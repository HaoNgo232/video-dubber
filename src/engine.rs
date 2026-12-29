use crate::seams::{
    AppConfig, AudioProcessor, CourseEvent, CriticKind, CriticRequest, GuidedRetranslationRequest,
    LessonItem, LessonResult, LessonStage, NoopTranscriber, RepairRequest, RepairStage,
    SyllableRateCache, Transcriber, Translator, TtsEngine, UtteranceBudget,
    DISPLAY_MAX_LINE_CHARS, DISPLAY_MAX_LINES,
};
use crate::measurement::{
    classify_utterance_boundary_kind, estimate_f0_fall_semitones, measure_cue_integrity_entries,
    measure_display, measure_spoken_fit, measurement_sidecar_path, write_lesson_measurement,
    CueBoundaryKind, LessonMeasurement, SpokenFitReport, UtteranceFitSample,
};
use crate::srt::{is_valid_srt_artifact, parse_srt_file, write_srt_file, SrtEntry};
use std::collections::VecDeque;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const SAMPLE_RATE: usize = 48_000;
pub const FALLBACK_TTS_MODEL: &str = "edge-tts/vi-VN-NamMinhNeural";
/// Fallback speak rate used until a voice has been measured from synthesized audio.
pub const DEFAULT_SYLLABLES_PER_SEC: f64 = 4.5;
/// Lines within this margin over the spoken budget keep their faithful wording.
pub const SPOKEN_OVERFLOW_MARGIN: f64 = 0.10;
pub const FADE_SAMPLES: usize = 144; // 3ms at 48kHz

static NOOP_TRANSCRIBER: NoopTranscriber = NoopTranscriber;

/// Translated entries plus the soft-fail cue indexes still over their
/// spoken budget after repair and the critic pass.
type TranslatedLesson = (Vec<SrtEntry>, Vec<usize>);

pub struct DubEngine<'a> {
    pub translator: &'a dyn Translator,
    pub tts: &'a dyn TtsEngine,
    pub audio: &'a dyn AudioProcessor,
    pub transcriber: &'a dyn Transcriber,
    pub retry_delay_ms: u64,
    syllable_rates: SyllableRateCache,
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
            syllable_rates: SyllableRateCache::new(),
        }
    }

    pub fn with_transcriber(mut self, transcriber: &'a dyn Transcriber) -> Self {
        self.transcriber = transcriber;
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
        let (tx, rx) = mpsc::sync_channel::<(usize, Vec<SrtEntry>, Vec<usize>)>(queue_cap);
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
                            Ok((vi_entries, soft_fails)) => {
                                if only_translate {
                                    self.record_lesson_measurement(
                                        lesson,
                                        &vi_entries,
                                        None,
                                        &soft_fails,
                                        &mut log_fn,
                                    );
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
                                    let mut payload = (idx, vi_entries, soft_fails);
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
                    let Ok((idx, vi_entries, soft_fails)) = item else { break };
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

                    let mut fit_samples: Vec<UtteranceFitSample> = Vec::new();
                    let res = self.synthesize_lesson(
                        cfg,
                        lesson,
                        &vi_entries,
                        cancel_flag,
                        &mut log_fn,
                        &mut fit_samples,
                    );
                    if res.status == "done" && !fit_samples.is_empty() {
                        self.record_lesson_measurement(
                            lesson,
                            &vi_entries,
                            Some(measure_spoken_fit(&fit_samples)),
                            &soft_fails,
                            &mut log_fn,
                        );
                    }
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

    fn record_lesson_measurement(
        &self,
        lesson: &LessonItem,
        vi_entries: &[SrtEntry],
        spoken: Option<SpokenFitReport>,
        soft_fail_cues: &[usize],
        log: &mut dyn FnMut(&str),
    ) {
        let source_entries = parse_srt_file(&lesson.srt_path).unwrap_or_default();
        let measurement = LessonMeasurement {
            title: lesson.rel_title.clone(),
            display: measure_display(&source_entries, vi_entries),
            spoken,
            soft_fail_cues: soft_fail_cues.to_vec(),
            integrity: measure_cue_integrity_entries(vi_entries),
        };
        if let Err(err) = write_lesson_measurement(
            &measurement_sidecar_path(&lesson.out_srt_path),
            &measurement,
        ) {
            log(&format!("  Không ghi được báo cáo đo lường: {}", err));
        }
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

        let (vi_entries, soft_fails) = match self.translate_lesson(cfg, lesson, cancel_flag, log) {
            Ok(pair) => pair,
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
            self.record_lesson_measurement(lesson, &vi_entries, None, &soft_fails, log);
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

        let mut fit_samples: Vec<UtteranceFitSample> = Vec::new();
        let result = self.synthesize_lesson(
            cfg,
            lesson,
            &vi_entries,
            cancel_flag,
            log,
            &mut fit_samples,
        );
        if result.status == "done" && !fit_samples.is_empty() {
            self.record_lesson_measurement(
                lesson,
                &vi_entries,
                Some(measure_spoken_fit(&fit_samples)),
                &soft_fails,
                log,
            );
        }
        result
    }

    fn translate_lesson(
        &self,
        cfg: &AppConfig,
        lesson: &LessonItem,
        cancel_flag: &Arc<AtomicBool>,
        log: &mut dyn FnMut(&str),
    ) -> Result<TranslatedLesson, (String, usize, String)> {
        if crate::srt::is_valid_srt_artifact(&lesson.out_srt_path) {
            log("  Đã có file .vi.srt, bỏ qua bước dịch.");
            return parse_srt_file(&lesson.out_srt_path)
                .map(|entries| (entries, Vec::new()))
                .map_err(|err| ("error".to_string(), 0, err));
        }

        log("  Đang dịch phụ đề...");
        let src_entries = match parse_srt_file(&lesson.srt_path) {
            Ok(e) if !e.is_empty() => e,
            Ok(_) => return Err(("error".to_string(), 0, "File phụ đề gốc trống".to_string())),
            Err(err) => return Err(("error".to_string(), 0, err)),
        };

        let brief = make_translation_brief(
            self.translator,
            cfg,
            &lesson.rel_title,
            &src_entries,
        );

        let syllables_per_sec = self
            .syllable_rates
            .rate_for(&cfg.tts_model, DEFAULT_SYLLABLES_PER_SEC);
        let budgets = budgets_for_entries(&src_entries, syllables_per_sec);
        let mut translated = Vec::with_capacity(src_entries.len());
        let mut soft_fails: Vec<usize> = Vec::new();
        let batch_size = 30;
        for (batch_idx, chunk) in src_entries.chunks(batch_size).enumerate() {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err((
                    "cancelled".to_string(),
                    translated.len(),
                    "Đã dừng theo yêu cầu".to_string(),
                ));
            }
            let offset = batch_idx * batch_size;
            let chunk_budgets = &budgets[offset..offset + chunk.len()];
            let mut batch_out = match translate_batch_with_retry_and_budgets(
                self.translator,
                cfg,
                chunk,
                brief.as_deref(),
                chunk_budgets,
                self.retry_delay_ms,
                cancel_flag,
            ) {
                Ok(out) => out,
                Err((status, err)) => return Err((status, translated.len(), err)),
            };
            let repair_ctx = BudgetRepair {
                translator: self.translator,
                cfg,
                brief: brief.as_deref(),
                source: chunk,
                budgets: chunk_budgets,
                cancel_flag,
            };
            repair_over_budget(&repair_ctx, &mut batch_out, log);
            critic_pass(&repair_ctx, &mut batch_out, log);
            soft_fails.extend(soft_fail_cue_indexes(&batch_out, chunk_budgets));
            translated.extend(batch_out);
            log(&format!(
                "  Dịch xong {}/{} câu...",
                (batch_idx * batch_size + chunk.len()).min(src_entries.len()),
                src_entries.len()
            ));
        }

        write_srt_file(&lesson.out_srt_path, &translated)
            .map_err(|err| ("error".to_string(), translated.len(), err))?;
        Ok((translated, soft_fails))
    }

    fn synthesize_lesson(
        &self,
        cfg: &AppConfig,
        lesson: &LessonItem,
        vi_entries: &[SrtEntry],
        cancel_flag: &Arc<AtomicBool>,
        log: &mut dyn FnMut(&str),
        fit_samples: &mut Vec<UtteranceFitSample>,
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
            .probe_duration_ms(lesson.video_path.as_deref(), fallback_dur);
        let total_samples =
            ((total_dur_ms as f64 / 1000.0) * SAMPLE_RATE as f64) as usize + SAMPLE_RATE;
        let mut timeline: Vec<i16> = vec![0; total_samples];
        let max_speed = cfg.max_speed.clamp(1.0, 1.5);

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

            // Final derivation safety net (covers entries loaded from a cached
            // .vi.srt, which carries no Spoken Text): respell whatever foreign
            // terms remain instead of voicing them raw. Wording is unchanged.
            let spoken_source = derive_spoken_text(&entry.text, entry.tts_text.as_deref(), &[]);
            let clean_text = sanitize_tts_text(&spoken_source);
            // Long utterances are synthesized as capped segments; each
            // segment's decoded PCM is concatenated into this slot below.
            let mut segment_audio: Vec<Vec<u8>> = Vec::new();
            for segment in split_long_tts_text(&clean_text) {
                match self.call_tts_with_fallback(
                    cfg,
                    &segment,
                    &mut active_tts_model,
                    cancel_flag,
                    log,
                ) {
                    Ok(b) => segment_audio.push(b),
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
                }
            }

            let mut decoded: Vec<i16> = Vec::new();
            for bytes in &segment_audio {
                match self.audio.decode_pcm_s16le(bytes, None) {
                    Ok(samples) => decoded.extend(samples),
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

            let mut trimmed = trim_pcm_silence(&decoded).to_vec();
            let raw_trimmed_ms = trimmed.len() as f64 * 1000.0 / SAMPLE_RATE as f64;
            let mut after_silence_ms = raw_trimmed_ms;
            let mut speed_factor_applied = 1.0f64;
            self.syllable_rates.record(
                &active_tts_model,
                count_syllables(&clean_text) as f64,
                trimmed.len() as f64 / SAMPLE_RATE as f64,
            );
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
                after_silence_ms = trimmed.len() as f64 * 1000.0 / SAMPLE_RATE as f64;
            }

            let dur_ms = (trimmed.len() as f64 * 1000.0) / SAMPLE_RATE as f64;
            if dur_ms > allowed_ms {
                let factor = ((dur_ms / allowed_ms) as f32).min(max_speed);
                if factor > 1.02 {
                    let mut fast_decoded: Vec<i16> = Vec::new();
                    let mut decode_err: Option<String> = None;
                    for bytes in &segment_audio {
                        match self.audio.decode_pcm_s16le(bytes, Some(factor)) {
                            Ok(samples) => fast_decoded.extend(samples),
                            Err(err) => {
                                decode_err = Some(err);
                                break;
                            }
                        }
                    }
                    match decode_err {
                        Some(err) => {
                            return LessonResult {
                                title: lesson.rel_title.clone(),
                                status: "error".to_string(),
                                translated_cues: vi_entries.len(),
                                synthesized_utterances: i,
                                active_tts_model,
                                error: Some(err),
                            };
                        }
                        None => {
                            let fast_trimmed = trim_pcm_silence(&fast_decoded);
                            trimmed = compress_internal_silence(fast_trimmed, allowed_samples, SAMPLE_RATE);
                            speed_factor_applied = factor as f64;
                        }
                    }
                }
            }

            let start_sample = ((entry.start_ms as f64 / 1000.0) * SAMPLE_RATE as f64) as usize;
            let write_len = trimmed
                .len()
                .min(timeline.len().saturating_sub(start_sample))
                .min(allowed_samples);

            let start_ms = entry.start_ms as f64;
            let written_ms = write_len as f64 * 1000.0 / SAMPLE_RATE as f64;
            let audible_end_ms = start_ms + written_ms;
            let trailing_silence_ms = utterances
                .get(i + 1)
                .map(|next| next.start_ms as f64 - audible_end_ms);
            let boundary_kind = classify_utterance_boundary_kind(
                &entry.text,
                utterances.get(i + 1).map(|next| next.text.as_str()),
            );
            let f0_fall_semitones =
                estimate_f0_fall_semitones(&trimmed, SAMPLE_RATE as u32);

            fit_samples.push(UtteranceFitSample {
                allowed_ms,
                raw_trimmed_ms,
                after_silence_ms,
                speed_factor_applied,
                final_ms: trimmed.len() as f64 * 1000.0 / SAMPLE_RATE as f64,
                written_ms,
                max_speed: max_speed as f64,
                cue_ids: vec![entry.index],
                start_ms,
                audible_end_ms,
                trailing_silence_ms,
                boundary_kind: Some(boundary_kind),
                f0_fall_semitones,
            });

            if write_len > 0 {
                apply_edge_fade(&mut trimmed[..write_len], FADE_SAMPLES);
                for j in 0..write_len {
                    let mixed = timeline[start_sample + j] as i32 + trimmed[j] as i32;
                    timeline[start_sample + j] =
                        mixed.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                }
            }

            if (i + 1) % 15 == 0 || i + 1 == utterances.len() {
                log(&format!("  TTS xong {}/{} cụm...", i + 1, utterances.len()));
            }
        }

        let tmp_audio_path =
            std::path::PathBuf::from(format!("{}.tmp", lesson.out_audio_path.display()));
        if let Err(err) = self.audio.encode_m4a(&timeline, &tmp_audio_path) {
            let _ = fs::remove_file(&tmp_audio_path);
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "error".to_string(),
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

        if let Some(rate) = self.syllable_rates.measured_rate(&active_tts_model) {
            log(&format!(
                "  [budget] measured TTS rate for {}: {:.2} syllables/sec",
                active_tts_model, rate
            ));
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

pub const BRIEF_OPENING_CUES: usize = 60;

pub fn make_translation_brief(
    translator: &dyn Translator,
    cfg: &AppConfig,
    title: &str,
    entries: &[SrtEntry],
) -> Option<String> {
    if entries.is_empty() && title.trim().is_empty() {
        return None;
    }
    let opening = &entries[..entries.len().min(BRIEF_OPENING_CUES)];
    match translator.generate_brief(cfg, title, opening) {
        Ok(b) if !b.trim().is_empty() => Some(b.trim().to_string()),
        _ => None,
    }
}

pub fn translate_batch_with_retry(
    translator: &dyn Translator,
    cfg: &AppConfig,
    chunk: &[SrtEntry],
    brief: Option<&str>,
    retry_delay_ms: u64,
    cancel_flag: &AtomicBool,
) -> Result<Vec<SrtEntry>, (String, String)> {
    translate_batch_with_retry_inner(translator, cfg, chunk, brief, None, retry_delay_ms, cancel_flag)
}

pub fn translate_batch_with_retry_and_budgets(
    translator: &dyn Translator,
    cfg: &AppConfig,
    chunk: &[SrtEntry],
    brief: Option<&str>,
    budgets: &[UtteranceBudget],
    retry_delay_ms: u64,
    cancel_flag: &AtomicBool,
) -> Result<Vec<SrtEntry>, (String, String)> {
    translate_batch_with_retry_inner(
        translator,
        cfg,
        chunk,
        brief,
        Some(budgets),
        retry_delay_ms,
        cancel_flag,
    )
}

fn translate_batch_with_retry_inner(
    translator: &dyn Translator,
    cfg: &AppConfig,
    chunk: &[SrtEntry],
    brief: Option<&str>,
    budgets: Option<&[UtteranceBudget]>,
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
        let result = match budgets {
            Some(b) => translator.translate_batch_with_budgets(cfg, chunk, brief, b),
            None => translator.translate_batch_with_brief(cfg, chunk, brief),
        };
        match result {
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

/// Allowed speaking window for entry `idx`: until the next entry starts
/// (minus a 30ms margin, at least 200ms); the last entry uses its own span.
pub fn allowed_window_ms(entries: &[SrtEntry], idx: usize) -> u64 {
    let Some(entry) = entries.get(idx) else {
        return 200;
    };
    match entries.get(idx + 1) {
        Some(next) => next.start_ms.saturating_sub(entry.start_ms).saturating_sub(30).max(200),
        None => entry.end_ms.saturating_sub(entry.start_ms).max(200),
    }
}

pub fn budgets_for_entries(entries: &[SrtEntry], syllables_per_sec: f64) -> Vec<UtteranceBudget> {
    entries
        .iter()
        .enumerate()
        .map(|(i, _)| UtteranceBudget::for_window(allowed_window_ms(entries, i), syllables_per_sec))
        .collect()
}

/// Vietnamese syllables are space-separated; hyphenated respellings
/// ("Clo-đờ") and words are counted token by token.
pub fn count_syllables(text: &str) -> usize {
    text.split_whitespace()
        .map(|token| {
            let token = token.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
            token
                .split('-')
                .filter(|part| part.chars().any(|c| c.is_alphanumeric()))
                .count()
        })
        .sum()
}

/// One row of the Translation Brief's terminology table: how a foreign term
/// is shown on screen and how it is respelled for speech.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefTerm {
    pub displayed: String,
    pub spoken: String,
}

fn clean_brief_cell(s: &str) -> String {
    s.trim()
        .trim_matches(|c: char| {
            matches!(c, '`' | '"' | '\'' | '*' | '#' | '>' | ':' | ',' | ';')
        })
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .to_string()
}

fn strip_list_marker(s: &str) -> &str {
    let mut out = s.trim_start();
    loop {
        if let Some(rest) = out
            .strip_prefix('-')
            .or_else(|| out.strip_prefix('*'))
            .or_else(|| out.strip_prefix('•'))
        {
            out = rest.trim_start();
            continue;
        }
        let digits: usize = out.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            let rest = &out[digits..];
            if let Some(after) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
                out = after.trim_start();
                continue;
            }
        }
        return out;
    }
}

/// Parse the terminology table out of a Translation Brief. The instructed
/// row shape is "English term -> displayed form | spoken respelling";
/// rows with only "displayed | spoken" are accepted too. Malformed lines
/// are skipped: the brief is prose, so parsing must never fail.
pub fn parse_brief_terminology(brief: &str) -> Vec<BriefTerm> {
    let mut out: Vec<BriefTerm> = Vec::new();
    let mut push = |displayed: String, spoken: String| {
        if displayed.is_empty()
            || spoken.is_empty()
            || displayed.chars().count() > 40
            || spoken.chars().count() > 60
            || !displayed.chars().any(|c| c.is_alphanumeric())
            || displayed.eq_ignore_ascii_case(&spoken)
            || out
                .iter()
                .any(|t| t.displayed.to_lowercase() == displayed.to_lowercase())
        {
            return;
        }
        out.push(BriefTerm { displayed, spoken });
    };
    for raw_line in brief.lines() {
        let line = strip_list_marker(raw_line.trim());
        if let Some((lhs, rhs)) = line.split_once("->") {
            if let Some((disp, spoken)) = rhs.split_once('|') {
                push(clean_brief_cell(disp), clean_brief_cell(spoken));
            } else {
                push(clean_brief_cell(lhs), clean_brief_cell(rhs));
            }
        } else if let Some((disp, spoken)) = line.split_once('|') {
            // Bare "displayed | spoken" rows only: short cells, no prose.
            if disp.contains(':') || disp.split_whitespace().count() > 4 || spoken.split_whitespace().count() > 4 {
                continue;
            }
            push(clean_brief_cell(disp), clean_brief_cell(spoken));
        }
    }
    out
}

fn split_token_punct(token: &str) -> (&str, &str, &str) {
    let start = token
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(i, _)| i)
        .unwrap_or(token.len());
    let rest = &token[start..];
    let core_len = rest
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    (&token[..start], &rest[..core_len], &rest[core_len..])
}

/// Case-insensitive whole-term replacement: the characters around the match
/// must not be alphanumeric, so "Claude" inside "Claude-powered" (hyphen
/// boundary) is replaced but inside "Claudes" is not.
fn replace_term_ci(text: &str, displayed: &str, spoken: &str) -> String {
    let hay: Vec<char> = text.chars().collect();
    let needle: Vec<char> = displayed.chars().collect();
    if needle.is_empty() || needle.len() > hay.len() {
        return text.to_string();
    }
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let needle_lower: Vec<char> = needle.iter().map(|&c| lower(c)).collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < hay.len() {
        let boundary_before = i == 0 || !hay[i - 1].is_alphanumeric();
        let end = i + needle_lower.len();
        let boundary_after = end >= hay.len() || !hay[end].is_alphanumeric();
        if boundary_before
            && boundary_after
            && end <= hay.len()
            && hay[i..end]
                .iter()
                .zip(needle_lower.iter())
                .all(|(&c, &n)| lower(c) == n)
        {
            out.push_str(spoken);
            i = end;
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

fn letter_respelling(c: char) -> &'static str {
    match c.to_ascii_lowercase() {
        'a' => "ây",
        'b' => "bi",
        'c' => "xi",
        'd' => "di",
        'e' => "i",
        'f' => "ép",
        'g' => "giê",
        'h' => "hát",
        'i' => "ai",
        'j' => "dây",
        'k' => "cây",
        'l' => "lờ",
        'm' => "em",
        'n' => "en",
        'o' => "o",
        'p' => "pi",
        'q' => "quy",
        'r' => "rờ",
        's' => "ét",
        't' => "ti",
        'u' => "u",
        'v' => "vi",
        'w' => "vê kép",
        'x' => "ích",
        'y' => "ai dài",
        'z' => "dét",
        _ => "",
    }
}

fn acronym_respelling(core: &str) -> Option<String> {
    if core.len() >= 2
        && core.len() <= 8
        && core.chars().all(|c| c.is_ascii_uppercase())
    {
        Some(
            core.chars()
                .map(letter_respelling)
                .collect::<Vec<_>>()
                .join("-"),
        )
    } else {
        None
    }
}

fn respell_acronyms_in_text(text: &str) -> String {
    text.split_whitespace()
        .map(|tok| {
            let (pre, core, suf) = split_token_punct(tok);
            match acronym_respelling(core) {
                Some(resp) => format!("{pre}{resp}{suf}"),
                None => tok.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// End index of the contiguous ellipsis sequence starting at `start`:
/// a run of 3+ `.` or a run of `…`, extended over back-to-back runs of
/// either form. `None` when no ellipsis starts there.
fn ellipsis_span_end(chars: &[char], start: usize) -> Option<usize> {
    fn run_end(chars: &[char], mut end: usize, c: char) -> usize {
        while end < chars.len() && chars[end] == c {
            end += 1;
        }
        end
    }
    let mut end = match chars[start] {
        '…' => run_end(chars, start + 1, '…'),
        '.' => {
            let run = run_end(chars, start + 1, '.');
            if run - start < 3 {
                return None;
            }
            run
        }
        _ => return None,
    };
    loop {
        if end >= chars.len() {
            break;
        }
        match chars[end] {
            '…' => end = run_end(chars, end + 1, '…'),
            '.' => {
                let run = run_end(chars, end + 1, '.');
                if run - end < 3 {
                    break;
                }
                end = run;
            }
            _ => break,
        }
    }
    Some(end)
}

/// Render every ellipsis (`...` or `…`) as a comma pause for voicing.
/// A trailing ellipsis becomes a trailing comma; a mid-sentence one
/// before the continuation becomes one comma. An ellipsis next to an
/// existing comma collapses into that comma, and one after terminal
/// or clause punctuation adds nothing, so the result never carries
/// `,,`, `, ,`, or a detached comma. A leading ellipsis with no
/// preceding text is dropped. Text without an ellipsis is unchanged.
fn replace_ellipsis_with_comma(text: &str) -> String {
    if !text.contains("...") && !text.contains('…') {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let Some(span_end) = ellipsis_span_end(&chars, i) else {
            out.push(chars[i]);
            i += 1;
            continue;
        };
        while out.ends_with(|c: char| c.is_whitespace()) {
            out.pop();
        }
        let mut next = span_end;
        while next < chars.len() && (chars[next].is_whitespace() || chars[next] == ',') {
            next += 1;
        }
        let has_following = next < chars.len();
        let has_preceding_text = out.chars().any(|c| c.is_alphanumeric());
        match out.chars().last() {
            _ if !has_preceding_text => {}
            Some(',' | '.' | '!' | '?' | ';' | ':') => {
                if has_following {
                    out.push(' ');
                }
            }
            _ => {
                out.push(',');
                if has_following {
                    out.push(' ');
                }
            }
        }
        i = next;
    }
    out
}

/// Derive Spoken Text from Displayed Text: the wording is the displayed
/// wording (or the translator's same-wording `tts_text`), with foreign
/// terms respelled — from the brief terminology table where a term is
/// listed, else from the translator's own respelling token-for-token,
/// else by deterministic letter-name respelling for acronyms left in
/// English spelling. An ellipsis in the wording becomes a comma in
/// Spoken Text, never a literal trail-off; Displayed Text keeps it.
/// Derivation never shortens the wording; only the
/// repair loop may condense, and only on spoken overflow.
pub fn derive_spoken_text(
    displayed_text: &str,
    model_tts_text: Option<&str>,
    terms: &[BriefTerm],
) -> String {
    let model = model_tts_text
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let displayed_tokens: Vec<&str> = displayed_text.split_whitespace().collect();
    let aligned_model: Option<Vec<&str>> = model.and_then(|m| {
        let toks: Vec<&str> = m.split_whitespace().collect();
        if !displayed_tokens.is_empty() && toks.len() == displayed_tokens.len() {
            Some(toks)
        } else {
            None
        }
    });

    let mut result = if let Some(mtoks) = aligned_model {
        // Token-for-token: keep the translator's respelled token wherever
        // it changed the displayed token; brief terms are swept below.
        displayed_tokens
            .iter()
            .zip(mtoks.iter())
            .map(|(d, m)| {
                let (_, dcore, _) = split_token_punct(d);
                let (_, mcore, _) = split_token_punct(m);
                if !dcore.is_empty() && !mcore.eq_ignore_ascii_case(dcore) {
                    (*m).to_string()
                } else {
                    (*d).to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        model.unwrap_or(displayed_text).to_string()
    };

    let mut sorted: Vec<&BriefTerm> = terms.iter().collect();
    sorted.sort_by_key(|t| std::cmp::Reverse(t.displayed.chars().count()));
    for term in sorted {
        result = replace_term_ci(&result, &term.displayed, &term.spoken);
    }
    replace_ellipsis_with_comma(&respell_acronyms_in_text(&result))
}

/// Foreign terms still left in English spelling in a spoken line: brief
/// terms that were not respelled, plus all-caps acronyms. Deterministic
/// catch for spoken lines that bypassed derivation.
pub fn unrespoken_english_terms(spoken_text: &str, terms: &[BriefTerm]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |tok: String| {
        if !out
            .iter()
            .any(|t| t.to_lowercase() == tok.to_lowercase())
        {
            out.push(tok);
        }
    };
    for term in terms {
        if replace_term_ci(spoken_text, &term.displayed, "\u{1}").contains('\u{1}') {
            push(term.displayed.clone());
        }
    }
    for tok in spoken_text.split_whitespace() {
        let (_, core, _) = split_token_punct(tok);
        if acronym_respelling(core).is_some() {
            push(core.to_string());
        }
    }
    out
}

/// Set an entry's Spoken Text (`tts_text`) to its derivation from its
/// Displayed Text, when the derivation differs. Displayed Text is never
/// modified here.
pub fn apply_spoken_derivation(entry: &mut SrtEntry, terms: &[BriefTerm]) {
    let derived = derive_spoken_text(&entry.text, entry.tts_text.as_deref(), terms);
    if derived != entry.text {
        entry.tts_text = Some(derived);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetCheck {
    pub display_chars: usize,
    pub display_budget_chars: usize,
    /// Displayed CPS overrun. Soft signal: never a reason to cut meaning.
    pub display_over: bool,
    pub display_line_over: bool,
    pub spoken_syllables: usize,
    pub spoken_budget_syllables: usize,
    pub spoken_over: bool,
    /// Spoken syllables beyond budget + margin: the only hard repair trigger.
    pub needs_spoken_repair: bool,
}

pub fn check_budgets(entry: &SrtEntry, budget: &UtteranceBudget) -> BudgetCheck {
    let display_chars = entry.text.chars().filter(|c| *c != '\n').count();
    let spoken_text = entry.tts_text.as_deref().unwrap_or(&entry.text);
    let spoken_syllables = count_syllables(spoken_text);
    BudgetCheck {
        display_chars,
        display_budget_chars: budget.display_chars,
        display_over: display_chars > budget.display_chars,
        display_line_over: entry
            .text
            .lines()
            .any(|line| line.chars().count() > DISPLAY_MAX_LINE_CHARS),
        spoken_syllables,
        spoken_budget_syllables: budget.spoken_syllables,
        spoken_over: spoken_syllables > budget.spoken_syllables,
        needs_spoken_repair: spoken_syllables as f64
            > budget.spoken_syllables as f64 * (1.0 + SPOKEN_OVERFLOW_MARGIN),
    }
}

/// Lossless display fix: split an over-long single line at a word boundary
/// into at most two lines of DISPLAY_MAX_LINE_CHARS. Never drops words.
pub fn rewrap_display_text(text: &str) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= DISPLAY_MAX_LINE_CHARS {
        return text.to_string();
    }
    if normalized.chars().count() > DISPLAY_MAX_LINE_CHARS * DISPLAY_MAX_LINES {
        return text.to_string();
    }
    let words: Vec<&str> = normalized.split_whitespace().collect();
    let mut best: Option<(usize, String)> = None;
    let mut first_len = 0usize;
    for split in 1..words.len() {
        first_len += words[split - 1].chars().count();
        if split > 1 {
            first_len += 1;
        }
        if first_len > DISPLAY_MAX_LINE_CHARS {
            break;
        }
        let second = words[split..].join(" ");
        if second.chars().count() > DISPLAY_MAX_LINE_CHARS {
            continue;
        }
        let balance = first_len.abs_diff(second.chars().count());
        if best.as_ref().map(|(b, _)| balance < *b).unwrap_or(true) {
            best = Some((balance, format!("{}\n{}", words[..split].join(" "), second)));
        }
    }
    best.map(|(_, wrapped)| wrapped).unwrap_or_else(|| text.to_string())
}

fn digit_sequences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_digit() {
            current.push(*c);
        } else if matches!(c, ',' | '.')
            && !current.is_empty()
            && chars.get(i + 1).map(|n| n.is_ascii_digit()).unwrap_or(false)
        {
            // Thousands/decimal separator inside a number: keep one token.
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

const VIETNAMESE_NEGATIONS: [&str; 4] = ["không", "chưa", "đừng", "chẳng"];

fn normalized_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|t| !t.is_empty())
        .collect()
}

/// Items a repair must never drop: numbers and Vietnamese negations from the
/// draft, plus capitalized names from the source line.
pub fn protected_tokens(source_text: &str, draft: &SrtEntry) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |tok: String| {
        if !out.contains(&tok) {
            out.push(tok);
        }
    };
    for tok in digit_sequences(source_text) {
        push(tok);
    }
    for tok in digit_sequences(&draft.text) {
        push(tok);
    }
    if let Some(tts) = &draft.tts_text {
        for tok in digit_sequences(tts) {
            push(tok);
        }
    }
    let draft_tokens: Vec<String> = {
        let mut v = normalized_tokens(&draft.text);
        if let Some(tts) = &draft.tts_text {
            v.extend(normalized_tokens(tts));
        }
        v
    };
    for tok in VIETNAMESE_NEGATIONS {
        if draft_tokens.iter().any(|t| t == tok) {
            push(tok.to_string());
        }
    }
    for (i, raw) in source_text.split_whitespace().enumerate() {
        if i == 0 {
            continue;
        }
        let tok = raw.trim_matches(|c: char| !c.is_alphanumeric());
        let mut chars = tok.chars();
        let capitalized = chars.next().map(|c| c.is_uppercase()).unwrap_or(false);
        if capitalized && tok.chars().count() >= 2 && tok.chars().any(|c| c.is_alphabetic()) {
            push(tok.to_string());
        }
    }
    out
}

/// The candidate becomes the new Spoken Text, so protected items (numbers,
/// negations) must survive in the candidate spoken wording itself — their
/// presence in the untouched Displayed Text does not count.
fn repair_preserves_protected(draft: &SrtEntry, candidate_spoken: &str) -> bool {
    let draft_spoken = draft.tts_text.as_deref().unwrap_or(&draft.text);
    let candidate_digits = digit_sequences(candidate_spoken);
    if digit_sequences(draft_spoken)
        .iter()
        .any(|d| !candidate_digits.contains(d))
    {
        return false;
    }
    let candidate_tokens = normalized_tokens(candidate_spoken);
    !normalized_tokens(draft_spoken)
        .iter()
        .filter(|t| VIETNAMESE_NEGATIONS.contains(&t.as_str()))
        .any(|t| !candidate_tokens.contains(t))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairOutcome {
    pub cue_index: usize,
    pub rounds: usize,
    pub stage: Option<RepairStage>,
    pub repaired: bool,
    pub soft_fail: bool,
}

pub struct BudgetRepair<'a> {
    pub translator: &'a dyn Translator,
    pub cfg: &'a AppConfig,
    pub brief: Option<&'a str>,
    pub source: &'a [SrtEntry],
    pub budgets: &'a [UtteranceBudget],
    pub cancel_flag: &'a AtomicBool,
}

/// Derive Spoken Text for every entry, check each against its budget, and
/// repair only spoken overflows beyond the margin: minimal edit first,
/// rewrite second, then stop — anything still over keeps its full wording
/// as a soft fail. A repair candidate is adopted as condensed Spoken Text
/// only; Displayed Text is canonical and is never shortened here. Display
/// overruns are soft signals and only get the lossless rewrap.
pub fn repair_over_budget(
    ctx: &BudgetRepair<'_>,
    translated: &mut [SrtEntry],
    log: &mut dyn FnMut(&str),
) -> Vec<RepairOutcome> {
    let translator = ctx.translator;
    let cfg = ctx.cfg;
    let brief = ctx.brief;
    let source = ctx.source;
    let budgets = ctx.budgets;
    let cancel_flag = ctx.cancel_flag;
    let mut outcomes: Vec<RepairOutcome> = translated
        .iter()
        .map(|e| RepairOutcome {
            cue_index: e.index,
            rounds: 0,
            stage: None,
            repaired: false,
            soft_fail: false,
        })
        .collect();
    if budgets.len() != translated.len() || source.len() != translated.len() {
        log(&format!(
            "[budget] skipped: {} entries vs {} budgets vs {} sources",
            translated.len(),
            budgets.len(),
            source.len()
        ));
        return outcomes;
    }

    // Spoken Text is derived from Displayed Text before any budget check:
    // respelling changes syllable counts, and foreign terms left in English
    // spelling are caught here instead of being voiced raw.
    let brief_terms: Vec<BriefTerm> = brief.map(parse_brief_terminology).unwrap_or_default();
    for entry in translated.iter_mut() {
        apply_spoken_derivation(entry, &brief_terms);
        let spoken = entry.tts_text.as_deref().unwrap_or(&entry.text);
        let leftovers = unrespoken_english_terms(spoken, &brief_terms);
        if !leftovers.is_empty() {
            log(&format!(
                "[spoken] cue {} term still in English spelling after derivation: {}",
                entry.index,
                leftovers.join(", ")
            ));
        }
    }

    let checks: Vec<BudgetCheck> = translated
        .iter()
        .zip(budgets.iter())
        .map(|(e, b)| check_budgets(e, b))
        .collect();
    let display_over = checks.iter().filter(|c| c.display_over || c.display_line_over).count();
    let originals: Vec<SrtEntry> = translated.to_vec();
    let mut pending: Vec<usize> = checks
        .iter()
        .enumerate()
        .filter(|(_, c)| c.needs_spoken_repair)
        .map(|(i, _)| i)
        .collect();
    let over_count = pending.len();

    for stage in [RepairStage::MinimalEdit, RepairStage::Rewrite] {
        if pending.is_empty() || cancel_flag.load(Ordering::Relaxed) {
            break;
        }
        let requests: Vec<RepairRequest> = pending
            .iter()
            .map(|&i| RepairRequest {
                source_text: source[i].text.clone(),
                draft: translated[i].clone(),
                budget: budgets[i],
                stage,
            })
            .collect();
        for req in &requests {
            let check = check_budgets(&req.draft, &req.budget);
            log(&format!(
                "[budget] cue {} over spoken budget ({} > {} syllables), repairing ({})",
                req.draft.index,
                check.spoken_syllables,
                check.spoken_budget_syllables,
                match stage {
                    RepairStage::MinimalEdit => "minimal-edit",
                    RepairStage::Rewrite => "rewrite",
                }
            ));
        }
        match translator.repair_batch(cfg, brief, &requests) {
            Ok(candidates) if candidates.len() == requests.len() => {
                let mut still_pending = Vec::new();
                let positions = pending.clone();
                for ((_, candidate), &i) in requests.iter().zip(candidates).zip(positions.iter()) {
                    outcomes[i].rounds += 1;
                    // The candidate is adopted as condensed Spoken Text only.
                    // Its spoken wording is its tts_text when present, else
                    // its text (translators that shorten a single variant).
                    let candidate_spoken = candidate
                        .tts_text
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(candidate.text.as_str());
                    if candidate_spoken.trim().is_empty() {
                        log(&format!(
                            "[budget] cue {} repair rejected: empty candidate",
                            candidate.index
                        ));
                        still_pending.push(i);
                        continue;
                    }
                    if !repair_preserves_protected(&translated[i], candidate_spoken) {
                        log(&format!(
                            "[budget] cue {} repair rejected: protected item dropped",
                            candidate.index
                        ));
                        still_pending.push(i);
                        continue;
                    }
                    let was_index = candidate.index;
                    let displayed_full = translated[i].text.clone();
                    let condensed_spoken =
                        derive_spoken_text(&displayed_full, Some(candidate_spoken), &brief_terms);
                    translated[i] = candidate;
                    translated[i].index = was_index;
                    translated[i].text = displayed_full;
                    translated[i].tts_text =
                        if condensed_spoken == translated[i].text {
                            None
                        } else {
                            Some(condensed_spoken)
                        };
                    if check_budgets(&translated[i], &budgets[i]).needs_spoken_repair {
                        still_pending.push(i);
                    } else {
                        outcomes[i].repaired = true;
                        outcomes[i].stage = Some(stage);
                    }
                }
                pending = still_pending;
            }
            Ok(_) => {
                log("[budget] repair failed: candidate count mismatch, keeping wording");
                break;
            }
            Err(err) => {
                log(&format!("[budget] repair unavailable ({err}), keeping wording"));
                break;
            }
        }
    }

    for &i in &pending {
        outcomes[i].soft_fail = true;
        translated[i] = originals[i].clone();
        log(&format!(
            "[budget] cue {} soft-fail: still over spoken budget, kept full wording",
            translated[i].index
        ));
    }

    for entry in translated.iter_mut() {
        entry.text = rewrap_display_text(&entry.text);
    }

    let repaired = outcomes.iter().filter(|o| o.repaired).count();
    let minimal = outcomes
        .iter()
        .filter(|o| o.stage == Some(RepairStage::MinimalEdit))
        .count();
    let rewrite = outcomes
        .iter()
        .filter(|o| o.stage == Some(RepairStage::Rewrite))
        .count();
    let soft_fail = outcomes.iter().filter(|o| o.soft_fail).count();
    log(&format!(
        "[budget] checked {} utterances ({} display-over soft), {} over spoken budget, \
         {} repaired (minimal-edit {}, rewrite {}), {} soft-fail kept full wording",
        translated.len(),
        display_over,
        over_count,
        repaired,
        minimal,
        rewrite,
        soft_fail
    ));
    outcomes
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CriticOutcome {
    pub cue_index: usize,
    pub flags: Vec<CriticKind>,
    pub confirmed: bool,
    pub rewritten: bool,
    pub hint: Option<String>,
}

/// Mixed-case ASCII words (e.g. "Docker", "iPhone") still sitting in spoken
/// text are usually English terms the model left raw: derivation respells
/// brief terms and all-caps acronyms, but an unknown term has no respelling
/// source. Sentence-initial tokens are skipped because ordinary capitalized
/// words land there.
pub fn unknown_mixed_case_terms(spoken_text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut sentence_start = true;
    for tok in spoken_text.split_whitespace() {
        let (_, core, _) = split_token_punct(tok);
        if !sentence_start
            && core.chars().count() >= 3
            && core.chars().all(|c| c.is_ascii_alphabetic())
            && core.chars().any(|c| c.is_ascii_uppercase())
            && core.chars().any(|c| c.is_ascii_lowercase())
            && !out.iter().any(|t| t == core)
        {
            out.push(core.to_string());
        }
        sentence_start = matches!(tok.chars().last(), Some('.' | '!' | '?'));
    }
    out
}

fn contains_ci(text: &str, needle: &str) -> bool {
    !needle.is_empty() && text.to_lowercase().contains(&needle.to_lowercase())
}

/// Deterministic flags that send one utterance to the critic audit:
/// spoken overflow past the margin, a never-drop item missing from the
/// displayed or spoken text, a briefed term whose displayed form never
/// landed, or an English term still voiced in English spelling.
pub fn critic_flags(
    source_text: &str,
    entry: &SrtEntry,
    budget: &UtteranceBudget,
    brief_terms: &[BriefTerm],
) -> Vec<CriticKind> {
    let mut flags = Vec::new();
    if check_budgets(entry, budget).needs_spoken_repair {
        flags.push(CriticKind::OverBudget);
    }
    let spoken_text = entry.tts_text.as_deref().unwrap_or(&entry.text);
    let displayed_digits = digit_sequences(&entry.text);
    let spoken_digits = digit_sequences(spoken_text);
    let spoken_tokens = normalized_tokens(spoken_text);
    let dropped = digit_sequences(source_text)
        .iter()
        .any(|d| !displayed_digits.contains(d))
        || displayed_digits
            .iter()
            .any(|d| !spoken_digits.contains(d))
        || normalized_tokens(&entry.text)
            .iter()
            .filter(|t| VIETNAMESE_NEGATIONS.contains(&t.as_str()))
            .any(|t| !spoken_tokens.contains(t));
    if dropped {
        flags.push(CriticKind::DroppedNeverDrop);
    }
    if brief_terms.iter().any(|term| {
        contains_ci(source_text, &term.displayed) && !contains_ci(&entry.text, &term.displayed)
    }) {
        flags.push(CriticKind::Terminology);
    }
    if !unrespoken_english_terms(spoken_text, brief_terms).is_empty()
        || !unknown_mixed_case_terms(spoken_text).is_empty()
    {
        flags.push(CriticKind::Respelling);
    }
    flags
}

/// Cue indexes still over their spoken budget after repair and the critic
/// pass: the soft-fail set surfaced in measurement artifacts and companion
/// responses instead of staying log-only.
pub fn soft_fail_cue_indexes(entries: &[SrtEntry], budgets: &[UtteranceBudget]) -> Vec<usize> {
    entries
        .iter()
        .zip(budgets.iter())
        .filter(|(entry, budget)| check_budgets(entry, budget).needs_spoken_repair)
        .map(|(entry, _)| entry.index)
        .collect()
}

/// Critic/adaptor pass over flagged utterances only. Deterministic flags
/// select the audit set; the critic proposes defects skeptically (default
/// no-defect), and a proposal is spent on a rewrite only after deterministic
/// re-verification: the category must match a flag on that cue and the
/// evidence must quote concrete offending text from the cue. Confirmed items
/// get exactly one guided-retranslation round-trip with the one-line hint;
/// the candidate is adopted only when protected items survive and the flag
/// set strictly improves. Unflagged output is never rewritten.
pub fn critic_pass(
    ctx: &BudgetRepair<'_>,
    translated: &mut [SrtEntry],
    log: &mut dyn FnMut(&str),
) -> Vec<CriticOutcome> {
    let mut outcomes: Vec<CriticOutcome> = translated
        .iter()
        .map(|e| CriticOutcome {
            cue_index: e.index,
            flags: Vec::new(),
            confirmed: false,
            rewritten: false,
            hint: None,
        })
        .collect();
    if ctx.budgets.len() != translated.len() || ctx.source.len() != translated.len() {
        log(&format!(
            "[critic] skipped: {} entries vs {} budgets vs {} sources",
            translated.len(),
            ctx.budgets.len(),
            ctx.source.len()
        ));
        return outcomes;
    }
    if ctx.cancel_flag.load(Ordering::Relaxed) {
        log("[critic] skipped: cancelled");
        return outcomes;
    }

    let brief_terms: Vec<BriefTerm> = ctx.brief.map(parse_brief_terminology).unwrap_or_default();
    for entry in translated.iter_mut() {
        apply_spoken_derivation(entry, &brief_terms);
    }
    let mut flagged: Vec<usize> = Vec::new();
    for (i, entry) in translated.iter().enumerate() {
        outcomes[i].flags = critic_flags(&ctx.source[i].text, entry, &ctx.budgets[i], &brief_terms);
        if !outcomes[i].flags.is_empty() {
            flagged.push(i);
        }
    }
    if flagged.is_empty() {
        log(&format!(
            "[critic] checked {} utterances, 0 flagged",
            translated.len()
        ));
        return outcomes;
    }

    let requests: Vec<CriticRequest> = flagged
        .iter()
        .map(|&i| CriticRequest {
            source_text: ctx.source[i].text.clone(),
            draft: translated[i].clone(),
            budget: ctx.budgets[i],
            flags: outcomes[i].flags.clone(),
        })
        .collect();
    let findings = match ctx.translator.critique_batch(ctx.cfg, ctx.brief, &requests) {
        Ok(f) => f,
        Err(err) => {
            log(&format!("[critic] unavailable ({err}), keeping wording"));
            return outcomes;
        }
    };

    // Skeptical re-verification: an unverified proposal defaults to no-defect.
    let mut hints: std::collections::HashMap<usize, Vec<String>> = std::collections::HashMap::new();
    for finding in &findings {
        let Some(req_pos) = finding.id.checked_sub(1) else {
            continue;
        };
        let Some(req) = requests.get(req_pos) else {
            continue;
        };
        let cue_i = flagged[req_pos];
        let verified = CriticKind::parse(&finding.category).is_some_and(|kind| {
            req.flags.contains(&kind)
                && !finding.evidence.trim().is_empty()
                && {
                    let needle = finding.evidence.trim().to_lowercase();
                    let spoken = req.draft.tts_text.as_deref().unwrap_or(&req.draft.text);
                    needle.chars().count() >= 2
                        && (req.source_text.to_lowercase().contains(&needle)
                            || req.draft.text.to_lowercase().contains(&needle)
                            || spoken.to_lowercase().contains(&needle))
                }
        });
        let hint = finding
            .hint
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("")
            .to_string();
        if hint.is_empty() {
            continue;
        }
        if verified {
            let entry_hints = hints.entry(cue_i).or_default();
            if !entry_hints.contains(&hint) {
                entry_hints.push(hint);
            }
        } else {
            log(&format!(
                "[critic] cue {} rejected unverified claim ({})",
                req.draft.index, finding.category
            ));
        }
    }

    let confirmed: Vec<usize> = flagged
        .iter()
        .copied()
        .filter(|i| hints.contains_key(i))
        .collect();
    for &i in &confirmed {
        outcomes[i].confirmed = true;
        outcomes[i].hint = Some(hints[&i].join("; "));
    }
    if confirmed.is_empty() {
        log(&format!(
            "[critic] checked {} utterances, {} flagged, 0 confirmed",
            translated.len(),
            flagged.len()
        ));
        return outcomes;
    }

    let guided_requests: Vec<GuidedRetranslationRequest> = confirmed
        .iter()
        .map(|&i| GuidedRetranslationRequest {
            source_text: ctx.source[i].text.clone(),
            draft: translated[i].clone(),
            hint: outcomes[i].hint.clone().unwrap_or_default(),
            flags: outcomes[i].flags.clone(),
        })
        .collect();
    let candidates =
        match ctx.translator.guided_retranslate_batch(ctx.cfg, ctx.brief, &guided_requests) {
            Ok(c) if c.len() == guided_requests.len() => c,
            Ok(_) => {
                log("[critic] guided retranslation failed: candidate count mismatch, keeping wording");
                return outcomes;
            }
            Err(err) => {
                log(&format!(
                    "[critic] guided retranslation unavailable ({err}), keeping wording"
                ));
                return outcomes;
            }
        };

    let originals: Vec<SrtEntry> = translated.to_vec();
    let mut rewritten = 0usize;
    for (candidate, &i) in candidates.into_iter().zip(confirmed.iter()) {
        let original = originals[i].clone();
        let mut candidate = candidate;
        candidate.index = original.index;
        let derived = derive_spoken_text(
            &candidate.text,
            candidate.tts_text.as_deref(),
            &brief_terms,
        );
        candidate.tts_text = if derived == candidate.text {
            None
        } else {
            Some(derived)
        };
        let candidate_spoken = candidate
            .tts_text
            .as_deref()
            .unwrap_or(&candidate.text)
            .to_string();
        let candidate_digits = digit_sequences(&candidate.text);
        let source_digits = digit_sequences(&ctx.source[i].text);
        let original_digits = digit_sequences(&original.text);
        let candidate_tokens = normalized_tokens(&candidate.text);
        let protected_ok = !candidate.text.trim().is_empty()
            && source_digits.iter().all(|d| candidate_digits.contains(d))
            && original_digits.iter().all(|d| candidate_digits.contains(d))
            && normalized_tokens(&original.text)
                .iter()
                .filter(|t| VIETNAMESE_NEGATIONS.contains(&t.as_str()))
                .all(|t| candidate_tokens.contains(t))
            && repair_preserves_protected(&original, &candidate_spoken);
        if !protected_ok {
            log(&format!(
                "[critic] cue {} rewrite rejected: protected item dropped",
                original.index
            ));
            continue;
        }
        let candidate_flags =
            critic_flags(&ctx.source[i].text, &candidate, &ctx.budgets[i], &brief_terms);
        let improved = candidate_flags.len() < outcomes[i].flags.len()
            && candidate_flags
                .iter()
                .all(|f| outcomes[i].flags.contains(f));
        if !improved {
            log(&format!(
                "[critic] cue {} rewrite rejected: no flag improvement",
                original.index
            ));
            continue;
        }
        translated[i] = candidate;
        outcomes[i].rewritten = true;
        rewritten += 1;
    }
    log(&format!(
        "[critic] checked {} utterances, {} flagged, {} confirmed, {} rewritten",
        translated.len(),
        flagged.len(),
        confirmed.len(),
        rewritten
    ));
    outcomes
}

/// Duration in seconds of a WAV byte stream, from its fmt/data chunks.
pub fn wav_duration_secs(bytes: &[u8]) -> Option<f64> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut byte_rate: Option<f64> = None;
    let mut data_bytes: Option<f64> = None;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let body_start = offset + 8;
        if chunk_id == b"fmt " && chunk_size >= 12 && body_start + 12 <= bytes.len() {
            let rate = u32::from_le_bytes([
                bytes[body_start + 8],
                bytes[body_start + 9],
                bytes[body_start + 10],
                bytes[body_start + 11],
            ]);
            if rate > 0 {
                byte_rate = Some(rate as f64);
            }
        } else if chunk_id == b"data" {
            data_bytes = Some(chunk_size as f64);
            break;
        }
        offset = body_start + chunk_size + (chunk_size % 2);
    }
    match (byte_rate, data_bytes) {
        (Some(rate), Some(data)) if rate > 0.0 => Some(data / rate),
        _ => None,
    }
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
            // Merge only across a weak boundary from a compatible speaker:
            // the accumulator tail must not be sentence-terminal, and the
            // speakers must not both be known and different. Unknown
            // (`None`) on either side is compatible, so unlabeled SRT
            // keeps merging as before.
            let boundary_kind =
                classify_utterance_boundary_kind(&last.text, Some(e.text.as_str()));
            let speakers_compatible = match (&last.speaker, &e.speaker) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            if last_dur < 2000
                && gap <= 1000
                && combined_dur <= 12000
                && boundary_kind != CueBoundaryKind::SentenceTerminal
                && speakers_compatible
            {
                last.end_ms = last.end_ms.max(e.end_ms);
                // Mirror the displayed join for Spoken Text so every merged
                // part's respelled wording is voiced, not just the first cue's.
                let merged_spoken = if last.tts_text.is_some() || e.tts_text.is_some() {
                    let mut spoken =
                        last.tts_text.clone().unwrap_or_else(|| last.text.clone());
                    if !spoken.ends_with(['.', '!', '?', ',', ';']) {
                        spoken.push(',');
                    }
                    spoken.push(' ');
                    spoken.push_str(e.tts_text.as_deref().unwrap_or(&e.text).trim());
                    Some(spoken)
                } else {
                    None
                };
                if !last.text.ends_with(['.', '!', '?', ',', ';']) {
                    last.text.push(',');
                }
                last.text.push(' ');
                last.text.push_str(e.text.trim());
                last.tts_text = merged_spoken;
                continue;
            }
        }
        merged.push(e.clone());
    }
    merged
}

// Gateway speech requests fail above a low per-request text ceiling (one
// lesson died at 295 UTF-8 bytes after 234-byte requests succeeded), so no
// single TTS request may carry more than 180 chars / 200 bytes.
const MAX_TTS_SEGMENT_CHARS: usize = 180;
const MAX_TTS_SEGMENT_BYTES: usize = 200;

fn tts_segment_within_limits(text: &str) -> bool {
    text.chars().count() <= MAX_TTS_SEGMENT_CHARS && text.len() <= MAX_TTS_SEGMENT_BYTES
}

/// Split one sanitized TTS utterance into capped segments for sequential
/// synthesis into the same timing slot. Splits prefer sentence punctuation,
/// then `;`, `,`, dashes, then the last space within the caps; a single word
/// longer than the caps is hard-split at the cap. Joining the segments with
/// a single space reproduces the input (already whitespace-normalized by
/// `sanitize_tts_text`), except across a hard-split word.
pub fn split_long_tts_text(text: &str) -> Vec<String> {
    if tts_segment_within_limits(text) {
        return vec![text.to_string()];
    }
    let mut segments = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() && !tts_segment_within_limits(rest) {
        let split = tts_split_point(rest);
        let first = rest[..split].trim();
        if !first.is_empty() {
            segments.push(first.to_string());
        }
        rest = rest[split..].trim();
    }
    if !rest.is_empty() {
        segments.push(rest.to_string());
    }
    if segments.is_empty() {
        vec![text.to_string()]
    } else {
        segments
    }
}

fn tts_split_point(rest: &str) -> usize {
    // Longest prefix within both caps (byte index just past its last char).
    let mut limit_end = 0;
    for (char_count, (idx, ch)) in rest.char_indices().enumerate() {
        if char_count + 1 > MAX_TTS_SEGMENT_CHARS || idx + ch.len_utf8() > MAX_TTS_SEGMENT_BYTES {
            break;
        }
        limit_end = idx + ch.len_utf8();
    }
    if limit_end == 0 {
        // Unreachable for a non-empty rest (one char always fits), but never
        // return 0: the caller must make progress.
        return rest.chars().next().map_or(0, |c| c.len_utf8());
    }

    // Last boundary of a kind within the limit; sentence punctuation, `;`,
    // and `,` need following whitespace so decimals/number groups stay whole.
    let last_boundary = |accept: fn(char) -> bool, need_space_after: bool| -> Option<usize> {
        let mut best = None;
        let mut chars = rest.char_indices().peekable();
        while let Some((idx, ch)) = chars.next() {
            let end = idx + ch.len_utf8();
            if end > limit_end {
                break;
            }
            if accept(ch)
                && (!need_space_after
                    || chars.peek().is_some_and(|&(_, next)| next.is_whitespace()))
            {
                best = Some(end);
            }
        }
        best
    };

    last_boundary(|c| matches!(c, '.' | '!' | '?' | '…'), true)
        .or_else(|| last_boundary(|c| c == ';', true))
        .or_else(|| last_boundary(|c| c == ',', true))
        .or_else(|| last_boundary(|c| matches!(c, '—' | '–'), false))
        .or_else(|| {
            rest[..limit_end]
                .char_indices()
                .filter(|&(_, c)| c.is_whitespace())
                .map(|(idx, _)| idx)
                .next_back()
        })
        .filter(|&split| !rest[..split].trim().is_empty())
        .unwrap_or(limit_end)
}
