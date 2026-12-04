use crate::seams::{
    AppConfig, AudioProcessor, CourseEvent, LessonItem, LessonResult, LessonStage,
    NoopTranscriber, PcmSink, Transcriber, Translator, TtsEngine,
};
use crate::srt::{
    is_valid_srt_artifact, parse_srt_file, wrap_entries_with_style, write_srt_file, SrtEntry,
    SubtitleStyle,
};
use std::collections::VecDeque;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const SAMPLE_RATE: usize = 48_000;
pub const FALLBACK_TTS_MODEL: &str = "edge-tts/vi-VN-NamMinhNeural";
pub const FADE_SAMPLES: usize = 144; // 3ms at 48kHz
/// Upper bound on PCM held in memory while streaming a timeline: 30s mono.
pub const TIMELINE_CHUNK_SAMPLES: usize = SAMPLE_RATE * 30;

/// Streams a sparse spoken timeline to a [`PcmSink`] in fixed-size chunks.
/// Memory is bounded by [`TIMELINE_CHUNK_SAMPLES`], not by video duration.
///
/// `mix_at` does real overlap-add: cue audio still sitting in the pending
/// buffer is summed with an overlapping cue before anything is written.
pub struct TimelineChunker {
    buffer: Vec<i16>,
    base: usize,
    zeros: Vec<i16>,
}

impl Default for TimelineChunker {
    fn default() -> Self {
        Self::new()
    }
}

impl TimelineChunker {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            base: 0,
            zeros: vec![0; TIMELINE_CHUNK_SAMPLES],
        }
    }

    fn buffered_until(&self) -> usize {
        self.base + self.buffer.len()
    }

    fn flush(&mut self, sink: &mut dyn PcmSink) -> Result<(), String> {
        if !self.buffer.is_empty() {
            sink.write(&self.buffer)?;
            self.base += self.buffer.len();
            self.buffer.clear();
        }
        Ok(())
    }

    /// Writes silence up to `pos`, keeping at most one chunk buffered.
    fn advance_to(
        &mut self,
        pos: usize,
        sink: &mut dyn PcmSink,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        while self.buffered_until() < pos {
            if cancel.load(Ordering::Relaxed) {
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            self.flush(sink)?;
            let n = (pos - self.base).min(TIMELINE_CHUNK_SAMPLES);
            sink.write(&self.zeros[..n])?;
            self.base += n;
        }
        Ok(())
    }

    /// Overlap-adds `samples` at absolute sample index `pos`.
    pub fn mix_at(
        &mut self,
        pos: usize,
        samples: &[i16],
        sink: &mut dyn PcmSink,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if pos < self.base {
            return Err(format!(
                "timeline cue at sample {} precedes flushed audio at {}",
                pos, self.base
            ));
        }
        self.advance_to(pos, sink, cancel)?;

        // Stream whole chunks straight through so one long cue cannot grow the
        // buffer past its bound; the tail stays buffered for overlap-add.
        let mut samples = samples;
        let offset = pos - self.base;
        if offset == 0 && self.buffer.is_empty() && samples.len() >= TIMELINE_CHUNK_SAMPLES {
            let whole = samples.len() - samples.len() % TIMELINE_CHUNK_SAMPLES;
            for chunk in samples[..whole].chunks(TIMELINE_CHUNK_SAMPLES) {
                sink.write(chunk)?;
                self.base += chunk.len();
            }
            samples = &samples[whole..];
            if samples.is_empty() {
                return Ok(());
            }
        }

        if offset + samples.len() > self.buffer.len() {
            self.buffer.resize(offset + samples.len(), 0);
        }
        for (dst, src) in self.buffer[offset..offset + samples.len()]
            .iter_mut()
            .zip(samples)
        {
            let mixed = *dst as i32 + *src as i32;
            *dst = mixed.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
        if self.buffer.len() >= TIMELINE_CHUNK_SAMPLES {
            self.flush(sink)?;
        }
        Ok(())
    }

    /// Pads with silence through `total` samples, then flushes the tail.
    pub fn finish(
        mut self,
        total: usize,
        sink: &mut dyn PcmSink,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        self.advance_to(total, sink, cancel)?;
        self.flush(sink)
    }
}

static NOOP_TRANSCRIBER: NoopTranscriber = NoopTranscriber;

pub struct DubEngine<'a> {
    pub translator: &'a dyn Translator,
    pub tts: &'a dyn TtsEngine,
    pub audio: &'a dyn AudioProcessor,
    pub transcriber: &'a dyn Transcriber,
    pub retry_delay_ms: u64,
    pub subtitle_style: SubtitleStyle,
}

impl<'a> DubEngine<'a> {
    pub fn new(
        translator: &'a dyn Translator,
        tts: &'a dyn TtsEngine,
        audio: &'a dyn AudioProcessor,
    ) -> Self {
        Self {
            translator,
            tts,
            audio,
            transcriber: &NOOP_TRANSCRIBER,
            retry_delay_ms: 1000,
            subtitle_style: SubtitleStyle::default(),
        }
    }

    pub fn with_transcriber(mut self, transcriber: &'a dyn Transcriber) -> Self {
        self.transcriber = transcriber;
        self
    }

    pub fn with_subtitle_style(mut self, style: SubtitleStyle) -> Self {
        self.subtitle_style = style.normalized();
        self
    }

    pub fn tts_workers_for_model(tts_model: &str, concurrency: usize) -> usize {
        let low = tts_model.to_lowercase();
        if low.starts_with("vieneu") || low.starts_with("google-tts") {
            1
        } else {
            concurrency.clamp(1, 8)
        }
    }

    pub fn process_course(
        &self,
        cfg: &AppConfig,
        lessons: &[LessonItem],
        only_translate: bool,
        cancel_flag: &Arc<AtomicBool>,
        on_event: &(dyn Fn(CourseEvent) + Sync),
    ) -> Vec<LessonResult> {
        let total = lessons.len();
        if total == 0 {
            return Vec::new();
        }

        let trans_workers = cfg.concurrency.clamp(1, 8).min(total);
        let tts_workers = if only_translate {
            0
        } else {
            Self::tts_workers_for_model(&cfg.tts_model, trans_workers).min(total)
        };
        let queue_cap = (trans_workers * 2).max(6);

        let trans_queue: Mutex<VecDeque<usize>> = Mutex::new((0..total).collect());
        let results_slots: Mutex<Vec<Option<LessonResult>>> = Mutex::new(vec![None; total]);
        let (tx, rx) = mpsc::sync_channel::<(usize, Vec<SrtEntry>)>(queue_cap);
        let tx_holder = Mutex::new(Some(tx));
        let active_translators = AtomicUsize::new(trans_workers);
        let rx_shared = Mutex::new(rx);

        std::thread::scope(|s| {
            // Stage 1: Translation Pool
            for _ in 0..trans_workers {
                s.spawn(|| {
                    loop {
                        if cancel_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        let next_idx = { trans_queue.lock().unwrap().pop_front() };
                        let Some(idx) = next_idx else { break };
                        let lesson = &lessons[idx];

                        let mut log_fn = |msg: &str| {
                            on_event(CourseEvent::Log {
                                index: idx,
                                title: lesson.rel_title.clone(),
                                message: msg.to_string(),
                            });
                        };

                        if !lesson.has_source_srt && !is_valid_srt_artifact(&lesson.srt_path) {
                            on_event(CourseEvent::StageChanged {
                                index: idx,
                                stage: LessonStage::Transcribing,
                            });
                            if let Err((status, err)) =
                                self.ensure_source_srt(cfg, lesson, cancel_flag, &mut log_fn)
                            {
                                let stage = if status == "cancelled" {
                                    LessonStage::Cancelled
                                } else {
                                    LessonStage::Error(err.clone())
                                };
                                let res = LessonResult {
                                    title: lesson.rel_title.clone(),
                                    status,
                                    translated_cues: 0,
                                    synthesized_utterances: 0,
                                    active_tts_model: cfg.tts_model.clone(),
                                    error: Some(err),
                                };
                                results_slots.lock().unwrap()[idx] = Some(res.clone());
                                on_event(CourseEvent::StageChanged { index: idx, stage });
                                on_event(CourseEvent::LessonCompleted(res));
                                continue;
                            }
                        }

                        on_event(CourseEvent::StageChanged {
                            index: idx,
                            stage: LessonStage::Translating,
                        });

                        match self.translate_lesson(cfg, lesson, cancel_flag, &mut log_fn) {
                            Ok(vi_entries) => {
                                if only_translate {
                                    let res = LessonResult {
                                        title: lesson.rel_title.clone(),
                                        status: "translated".to_string(),
                                        translated_cues: vi_entries.len(),
                                        synthesized_utterances: 0,
                                        active_tts_model: cfg.tts_model.clone(),
                                        error: None,
                                    };
                                    results_slots.lock().unwrap()[idx] = Some(res.clone());
                                    on_event(CourseEvent::StageChanged {
                                        index: idx,
                                        stage: LessonStage::Done,
                                    });
                                    on_event(CourseEvent::LessonCompleted(res));
                                } else {
                                    on_event(CourseEvent::StageChanged {
                                        index: idx,
                                        stage: LessonStage::QueuedForTts,
                                    });
                                    let mut payload = (idx, vi_entries);
                                    loop {
                                        if cancel_flag.load(Ordering::Relaxed) {
                                            let res = LessonResult {
                                                title: lesson.rel_title.clone(),
                                                status: "cancelled".to_string(),
                                                translated_cues: payload.1.len(),
                                                synthesized_utterances: 0,
                                                active_tts_model: cfg.tts_model.clone(),
                                                error: Some("Đã dừng theo yêu cầu".to_string()),
                                            };
                                            results_slots.lock().unwrap()[idx] = Some(res.clone());
                                            on_event(CourseEvent::StageChanged {
                                                index: idx,
                                                stage: LessonStage::Cancelled,
                                            });
                                            on_event(CourseEvent::LessonCompleted(res));
                                            break;
                                        }
                                        let send_res = {
                                            let guard = tx_holder.lock().unwrap();
                                            match guard.as_ref() {
                                                Some(sender) => sender.try_send(payload),
                                                None => break,
                                            }
                                        };
                                        match send_res {
                                            Ok(()) => break,
                                            Err(TrySendError::Full(returned)) => {
                                                payload = returned;
                                                std::thread::sleep(Duration::from_millis(20));
                                            }
                                            Err(TrySendError::Disconnected(_)) => break,
                                        }
                                    }
                                }
                            }
                            Err((status, translated_cues, err)) => {
                                let stage = if status == "cancelled" {
                                    LessonStage::Cancelled
                                } else {
                                    LessonStage::Error(err.clone())
                                };
                                let res = LessonResult {
                                    title: lesson.rel_title.clone(),
                                    status,
                                    translated_cues,
                                    synthesized_utterances: 0,
                                    active_tts_model: cfg.tts_model.clone(),
                                    error: Some(err),
                                };
                                results_slots.lock().unwrap()[idx] = Some(res.clone());
                                on_event(CourseEvent::StageChanged { index: idx, stage });
                                on_event(CourseEvent::LessonCompleted(res));
                            }
                        }
                    }

                    if active_translators.fetch_sub(1, Ordering::AcqRel) == 1 {
                        // Last translation worker closes channel so TTS workers exit cleanly
                        tx_holder.lock().unwrap().take();
                    }
                });
            }

            // Stage 2: Synthesis Pool
            for _ in 0..tts_workers {
                s.spawn(|| loop {
                    if cancel_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let item = { rx_shared.lock().unwrap().recv() };
                    let Ok((idx, vi_entries)) = item else { break };
                    let lesson = &lessons[idx];

                    on_event(CourseEvent::StageChanged {
                        index: idx,
                        stage: LessonStage::Synthesizing,
                    });

                    let mut log_fn = |msg: &str| {
                        on_event(CourseEvent::Log {
                            index: idx,
                            title: lesson.rel_title.clone(),
                            message: msg.to_string(),
                        });
                    };

                    let res =
                        self.synthesize_lesson(cfg, lesson, &vi_entries, cancel_flag, &mut log_fn);
                    let stage = if res.status == "cancelled" {
                        LessonStage::Cancelled
                    } else if let Some(err) = &res.error {
                        LessonStage::Error(err.clone())
                    } else {
                        LessonStage::Done
                    };
                    results_slots.lock().unwrap()[idx] = Some(res.clone());
                    on_event(CourseEvent::StageChanged { index: idx, stage });
                    on_event(CourseEvent::LessonCompleted(res));
                });
            }
        });

        let mut slots = results_slots.into_inner().unwrap();
        let mut out = Vec::with_capacity(total);
        for (idx, slot) in slots.iter_mut().enumerate() {
            if let Some(res) = slot.take() {
                out.push(res);
            } else {
                let res = LessonResult {
                    title: lessons[idx].rel_title.clone(),
                    status: "cancelled".to_string(),
                    translated_cues: 0,
                    synthesized_utterances: 0,
                    active_tts_model: cfg.tts_model.clone(),
                    error: Some("Đã dừng theo yêu cầu".to_string()),
                };
                on_event(CourseEvent::StageChanged {
                    index: idx,
                    stage: LessonStage::Cancelled,
                });
                on_event(CourseEvent::LessonCompleted(res.clone()));
                out.push(res);
            }
        }
        out
    }

    fn ensure_source_srt(
        &self,
        cfg: &AppConfig,
        lesson: &LessonItem,
        cancel_flag: &Arc<AtomicBool>,
        log: &mut dyn FnMut(&str),
    ) -> Result<(), (String, String)> {
        if lesson.has_source_srt || is_valid_srt_artifact(&lesson.srt_path) {
            return Ok(());
        }
        let Some(video_path) = &lesson.video_path else {
            return Err((
                "error".to_string(),
                "Không tìm thấy file phụ đề gốc (.srt) hoặc video nguồn".to_string(),
            ));
        };
        log("  Chưa có phụ đề gốc — đang tạo phụ đề tự động (STT)...");
        let entries = self
            .transcriber
            .transcribe(cfg, video_path, cancel_flag)
            .map_err(|err| {
                let status = if cancel_flag.load(Ordering::Relaxed) {
                    "cancelled"
                } else {
                    "error"
                };
                (status.to_string(), err)
            })?;
        if entries.is_empty() {
            return Err((
                "error".to_string(),
                "Bộ tạo phụ đề trả về 0 câu".to_string(),
            ));
        }
        write_srt_file(&lesson.srt_path, &entries)
            .map_err(|err| ("error".to_string(), err))?;
        log(&format!("  Đã tạo {} câu phụ đề gốc.", entries.len()));
        Ok(())
    }

    pub fn process_lesson(
        &self,
        cfg: &AppConfig,
        lesson: &LessonItem,
        only_translate: bool,
        cancel_flag: &Arc<AtomicBool>,
        log: &mut dyn FnMut(&str),
    ) -> LessonResult {
        if let Err((status, err)) = self.ensure_source_srt(cfg, lesson, cancel_flag, log) {
            return LessonResult {
                title: lesson.rel_title.clone(),
                status,
                translated_cues: 0,
                synthesized_utterances: 0,
                active_tts_model: cfg.tts_model.clone(),
                error: Some(err),
            };
        }

        let vi_entries = match self.translate_lesson(cfg, lesson, cancel_flag, log) {
            Ok(e) => e,
            Err((status, translated_cues, err)) => {
                return LessonResult {
                    title: lesson.rel_title.clone(),
                    status,
                    translated_cues,
                    synthesized_utterances: 0,
                    active_tts_model: cfg.tts_model.clone(),
                    error: Some(err),
                };
            }
        };

        if only_translate {
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "translated".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: 0,
                active_tts_model: cfg.tts_model.clone(),
                error: None,
            };
        }

        if cancel_flag.load(Ordering::Relaxed) {
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "cancelled".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: 0,
                active_tts_model: cfg.tts_model.clone(),
                error: Some("Đã dừng theo yêu cầu".to_string()),
            };
        }

        self.synthesize_lesson(cfg, lesson, &vi_entries, cancel_flag, log)
    }

    fn translate_lesson(
        &self,
        cfg: &AppConfig,
        lesson: &LessonItem,
        cancel_flag: &Arc<AtomicBool>,
        log: &mut dyn FnMut(&str),
    ) -> Result<Vec<SrtEntry>, (String, usize, String)> {
        if crate::srt::is_valid_srt_artifact(&lesson.out_srt_path) {
            log("  Đã có file .vi.srt, bỏ qua bước dịch.");
            return parse_srt_file(&lesson.out_srt_path)
                .map_err(|err| ("error".to_string(), 0, err));
        }

        log("  Đang dịch phụ đề...");
        let src_entries = match parse_srt_file(&lesson.srt_path) {
            Ok(e) if !e.is_empty() => e,
            Ok(_) => return Err(("error".to_string(), 0, "File phụ đề gốc trống".to_string())),
            Err(err) => return Err(("error".to_string(), 0, err)),
        };

        let mut translated = Vec::with_capacity(src_entries.len());
        let batch_size = 30;
        for (batch_idx, chunk) in src_entries.chunks(batch_size).enumerate() {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err((
                    "cancelled".to_string(),
                    translated.len(),
                    "Đã dừng theo yêu cầu".to_string(),
                ));
            }
            let batch_out = match translate_batch_with_retry(
                self.translator,
                cfg,
                chunk,
                self.retry_delay_ms,
                cancel_flag,
            ) {
                Ok(out) => out,
                Err((status, err)) => return Err((status, translated.len(), err)),
            };
            translated.extend(batch_out);
            log(&format!(
                "  Dịch xong {}/{} câu...",
                (batch_idx * batch_size + chunk.len()).min(src_entries.len()),
                src_entries.len()
            ));
        }

        let export_entries = wrap_entries_with_style(&translated, &self.subtitle_style);
        write_srt_file(&lesson.out_srt_path, &export_entries)
            .map_err(|err| ("error".to_string(), translated.len(), err))?;
        Ok(translated)
    }

    fn synthesize_lesson(
        &self,
        cfg: &AppConfig,
        lesson: &LessonItem,
        vi_entries: &[SrtEntry],
        cancel_flag: &Arc<AtomicBool>,
        log: &mut dyn FnMut(&str),
    ) -> LessonResult {
        let mut active_tts_model = cfg.tts_model.clone();
        if crate::srt::is_valid_audio_artifact(&lesson.out_audio_path) {
            log("  Đã có file audio .vi.m4a, bỏ qua bước TTS.");
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "done".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: 0,
                active_tts_model,
                error: None,
            };
        }

        if let Some(parent) = lesson.out_audio_path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                return LessonResult {
                    title: lesson.rel_title.clone(),
                    status: "error".to_string(),
                    translated_cues: vi_entries.len(),
                    synthesized_utterances: 0,
                    active_tts_model,
                    error: Some(err.to_string()),
                };
            }
        }

        let utterances = merge_short_entries_for_tts(vi_entries);
        let fallback_dur = vi_entries.last().map(|e| e.end_ms + 2000).unwrap_or(5000);
        let total_dur_ms = self
            .audio
            .probe_duration_ms(lesson.video_path.as_deref(), fallback_dur, cancel_flag.as_ref());
        let total_samples =
            ((total_dur_ms as f64 / 1000.0) * SAMPLE_RATE as f64) as usize + SAMPLE_RATE;
        let max_speed = cfg.max_speed.clamp(1.0, 1.5);

        let tmp_audio_path =
            std::path::PathBuf::from(format!("{}.tmp", lesson.out_audio_path.display()));
        let mut sink = match self.audio.open_m4a_encoder(&tmp_audio_path) {
            Ok(sink) => sink,
            Err(err) => {
                let _ = fs::remove_file(&tmp_audio_path);
                return LessonResult {
                    title: lesson.rel_title.clone(),
                    status: "error".to_string(),
                    translated_cues: vi_entries.len(),
                    synthesized_utterances: 0,
                    active_tts_model,
                    error: Some(err),
                };
            }
        };
        let mut timeline = TimelineChunker::new();

        for (i, entry) in utterances.iter().enumerate() {
            if cancel_flag.load(Ordering::Relaxed) {
                return LessonResult {
                    title: lesson.rel_title.clone(),
                    status: "cancelled".to_string(),
                    translated_cues: vi_entries.len(),
                    synthesized_utterances: i,
                    active_tts_model,
                    error: Some("Đã dừng theo yêu cầu".to_string()),
                };
            }

            let clean_text = sanitize_tts_text(&entry.text);
            let raw_bytes = match self.call_tts_with_fallback(
                cfg,
                &clean_text,
                &mut active_tts_model,
                cancel_flag,
                log,
            ) {
                Ok(b) => b,
                Err(err) => {
                    let is_cancelled = cancel_flag.load(Ordering::Relaxed);
                    return LessonResult {
                        title: lesson.rel_title.clone(),
                        status: if is_cancelled { "cancelled" } else { "error" }.to_string(),
                        translated_cues: vi_entries.len(),
                        synthesized_utterances: i,
                        active_tts_model,
                        error: Some(if is_cancelled {
                            "Đã dừng theo yêu cầu".to_string()
                        } else {
                            err
                        }),
                    };
                }
            };

            let decoded = match self
                .audio
                .decode_pcm_s16le(&raw_bytes, None, cancel_flag.as_ref())
            {
                Ok(s) => s,
                Err(err) => {
                    return LessonResult {
                        title: lesson.rel_title.clone(),
                        status: "error".to_string(),
                        translated_cues: vi_entries.len(),
                        synthesized_utterances: i,
                        active_tts_model,
                        error: Some(err),
                    };
                }
            };

            let mut trimmed = trim_pcm_silence(&decoded).to_vec();
            let next_start_ms = if i + 1 < utterances.len() {
                utterances[i + 1].start_ms
            } else {
                total_dur_ms
            };
            let allowed_ms = next_start_ms
                .saturating_sub(entry.start_ms)
                .saturating_sub(30)
                .max(200) as f64;
            let allowed_samples = ((allowed_ms / 1000.0) * SAMPLE_RATE as f64) as usize;

            if trimmed.len() > allowed_samples {
                trimmed = compress_internal_silence(&trimmed, allowed_samples, SAMPLE_RATE);
            }

            let dur_ms = (trimmed.len() as f64 * 1000.0) / SAMPLE_RATE as f64;
            if dur_ms > allowed_ms {
                let factor = ((dur_ms / allowed_ms) as f32).min(max_speed);
                if factor > 1.02 {
                    match self
                        .audio
                        .decode_pcm_s16le(&raw_bytes, Some(factor), cancel_flag.as_ref())
                    {
                        Ok(fast_decoded) => {
                            let fast_trimmed = trim_pcm_silence(&fast_decoded);
                            trimmed = compress_internal_silence(fast_trimmed, allowed_samples, SAMPLE_RATE);
                        }
                        Err(err) => {
                            return LessonResult {
                                title: lesson.rel_title.clone(),
                                status: "error".to_string(),
                                translated_cues: vi_entries.len(),
                                synthesized_utterances: i,
                                active_tts_model,
                                error: Some(err),
                            };
                        }
                    }
                }
            }

            let start_sample = ((entry.start_ms as f64 / 1000.0) * SAMPLE_RATE as f64) as usize;
            let write_len = trimmed
                .len()
                .min(total_samples.saturating_sub(start_sample))
                .min(allowed_samples);

            if write_len > 0 {
                apply_edge_fade(&mut trimmed[..write_len], FADE_SAMPLES);
                if let Err(err) = timeline.mix_at(
                    start_sample,
                    &trimmed[..write_len],
                    sink.as_mut(),
                    cancel_flag,
                ) {
                    let _ = fs::remove_file(&tmp_audio_path);
                    let is_cancelled = cancel_flag.load(Ordering::Relaxed);
                    return LessonResult {
                        title: lesson.rel_title.clone(),
                        status: if is_cancelled { "cancelled" } else { "error" }.to_string(),
                        translated_cues: vi_entries.len(),
                        synthesized_utterances: i,
                        active_tts_model,
                        error: Some(err),
                    };
                }
            }

            if (i + 1) % 15 == 0 || i + 1 == utterances.len() {
                log(&format!("  TTS xong {}/{} cụm...", i + 1, utterances.len()));
            }
        }

        if let Err(err) = timeline.finish(total_samples, sink.as_mut(), cancel_flag) {
            let _ = fs::remove_file(&tmp_audio_path);
            let is_cancelled = cancel_flag.load(Ordering::Relaxed);
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: if is_cancelled { "cancelled" } else { "error" }.to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: utterances.len(),
                active_tts_model,
                error: Some(err),
            };
        }
        if let Err(err) = sink.finish() {
            let _ = fs::remove_file(&tmp_audio_path);
            let is_cancelled = cancel_flag.load(Ordering::Relaxed);
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: if is_cancelled { "cancelled" } else { "error" }.to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: utterances.len(),
                active_tts_model,
                error: Some(err),
            };
        }
        let tmp_ok = fs::metadata(&tmp_audio_path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
        if !tmp_ok {
            let _ = fs::remove_file(&tmp_audio_path);
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "error".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: utterances.len(),
                active_tts_model,
                error: Some("Encoded audio output is empty".to_string()),
            };
        }
        if let Err(err) = fs::rename(&tmp_audio_path, &lesson.out_audio_path) {
            let _ = fs::remove_file(&tmp_audio_path);
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "error".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: utterances.len(),
                active_tts_model,
                error: Some(format!("Failed to finalize audio file: {}", err)),
            };
        }

        LessonResult {
            title: lesson.rel_title.clone(),
            status: "done".to_string(),
            translated_cues: vi_entries.len(),
            synthesized_utterances: utterances.len(),
            active_tts_model,
            error: None,
        }
    }

    pub fn sleep_cancellable(total_ms: u64, cancel_flag: &AtomicBool) -> bool {
        let mut remaining = total_ms;
        while remaining > 0 {
            if cancel_flag.load(Ordering::Relaxed) {
                return true;
            }
            let step = remaining.min(50);
            std::thread::sleep(Duration::from_millis(step));
            remaining -= step;
        }
        cancel_flag.load(Ordering::Relaxed)
    }

    pub fn call_tts_with_fallback(
        &self,
        cfg: &AppConfig,
        text: &str,
        active_tts_model: &mut String,
        cancel_flag: &AtomicBool,
        log: &mut dyn FnMut(&str),
    ) -> Result<Vec<u8>, String> {
        synthesize_tts_with_fallback(
            self.tts,
            cfg,
            text,
            active_tts_model,
            self.retry_delay_ms,
            cancel_flag,
            log,
        )
    }
}

pub fn synthesize_tts_with_fallback(
    tts: &dyn TtsEngine,
    cfg: &AppConfig,
    text: &str,
    active_tts_model: &mut String,
    retry_delay_ms: u64,
    cancel_flag: &AtomicBool,
    log: &mut dyn FnMut(&str),
) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    let primary_attempts = if active_tts_model == FALLBACK_TTS_MODEL {
        3
    } else {
        2
    };
    for attempt in 0..primary_attempts {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("Đã dừng theo yêu cầu".to_string());
        }
        if attempt > 0
            && retry_delay_ms > 0
            && DubEngine::sleep_cancellable(retry_delay_ms, cancel_flag)
        {
            return Err("Đã dừng theo yêu cầu".to_string());
        }
        match tts.synthesize(cfg, active_tts_model, text) {
            Ok(bytes) => return Ok(bytes),
            Err(err) => {
                last_err = err.message.clone();
                if cancel_flag.load(Ordering::Relaxed) {
                    return Err("Đã dừng theo yêu cầu".to_string());
                }
                if !err.is_retryable() {
                    return Err(last_err);
                }
            }
        }
    }

    if active_tts_model != FALLBACK_TTS_MODEL {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("Đã dừng theo yêu cầu".to_string());
        }
        log(&format!(
            "  [Fallback] {} bị lỗi/giới hạn ({}), chuyển sang {}...",
            active_tts_model, last_err, FALLBACK_TTS_MODEL
        ));
        *active_tts_model = FALLBACK_TTS_MODEL.to_string();
        for attempt in 0..3 {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            if attempt > 0
                && retry_delay_ms > 0
                && DubEngine::sleep_cancellable(retry_delay_ms * (1 << attempt), cancel_flag)
            {
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            match tts.synthesize(cfg, active_tts_model, text) {
                Ok(bytes) => return Ok(bytes),
                Err(err) => {
                    last_err = err.message.clone();
                    if cancel_flag.load(Ordering::Relaxed) {
                        return Err("Đã dừng theo yêu cầu".to_string());
                    }
                    if !err.is_retryable() {
                        return Err(last_err);
                    }
                }
            }
        }
    }

    Err(last_err)
}

pub fn translate_batch_with_retry(
    translator: &dyn Translator,
    cfg: &AppConfig,
    chunk: &[SrtEntry],
    retry_delay_ms: u64,
    cancel_flag: &AtomicBool,
) -> Result<Vec<SrtEntry>, (String, String)> {
    let mut last_err = String::new();
    for attempt in 0..3 {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err(("cancelled".to_string(), "Đã dừng theo yêu cầu".to_string()));
        }
        if attempt > 0
            && retry_delay_ms > 0
            && DubEngine::sleep_cancellable(retry_delay_ms * attempt as u64, cancel_flag)
        {
            return Err(("cancelled".to_string(), "Đã dừng theo yêu cầu".to_string()));
        }
        match translator.translate_batch(cfg, chunk) {
            Ok(out) if out.len() == chunk.len() => return Ok(out),
            Ok(out) => {
                last_err = format!(
                    "Số câu dịch trả về ({}) không khớp batch ({})",
                    out.len(),
                    chunk.len()
                );
            }
            Err(err) => {
                last_err = err;
            }
        }
    }
    Err(("error".to_string(), last_err))
}

pub fn compress_internal_silence(samples: &[i16], target_samples: usize, sample_rate: usize) -> Vec<i16> {
    if samples.len() <= target_samples {
        return samples.to_vec();
    }

    let threshold = 180u16;
    let min_run = (sample_rate * 120) / 1000;
    let min_floor = (sample_rate * 60) / 1000;
    let fade = ((sample_rate * 3) / 1000).max(1);

    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < samples.len() {
        if samples[i].unsigned_abs() <= threshold {
            let start = i;
            while i < samples.len() && samples[i].unsigned_abs() <= threshold {
                i += 1;
            }
            if i - start >= min_run && i - start > min_floor {
                runs.push((start, i));
            }
        } else {
            i += 1;
        }
    }

    let total_reducible: usize = runs.iter().map(|(s, e)| (e - s) - min_floor).sum();
    if total_reducible == 0 {
        return samples.to_vec();
    }

    let excess = samples.len() - target_samples;
    let ratio = (excess as f64 / total_reducible as f64).min(1.0);

    let mut out = Vec::with_capacity(samples.len().saturating_sub((excess).min(total_reducible)));
    let mut cursor = 0usize;

    for (s, e) in runs {
        if s > cursor {
            out.extend_from_slice(&samples[cursor..s]);
        }
        let run_len = e - s;
        let reducible = run_len - min_floor;
        let cut = ((reducible as f64 * ratio).round() as usize).min(reducible);
        let keep = run_len - cut;

        let head_keep = keep / 2;
        let tail_keep = keep - head_keep;
        let splice_idx = out.len() + head_keep;

        out.extend_from_slice(&samples[s..s + head_keep]);
        out.extend_from_slice(&samples[e - tail_keep..e]);

        // Smooth 3ms crossfade across the splice boundary
        let f = fade.min(head_keep).min(tail_keep);
        for k in 0..f {
            let t = k as f32 / f as f32;
            let idx_left = splice_idx - f + k;
            let idx_right = splice_idx + k;
            out[idx_left] = (out[idx_left] as f32 * (1.0 - t)) as i16;
            out[idx_right] = (out[idx_right] as f32 * t) as i16;
        }
        cursor = e;
    }

    if cursor < samples.len() {
        out.extend_from_slice(&samples[cursor..]);
    }
    out
}

pub fn sanitize_tts_text(text: &str) -> String {
    let replaced = text
        .replace('&', " và ")
        .replace(['<', '>'], " ");
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn trim_pcm_silence(samples: &[i16]) -> &[i16] {
    let threshold = 180u16;
    let start = samples
        .iter()
        .position(|&s| s.unsigned_abs() > threshold)
        .unwrap_or(0);
    let end = samples
        .iter()
        .rposition(|&s| s.unsigned_abs() > threshold)
        .map(|p| p + 1)
        .unwrap_or(samples.len());
    if start >= end {
        samples
    } else {
        &samples[start..end]
    }
}

pub fn apply_edge_fade(samples: &mut [i16], fade_len: usize) {
    let len = samples.len();
    if len == 0 || fade_len == 0 {
        return;
    }
    let f = fade_len.min(len / 2);
    for i in 0..f {
        let gain = i as f32 / f as f32;
        samples[i] = (samples[i] as f32 * gain) as i16;
        samples[len - 1 - i] = (samples[len - 1 - i] as f32 * gain) as i16;
    }
}

pub fn merge_short_entries_for_tts(entries: &[SrtEntry]) -> Vec<SrtEntry> {
    let mut merged: Vec<SrtEntry> = Vec::new();
    for e in entries {
        if let Some(last) = merged.last_mut() {
            let last_dur = last.end_ms.saturating_sub(last.start_ms);
            let gap = e.start_ms.saturating_sub(last.end_ms);
            let combined_dur = e.end_ms.saturating_sub(last.start_ms);
            if last_dur < 2000 && gap <= 1000 && combined_dur <= 12000 {
                last.end_ms = last.end_ms.max(e.end_ms);
                if !last.text.ends_with(['.', '!', '?', ',', ';']) {
                    last.text.push(',');
                }
                last.text.push(' ');
                last.text.push_str(e.text.trim());
                continue;
            }
        }
        merged.push(e.clone());
    }
    merged
}
