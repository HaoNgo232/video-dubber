use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use video_dubber::engine::DubEngine;
use video_dubber::measurement::{
    aggregate_lessons, estimate_f0_fall_semitones, measure_cue_integrity,
    measure_cue_integrity_entries, measure_display, measure_lesson_files, measure_spoken_fit,
    measurement_sidecar_path, write_lesson_measurement, CueBoundaryKind, LessonMeasurement,
    UtteranceFitSample,
};
use video_dubber::seams::{AppConfig, AudioProcessor, LessonItem, Translator, TtsEngine};
use video_dubber::srt::SrtEntry;

fn entry(index: usize, start_ms: u64, end_ms: u64, text: &str) -> SrtEntry {
    SrtEntry {
        index,
        start_ms,
        end_ms,
        text: text.to_string(),
        tts_text: None,
        speaker: None,
    }
}

fn translated(text: &str) -> SrtEntry {
    entry(1, 0, 1000, text)
}

#[test]
fn cps_counts_spaces_and_punctuation_per_event() {
    // "abcd efgh." is 10 chars incl. the space and the dot: 10 chars / 0.5s = 20 CPS.
    let fast = entry(1, 0, 500, "abcd efgh.");
    let report = measure_display(&[], &[fast]);
    assert_eq!(report.events, 1);
    assert_eq!(
        report.cps_violations, 1,
        "20 CPS exceeds the VN 17 CPS limit"
    );
    assert_eq!(report.cps_pass_rate, 0.0);
    assert_eq!(report.cps_max, Some(20.0));

    // Same text over 1s is 10 CPS and passes.
    let report = measure_display(&[], &[translated("abcd efgh.")]);
    assert_eq!(report.cps_violations, 0);
    assert_eq!(report.cps_pass_rate, 1.0);
    assert_eq!(report.cps_p95, Some(10.0));
}

#[test]
fn cps_p95_is_nearest_rank_over_event_values() {
    // 20 events with CPS 1..=20 (n chars over 1s = n CPS). p95 nearest-rank = 19th value.
    let events: Vec<SrtEntry> = (1..=20)
        .map(|n| entry(n, 0, 1000, &"a".repeat(n)))
        .collect();
    let report = measure_display(&[], &events);
    assert_eq!(report.cps_p95, Some(19.0));
    assert_eq!(report.cps_max, Some(20.0));
    // 17 of 20 events are <= 17 CPS.
    assert_eq!(report.cps_pass_rate, 17.0 / 20.0);
}

#[test]
fn chars_per_line_limit_is_42_and_lines_per_event_limit_is_2() {
    let ok_line = "a".repeat(42);
    let long_line = "a".repeat(43);
    let two_lines = format!("{}\n{}", "b".repeat(40), "c".repeat(40));
    let three_lines = "x\ny\nz".to_string();
    let events = vec![
        entry(1, 0, 5000, &ok_line),
        entry(2, 0, 5000, &long_line),
        entry(3, 0, 5000, &two_lines),
        entry(4, 0, 5000, &three_lines),
    ];
    let report = measure_display(&[], &events);
    assert_eq!(
        report.chars_line_violations, 1,
        "only the 43-char line violates"
    );
    assert_eq!(report.chars_per_line_pass_rate, 3.0 / 4.0);
    assert_eq!(report.max_line_chars, 43);
    assert_eq!(
        report.lines_event_violations, 1,
        "only the 3-line event violates"
    );
    assert_eq!(report.lines_per_event_pass_rate, 3.0 / 4.0);
}

#[test]
fn empty_and_unchanged_leakage_are_counted_name_only_excluded() {
    let source = vec![
        entry(1, 0, 2000, "Hello world"),
        entry(2, 2000, 4000, "Docker"),
        entry(3, 4000, 6000, "Good morning"),
    ];
    let translated_entries = vec![
        entry(1, 0, 2000, "Hello  world"), // whitespace-normalized identical
        entry(2, 2000, 4000, "Docker"),    // name-only: excluded from unchanged
        entry(3, 4000, 6000, ""),          // empty
    ];
    let report = measure_display(&source, &translated_entries);
    assert_eq!(report.empty_count, 1);
    assert_eq!(report.empty_rate, 1.0 / 3.0);
    assert_eq!(report.unchanged_count, 1);
    assert_eq!(report.unchanged_excluded_name_only, 1);
    assert_eq!(report.unchanged_eligible, 2);
    assert_eq!(report.unchanged_rate, 0.5);
}

#[test]
fn duration_violations_are_attributed_to_source_translator_or_unattributed() {
    // Source window 500ms is below the 5/6s minimum; translator kept the timings.
    let source = vec![entry(1, 0, 500, "Hello world")];
    let same_timings = vec![entry(1, 0, 500, "Xin chào")];
    let report = measure_display(&source, &same_timings);
    assert_eq!(report.duration_violations_source_inherited, 1);
    assert_eq!(report.duration_violations_translator_caused, 0);
    assert_eq!(report.duration_violations_unattributed, 0);

    // Translator shrank a valid 2s source window to 400ms.
    let source = vec![entry(1, 0, 2000, "Hello world")];
    let shrunk = vec![entry(1, 0, 400, "Xin chào")];
    let report = measure_display(&source, &shrunk);
    assert_eq!(report.duration_violations_source_inherited, 0);
    assert_eq!(report.duration_violations_translator_caused, 1);

    // No aligned source: cannot blame either side.
    let report = measure_display(&[], &shrunk);
    assert_eq!(report.duration_violations_unattributed, 1);
    assert_eq!(report.duration_violations_translator_caused, 0);

    // An 8s window exceeds the 7s maximum wherever it came from.
    let long_source = vec![entry(1, 0, 8000, "Hello world")];
    let long_translated = vec![entry(1, 0, 8000, "Xin chào")];
    let report = measure_display(&long_source, &long_translated);
    assert_eq!(report.duration_violations_source_inherited, 1);
}

#[test]
fn gap_violations_use_netflix_interval_and_are_attributed() {
    // 200ms gap sits in the forbidden (2 frames, 0.5s) interval at 24fps.
    let source = vec![
        entry(1, 0, 1000, "First line"),
        entry(2, 1200, 3200, "Second line"),
    ];
    let same = source.clone();
    let report = measure_display(&source, &same);
    assert_eq!(report.gap_pairs, 1);
    assert_eq!(report.gap_violations_source_inherited, 1);
    assert_eq!(report.gap_violations_translator_caused, 0);

    // Translator moved the second event into the forbidden interval.
    let ok_source = vec![
        entry(1, 0, 1000, "First line"),
        entry(2, 3000, 5000, "Second line"),
    ];
    let moved = vec![
        entry(1, 0, 1000, "Dòng một"),
        entry(2, 1200, 3200, "Dòng hai"),
    ];
    let report = measure_display(&ok_source, &moved);
    assert_eq!(report.gap_violations_source_inherited, 0);
    assert_eq!(report.gap_violations_translator_caused, 1);

    // 600ms and 50ms gaps are both allowed by the profile.
    let clean = vec![
        entry(1, 0, 1000, "Một"),
        entry(2, 1050, 3050, "Hai"),
        entry(3, 3650, 5650, "Ba"),
    ];
    let report = measure_display(&[], &clean);
    assert_eq!(report.gap_pairs, 2);
    assert_eq!(report.gap_violations_source_inherited, 0);
    assert_eq!(report.gap_violations_translator_caused, 0);
    assert_eq!(report.gap_violations_unattributed, 0);
}

fn sample(
    allowed_ms: f64,
    raw_trimmed_ms: f64,
    after_silence_ms: f64,
    speed_factor_applied: f64,
    final_ms: f64,
    written_ms: f64,
    max_speed: f64,
) -> UtteranceFitSample {
    UtteranceFitSample {
        allowed_ms,
        raw_trimmed_ms,
        after_silence_ms,
        speed_factor_applied,
        final_ms,
        written_ms,
        max_speed,
        cue_ids: Vec::new(),
        start_ms: 0.0,
        audible_end_ms: 0.0,
        trailing_silence_ms: None,
        boundary_kind: None,
        f0_fall_semitones: None,
    }
}

fn trailing_sample(
    trailing_silence_ms: Option<f64>,
    boundary_kind: Option<CueBoundaryKind>,
) -> UtteranceFitSample {
    let mut fitted = sample(1000.0, 800.0, 800.0, 1.0, 800.0, 800.0, 1.5);
    fitted.cue_ids = vec![7];
    fitted.start_ms = 1000.0;
    fitted.audible_end_ms = 1800.0;
    fitted.trailing_silence_ms = trailing_silence_ms;
    fitted.boundary_kind = boundary_kind;
    fitted
}

fn f0_fall_sample(
    f0_fall_semitones: Option<f64>,
    boundary_kind: Option<CueBoundaryKind>,
) -> UtteranceFitSample {
    let mut fitted = sample(1000.0, 800.0, 800.0, 1.0, 800.0, 800.0, 1.5);
    fitted.f0_fall_semitones = f0_fall_semitones;
    fitted.boundary_kind = boundary_kind;
    fitted
}

const TONE_RATE_HZ: u32 = 48_000;

/// A 300 ms two-tone PCM buffer: `early_hz` for the first half, `late_hz`
/// for the second. Generated in code; no fixture files.
fn two_tone_pcm(early_hz: f64, late_hz: f64) -> Vec<i16> {
    let half = (TONE_RATE_HZ as usize * 150) / 1000;
    let mut pcm = Vec::with_capacity(half * 2);
    for (freq, count) in [(early_hz, half), (late_hz, half)] {
        for n in 0..count {
            let phase = 2.0 * std::f64::consts::PI * freq * n as f64 / TONE_RATE_HZ as f64;
            pcm.push((12_000.0 * phase.sin()) as i16);
        }
    }
    pcm
}

#[test]
fn spoken_fit_separates_natural_silence_atempo_overflow_and_truncation() {
    let samples = vec![
        // Fits at natural speed.
        sample(1000.0, 800.0, 800.0, 1.0, 800.0, 800.0, 1.5),
        // Only fits after internal-silence compression.
        sample(1000.0, 1400.0, 900.0, 1.0, 900.0, 900.0, 1.5),
        // Needs exactly the 1.5 cap; fits, nothing truncated.
        sample(1000.0, 1500.0, 1500.0, 1.5, 1000.0, 1000.0, 1.5),
        // Needs 2.0x but cap is 1.5x: overflows after cap and is cut at write.
        sample(1000.0, 2000.0, 2000.0, 1.5, 1333.0, 1000.0, 1.5),
    ];
    let report = measure_spoken_fit(&samples);
    assert_eq!(report.utterances, 4);
    assert_eq!(report.fits_at_1_0, 1);
    assert_eq!(report.fit_at_1_0_rate, 0.25);
    assert_eq!(report.fits_after_silence, 2);
    assert_eq!(report.after_silence_fit_rate, 0.5);
    assert_eq!(report.atempo_applied_count, 2);
    assert_eq!(report.speed_factor_mean, Some(1.25));
    assert_eq!(report.speed_factor_p95, Some(1.5));
    assert_eq!(report.speed_factor_max, Some(1.5));
    assert_eq!(report.speed_factor_over_1_4_count, 2);
    assert_eq!(report.overflow_after_cap_count, 1);
    assert_eq!(report.overflow_after_cap_rate, 0.25);
    assert_eq!(report.truncated_count, 1);
    assert_eq!(report.truncated_rate, 0.25);
}

#[test]
fn spoken_fit_truncation_without_cap_does_not_count_as_overflow() {
    // 0.5% over the window: below the engine's 1.02 speed-up trigger, so no
    // atempo is applied and the tail is cut at write — truncation, not overflow-after-cap.
    let samples = vec![sample(1000.0, 1005.0, 1005.0, 1.0, 1005.0, 1000.0, 1.5)];
    let report = measure_spoken_fit(&samples);
    assert_eq!(report.truncated_count, 1);
    assert_eq!(report.overflow_after_cap_count, 0);
    assert_eq!(report.atempo_applied_count, 0);
}

#[test]
fn trailing_silence_medians_split_by_boundary_and_exclude_none() {
    use CueBoundaryKind::{MidPhraseCut, OpenContinuation, SentenceTerminal};
    let samples = vec![
        trailing_sample(Some(300.0), Some(SentenceTerminal)),
        trailing_sample(Some(100.0), Some(SentenceTerminal)),
        trailing_sample(Some(200.0), Some(SentenceTerminal)),
        trailing_sample(Some(10.0), Some(OpenContinuation)),
        trailing_sample(Some(30.0), Some(MidPhraseCut)),
        trailing_sample(None, Some(SentenceTerminal)),
        trailing_sample(None, None),
        trailing_sample(Some(9999.0), None),
    ];
    let probe = &samples[0];
    assert_eq!(probe.cue_ids, vec![7]);
    assert_eq!(probe.start_ms, 1000.0);
    assert_eq!(probe.audible_end_ms, 1800.0);

    let report = measure_spoken_fit(&samples);
    assert_eq!(report.trailing_silence_terminal_count, 3);
    assert_eq!(report.trailing_silence_terminal_median_ms, Some(200.0));
    assert_eq!(report.trailing_silence_nonterminal_count, 2);
    assert_eq!(report.trailing_silence_nonterminal_median_ms, Some(20.0));
}

#[test]
fn trailing_silence_empty_class_median_is_none() {
    use CueBoundaryKind::SentenceTerminal;
    let report = measure_spoken_fit(&[trailing_sample(Some(40.0), Some(SentenceTerminal))]);
    assert_eq!(report.trailing_silence_terminal_count, 1);
    assert_eq!(report.trailing_silence_terminal_median_ms, Some(40.0));
    assert_eq!(report.trailing_silence_nonterminal_count, 0);
    assert_eq!(report.trailing_silence_nonterminal_median_ms, None);

    let empty = measure_spoken_fit(&[]);
    assert_eq!(empty.trailing_silence_terminal_count, 0);
    assert_eq!(empty.trailing_silence_terminal_median_ms, None);
    assert_eq!(empty.trailing_silence_nonterminal_count, 0);
    assert_eq!(empty.trailing_silence_nonterminal_median_ms, None);
}

#[test]
fn spoken_fit_without_trailing_fields_deserializes_to_default() {
    let report = measure_spoken_fit(&[]);
    let mut value = serde_json::to_value(&report).expect("serialize spoken fit");
    value
        .as_object_mut()
        .expect("object")
        .retain(|key, _| !key.starts_with("trailing_silence"));
    let back: video_dubber::measurement::SpokenFitReport =
        serde_json::from_value(value).expect("old spoken fit without trailing fields parses");
    assert_eq!(back.trailing_silence_terminal_count, 0);
    assert_eq!(back.trailing_silence_terminal_median_ms, None);
    assert_eq!(back.trailing_silence_nonterminal_count, 0);
    assert_eq!(back.trailing_silence_nonterminal_median_ms, None);
}

#[test]
fn f0_fall_falling_tone_is_about_minus_five_semitones() {
    let fall = estimate_f0_fall_semitones(&two_tone_pcm(200.0, 150.0), TONE_RATE_HZ)
        .expect("falling tone estimates");
    eprintln!("falling 200->150 Hz f0 fall = {fall:.3} st (expected -4.98 +- 1.0)");
    assert!((fall + 4.98).abs() <= 1.0, "fall {fall} st");
}

#[test]
fn f0_fall_rising_tone_is_positive() {
    let fall = estimate_f0_fall_semitones(&two_tone_pcm(150.0, 200.0), TONE_RATE_HZ)
        .expect("rising tone estimates");
    eprintln!("rising 150->200 Hz f0 fall = {fall:.3} st (expected +4.98 +- 1.0)");
    assert!((fall - 4.98).abs() <= 1.0, "fall {fall} st");
}

#[test]
fn f0_fall_flat_tone_is_about_zero() {
    let fall = estimate_f0_fall_semitones(&two_tone_pcm(200.0, 200.0), TONE_RATE_HZ)
        .expect("flat tone estimates");
    eprintln!("flat 200->200 Hz f0 fall = {fall:.3} st (expected 0 +- 0.75)");
    assert!(fall.abs() <= 0.75, "fall {fall} st");
}

#[test]
fn f0_fall_silence_and_too_short_input_are_none() {
    let silence = vec![0i16; (TONE_RATE_HZ as usize * 300) / 1000];
    assert_eq!(estimate_f0_fall_semitones(&silence, TONE_RATE_HZ), None);
    let too_short = &two_tone_pcm(200.0, 150.0)[..(TONE_RATE_HZ as usize * 30) / 1000];
    assert_eq!(estimate_f0_fall_semitones(too_short, TONE_RATE_HZ), None);
    assert_eq!(
        estimate_f0_fall_semitones(&two_tone_pcm(200.0, 150.0), 0),
        None
    );
}

#[test]
fn f0_fall_medians_split_by_boundary_and_exclude_none() {
    use CueBoundaryKind::{MidPhraseCut, OpenContinuation, SentenceTerminal};
    let samples = vec![
        f0_fall_sample(Some(-6.0), Some(SentenceTerminal)),
        f0_fall_sample(Some(-4.0), Some(SentenceTerminal)),
        f0_fall_sample(Some(-5.0), Some(SentenceTerminal)),
        f0_fall_sample(Some(-1.0), Some(OpenContinuation)),
        f0_fall_sample(Some(2.0), Some(MidPhraseCut)),
        f0_fall_sample(None, Some(SentenceTerminal)),
        f0_fall_sample(None, None),
        f0_fall_sample(Some(999.0), None),
    ];
    let report = measure_spoken_fit(&samples);
    assert_eq!(report.f0_fall_terminal_count, 3);
    assert_eq!(report.f0_fall_terminal_median_semitones, Some(-5.0));
    assert_eq!(report.f0_fall_nonterminal_count, 2);
    assert_eq!(report.f0_fall_nonterminal_median_semitones, Some(0.5));

    let terminal_only =
        measure_spoken_fit(&[f0_fall_sample(Some(-3.0), Some(SentenceTerminal))]);
    assert_eq!(terminal_only.f0_fall_terminal_count, 1);
    assert_eq!(terminal_only.f0_fall_terminal_median_semitones, Some(-3.0));
    assert_eq!(terminal_only.f0_fall_nonterminal_count, 0);
    assert_eq!(terminal_only.f0_fall_nonterminal_median_semitones, None);
}

#[test]
fn f0_fall_aggregation_recomputes_medians_from_merged_samples() {
    use CueBoundaryKind::SentenceTerminal;
    let lesson_a = LessonMeasurement {
        title: "A".to_string(),
        display: measure_display(&[], &[]),
        spoken: Some(measure_spoken_fit(&[f0_fall_sample(
            Some(-9.0),
            Some(SentenceTerminal),
        )])),
        soft_fail_cues: Vec::new(),
        integrity: Default::default(),
    };
    let lesson_b = LessonMeasurement {
        title: "B".to_string(),
        display: measure_display(&[], &[]),
        spoken: Some(measure_spoken_fit(&[
            f0_fall_sample(Some(-1.0), Some(SentenceTerminal)),
            f0_fall_sample(Some(-2.0), Some(SentenceTerminal)),
            f0_fall_sample(None, Some(SentenceTerminal)),
        ])),
        soft_fail_cues: Vec::new(),
        integrity: Default::default(),
    };
    let aggregate = aggregate_lessons(&[lesson_a, lesson_b]);
    let spoken = aggregate.spoken.expect("spoken aggregate present");
    // Merged terminal samples [-9, -1, -2]: true median -2, not median of
    // the per-lesson medians (-9 and -1.5).
    assert_eq!(spoken.f0_fall_terminal_count, 3);
    assert_eq!(spoken.f0_fall_terminal_median_semitones, Some(-2.0));
    assert_eq!(spoken.f0_fall_nonterminal_count, 0);
    assert_eq!(spoken.f0_fall_nonterminal_median_semitones, None);
}

#[test]
fn spoken_fit_without_f0_fall_fields_deserializes_to_default() {
    let report = measure_spoken_fit(&[]);
    let mut value = serde_json::to_value(&report).expect("serialize spoken fit");
    value
        .as_object_mut()
        .expect("object")
        .retain(|key, _| !key.starts_with("f0_fall"));
    let back: video_dubber::measurement::SpokenFitReport =
        serde_json::from_value(value).expect("old spoken fit without f0 fields parses");
    assert_eq!(back.f0_fall_terminal_count, 0);
    assert_eq!(back.f0_fall_terminal_median_semitones, None);
    assert_eq!(back.f0_fall_nonterminal_count, 0);
    assert_eq!(back.f0_fall_nonterminal_median_semitones, None);
}

#[test]
fn aggregation_weights_by_events_and_utterances_without_blending() {
    let lesson_a = LessonMeasurement {
        title: "A".to_string(),
        display: measure_display(&[], &[entry(1, 0, 1000, &"a".repeat(10))]),
        spoken: Some(measure_spoken_fit(&[sample(
            1000.0, 800.0, 800.0, 1.0, 800.0, 800.0, 1.5,
        )])),
        soft_fail_cues: vec![2],
        integrity: Default::default(),
    };
    let lesson_b = LessonMeasurement {
        title: "B".to_string(),
        display: measure_display(
            &[],
            &[
                entry(1, 0, 1000, &"a".repeat(20)),
                entry(2, 0, 1000, &"a".repeat(20)),
                entry(3, 0, 1000, &"a".repeat(10)),
            ],
        ),
        spoken: Some(measure_spoken_fit(&[
            sample(1000.0, 1500.0, 1500.0, 1.5, 1000.0, 1000.0, 1.5),
            sample(1000.0, 1500.0, 1500.0, 1.5, 1000.0, 1000.0, 1.5),
            sample(1000.0, 1500.0, 1500.0, 1.5, 1000.0, 1000.0, 1.5),
        ])),
        soft_fail_cues: Vec::new(),
        integrity: Default::default(),
    };
    let aggregate = aggregate_lessons(&[lesson_a, lesson_b]);
    assert_eq!(aggregate.lessons, 2);
    // Display aggregates over events: 2 of 4 pass, not the mean of lesson rates.
    assert_eq!(aggregate.display.events, 4);
    assert_eq!(aggregate.display.cps_pass_rate, 0.5);
    // Percentile recomputed from merged samples [10, 20, 20, 10].
    assert_eq!(aggregate.display.cps_p95, Some(20.0));
    // Spoken aggregates over utterances, kept separate from display.
    let spoken = aggregate.spoken.expect("spoken aggregate present");
    assert_eq!(spoken.utterances, 4);
    assert_eq!(spoken.speed_factor_mean, Some(1.375));
    assert_eq!(spoken.fit_at_1_0_rate, 0.25);
    // Soft-fail cues aggregate as a count; display and spoken stay separate.
    assert_eq!(aggregate.soft_fail_count, 1);
}

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(1);

fn temp_root(name: &str) -> PathBuf {
    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "video_dubber_measurement_{}_{}_{}",
        name,
        std::process::id(),
        id
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn write_srt_file(path: &std::path::Path, entries: &[SrtEntry]) {
    let mut content = String::new();
    for e in entries {
        let ts = |ms: u64| {
            format!(
                "00:{:02}:{:02},{:03}",
                ms / 60_000,
                (ms / 1000) % 60,
                ms % 1000
            )
        };
        content.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            e.index,
            ts(e.start_ms),
            ts(e.end_ms),
            e.text
        ));
    }
    fs::write(path, content).unwrap();
}

#[test]
fn lesson_files_measurement_reads_display_offline_and_spoken_from_sidecar() {
    let root = temp_root("files");
    let source_path = root.join("lesson.srt");
    let translated_path = root.join("lesson.vi.srt");
    write_srt_file(
        &source_path,
        &[
            entry(1, 0, 2000, "Hello world"),
            entry(2, 3000, 5000, "Good morning"),
        ],
    );
    write_srt_file(
        &translated_path,
        &[
            entry(1, 0, 2000, "Xin chào thế giới"),
            entry(2, 3000, 5000, "Chào buổi sáng"),
        ],
    );

    // No sidecar yet: spoken stays None, display is measured from the files.
    let measured =
        measure_lesson_files("lesson", &source_path, &translated_path).expect("measure from files");
    assert_eq!(measured.display.events, 2);
    assert!(measured.spoken.is_none());

    // Sidecar written by a synthesis run supplies the spoken-fit report.
    let sidecar = measurement_sidecar_path(&translated_path);
    let recorded = LessonMeasurement {
        title: "lesson".to_string(),
        display: measured.display.clone(),
        spoken: Some(measure_spoken_fit(&[sample(
            1000.0, 800.0, 800.0, 1.0, 800.0, 800.0, 1.5,
        )])),
        soft_fail_cues: vec![2],
        integrity: Default::default(),
    };
    write_lesson_measurement(&sidecar, &recorded).expect("write sidecar");

    let measured = measure_lesson_files("lesson", &source_path, &translated_path)
        .expect("measure with sidecar");
    let spoken = measured.spoken.expect("spoken from sidecar");
    assert_eq!(spoken.utterances, 1);
    assert_eq!(spoken.fit_at_1_0_rate, 1.0);
    assert_eq!(measured.soft_fail_cues, vec![2]);
    assert_eq!(measured.display.events, 2);

    // A corrupt sidecar must not break the offline display measurement.
    fs::write(&sidecar, "not json").unwrap();
    let measured = measure_lesson_files("lesson", &source_path, &translated_path)
        .expect("measure despite corrupt sidecar");
    assert!(measured.spoken.is_none());
    assert_eq!(measured.display.events, 2);

    let _ = fs::remove_dir_all(&root);
}

struct LongTextTranslator {
    text: String,
}

impl Translator for LongTextTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        Ok(cues
            .iter()
            .map(|c| SrtEntry {
                text: self.text.clone(),
                ..c.clone()
            })
            .collect())
    }

    fn translate_batch_with_brief(
        &self,
        cfg: &AppConfig,
        cues: &[SrtEntry],
        _brief: Option<&str>,
    ) -> Result<Vec<SrtEntry>, String> {
        self.translate_batch(cfg, cues)
    }

    fn generate_brief(
        &self,
        _cfg: &AppConfig,
        _title: &str,
        _opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        Ok("brief".to_string())
    }
}

/// One fake byte stands for 1ms of loud audio at natural speed (48 samples),
/// so utterance lengths are directly controlled by the fake TTS output size.
const MS_PER_BYTE: usize = 48;

struct SizedTts;

impl TtsEngine for SizedTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        text: &str,
    ) -> Result<Vec<u8>, video_dubber::seams::HttpError> {
        // 10 bytes per character: a 400-char cue synthesizes to 4000ms.
        Ok(vec![200u8; text.chars().count() * 10])
    }
}

struct SizedAudio;

impl AudioProcessor for SizedAudio {
    fn decode_pcm_s16le(&self, raw: &[u8], atempo: Option<f32>) -> Result<Vec<i16>, String> {
        let natural = raw.len() * MS_PER_BYTE;
        let scaled = match atempo {
            Some(factor) if factor > 0.0 => (natural as f64 / factor as f64) as usize,
            _ => natural,
        };
        Ok(vec![20_000i16; scaled])
    }

    fn encode_m4a(&self, _pcm: &[i16], out: &std::path::Path) -> Result<(), String> {
        fs::write(out, b"fake").map_err(|e| e.to_string())
    }

    fn probe_duration_ms(&self, _video: Option<&std::path::Path>, fallback: u64) -> u64 {
        fallback
    }
}

fn engine_lesson(root: &std::path::Path, name: &str) -> LessonItem {
    let input_dir = root.join("input");
    fs::create_dir_all(&input_dir).unwrap();
    let srt_path = input_dir.join(format!("{}.srt", name));
    let cues: Vec<SrtEntry> = (1..=3usize)
        .map(|i| {
            entry(
                i,
                ((i - 1) * 3000) as u64,
                ((i - 1) * 3000 + 2000) as u64,
                &format!("English line {}", i),
            )
        })
        .collect();
    write_srt_file(&srt_path, &cues);
    LessonItem {
        rel_title: name.to_string(),
        srt_path,
        video_path: None,
        out_srt_path: root.join("output").join(format!("{}.vi.srt", name)),
        out_audio_path: root.join("output").join(format!("{}.vi.m4a", name)),
        has_source_srt: true,
        has_srt_vi: false,
        has_audio_vi: false,
        last_error: None,
    }
}

fn engine_cfg() -> AppConfig {
    AppConfig {
        ninerouter_url: "http://127.0.0.1:0".to_string(),
        ninerouter_key: "test-key".to_string(),
        chat_model: "fake-chat".to_string(),
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        max_speed: 1.25,
        ..AppConfig::default()
    }
}

fn run_engine(root: &std::path::Path, name: &str, only_translate: bool) -> LessonItem {
    let lesson = engine_lesson(root, name);
    let translator = LongTextTranslator {
        text: "a".repeat(400),
    };
    let tts = SizedTts;
    let audio = SizedAudio;
    let engine = DubEngine::new(&translator, &tts, &audio);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut log = |_msg: &str| {};
    let result = engine.process_lesson(&engine_cfg(), &lesson, only_translate, &cancel, &mut log);
    assert!(
        result.error.is_none(),
        "engine run failed: {:?}",
        result.error
    );
    lesson
}

#[test]
fn engine_records_real_spoken_fit_outcomes_into_sidecar() {
    let root = temp_root("engine-full");
    let lesson = run_engine(&root, "full", false);
    let sidecar = measurement_sidecar_path(&lesson.out_srt_path);
    let raw = fs::read_to_string(&sidecar).expect("sidecar written by synthesis run");
    let recorded: LessonMeasurement = serde_json::from_str(&raw).expect("sidecar parses");
    assert_eq!(recorded.display.events, 3);
    let spoken = recorded.spoken.expect("spoken report recorded");
    // 400 chars -> 4000ms of speech. Windows (next start, or last end + 2000ms
    // fallback, minus the engine's 30ms cushion) are 2970/2970/3970ms. The
    // first two overflow the 1.25 cap; the last is only 0.8% over, below the
    // engine's 1.02 atempo trigger, so it is cut at write without atempo.
    assert_eq!(spoken.utterances, 3);
    assert_eq!(spoken.atempo_applied_count, 2);
    assert_eq!(spoken.overflow_after_cap_count, 2);
    assert_eq!(spoken.truncated_count, 3);
    assert_eq!(spoken.trailing_silence_nonterminal_count, 2);
    assert_eq!(spoken.trailing_silence_nonterminal_median_ms, Some(30.0));
    assert_eq!(spoken.trailing_silence_terminal_count, 0);
    assert_eq!(spoken.trailing_silence_terminal_median_ms, None);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn engine_translate_only_writes_display_only_sidecar() {
    let root = temp_root("engine-translate");
    let lesson = run_engine(&root, "translate-only", true);
    let sidecar = measurement_sidecar_path(&lesson.out_srt_path);
    let raw = fs::read_to_string(&sidecar).expect("sidecar written by translate-only run");
    let recorded: LessonMeasurement = serde_json::from_str(&raw).expect("sidecar parses");
    assert_eq!(recorded.display.events, 3);
    assert!(recorded.spoken.is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn empty_input_reports_zero_rates_and_no_percentiles() {
    let report = measure_display(&[], &[]);
    assert_eq!(report.events, 0);
    assert_eq!(report.cps_pass_rate, 0.0);
    assert_eq!(report.cps_p95, None);
    assert_eq!(report.cps_max, None);
    assert_eq!(report.chars_per_line_p95, None);
}

fn cue_pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(id, text)| (id.to_string(), text.to_string()))
        .collect()
}

#[test]
fn cue_integrity_complete_clause_is_terminal_and_multi_cue_sentence_closes() {
    let report = measure_cue_integrity(&cue_pairs(&[
        ("1", "Khi trời mưa,"),
        ("2", "tôi ở nhà."),
        ("3", "Sáng hôm sau trời nắng!"),
    ]));
    assert_eq!(report.cues, 3);
    assert_eq!(report.terminal_count, 2);
    assert_eq!(report.open_count, 1);
    assert_eq!(report.cut_count, 0);
    assert_eq!(report.cut_rate, 0.0);
    assert_eq!(report.terminal_rate, 2.0 / 3.0);
    assert_eq!(report.boundaries[0].kind, CueBoundaryKind::OpenContinuation);
    assert_eq!(report.boundaries[0].rule, "trailing_comma");
    assert_eq!(report.boundaries[1].kind, CueBoundaryKind::SentenceTerminal);
    assert_eq!(report.boundaries[1].rule, "terminal_punctuation");
    assert_eq!(report.sentence_groups, 2);
    assert_eq!(report.unclosed_groups, 0);
    assert!(report.unclosed_group_cue_ids.is_empty());
    assert!(report.cut_cue_ids.is_empty());
}

#[test]
fn cue_integrity_flags_vietnamese_dangling_patterns_as_mid_phrase_cuts() {
    let cases: &[(&str, &str, &str)] = &[
        // (first cue text, completing cue text, expected rule)
        ("Tôi nhìn thấy cái", "sách ở trên bàn.", "dangling_classifier"),
        ("Tôi mua một", "quyển sách mới.", "dangling_classifier"),
        ("Cô ấy đứng trong", "phòng học rộng.", "dangling_preposition"),
        ("Sách của", "anh ấy ở trên bàn.", "dangling_preposition"),
        ("Tôi không", "thích món này đâu.", "dangling_negation_auxiliary"),
        ("Cô ấy sẽ", "đến vào ngày mai.", "dangling_negation_auxiliary"),
        ("Cô ấy nặng 50", "kilôgam.", "mid_number_unit"),
        ("Anh ấy đếm đến hai mươi", "lăm người.", "mid_number_unit"),
    ];
    for (first, second, rule) in cases {
        let report = measure_cue_integrity(&cue_pairs(&[("1", first), ("2", second)]));
        assert_eq!(
            report.boundaries[0].kind,
            CueBoundaryKind::MidPhraseCut,
            "{first:?} must be a cut"
        );
        assert_eq!(report.boundaries[0].rule, *rule, "{first:?}");
        assert_eq!(report.cut_cue_ids, vec!["1".to_string()], "{first:?}");
        assert_eq!(report.cut_count, 1, "{first:?}");
        assert_eq!(report.boundaries[1].kind, CueBoundaryKind::SentenceTerminal);
    }
}

#[test]
fn cue_integrity_comma_and_conjunction_endings_are_open_continuations_not_cuts() {
    let report = measure_cue_integrity(&cue_pairs(&[
        ("1", "Tôi đi chợ, và"),
        ("2", "mua rau về nấu cơm."),
    ]));
    assert_eq!(report.boundaries[0].kind, CueBoundaryKind::OpenContinuation);
    assert_eq!(report.boundaries[0].rule, "trailing_conjunction");
    assert_eq!(report.cut_count, 0);
    assert_eq!(report.sentence_groups, 1);
    assert_eq!(report.unclosed_groups, 0);
}

#[test]
fn cue_integrity_reports_sentence_group_that_never_closes() {
    let report = measure_cue_integrity(&cue_pairs(&[
        ("1", "Tôi đi chợ,"),
        ("2", "và mua rau"),
    ]));
    assert_eq!(report.terminal_count, 0);
    assert_eq!(report.sentence_groups, 0);
    assert_eq!(report.unclosed_groups, 1);
    assert_eq!(
        report.unclosed_group_cue_ids,
        vec!["1".to_string(), "2".to_string()]
    );
    // Uncertain tails prefer open_continuation over inventing a cut.
    assert_eq!(report.boundaries[1].kind, CueBoundaryKind::OpenContinuation);
    assert_eq!(report.boundaries[1].rule, "unterminated_tail");
}

#[test]
fn aggregate_lessons_sums_cue_integrity_counts_rates_and_cut_ids() {
    let lesson_a = LessonMeasurement {
        title: "A".to_string(),
        display: measure_display(&[], &[]),
        spoken: None,
        soft_fail_cues: Vec::new(),
        integrity: measure_cue_integrity(&cue_pairs(&[
            ("1", "Tôi nhìn thấy cái"),
            ("2", "sách ở trên bàn."),
        ])),
    };
    let lesson_b = LessonMeasurement {
        title: "B".to_string(),
        display: measure_display(&[], &[]),
        spoken: None,
        soft_fail_cues: Vec::new(),
        integrity: measure_cue_integrity(&cue_pairs(&[("9", "Trời hôm nay đẹp.")])),
    };
    let aggregate = aggregate_lessons(&[lesson_a, lesson_b]);
    assert_eq!(aggregate.integrity.cues, 3);
    assert_eq!(aggregate.integrity.terminal_count, 2);
    assert_eq!(aggregate.integrity.cut_count, 1);
    assert_eq!(aggregate.integrity.cut_rate, 1.0 / 3.0);
    assert_eq!(aggregate.integrity.cut_cue_ids, vec!["1".to_string()]);
    assert_eq!(aggregate.integrity.sentence_groups, 2);
}

#[test]
fn lesson_and_aggregate_json_without_integrity_deserialize_to_default() {
    let recorded = LessonMeasurement {
        title: "old".to_string(),
        display: measure_display(&[], &[translated("Xin chào.")]),
        spoken: None,
        soft_fail_cues: vec![1],
        integrity: measure_cue_integrity(&cue_pairs(&[("1", "Xin chào.")])),
    };
    let mut value = serde_json::to_value(&recorded).expect("serialize lesson");
    value.as_object_mut().expect("object").remove("integrity");
    let back: LessonMeasurement =
        serde_json::from_value(value).expect("old sidecar without integrity parses");
    assert_eq!(back.integrity, Default::default());

    let aggregate = aggregate_lessons(&[recorded]);
    let mut value = serde_json::to_value(&aggregate).expect("serialize aggregate");
    value.as_object_mut().expect("object").remove("integrity");
    let back_agg: video_dubber::measurement::AggregateMeasurement =
        serde_json::from_value(value).expect("old aggregate without integrity parses");
    assert_eq!(back_agg.integrity, Default::default());
}

#[test]
fn cue_integrity_entries_measure_srt_entries_by_index_and_skip_empty_cues() {
    let entries = vec![
        entry(7, 0, 1000, "Tôi đã ăn cơm."),
        entry(8, 1000, 2000, "   "),
        entry(9, 2000, 3000, "Rồi tôi uống nước."),
    ];
    let report = measure_cue_integrity_entries(&entries);
    assert_eq!(report.cues, 3);
    assert_eq!(report.terminal_count, 2);
    assert_eq!(report.sentence_groups, 2);
    let ids: Vec<&str> = report.boundaries.iter().map(|b| b.cue_id.as_str()).collect();
    assert_eq!(ids, vec!["7", "9"]);
}
