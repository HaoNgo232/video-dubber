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
    }
    finalize_spoken(&mut report);
    report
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
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AggregateMeasurement {
    pub lessons: usize,
    pub display: DisplayReport,
    pub spoken: Option<SpokenFitReport>,
    #[serde(default)]
    pub soft_fail_count: usize,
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
    AggregateMeasurement {
        lessons: lessons.len(),
        display: aggregate_display(&displays),
        spoken: aggregate_spoken(&spokers),
        soft_fail_count: lessons.iter().map(|l| l.soft_fail_cues.len()).sum(),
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
    Ok(LessonMeasurement {
        title: title.to_string(),
        display,
        spoken,
        soft_fail_cues,
    })
}
