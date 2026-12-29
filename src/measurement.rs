use crate::srt::{parse_srt_file, SrtEntry};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const VN_MAX_CPS: f64 = 17.0;
pub const MAX_CHARS_PER_LINE: usize = 42;
pub const MAX_LINES_PER_EVENT: usize = 2;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DisplayReport {
    pub events: usize,
    pub cps_pass_rate: f64,
    pub cps_violations: usize,
    pub cps_p95: Option<f64>,
    pub cps_max: Option<f64>,
    pub cps_samples: Vec<f64>,
    pub chars_per_line_pass_rate: f64,
    pub chars_line_violations: usize,
    pub max_line_chars: usize,
    pub chars_per_line_p95: Option<f64>,
    pub chars_per_line_samples: Vec<f64>,
    pub lines_per_event_pass_rate: f64,
    pub lines_event_violations: usize,
    pub empty_count: usize,
    pub empty_rate: f64,
    pub unchanged_count: usize,
    pub unchanged_rate: f64,
    pub unchanged_eligible: usize,
    pub unchanged_excluded_name_only: usize,
    pub consecutive_duplicate_count: usize,
    pub duration_violations_source_inherited: usize,
    pub duration_violations_translator_caused: usize,
    pub duration_violations_unattributed: usize,
    pub gap_pairs: usize,
    pub gap_violations_source_inherited: usize,
    pub gap_violations_translator_caused: usize,
    pub gap_violations_unattributed: usize,
}

const MIN_DURATION_MS: u64 = 834;
const MAX_DURATION_MS: u64 = 7000;
const GAP_MIN_OK_MS: i64 = 500;
const GAP_TWO_FRAMES_MS: i64 = 83;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TimingAttribution {
    SourceInherited,
    TranslatorCaused,
    Unattributed,
}

fn attribution(source: Option<&SrtEntry>, translated: &SrtEntry) -> TimingAttribution {
    match source {
        None => TimingAttribution::Unattributed,
        Some(s) if s.start_ms == translated.start_ms && s.end_ms == translated.end_ms => {
            TimingAttribution::SourceInherited
        }
        Some(_) => TimingAttribution::TranslatorCaused,
    }
}

fn pair_attribution(
    first: Option<&SrtEntry>,
    second: Option<&SrtEntry>,
    first_t: &SrtEntry,
    second_t: &SrtEntry,
) -> TimingAttribution {
    match (first, second) {
        (Some(a), Some(b))
            if a.start_ms == first_t.start_ms
                && a.end_ms == first_t.end_ms
                && b.start_ms == second_t.start_ms
                && b.end_ms == second_t.end_ms =>
        {
            TimingAttribution::SourceInherited
        }
        (Some(_), Some(_)) => TimingAttribution::TranslatorCaused,
        _ => TimingAttribution::Unattributed,
    }
}

fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn is_name_only(source_text: &str) -> bool {
    let mut saw_token = false;
    for token in source_text.split_whitespace() {
        let word: String = token.chars().filter(|c| c.is_alphabetic()).collect();
        if word.is_empty() {
            continue;
        }
        saw_token = true;
        let first_upper = word.chars().next().is_some_and(|c| c.is_uppercase());
        let all_upper = word.chars().all(|c| c.is_uppercase());
        if !first_upper && !all_upper {
            return false;
        }
    }
    saw_token
}

fn rate(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

pub(crate) fn percentile95(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = (0.95 * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    Some(sorted[idx])
}

fn median_ms(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some((sorted[mid - 1] + sorted[mid]) / 2.0)
    }
}

fn finalize_display(report: &mut DisplayReport) {
    let events = report.events;
    report.cps_pass_rate = rate(events - report.cps_violations.min(events), events);
    report.cps_p95 = percentile95(&report.cps_samples);
    report.cps_max = report
        .cps_samples
        .iter()
        .cloned()
        .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |a: f64| a.max(v))));
    report.chars_per_line_p95 = percentile95(&report.chars_per_line_samples);
    report.chars_per_line_pass_rate =
        rate(events - report.chars_line_violations.min(events), events);
    report.lines_per_event_pass_rate =
        rate(events - report.lines_event_violations.min(events), events);
    report.empty_rate = rate(report.empty_count, events);
    report.unchanged_rate = rate(report.unchanged_count, report.unchanged_eligible);
}

/// Deterministic display checks over one Lesson's translated events.
///
/// CPS counts every character except line breaks (spaces and punctuation
/// included) over the event window. `source` is aligned by position; pass an
/// empty slice when no source is available, which leaves timing violations
/// unattributed rather than blaming the translator.
pub fn measure_display(source: &[SrtEntry], translated: &[SrtEntry]) -> DisplayReport {
    let mut report = DisplayReport {
        events: translated.len(),
        ..DisplayReport::default()
    };
    for (i, event) in translated.iter().enumerate() {
        let aligned_source = source.get(i);
        let lines: Vec<&str> = event.text.split('\n').collect();
        let line_lengths: Vec<usize> = lines
            .iter()
            .map(|l| l.trim_end_matches('\r').chars().count())
            .collect();
        let max_line_chars = line_lengths.iter().copied().max().unwrap_or(0);
        report.chars_per_line_samples.push(max_line_chars as f64);
        report.max_line_chars = report.max_line_chars.max(max_line_chars);
        if line_lengths.iter().any(|len| *len > MAX_CHARS_PER_LINE) {
            report.chars_line_violations += 1;
        }
        if lines.len() > MAX_LINES_PER_EVENT {
            report.lines_event_violations += 1;
        }

        let chars = event
            .text
            .chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .count();
        let duration_ms = event.end_ms.saturating_sub(event.start_ms);
        if duration_ms == 0 {
            if chars > 0 {
                report.cps_violations += 1;
            }
        } else {
            let cps = chars as f64 / (duration_ms as f64 / 1000.0);
            report.cps_samples.push(cps);
            if cps > VN_MAX_CPS {
                report.cps_violations += 1;
            }
        }

        if event.text.trim().is_empty() {
            report.empty_count += 1;
        }

        if let Some(src) = aligned_source {
            if is_name_only(&src.text) {
                report.unchanged_excluded_name_only += 1;
            } else {
                report.unchanged_eligible += 1;
                if normalized(&event.text) == normalized(&src.text) {
                    report.unchanged_count += 1;
                }
            }
        }

        if !(MIN_DURATION_MS..=MAX_DURATION_MS).contains(&duration_ms) {
            match attribution(aligned_source, event) {
                TimingAttribution::SourceInherited => {
                    report.duration_violations_source_inherited += 1
                }
                TimingAttribution::TranslatorCaused => {
                    report.duration_violations_translator_caused += 1
                }
                TimingAttribution::Unattributed => report.duration_violations_unattributed += 1,
            }
        }

        if i > 0 {
            let prev = &translated[i - 1];
            report.gap_pairs += 1;
            let gap_ms = event.start_ms as i64 - prev.end_ms as i64;
            if gap_ms < 0 || (gap_ms > GAP_TWO_FRAMES_MS && gap_ms < GAP_MIN_OK_MS) {
                match pair_attribution(source.get(i - 1), aligned_source, prev, event) {
                    TimingAttribution::SourceInherited => {
                        report.gap_violations_source_inherited += 1
                    }
                    TimingAttribution::TranslatorCaused => {
                        report.gap_violations_translator_caused += 1
                    }
                    TimingAttribution::Unattributed => report.gap_violations_unattributed += 1,
                }
            }
            if let (Some(src), Some(prev_src)) = (aligned_source, source.get(i - 1)) {
                let same_translation = normalized(&event.text) == normalized(&prev.text)
                    && !normalized(&event.text).is_empty();
                let different_source = normalized(&src.text) != normalized(&prev_src.text);
                if same_translation && different_source {
                    report.consecutive_duplicate_count += 1;
                }
            }
        }
    }

    finalize_display(&mut report);
    report
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UtteranceFitSample {
    pub allowed_ms: f64,
    pub raw_trimmed_ms: f64,
    pub after_silence_ms: f64,
    pub speed_factor_applied: f64,
    pub final_ms: f64,
    pub written_ms: f64,
    pub max_speed: f64,
    pub cue_ids: Vec<usize>,
    pub start_ms: f64,
    pub audible_end_ms: f64,
    pub trailing_silence_ms: Option<f64>,
    pub boundary_kind: Option<CueBoundaryKind>,
    pub f0_fall_semitones: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SpokenFitReport {
    pub utterances: usize,
    pub fits_at_1_0: usize,
    pub fit_at_1_0_rate: f64,
    pub fits_after_silence: usize,
    pub after_silence_fit_rate: f64,
    pub atempo_applied_count: usize,
    pub speed_factor_mean: Option<f64>,
    pub speed_factor_p95: Option<f64>,
    pub speed_factor_max: Option<f64>,
    pub speed_factor_samples: Vec<f64>,
    pub speed_factor_over_1_4_count: usize,
    pub overflow_after_cap_count: usize,
    pub overflow_after_cap_rate: f64,
    pub truncated_count: usize,
    pub truncated_rate: f64,
    #[serde(default)]
    pub trailing_silence_terminal_count: usize,
    #[serde(default)]
    pub trailing_silence_terminal_median_ms: Option<f64>,
    #[serde(default)]
    pub trailing_silence_terminal_samples: Vec<f64>,
    #[serde(default)]
    pub trailing_silence_nonterminal_count: usize,
    #[serde(default)]
    pub trailing_silence_nonterminal_median_ms: Option<f64>,
    #[serde(default)]
    pub trailing_silence_nonterminal_samples: Vec<f64>,
    #[serde(default)]
    pub f0_fall_terminal_count: usize,
    #[serde(default)]
    pub f0_fall_terminal_median_semitones: Option<f64>,
    #[serde(default)]
    pub f0_fall_terminal_samples: Vec<f64>,
    #[serde(default)]
    pub f0_fall_nonterminal_count: usize,
    #[serde(default)]
    pub f0_fall_nonterminal_median_semitones: Option<f64>,
    #[serde(default)]
    pub f0_fall_nonterminal_samples: Vec<f64>,
}

const EPS_MS: f64 = 1e-9;

fn finalize_spoken(report: &mut SpokenFitReport) {
    let n = report.utterances;
    report.fit_at_1_0_rate = rate(report.fits_at_1_0, n);
    report.after_silence_fit_rate = rate(report.fits_after_silence, n);
    report.overflow_after_cap_rate = rate(report.overflow_after_cap_count, n);
    report.truncated_rate = rate(report.truncated_count, n);
    if report.speed_factor_samples.is_empty() {
        report.speed_factor_mean = None;
        report.speed_factor_p95 = None;
        report.speed_factor_max = None;
    } else {
        let sum: f64 = report.speed_factor_samples.iter().sum();
        report.speed_factor_mean = Some(sum / report.speed_factor_samples.len() as f64);
        report.speed_factor_p95 = percentile95(&report.speed_factor_samples);
        report.speed_factor_max = report
            .speed_factor_samples
            .iter()
            .cloned()
            .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |a: f64| a.max(v))));
    }
    report.trailing_silence_terminal_count = report.trailing_silence_terminal_samples.len();
    report.trailing_silence_terminal_median_ms =
        median_ms(&report.trailing_silence_terminal_samples);
    report.trailing_silence_nonterminal_count =
        report.trailing_silence_nonterminal_samples.len();
    report.trailing_silence_nonterminal_median_ms =
        median_ms(&report.trailing_silence_nonterminal_samples);
    report.f0_fall_terminal_count = report.f0_fall_terminal_samples.len();
    report.f0_fall_terminal_median_semitones = median_ms(&report.f0_fall_terminal_samples);
    report.f0_fall_nonterminal_count = report.f0_fall_nonterminal_samples.len();
    report.f0_fall_nonterminal_median_semitones =
        median_ms(&report.f0_fall_nonterminal_samples);
}

/// Deterministic spoken-fit checks over one Lesson's per-utterance outcomes.
/// Fit/truncation are judged against the cue window from the real synthesis
/// loop, never from the display text.
pub fn measure_spoken_fit(samples: &[UtteranceFitSample]) -> SpokenFitReport {
    let mut report = SpokenFitReport {
        utterances: samples.len(),
        ..SpokenFitReport::default()
    };
    for s in samples {
        if s.raw_trimmed_ms <= s.allowed_ms + EPS_MS {
            report.fits_at_1_0 += 1;
        }
        if s.after_silence_ms <= s.allowed_ms + EPS_MS {
            report.fits_after_silence += 1;
        }
        if s.speed_factor_applied > 1.0 {
            report.atempo_applied_count += 1;
        }
        if s.speed_factor_applied > 1.4 {
            report.speed_factor_over_1_4_count += 1;
        }
        report.speed_factor_samples.push(s.speed_factor_applied);
        let needed_factor = if s.allowed_ms > 0.0 {
            s.after_silence_ms / s.allowed_ms
        } else if s.after_silence_ms > 0.0 {
            f64::INFINITY
        } else {
            1.0
        };
        if needed_factor > s.max_speed {
            report.overflow_after_cap_count += 1;
        }
        if s.written_ms + EPS_MS < s.final_ms {
            report.truncated_count += 1;
        }
        if let Some(trailing_ms) = s.trailing_silence_ms {
            match s.boundary_kind {
                Some(CueBoundaryKind::SentenceTerminal) => {
                    report.trailing_silence_terminal_samples.push(trailing_ms)
                }
                Some(CueBoundaryKind::OpenContinuation | CueBoundaryKind::MidPhraseCut) => {
                    report.trailing_silence_nonterminal_samples.push(trailing_ms)
                }
                None => {}
            }
        }
        if let Some(fall_st) = s.f0_fall_semitones {
            match s.boundary_kind {
                Some(CueBoundaryKind::SentenceTerminal) => {
                    report.f0_fall_terminal_samples.push(fall_st)
                }
                Some(CueBoundaryKind::OpenContinuation | CueBoundaryKind::MidPhraseCut) => {
                    report.f0_fall_nonterminal_samples.push(fall_st)
                }
                None => {}
            }
        }
    }
    finalize_spoken(&mut report);
    report
}

const F0_TAIL_MS: usize = 300;
const F0_FRAME_MS: usize = 40;
const F0_HOP_MS: usize = 20;
const F0_MIN_HZ: f64 = 50.0;
const F0_MAX_HZ: f64 = 400.0;
const F0_MIN_RMS: f64 = 500.0;
const F0_MIN_PEAK_CORR: f64 = 0.6;
const F0_PEAK_FRACTION_OF_MAX: f64 = 0.9;

/// Estimate the F0 fall over the tail of an utterance, in semitones
/// (`12 * log2(late/early)`, negative = falling). Uses at most the last
/// 300 ms of `tail_pcm`, split into early/late halves; each half's F0 is
/// the median voiced-frame estimate (40 ms frames at a 20 ms hop, RMS
/// gate, normalized-autocorrelation peak in the 50-400 Hz lag range).
/// Returns `None` when either half has no voiced frame, the input is too
/// short to fill one frame per half, or `sample_rate_hz` is 0. Pure
/// function over PCM samples; validated on synthetic tones only.
pub fn estimate_f0_fall_semitones(tail_pcm: &[i16], sample_rate_hz: u32) -> Option<f64> {
    if sample_rate_hz == 0 || tail_pcm.is_empty() {
        return None;
    }
    let rate = sample_rate_hz as usize;
    let tail_samples = (rate * F0_TAIL_MS / 1000).max(1);
    let tail = if tail_pcm.len() > tail_samples {
        &tail_pcm[tail_pcm.len() - tail_samples..]
    } else {
        tail_pcm
    };
    let mid = tail.len() / 2;
    let early_hz = half_f0_median(&tail[..mid], sample_rate_hz)?;
    let late_hz = half_f0_median(&tail[mid..], sample_rate_hz)?;
    if early_hz <= 0.0 || late_hz <= 0.0 {
        return None;
    }
    Some(12.0 * (late_hz / early_hz).log2())
}

fn half_f0_median(half: &[i16], sample_rate_hz: u32) -> Option<f64> {
    let rate = sample_rate_hz as usize;
    let frame_len = rate * F0_FRAME_MS / 1000;
    let hop = (rate * F0_HOP_MS / 1000).max(1);
    if frame_len == 0 || half.len() < frame_len {
        return None;
    }
    let mut estimates = Vec::new();
    let mut start = 0usize;
    while start + frame_len <= half.len() {
        if let Some(f0) = frame_f0(&half[start..start + frame_len], sample_rate_hz) {
            estimates.push(f0);
        }
        start += hop;
    }
    median_ms(&estimates)
}

fn frame_f0(frame: &[i16], sample_rate_hz: u32) -> Option<f64> {
    let n = frame.len();
    if n == 0 || sample_rate_hz == 0 {
        return None;
    }
    let mean = frame.iter().map(|&s| f64::from(s)).sum::<f64>() / n as f64;
    let centered: Vec<f64> = frame.iter().map(|&s| f64::from(s) - mean).collect();
    let rms = (centered.iter().map(|x| x * x).sum::<f64>() / n as f64).sqrt();
    if rms < F0_MIN_RMS {
        return None;
    }
    let min_lag = ((sample_rate_hz as f64) / F0_MAX_HZ).floor() as usize;
    let max_lag = ((sample_rate_hz as f64) / F0_MIN_HZ).ceil() as usize;
    if min_lag == 0 || min_lag >= n || max_lag <= min_lag {
        return None;
    }
    let max_lag = max_lag.min(n - 1);
    let mut prefix_sq = Vec::with_capacity(n + 1);
    prefix_sq.push(0.0f64);
    for x in &centered {
        prefix_sq.push(prefix_sq.last().copied().unwrap_or(0.0) + x * x);
    }
    let mut corrs = Vec::with_capacity(max_lag - min_lag + 1);
    let mut best_corr = f64::NEG_INFINITY;
    let mut best_idx = 0usize;
    for (idx, lag) in (min_lag..=max_lag).enumerate() {
        let mut numerator = 0.0f64;
        for i in 0..(n - lag) {
            numerator += centered[i] * centered[i + lag];
        }
        let energy_a = prefix_sq[n - lag];
        let energy_b = prefix_sq[n] - prefix_sq[lag];
        let denom = (energy_a * energy_b).sqrt();
        let corr = if denom > 0.0 {
            numerator / denom
        } else {
            0.0
        };
        if corr > best_corr {
            best_corr = corr;
            best_idx = idx;
        }
        corrs.push(corr);
    }
    if best_corr < F0_MIN_PEAK_CORR {
        return None;
    }
    let threshold = F0_PEAK_FRACTION_OF_MAX * best_corr;
    let chosen_idx = corrs
        .iter()
        .enumerate()
        .find(|(idx, &corr)| {
            corr >= threshold
                && (*idx == 0 || corr > corrs[idx - 1])
                && (*idx + 1 >= corrs.len() || corr >= corrs[*idx + 1])
        })
        .map(|(idx, _)| idx)
        .unwrap_or(best_idx);
    Some(sample_rate_hz as f64 / (min_lag + chosen_idx) as f64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueBoundaryKind {
    SentenceTerminal,
    OpenContinuation,
    MidPhraseCut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CueBoundary {
    pub cue_id: String,
    pub kind: CueBoundaryKind,
    pub rule: String,
}

/// Listen-first ("tròn ý") integrity over one ordered run of Displayed Text
/// cues: purely text-side, deterministic, no model calls. Each non-empty cue
/// is classified by how it ends (see `classify_cue_boundary` for the rule
/// list); cues are then grouped into sentences, where a group closes only on
/// a `sentence_terminal` cue. Rates use classified cues as the denominator;
/// empty cues count in `cues` but are never classified.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CueIntegrityReport {
    #[serde(default)]
    pub cues: usize,
    #[serde(default)]
    pub terminal_count: usize,
    #[serde(default)]
    pub open_count: usize,
    #[serde(default)]
    pub cut_count: usize,
    #[serde(default)]
    pub terminal_rate: f64,
    #[serde(default)]
    pub open_rate: f64,
    #[serde(default)]
    pub cut_rate: f64,
    #[serde(default)]
    pub cut_cue_ids: Vec<String>,
    #[serde(default)]
    pub boundaries: Vec<CueBoundary>,
    #[serde(default)]
    pub sentence_groups: usize,
    #[serde(default)]
    pub unclosed_groups: usize,
    #[serde(default)]
    pub unclosed_group_cue_ids: Vec<String>,
}

const DANGLING_CLASSIFIERS: &[&str] = &[
    "cái", "con", "chiếc", "quyển", "cuốn", "cây", "quả", "trái", "bộ", "đôi", "tờ", "trang",
    "một", "các", "những", "mọi", "mỗi", "vài", "mấy",
];
const DANGLING_PREPOSITIONS: &[&str] = &[
    "trong", "trên", "dưới", "của", "cho", "với", "tại", "từ", "đến", "về", "bên", "cạnh",
    "trước", "sau", "giữa", "qua", "theo", "bằng", "nhờ", "vào", "ra", "lên", "xuống", "ở",
];
const DANGLING_AUXILIARIES: &[&str] = &[
    "không", "chưa", "đừng", "sẽ", "đã", "đang", "được", "bị", "phải", "cần", "muốn",
];
const TRAILING_CONJUNCTIONS: &[&str] = &[
    "và", "nhưng", "mà", "vì", "nên", "rồi", "thì", "khi", "nếu", "để", "hoặc", "hay", "còn",
];
const TRAILING_SUBORDINATORS: &[&str] = &["rằng", "là"];
const TRAILING_COMPARATIVES: &[&str] = &["hơn", "như"];
const NUMBER_WORDS: &[&str] = &[
    "một", "hai", "ba", "bốn", "năm", "sáu", "bảy", "tám", "chín", "mười", "lẻ", "mươi", "trăm",
    "nghìn", "ngàn", "triệu", "tỷ",
];
const NEXT_UNIT_TOKENS: &[&str] = &[
    "kg", "kilôgam", "kilogram", "gam", "gram", "km", "cm", "mm", "ml", "lít", "lit", "mét", "met",
    "nghìn", "ngàn",
    "triệu", "tỷ", "trăm", "mươi", "lẻ", "đồng", "đô", "usd", "vnd", "phần", "tuổi", "ngày",
    "năm", "tháng", "giờ", "phút", "giây",
];
const NUMBER_SCALES: &[&str] = &["trăm", "nghìn", "ngàn", "triệu", "tỷ"];

fn integrity_token(raw: &str) -> String {
    raw.trim_matches(|c: char| {
        matches!(
            c,
            ',' | ';' | ':' | '.' | '!' | '?' | '…' | '(' | ')' | '[' | ']' | '{' | '}' | '"'
                | '\'' | '“' | '”' | '‘' | '’' | '«' | '»'
        )
    })
    .to_lowercase()
}

fn integrity_tokens(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(integrity_token)
        .filter(|t| !t.is_empty())
        .collect()
}

fn is_numeric_token(token: &str) -> bool {
    token.chars().any(|c| c.is_ascii_digit())
        && token
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ':' | '/' | '-' | '%'))
}

/// Classifies one cue by its ending. Rule priority is deliberate and
/// conservative: terminal punctuation wins first (so a complete clause is
/// never a cut), then the strong dangling-token cut rules, then open
/// continuation signals, then the `unterminated_tail` fallback. When unsure
/// the result is `open_continuation`, never an invented cut. Mid-number
/// detection needs the next cue: a numeric tail is a cut only when the next
/// cue opens with a unit/scale word, and "mươi" is a cut on its own because
/// a tens compound cannot end there. The classes follow the BBC Subtitle
/// Guidelines v1.2.5 / Netflix Vietnamese Timed Text alignment rules: break
/// at clause boundaries first, then major phrases, never mid-phrase or
/// inside a noun phrase. An ellipsis is `open_continuation` for display
/// only; spoken text renders it as a comma or pause, never voiced.
fn classify_cue_boundary(
    text: &str,
    tokens: &[String],
    next_first_token: Option<&str>,
) -> (CueBoundaryKind, &'static str) {
    use CueBoundaryKind::{MidPhraseCut, OpenContinuation, SentenceTerminal};
    let trimmed = text.trim();
    if trimmed.ends_with('…') || trimmed.ends_with("...") {
        return (OpenContinuation, "trailing_ellipsis");
    }
    let core = trimmed.trim_end_matches(|c: char| {
        matches!(c, '"' | '\'' | '”' | '’' | ')' | ']' | '}' | '»')
    });
    if matches!(core.chars().last(), Some('.' | '!' | '?')) {
        return (SentenceTerminal, "terminal_punctuation");
    }
    let Some(last) = tokens.last().map(String::as_str) else {
        return (OpenContinuation, "unterminated_tail");
    };
    let prev = tokens.get(tokens.len().saturating_sub(2)).map(String::as_str);
    let next_is_unit = next_first_token.is_some_and(|t| NEXT_UNIT_TOKENS.contains(&t));
    let mid_number = last == "mươi"
        || (is_numeric_token(last) && next_is_unit)
        || (NUMBER_SCALES.contains(&last)
            && prev.is_some_and(|p| is_numeric_token(p) || NUMBER_WORDS.contains(&p))
            && next_first_token.is_some_and(|t| {
                is_numeric_token(t) || NUMBER_WORDS.contains(&t) || NEXT_UNIT_TOKENS.contains(&t)
            }));
    if mid_number {
        return (MidPhraseCut, "mid_number_unit");
    }
    if DANGLING_CLASSIFIERS.contains(&last) {
        return (MidPhraseCut, "dangling_classifier");
    }
    if DANGLING_PREPOSITIONS.contains(&last) {
        return (MidPhraseCut, "dangling_preposition");
    }
    if DANGLING_AUXILIARIES.contains(&last) {
        return (MidPhraseCut, "dangling_negation_auxiliary");
    }
    if TRAILING_CONJUNCTIONS.contains(&last) {
        return (OpenContinuation, "trailing_conjunction");
    }
    if TRAILING_SUBORDINATORS.contains(&last) {
        return (OpenContinuation, "trailing_subordinator");
    }
    if TRAILING_COMPARATIVES.contains(&last) {
        return (OpenContinuation, "trailing_comparative");
    }
    if trimmed.ends_with(',') {
        return (OpenContinuation, "trailing_comma");
    }
    if trimmed.ends_with([';', ':', '—']) {
        return (OpenContinuation, "trailing_clause_punctuation");
    }
    (OpenContinuation, "unterminated_tail")
}

pub(crate) fn classify_utterance_boundary_kind(
    text: &str,
    next_text: Option<&str>,
) -> CueBoundaryKind {
    let tokens = integrity_tokens(text);
    let next_tokens = next_text.map(integrity_tokens);
    let next_first = next_tokens
        .as_ref()
        .and_then(|t| t.first())
        .map(String::as_str);
    classify_cue_boundary(text, &tokens, next_first).0
}

fn finalize_integrity(report: &mut CueIntegrityReport) {
    let classified = report.terminal_count + report.open_count + report.cut_count;
    report.terminal_rate = rate(report.terminal_count, classified);
    report.open_rate = rate(report.open_count, classified);
    report.cut_rate = rate(report.cut_count, classified);
}

/// Deterministic listen-first integrity over ordered `(cue_id, Displayed
/// Text)` pairs. Sentence groups are formed in order and close only on
/// terminal cues; a trailing group that never closes is reported by cue id.
pub fn measure_cue_integrity(cues: &[(String, String)]) -> CueIntegrityReport {
    let mut report = CueIntegrityReport {
        cues: cues.len(),
        ..CueIntegrityReport::default()
    };
    let tokenized: Vec<Vec<String>> = cues.iter().map(|(_, t)| integrity_tokens(t)).collect();
    let mut pending: Vec<String> = Vec::new();
    for (i, (cue_id, text)) in cues.iter().enumerate() {
        if tokenized[i].is_empty() {
            continue;
        }
        let next_first = tokenized
            .get(i + 1)
            .and_then(|t| t.first())
            .map(String::as_str);
        let (kind, rule) = classify_cue_boundary(text, &tokenized[i], next_first);
        match kind {
            CueBoundaryKind::SentenceTerminal => {
                report.terminal_count += 1;
                report.sentence_groups += 1;
                pending.clear();
            }
            CueBoundaryKind::OpenContinuation => report.open_count += 1,
            CueBoundaryKind::MidPhraseCut => {
                report.cut_count += 1;
                report.cut_cue_ids.push(cue_id.clone());
            }
        }
        if kind != CueBoundaryKind::SentenceTerminal {
            pending.push(cue_id.clone());
        }
        report.boundaries.push(CueBoundary {
            cue_id: cue_id.clone(),
            kind,
            rule: rule.to_string(),
        });
    }
    if !pending.is_empty() {
        report.unclosed_groups = 1;
        report.unclosed_group_cue_ids = pending;
    }
    finalize_integrity(&mut report);
    report
}

/// Integrity over SRT entries, keyed by entry index as the cue id.
pub fn measure_cue_integrity_entries(entries: &[SrtEntry]) -> CueIntegrityReport {
    let pairs: Vec<(String, String)> = entries
        .iter()
        .map(|e| (e.index.to_string(), e.text.clone()))
        .collect();
    measure_cue_integrity(&pairs)
}

pub(crate) fn merge_cue_integrity(parts: &[CueIntegrityReport]) -> CueIntegrityReport {
    let mut out = CueIntegrityReport::default();
    for p in parts {
        out.cues += p.cues;
        out.terminal_count += p.terminal_count;
        out.open_count += p.open_count;
        out.cut_count += p.cut_count;
        out.cut_cue_ids.extend(p.cut_cue_ids.iter().cloned());
        out.boundaries.extend(p.boundaries.iter().cloned());
        out.sentence_groups += p.sentence_groups;
        out.unclosed_groups += p.unclosed_groups;
        out
            .unclosed_group_cue_ids
            .extend(p.unclosed_group_cue_ids.iter().cloned());
    }
    finalize_integrity(&mut out);
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LessonMeasurement {
    pub title: String,
    pub display: DisplayReport,
    pub spoken: Option<SpokenFitReport>,
    /// Cue indexes still over their spoken budget after repair: the
    /// soft-fail set, recorded per lesson instead of staying log-only.
    #[serde(default)]
    pub soft_fail_cues: Vec<usize>,
    /// Listen-first cue integrity over the Displayed Texts (additive;
    /// older sidecars without it deserialize to the default report).
    #[serde(default)]
    pub integrity: CueIntegrityReport,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AggregateMeasurement {
    pub lessons: usize,
    pub display: DisplayReport,
    pub spoken: Option<SpokenFitReport>,
    #[serde(default)]
    pub soft_fail_count: usize,
    #[serde(default)]
    pub integrity: CueIntegrityReport,
}

fn aggregate_display(reports: &[&DisplayReport]) -> DisplayReport {
    let mut out = DisplayReport::default();
    for r in reports {
        out.events += r.events;
        out.cps_violations += r.cps_violations;
        out.cps_samples.extend(r.cps_samples.iter().copied());
        out.chars_line_violations += r.chars_line_violations;
        out.max_line_chars = out.max_line_chars.max(r.max_line_chars);
        out.chars_per_line_samples
            .extend(r.chars_per_line_samples.iter().copied());
        out.lines_event_violations += r.lines_event_violations;
        out.empty_count += r.empty_count;
        out.unchanged_count += r.unchanged_count;
        out.unchanged_eligible += r.unchanged_eligible;
        out.unchanged_excluded_name_only += r.unchanged_excluded_name_only;
        out.consecutive_duplicate_count += r.consecutive_duplicate_count;
        out.duration_violations_source_inherited += r.duration_violations_source_inherited;
        out.duration_violations_translator_caused += r.duration_violations_translator_caused;
        out.duration_violations_unattributed += r.duration_violations_unattributed;
        out.gap_pairs += r.gap_pairs;
        out.gap_violations_source_inherited += r.gap_violations_source_inherited;
        out.gap_violations_translator_caused += r.gap_violations_translator_caused;
        out.gap_violations_unattributed += r.gap_violations_unattributed;
    }
    finalize_display(&mut out);
    out
}

fn aggregate_spoken(reports: &[&SpokenFitReport]) -> Option<SpokenFitReport> {
    if reports.is_empty() {
        return None;
    }
    let mut out = SpokenFitReport::default();
    for r in reports {
        out.utterances += r.utterances;
        out.fits_at_1_0 += r.fits_at_1_0;
        out.fits_after_silence += r.fits_after_silence;
        out.atempo_applied_count += r.atempo_applied_count;
        out.speed_factor_samples
            .extend(r.speed_factor_samples.iter().copied());
        out.speed_factor_over_1_4_count += r.speed_factor_over_1_4_count;
        out.overflow_after_cap_count += r.overflow_after_cap_count;
        out.truncated_count += r.truncated_count;
        out.trailing_silence_terminal_samples
            .extend(r.trailing_silence_terminal_samples.iter().copied());
        out.trailing_silence_nonterminal_samples
            .extend(r.trailing_silence_nonterminal_samples.iter().copied());
        out.f0_fall_terminal_samples
            .extend(r.f0_fall_terminal_samples.iter().copied());
        out.f0_fall_nonterminal_samples
            .extend(r.f0_fall_nonterminal_samples.iter().copied());
    }
    finalize_spoken(&mut out);
    Some(out)
}

/// Aggregates per-Lesson reports weighted by event/utterance counts, with
/// percentiles recomputed from the merged samples. Display and spoken stay
/// separate fields; no blended score is produced.
pub fn aggregate_lessons(lessons: &[LessonMeasurement]) -> AggregateMeasurement {
    let displays: Vec<&DisplayReport> = lessons.iter().map(|l| &l.display).collect();
    let spokers: Vec<&SpokenFitReport> = lessons.iter().filter_map(|l| l.spoken.as_ref()).collect();
    let integrities: Vec<CueIntegrityReport> =
        lessons.iter().map(|l| l.integrity.clone()).collect();
    AggregateMeasurement {
        lessons: lessons.len(),
        display: aggregate_display(&displays),
        spoken: aggregate_spoken(&spokers),
        soft_fail_count: lessons.iter().map(|l| l.soft_fail_cues.len()).sum(),
        integrity: merge_cue_integrity(&integrities),
    }
}

/// Sidecar holding one Lesson's spoken-fit report next to its `.vi.srt`:
/// `lesson.vi.srt` -> `lesson.vi.measurement.json`.
pub fn measurement_sidecar_path(translated_srt: &Path) -> PathBuf {
    translated_srt.with_extension("measurement.json")
}

pub fn write_lesson_measurement(
    path: &Path,
    measurement: &LessonMeasurement,
) -> Result<(), String> {
    let body = serde_json::to_string_pretty(measurement).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let mut tmp = path.to_path_buf();
    tmp.set_extension("json.tmp");
    fs::write(&tmp, body).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Offline measurement of one Lesson from its on-disk artifacts: display is
/// recomputed from the source/translated SRT pair, spoken fit comes from the
/// sidecar a synthesis run recorded (absent or corrupt sidecars yield `None`,
/// never an error). No model calls.
pub fn measure_lesson_files(
    title: &str,
    source_srt: &Path,
    translated_srt: &Path,
) -> Result<LessonMeasurement, String> {
    let translated = parse_srt_file(translated_srt)?;
    let source = parse_srt_file(source_srt).unwrap_or_default();
    let display = measure_display(&source, &translated);
    let recorded = fs::read_to_string(measurement_sidecar_path(translated_srt))
        .ok()
        .and_then(|raw| serde_json::from_str::<LessonMeasurement>(&raw).ok());
    let (spoken, soft_fail_cues) = match recorded {
        Some(rec) => (rec.spoken, rec.soft_fail_cues),
        None => (None, Vec::new()),
    };
    // Integrity is recomputed from the translated SRT like display, so an
    // older sidecar without the field (or a corrupt one) still measures.
    let integrity = measure_cue_integrity_entries(&translated);
    Ok(LessonMeasurement {
        title: title.to_string(),
        display,
        spoken,
        soft_fail_cues,
        integrity,
    })
}
