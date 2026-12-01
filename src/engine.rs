use crate::seams::{AppConfig, AudioProcessor, LessonItem, LessonResult, Translator, TtsEngine};
use crate::srt::{parse_srt_file, write_srt_file, SrtEntry};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const SAMPLE_RATE: usize = 48_000;
pub const FALLBACK_TTS_MODEL: &str = "edge-tts/vi-VN-NamMinhNeural";
pub const FADE_SAMPLES: usize = 144; // 3ms at 48kHz

pub struct DubEngine<'a> {
    pub translator: &'a dyn Translator,
    pub tts: &'a dyn TtsEngine,
    pub audio: &'a dyn AudioProcessor,
    pub retry_delay_ms: u64,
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
            retry_delay_ms: 1000,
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
        let mut active_tts_model = cfg.tts_model.clone();

        // 1. Translate SRT
        let vi_entries = if lesson.out_srt_path.exists() {
            log("  Đã có file .vi.srt, bỏ qua bước dịch.");
            match parse_srt_file(&lesson.out_srt_path) {
                Ok(e) => e,
                Err(err) => {
                    return LessonResult {
                        title: lesson.rel_title.clone(),
                        status: "error".to_string(),
                        translated_cues: 0,
                        synthesized_utterances: 0,
                        active_tts_model,
                        error: Some(err),
                    };
                }
            }
        } else {
            log("  Đang dịch phụ đề...");
            let src_entries = match parse_srt_file(&lesson.srt_path) {
                Ok(e) if !e.is_empty() => e,
                Ok(_) => {
                    return LessonResult {
                        title: lesson.rel_title.clone(),
                        status: "error".to_string(),
                        translated_cues: 0,
                        synthesized_utterances: 0,
                        active_tts_model,
                        error: Some("File phụ đề gốc trống".to_string()),
                    };
                }
                Err(err) => {
                    return LessonResult {
                        title: lesson.rel_title.clone(),
                        status: "error".to_string(),
                        translated_cues: 0,
                        synthesized_utterances: 0,
                        active_tts_model,
                        error: Some(err),
                    };
                }
            };

            let mut translated = Vec::with_capacity(src_entries.len());
            let batch_size = 30;
            for (batch_idx, chunk) in src_entries.chunks(batch_size).enumerate() {
                if cancel_flag.load(Ordering::Relaxed) {
                    return LessonResult {
                        title: lesson.rel_title.clone(),
                        status: "cancelled".to_string(),
                        translated_cues: translated.len(),
                        synthesized_utterances: 0,
                        active_tts_model,
                        error: Some("Đã dừng theo yêu cầu".to_string()),
                    };
                }
                match self.translator.translate_batch(cfg, chunk) {
                    Ok(batch_out) => {
                        if batch_out.len() != chunk.len() {
                            return LessonResult {
                                title: lesson.rel_title.clone(),
                                status: "error".to_string(),
                                translated_cues: translated.len(),
                                synthesized_utterances: 0,
                                active_tts_model,
                                error: Some(format!(
                                    "Số câu dịch trả về ({}) không khớp batch ({})",
                                    batch_out.len(),
                                    chunk.len()
                                )),
                            };
                        }
                        translated.extend(batch_out);
                        log(&format!(
                            "  Dịch xong {}/{} câu...",
                            (batch_idx * batch_size + chunk.len()).min(src_entries.len()),
                            src_entries.len()
                        ));
                    }
                    Err(err) => {
                        return LessonResult {
                            title: lesson.rel_title.clone(),
                            status: "error".to_string(),
                            translated_cues: translated.len(),
                            synthesized_utterances: 0,
                            active_tts_model,
                            error: Some(err),
                        };
                    }
                }
            }

            if let Err(err) = write_srt_file(&lesson.out_srt_path, &translated) {
                return LessonResult {
                    title: lesson.rel_title.clone(),
                    status: "error".to_string(),
                    translated_cues: translated.len(),
                    synthesized_utterances: 0,
                    active_tts_model,
                    error: Some(err),
                };
            }
            translated
        };

        if only_translate {
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "translated".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: 0,
                active_tts_model,
                error: None,
            };
        }

        if cancel_flag.load(Ordering::Relaxed) {
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "cancelled".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: 0,
                active_tts_model,
                error: Some("Đã dừng theo yêu cầu".to_string()),
            };
        }

        // 2. Synthesize audio
        if lesson.out_audio_path.exists() {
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

        let utterances = merge_short_entries_for_tts(&vi_entries);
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

            let raw_bytes = match self.call_tts_with_fallback(
                cfg,
                &entry.text,
                &mut active_tts_model,
                log,
            ) {
                Ok(b) => b,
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

            let decoded = match self.audio.decode_pcm_s16le(&raw_bytes, None) {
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
                    match self.audio.decode_pcm_s16le(&raw_bytes, Some(factor)) {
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
                .min(timeline.len().saturating_sub(start_sample))
                .min(allowed_samples);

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

        if let Err(err) = self.audio.encode_m4a(&timeline, &lesson.out_audio_path) {
            return LessonResult {
                title: lesson.rel_title.clone(),
                status: "error".to_string(),
                translated_cues: vi_entries.len(),
                synthesized_utterances: utterances.len(),
                active_tts_model,
                error: Some(err),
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

    fn call_tts_with_fallback(
        &self,
        cfg: &AppConfig,
        text: &str,
        active_tts_model: &mut String,
        log: &mut dyn FnMut(&str),
    ) -> Result<Vec<u8>, String> {
        let mut last_err = String::new();
        for attempt in 0..2 {
            if attempt > 0 && self.retry_delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(self.retry_delay_ms));
            }
            match self.tts.synthesize(cfg, active_tts_model, text) {
                Ok(bytes) => return Ok(bytes),
                Err(err) => {
                    last_err = err.message.clone();
                    if !err.is_retryable() {
                        return Err(last_err);
                    }
                }
            }
        }

        if active_tts_model != FALLBACK_TTS_MODEL {
            log(&format!(
                "  [Fallback] {} bị lỗi/giới hạn ({}), chuyển sang {}...",
                active_tts_model, last_err, FALLBACK_TTS_MODEL
            ));
            *active_tts_model = FALLBACK_TTS_MODEL.to_string();
            for attempt in 0..3 {
                if attempt > 0 && self.retry_delay_ms > 0 {
                    std::thread::sleep(Duration::from_millis(
                        self.retry_delay_ms * (1 << attempt),
                    ));
                }
                match self.tts.synthesize(cfg, active_tts_model, text) {
                    Ok(bytes) => return Ok(bytes),
                    Err(err) => last_err = err.message,
                }
            }
        }

        Err(last_err)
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
