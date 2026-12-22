use video_dubber::adapters::{check_environment, scan_course};
use video_dubber::seams::AppConfig;
use video_dubber::engine::{
    apply_edge_fade, compress_internal_silence, merge_short_entries_for_tts, split_long_tts_text,
    trim_pcm_silence,
};
use video_dubber::srt::{
    extract_speaker_prefix, format_timestamp_ms, parse_srt_file, parse_srt_str,
    parse_timestamp_ms, write_srt_file, SrtEntry,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static TEST_DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = TEST_DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("video_dubber_test_{}_{}_{}", prefix, pid, id));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("failed to create temp test dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn cue(index: usize, start_ms: u64, end_ms: u64, text: &str) -> SrtEntry {
    SrtEntry {
        index,
        start_ms,
        end_ms,
        text: text.to_string(),
        tts_text: None,
        speaker: None,
    }
}

fn speaker_cue(
    index: usize,
    start_ms: u64,
    end_ms: u64,
    text: &str,
    speaker: Option<&str>,
) -> SrtEntry {
    let mut entry = cue(index, start_ms, end_ms, text);
    entry.speaker = speaker.map(str::to_string);
    entry
}

#[test]
fn test_parse_and_format_timestamp_ms() {
    assert_eq!(parse_timestamp_ms("00:00:00,000"), Some(0));
    assert_eq!(parse_timestamp_ms("00:01:02,345"), Some(62_345));
    assert_eq!(parse_timestamp_ms("01:02:03,004"), Some(3_723_004));

    // Dot separator
    assert_eq!(parse_timestamp_ms("00:01:02.345"), Some(62_345));
    assert_eq!(parse_timestamp_ms("02:00:00.050"), Some(7_200_050));

    // Surrounding and internal whitespace
    assert_eq!(parse_timestamp_ms("  00:01:02,345  "), Some(62_345));
    assert_eq!(parse_timestamp_ms(" 00 : 01 : 02 , 345 "), Some(62_345));

    // Invalid strings
    assert_eq!(parse_timestamp_ms(""), None);
    assert_eq!(parse_timestamp_ms("00:01"), None);
    assert_eq!(parse_timestamp_ms("00:01:02"), None);
    assert_eq!(parse_timestamp_ms("00:01:02:03"), None);
    assert_eq!(parse_timestamp_ms("aa:01:02,345"), None);
    assert_eq!(parse_timestamp_ms("00:01:02,xyz"), None);

    // Format
    assert_eq!(format_timestamp_ms(0), "00:00:00,000");
    assert_eq!(format_timestamp_ms(62_345), "00:01:02,345");
    assert_eq!(format_timestamp_ms(3_723_004), "01:02:03,004");
}

#[test]
fn test_parse_and_write_srt_roundtrip() {
    let tmp = TempDirGuard::new("srt_roundtrip");
    let raw_path = tmp.path.join("raw.srt");
    let out_path = tmp.path.join("nested").join("out.srt");

    let raw_content = concat!(
        "\u{feff}",
        "1\r\n",
        "00:00:01,000 --> 00:00:03,500\r\n",
        "Hello world\r\n",
        "Second line\r\n",
        "\r\n",
        "\r\n",
        "bad_block_only_two_lines\r\n",
        "00:00:04,000 --> 00:00:05,000\r\n",
        "\r\n",
        "99\r\n",
        "not_a_timestamp_arrow\r\n",
        "Skipped text\r\n",
        "\r\n",
        "100\r\n",
        "bad:00:00,000 --> 00:00:06,000\r\n",
        "Skipped invalid timestamp\r\n",
        "\r\n",
        "2\r\n",
        "00:00:07.250 --> 00:00:09.750\r\n",
        "Third cue\r\n",
    );
    fs::write(&raw_path, raw_content).expect("write raw srt");

    let parsed = parse_srt_file(&raw_path).expect("parse raw srt");
    assert_eq!(parsed.len(), 2);

    assert_eq!(parsed[0].index, 1);
    assert_eq!(parsed[0].start_ms, 1000);
    assert_eq!(parsed[0].end_ms, 3500);
    assert_eq!(parsed[0].text, "Hello world Second line");

    assert_eq!(parsed[1].index, 2);
    assert_eq!(parsed[1].start_ms, 7250);
    assert_eq!(parsed[1].end_ms, 9750);
    assert_eq!(parsed[1].text, "Third cue");

    write_srt_file(&out_path, &parsed).expect("write roundtrip srt");
    let reparsed = parse_srt_file(&out_path).expect("reparse srt");
    assert_eq!(reparsed.len(), 2);
    assert_eq!(reparsed[0].index, 1);
    assert_eq!(reparsed[0].start_ms, 1000);
    assert_eq!(reparsed[0].end_ms, 3500);
    assert_eq!(reparsed[0].text, "Hello world Second line");
    assert_eq!(reparsed[1].index, 2);
    assert_eq!(reparsed[1].start_ms, 7250);
    assert_eq!(reparsed[1].end_ms, 9750);
    assert_eq!(reparsed[1].text, "Third cue");
}

#[test]
fn test_merge_short_entries_for_tts() {
    // Empty input
    assert!(merge_short_entries_for_tts(&[]).is_empty());

    // Merges consecutive short cues (< 2000ms) with gap <= 1000ms, adding comma if no punctuation
    let entries = vec![
        cue(1, 0, 1500, "Hello"),
        cue(2, 2500, 3500, "world"), // gap = 1000ms, combined = 3500ms
        cue(3, 3600, 4600, "again!"), // prev merged dur is 3500ms >= 2000ms -> does NOT merge
    ];
    let merged = merge_short_entries_for_tts(&entries);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].start_ms, 0);
    assert_eq!(merged[0].end_ms, 3500);
    assert_eq!(merged[0].text, "Hello, world");
    assert_eq!(merged[1].start_ms, 3600);
    assert_eq!(merged[1].end_ms, 4600);
    assert_eq!(merged[1].text, "again!");

    // A sentence-terminal tail never merges, even when short and close.
    // (Flipped on purpose for ticket 11: this used to merge into "Wait. Okay".)
    let punct_entries = vec![
        cue(1, 0, 1000, "Wait."),
        cue(2, 1200, 2000, "Okay"),
    ];
    let punct_merged = merge_short_entries_for_tts(&punct_entries);
    assert_eq!(punct_merged.len(), 2);
    assert_eq!(punct_merged[0].text, "Wait.");
    assert_eq!(punct_merged[1].text, "Okay");

    // Does NOT merge when gap > 1000ms
    let gap_entries = vec![
        cue(1, 0, 1000, "First"),
        cue(2, 2001, 3000, "Second"),
    ];
    let gap_merged = merge_short_entries_for_tts(&gap_entries);
    assert_eq!(gap_merged.len(), 2);

    // Does NOT merge when first cue duration >= 2000ms
    let long_first = vec![
        cue(1, 0, 2000, "Two seconds"),
        cue(2, 2100, 2500, "Short"),
    ];
    let long_first_merged = merge_short_entries_for_tts(&long_first);
    assert_eq!(long_first_merged.len(), 2);

    // Splits when combined duration would exceed 12000ms
    let exceed_entries = vec![
        cue(1, 0, 1500, "Short start"),
        cue(2, 1600, 12001, "Very long second cue"),
    ];
    let exceed_merged = merge_short_entries_for_tts(&exceed_entries);
    assert_eq!(exceed_merged.len(), 2);
    assert_eq!(exceed_merged[0].text, "Short start");
    assert_eq!(exceed_merged[1].text, "Very long second cue");
}

#[test]
fn test_merge_short_entries_speaker_and_boundary_gate() {
    // Open (non-terminal) tail with unknown speakers merges as before.
    let unknown = vec![
        cue(1, 0, 1000, "Hello"),
        cue(2, 1200, 2000, "world"),
    ];
    let merged = merge_short_entries_for_tts(&unknown);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].text, "Hello, world");

    // Same known speaker with an open tail merges.
    let same = vec![
        speaker_cue(1, 0, 1000, "Hello", Some("alice")),
        speaker_cue(2, 1200, 2000, "world", Some("alice")),
    ];
    let merged = merge_short_entries_for_tts(&same);
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].text, "Hello, world");

    // Different known speakers with an open tail do NOT merge.
    let different = vec![
        speaker_cue(1, 0, 1000, "Hello", Some("alice")),
        speaker_cue(2, 1200, 2000, "world", Some("bob")),
    ];
    let merged = merge_short_entries_for_tts(&different);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].text, "Hello");
    assert_eq!(merged[1].text, "world");

    // Unknown on either side is compatible and merges.
    let one_unknown = vec![
        speaker_cue(1, 0, 1000, "Hello", None),
        speaker_cue(2, 1200, 2000, "world", Some("bob")),
    ];
    assert_eq!(merge_short_entries_for_tts(&one_unknown).len(), 1);
    let other_unknown = vec![
        speaker_cue(1, 0, 1000, "Hello", Some("alice")),
        speaker_cue(2, 1200, 2000, "world", None),
    ];
    assert_eq!(merge_short_entries_for_tts(&other_unknown).len(), 1);

    // A sentence-terminal tail blocks the merge even for the same speaker.
    let terminal_same = vec![
        speaker_cue(1, 0, 1000, "Done.", Some("alice")),
        speaker_cue(2, 1200, 2000, "Next", Some("alice")),
    ];
    let merged = merge_short_entries_for_tts(&terminal_same);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].text, "Done.");
}

fn assert_tts_segments_within_caps(segments: &[String]) {
    for segment in segments {
        assert!(!segment.is_empty());
        assert!(segment.chars().count() <= 180, "segment too long: {segment}");
        assert!(segment.len() <= 200, "segment too many bytes: {segment}");
    }
}

#[test]
fn test_split_long_tts_text_short_unchanged() {
    let short = "Xin chào, đây là một câu ngắn.";
    assert_eq!(split_long_tts_text(short), vec![short.to_string()]);
    assert_eq!(split_long_tts_text(""), vec![String::new()]);
}

#[test]
fn test_split_long_tts_text_culprit_shaped() {
    // Shape of the lesson-killing utterance: ~220 chars / ~295 UTF-8 bytes
    // with commas and Vietnamese diacritics.
    let culprit = "Khi nhìn thấy tín hiệu đỏ trên màn hình, người điều khiển cần dừng lại ngay, kiểm tra lại toàn bộ hệ thống, rồi mới tiếp tục quá trình vận hành bình thường cho đến khi mọi chỉ số đều trở về trạng thái an toàn ban đầu.";
    assert!(culprit.chars().count() > 180);
    assert!(culprit.len() > 200);
    let segments = split_long_tts_text(culprit);
    assert!(segments.len() >= 2);
    assert_tts_segments_within_caps(&segments);
    assert_eq!(segments.join(" "), culprit);
}

#[test]
fn test_split_long_tts_text_sentence_boundary_first() {
    // The sentence ends long before the text cap, with later commas in the
    // tail: the split must land on the sentence boundary, not a later comma.
    let text = "Câu đầu tiên kết thúc tại đây. Phần còn lại kéo dài với nhiều phẩy, phẩy thứ hai ở giữa câu, và phẩy thứ ba gần cuối câu để kiểm tra thứ tự ưu tiên khi chia nhỏ.";
    assert!(text.len() > 200);
    let segments = split_long_tts_text(text);
    assert!(segments.len() >= 2);
    assert_eq!(segments[0], "Câu đầu tiên kết thúc tại đây.");
    assert_tts_segments_within_caps(&segments);
    assert_eq!(segments.join(" "), text);
}

#[test]
fn test_split_long_tts_text_single_long_word_hard_splits() {
    let word = "a".repeat(500);
    let segments = split_long_tts_text(&word);
    assert!(segments.len() >= 3);
    assert_tts_segments_within_caps(&segments);
    assert_eq!(segments.concat(), word);
}

#[test]
fn test_split_long_tts_text_byte_cap_binds_before_char_cap() {
    // 179 chars (under the char cap) but 239 UTF-8 bytes (over the byte cap).
    let text = vec!["tiếng"; 30].join(" ");
    assert!(text.chars().count() <= 180);
    assert!(text.len() > 200);
    let segments = split_long_tts_text(&text);
    assert!(segments.len() >= 2);
    assert_tts_segments_within_caps(&segments);
    assert_eq!(segments.join(" "), text);
}

#[test]
fn test_extract_speaker_prefix_labels() {
    // Positives: every supported leading-label shape, normalized.
    assert_eq!(extract_speaker_prefix("ALICE: Hello there"), Some("alice".to_string()));
    assert_eq!(
        extract_speaker_prefix("Alice Smith: Hello"),
        Some("alice smith".to_string())
    );
    assert_eq!(extract_speaker_prefix("- ALICE: Hello"), Some("alice".to_string()));
    assert_eq!(extract_speaker_prefix("[Alice] Hello"), Some("alice".to_string()));
    assert_eq!(extract_speaker_prefix("[Alice]: Hello"), Some("alice".to_string()));
    assert_eq!(extract_speaker_prefix("**Alice** Hello"), Some("alice".to_string()));
    assert_eq!(extract_speaker_prefix("**Alice**: Hello"), Some("alice".to_string()));

    // Negatives: times, digits, plain sentences, and unlabeled text.
    assert_eq!(extract_speaker_prefix("12:30 the meeting starts"), None);
    assert_eq!(extract_speaker_prefix("Alice 12: hello"), None);
    assert_eq!(
        extract_speaker_prefix("This is a plain sentence with a later colon: nothing"),
        None
    );
    assert_eq!(extract_speaker_prefix("Hello world"), None);
    assert_eq!(extract_speaker_prefix(""), None);

    // parse_srt_str populates the key but keeps the displayed text intact.
    let raw = concat!(
        "1\n00:00:00,000 --> 00:00:01,500\nALICE: Hello there\n\n",
        "2\n00:00:02,000 --> 00:00:03,500\n12:30 is the time\n\n",
        "3\n00:00:04,000 --> 00:00:05,500\nJust a plain line\n",
    );
    let entries = parse_srt_str(raw);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].speaker, Some("alice".to_string()));
    assert_eq!(entries[0].text, "ALICE: Hello there");
    assert_eq!(entries[1].speaker, None);
    assert_eq!(entries[1].text, "12:30 is the time");
    assert_eq!(entries[2].speaker, None);
    assert_eq!(entries[2].text, "Just a plain line");
}

#[test]
fn test_trim_pcm_silence() {
    let samples = vec![0, 50, -180, 180, 181, 0, -200, 100, -180, 0];
    let trimmed = trim_pcm_silence(&samples);
    assert_eq!(trimmed, &[181, 0, -200]);

    // All silence (including threshold boundary +-180)
    let all_silence = vec![0, 100, -180, 180, -1];
    let trimmed_silence = trim_pcm_silence(&all_silence);
    assert_eq!(trimmed_silence, all_silence.as_slice());

    // Empty buffer
    let empty: Vec<i16> = vec![];
    assert!(trim_pcm_silence(&empty).is_empty());
}

#[test]
fn test_apply_edge_fade() {
    // Empty buffer does not panic
    let mut empty: Vec<i16> = vec![];
    apply_edge_fade(&mut empty, 144);
    assert!(empty.is_empty());

    // Short buffer where len < 2 * fade_len does not panic and fades edges to 0
    let mut short = vec![1000i16; 5];
    apply_edge_fade(&mut short, 144);
    assert_eq!(short[0], 0);
    assert_eq!(short[4], 0);
    assert_eq!(short[2], 1000);
    assert_eq!(short[1], 500);
    assert_eq!(short[3], 500);

    // Normal buffer fades smoothly to 0 at both ends and keeps middle intact
    let mut normal = vec![10_000i16; 500];
    apply_edge_fade(&mut normal, 144);
    assert_eq!(normal[0], 0);
    assert_eq!(normal[499], 0);
    assert_eq!(normal[250], 10_000);
    for i in 1..144 {
        assert!(normal[i] >= normal[i - 1]);
        assert!(normal[500 - 1 - i] >= normal[500 - i]);
    }
}

#[test]
fn test_scan_course() {
    let tmp = TempDirGuard::new("scan_course");
    let input_dir = tmp.path.join("input");
    let output_dir = tmp.path.join("output");
    let section_dir = input_dir.join("01 Intro");
    fs::create_dir_all(&section_dir).expect("create section dir");

    // 1. Numeric prefix fallback match: "001 Foo & Bar.srt" -> "001 Foo  Bar.mp4"
    let srt1 = section_dir.join("001 Foo & Bar.srt");
    let mp4_1 = section_dir.join("001 Foo  Bar.mp4");
    fs::write(&srt1, "1\n00:00:00,000 --> 00:00:01,000\nHi\n\n").unwrap();
    fs::write(&mp4_1, b"fake mp4").unwrap();

    // 2. Exact .mp4 match + existing .vi.srt in input_dir (must be ignored)
    let srt2 = section_dir.join("002 Setup.srt");
    let mp4_2 = section_dir.join("002 Setup.mp4");
    let ignored_vi_srt = section_dir.join("002 Setup.vi.srt");
    fs::write(&srt2, "1\n00:00:00,000 --> 00:00:01,000\nSetup\n\n").unwrap();
    fs::write(&mp4_2, b"fake mp4 2").unwrap();
    fs::write(&ignored_vi_srt, "1\n00:00:00,000 --> 00:00:01,000\nCai dat\n\n").unwrap();

    // 3. .srt without matching video
    let srt3 = section_dir.join("003 NoVideo.srt");
    fs::write(&srt3, "1\n00:00:00,000 --> 00:00:01,000\nNo video\n\n").unwrap();

    // Pre-create output .vi.srt for lesson 1 to verify has_srt_vi detection
    let out_section = output_dir.join("01 Intro");
    fs::create_dir_all(&out_section).unwrap();
    fs::write(
        out_section.join("001 Foo & Bar.vi.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nXin chao\n\n",
    )
    .unwrap();

    let lessons = scan_course(&input_dir, &output_dir);
    assert_eq!(lessons.len(), 3);

    assert_eq!(lessons[0].rel_title, "01 Intro/001 Foo & Bar");
    assert_eq!(lessons[0].srt_path, srt1);
    assert_eq!(lessons[0].video_path.as_ref(), Some(&mp4_1));
    assert!(lessons[0].has_srt_vi);
    assert!(!lessons[0].has_audio_vi);

    assert_eq!(lessons[1].rel_title, "01 Intro/002 Setup");
    assert_eq!(lessons[1].srt_path, srt2);
    assert_eq!(lessons[1].video_path.as_ref(), Some(&mp4_2));
    assert!(!lessons[1].has_srt_vi);
    assert!(!lessons[1].has_audio_vi);

    assert_eq!(lessons[2].rel_title, "01 Intro/003 NoVideo");
    assert_eq!(lessons[2].srt_path, srt3);
    assert!(lessons[2].video_path.is_none());

    // Non-existent input_dir returns empty list
    assert!(scan_course(&tmp.path.join("missing"), &output_dir).is_empty());
}

#[test]
fn test_scan_course_beside_source_when_output_dir_empty() {
    let tmp = TempDirGuard::new("scan_course_beside_source");
    let input_dir = tmp.path.join("course");
    let section_dir = input_dir.join("01 Intro");
    fs::create_dir_all(&section_dir).expect("create section dir");

    // 1. Video with matching .srt + existing .vi.srt and .vi.m4a beside it
    let srt1 = section_dir.join("001 Welcome.srt");
    let mp4_1 = section_dir.join("001 Welcome.mp4");
    let vi_srt_1 = section_dir.join("001 Welcome.vi.srt");
    let vi_m4a_1 = section_dir.join("001 Welcome.vi.m4a");
    fs::write(&srt1, "1\n00:00:00,000 --> 00:00:01,000\nHello\n\n").unwrap();
    fs::write(&mp4_1, b"fake mp4 1").unwrap();
    fs::write(&vi_srt_1, "1\n00:00:00,000 --> 00:00:01,000\nXin chao\n\n").unwrap();
    fs::write(&vi_m4a_1, vec![0u8; 2048]).unwrap();

    // 2. Video without source .srt (and an unrelated .vi.srt that must be ignored)
    let mp4_2 = section_dir.join("002 NoSub.mp4");
    let orphan_vi_srt = section_dir.join("002 NoSub.vi.srt");
    fs::write(&mp4_2, b"fake mp4 2").unwrap();
    fs::write(&orphan_vi_srt, "1\n00:00:00,000 --> 00:00:01,000\nKhong co sub goc\n\n").unwrap();

    // 3. Standalone .srt without video
    let srt3 = section_dir.join("003 AudioOnly.srt");
    fs::write(&srt3, "1\n00:00:00,000 --> 00:00:01,000\nText only\n\n").unwrap();

    for empty_out in [Path::new(""), Path::new("   ")] {
        let lessons = scan_course(&input_dir, empty_out);
        assert_eq!(lessons.len(), 3, "existing *.vi.srt must not create extra lessons");

        assert_eq!(lessons[0].rel_title, "01 Intro/001 Welcome");
        assert_eq!(lessons[0].srt_path, srt1);
        assert_eq!(lessons[0].out_srt_path, vi_srt_1);
        assert_eq!(lessons[0].out_audio_path, vi_m4a_1);
        assert!(lessons[0].has_source_srt);
        assert!(lessons[0].has_srt_vi);
        assert!(lessons[0].has_audio_vi);

        assert_eq!(lessons[1].rel_title, "01 Intro/002 NoSub");
        assert_eq!(lessons[1].srt_path, section_dir.join("002 NoSub.srt"));
        assert_eq!(lessons[1].out_srt_path, orphan_vi_srt);
        assert_eq!(lessons[1].out_audio_path, section_dir.join("002 NoSub.vi.m4a"));
        assert!(!lessons[1].has_source_srt);
        assert!(lessons[1].has_srt_vi);
        assert!(!lessons[1].has_audio_vi);

        assert_eq!(lessons[2].rel_title, "01 Intro/003 AudioOnly");
        assert_eq!(lessons[2].srt_path, srt3);
        assert_eq!(lessons[2].out_srt_path, section_dir.join("003 AudioOnly.vi.srt"));
        assert_eq!(lessons[2].out_audio_path, section_dir.join("003 AudioOnly.vi.m4a"));
        assert!(lessons[2].has_source_srt);
    }
}

#[test]
fn test_compress_internal_silence() {
    let sr = 48_000usize;
    // Speech (500ms) + Silence (400ms >= 120ms) + Speech (500ms) = 1400ms (67,200 samples)
    let mut pcm = Vec::new();
    pcm.extend(vec![3000i16; sr / 2]);
    pcm.extend(vec![0i16; (sr * 400) / 1000]);
    pcm.extend(vec![3000i16; sr / 2]);

    // Target 1100ms (52,800 samples): 300ms excess can be absorbed by compressing 400ms pause -> 100ms (>= 60ms floor)
    let compressed = compress_internal_silence(&pcm, (sr * 1100) / 1000, sr);
    assert_eq!(compressed.len(), (sr * 1100) / 1000);

    // Short internal pause (< 120ms) is NOT compressed
    let mut short_pause_pcm = Vec::new();
    short_pause_pcm.extend(vec![3000i16; sr / 2]);
    short_pause_pcm.extend(vec![0i16; (sr * 80) / 1000]);
    short_pause_pcm.extend(vec![3000i16; sr / 2]);
    let untouched = compress_internal_silence(&short_pause_pcm, sr / 2, sr);
    assert_eq!(untouched.len(), short_pause_pcm.len());

    // Minimum 60ms floor is respected even when target is much smaller
    let floor_capped = compress_internal_silence(&pcm, sr / 2, sr);
    let expected_min = sr + (sr * 60) / 1000;
    assert_eq!(floor_capped.len(), expected_min);
}

#[test]
fn test_check_environment_warns_when_vieneu_unavailable() {
    let cfg = AppConfig {
        tts_model: "vieneu-tts".to_string(),
        vieneu_url: "http://127.0.0.1:59999".to_string(),
        ninerouter_url: "http://127.0.0.1:59998".to_string(),
        ..Default::default()
    };

    let report = check_environment(&cfg);
    assert!(!report.vieneu_ok);
    assert!(!report.ninerouter_ok);
    assert!(
        report.warnings.iter().any(|w| w.contains("VieNeu-TTS") && w.contains("Edge TTS")),
        "Expected VieNeu-TTS warning suggesting Edge TTS, got: {:?}",
        report.warnings
    );
}

#[test]
fn test_default_config_is_provider_agnostic() {
    let cfg = AppConfig::default();
    if std::env::var("OPENAI_BASE_URL").is_err() && std::env::var("NINEROUTER_URL").is_err() {
        assert_eq!(cfg.ninerouter_url, "https://api.openai.com");
    }
    assert!(!cfg.chat_model.starts_with("ocg/"));
}

#[test]
fn test_default_config_paths_empty_and_no_legacy_udemy() {
    let cfg = AppConfig::default();
    assert_eq!(cfg.input_dir, "");
    assert_eq!(cfg.output_dir, "");
    assert!(!cfg.input_dir.to_ascii_lowercase().contains("udemy"));
    assert!(!cfg.output_dir.to_ascii_lowercase().contains("udemy"));
}

#[test]
fn test_app_config_backward_compat_deserialization_without_tts_fields() {
    let legacy_json = r#"{
        "ninerouter_url": "https://api.example.com",
        "ninerouter_key": "sk-primary",
        "chat_model": "gpt-4o-mini",
        "tts_model": "edge-tts/vi-VN-NamMinhNeural",
        "input_dir": "in",
        "output_dir": "out",
        "max_speed": 1.3
    }"#;
    let cfg: AppConfig = serde_json::from_str(legacy_json).expect("legacy config must deserialize");
    assert_eq!(cfg.tts_api_url, "");
    assert_eq!(cfg.tts_api_key, "");
    assert_eq!(cfg.tts_voice, "");
    assert_eq!(cfg.effective_tts_url(), "https://api.example.com");
    assert_eq!(cfg.effective_tts_key(), "sk-primary");
    assert_eq!(cfg.effective_tts_voice(), "alloy");
}

#[test]
fn test_app_config_tts_override_and_mode_detection() {
    use video_dubber::seams::TtsProviderMode;

    let cfg = AppConfig {
        ninerouter_url: "https://llm.example.com".to_string(),
        ninerouter_key: "llm-key".to_string(),
        tts_api_url: "https://tts.example.com/".to_string(),
        tts_api_key: "tts-key".to_string(),
        tts_voice: "nova".to_string(),
        ..Default::default()
    };

    assert_eq!(cfg.effective_tts_url(), "https://tts.example.com/");
    assert_eq!(cfg.effective_tts_key(), "tts-key");
    assert_eq!(cfg.effective_tts_voice(), "nova");

    assert_eq!(
        AppConfig::tts_mode("edge-tts/vi-VN-NamMinhNeural"),
        TtsProviderMode::EdgeTts
    );
    assert_eq!(AppConfig::tts_mode("edge-tts"), TtsProviderMode::EdgeTts);
    assert_eq!(AppConfig::tts_mode("vieneu-tts"), TtsProviderMode::VieNeuTts);
    assert_eq!(AppConfig::tts_mode("vieneu:Ngoc"), TtsProviderMode::VieNeuTts);
    assert_eq!(
        AppConfig::tts_mode("tts-1"),
        TtsProviderMode::OpenAiCompatible
    );
    assert_eq!(
        AppConfig::tts_mode("gpt-4o-mini-tts"),
        TtsProviderMode::OpenAiCompatible
    );
}

#[test]
fn test_cli_parses_tts_url_key_voice_flags() {
    use clap::Parser;
    use video_dubber::cli::CliArgs;

    let args = CliArgs::try_parse_from([
        "video-dubber",
        "--cli",
        "--tts-model",
        "tts-1",
        "--tts-url",
        "https://tts.custom.local",
        "--tts-key",
        "tts-secret",
        "--tts-voice",
        "shimmer",
    ])
    .expect("CLI flags should parse");

    assert_eq!(args.tts_model.as_deref(), Some("tts-1"));
    assert_eq!(args.tts_url.as_deref(), Some("https://tts.custom.local"));
    assert_eq!(args.tts_key.as_deref(), Some("tts-secret"));
    assert_eq!(args.tts_voice.as_deref(), Some("shimmer"));
}

#[test]
fn test_cli_parses_golden_texts_flag() {
    use clap::Parser;
    use video_dubber::cli::CliArgs;

    let args = CliArgs::try_parse_from([
        "video-dubber",
        "--cli",
        "--golden",
        "out.json",
        "--golden-texts",
        "frozen.json",
    ])
    .expect("CLI flags should parse");

    assert_eq!(args.golden_texts.as_deref(), Some("frozen.json"));
}

#[test]
fn test_check_environment_suppresses_tts_and_stt_warnings_when_not_needed() {
    use std::cell::RefCell;
    use video_dubber::adapters::check_environment_with_probes;

    let cfg = AppConfig {
        ninerouter_url: "https://llm.example.com".to_string(),
        ninerouter_key: "sk-llm".to_string(),
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        vieneu_url: "http://localhost:8000".to_string(),
        tts_api_url: "https://tts.unreachable.local".to_string(),
        stt_provider: "auto".to_string(),
        stt_api_url: "https://stt.unreachable.local".to_string(),
        ..Default::default()
    };

    let probed_urls = RefCell::new(Vec::<String>::new());
    let report = check_environment_with_probes(&cfg, true, true, true, true, |url, _key| {
        probed_urls.borrow_mut().push(url.to_string());
        url.starts_with("https://llm.example.com")
    });

    assert!(report.warnings.is_empty(), "expected no warnings, got {:?}", report.warnings);
    assert!(report.ninerouter_ok);
    assert!(report.has_local_whisper);
    let urls = probed_urls.into_inner();
    assert_eq!(urls, vec!["https://llm.example.com/v1/models".to_string()]);
}

#[test]
fn test_check_environment_warns_for_custom_tts_and_stt_api_when_needed() {
    use video_dubber::adapters::check_environment_with_probes;

    // 1. Custom OpenAI-compatible TTS with unreachable tts_api_url + stt_provider="api" with unreachable stt_api_url
    let cfg = AppConfig {
        ninerouter_url: "https://llm.example.com".to_string(),
        ninerouter_key: "sk-llm".to_string(),
        tts_model: "tts-1".to_string(),
        tts_api_url: "https://tts.down.local".to_string(),
        stt_provider: "api".to_string(),
        stt_api_url: "https://stt.down.local".to_string(),
        ..Default::default()
    };

    let report = check_environment_with_probes(&cfg, true, true, true, true, |url, _key| {
        url.starts_with("https://llm.example.com")
    });
    assert!(
        report.warnings.iter().any(|w| w.contains("TTS API") && w.contains("https://tts.down.local")),
        "expected TTS API warning, got {:?}",
        report.warnings
    );
    assert!(
        report.warnings.iter().any(|w| w.contains("STT API") && w.contains("https://stt.down.local")),
        "expected STT API warning, got {:?}",
        report.warnings
    );
    // stt_provider == "api" should not warn about missing Local Whisper
    assert!(
        !report.warnings.iter().any(|w| w.contains("Local Whisper")),
        "did not expect Local Whisper warning in api mode, got {:?}",
        report.warnings
    );

    // 2. stt_provider == "auto" with has_local_whisper == false and unreachable stt_api_url -> warns both
    let cfg_auto = AppConfig {
        ninerouter_url: "https://llm.example.com".to_string(),
        ninerouter_key: "sk-llm".to_string(),
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        stt_provider: "auto".to_string(),
        stt_api_url: "https://stt.down.local".to_string(),
        ..Default::default()
    };
    let report_auto = check_environment_with_probes(&cfg_auto, true, true, true, false, |url, _key| {
        url.starts_with("https://llm.example.com")
    });
    assert!(
        report_auto.warnings.iter().any(|w| w.contains("Local Whisper")),
        "expected Local Whisper warning, got {:?}",
        report_auto.warnings
    );
    assert!(
        report_auto.warnings.iter().any(|w| w.contains("STT API") && w.contains("https://stt.down.local")),
        "expected STT API warning when local whisper missing, got {:?}",
        report_auto.warnings
    );

    // 3. stt_provider == "local" with has_local_whisper == false -> warns Local Whisper only, not STT API
    let cfg_local = AppConfig {
        stt_provider: "local".to_string(),
        ..cfg_auto
    };
    let report_local = check_environment_with_probes(&cfg_local, true, true, true, false, |url, _key| {
        url.starts_with("https://llm.example.com")
    });
    assert!(
        report_local.warnings.iter().any(|w| w.contains("Local Whisper")),
        "expected Local Whisper warning, got {:?}",
        report_local.warnings
    );
    assert!(
        !report_local.warnings.iter().any(|w| w.contains("STT API")),
        "did not expect STT API warning in local mode, got {:?}",
        report_local.warnings
    );
}

#[test]
fn test_preflight_api_key_guard() {
    use video_dubber::seams::{check_preflight_api_key, LessonItem};

    let make_lesson = |has_srt_vi: bool| LessonItem {
        rel_title: "01. Intro".to_string(),
        video_path: None,
        srt_path: PathBuf::from("01.srt"),
        out_srt_path: PathBuf::from("01.vi.srt"),
        out_audio_path: PathBuf::from("01.vi.m4a"),
        has_source_srt: true,
        has_srt_vi,
        has_audio_vi: false,
        last_error: None,
    };

    let needs_translate = make_lesson(false);
    let already_translated = make_lesson(true);

    // Non-localhost + empty key + lesson needs translation -> Err
    let cfg_remote_no_key = AppConfig {
        ninerouter_url: "https://api.openai.com".to_string(),
        ninerouter_key: "   ".to_string(),
        ..Default::default()
    };
    assert!(check_preflight_api_key(&cfg_remote_no_key, &[&needs_translate]).is_err());

    // Non-localhost + empty key + all lessons already translated -> Ok
    assert!(check_preflight_api_key(&cfg_remote_no_key, &[&already_translated]).is_ok());

    // Localhost + empty key + lesson needs translation -> Ok
    let cfg_localhost = AppConfig {
        ninerouter_url: "http://localhost:11434".to_string(),
        ninerouter_key: "".to_string(),
        ..Default::default()
    };
    assert!(check_preflight_api_key(&cfg_localhost, &[&needs_translate]).is_ok());

    let cfg_loopback = AppConfig {
        ninerouter_url: "http://127.0.0.1:8080".to_string(),
        ninerouter_key: "".to_string(),
        ..Default::default()
    };
    assert!(check_preflight_api_key(&cfg_loopback, &[&needs_translate]).is_ok());

    // Non-localhost + non-empty key + lesson needs translation -> Ok
    let cfg_remote_with_key = AppConfig {
        ninerouter_url: "https://api.openai.com".to_string(),
        ninerouter_key: "sk-test".to_string(),
        ..Default::default()
    };
    assert!(check_preflight_api_key(&cfg_remote_with_key, &[&needs_translate]).is_ok());
}

#[test]
fn test_needs_api_retry_when_llm_down_and_flaky_probe_recovers() {
    use std::cell::Cell;
    use video_dubber::adapters::{check_environment_with_probes, needs_api_retry};

    let cfg = AppConfig {
        ninerouter_url: "http://localhost:20128".to_string(),
        ninerouter_key: "sk-test".to_string(),
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        stt_provider: "local".to_string(),
        ..Default::default()
    };

    // API down at startup -> retryable, banner warning present
    let down = check_environment_with_probes(&cfg, true, true, true, true, |_url, _key| false);
    assert!(needs_api_retry(&down), "LLM down must be retryable");
    assert!(
        down.warnings.iter().any(|w| w.contains("Không kết nối được API")),
        "expected API warning, got {:?}",
        down.warnings
    );

    // API up -> no retry
    let up = check_environment_with_probes(&cfg, true, true, true, true, |_url, _key| true);
    assert!(!needs_api_retry(&up), "LLM up must not retry");
    assert!(up.warnings.is_empty(), "expected no warnings, got {:?}", up.warnings);

    // Non-API problem (missing FFmpeg) with API up -> warn but do not retry
    let no_ffmpeg =
        check_environment_with_probes(&cfg, false, false, true, true, |_url, _key| true);
    assert!(!no_ffmpeg.warnings.is_empty());
    assert!(!needs_api_retry(&no_ffmpeg), "non-API warnings must not trigger API retry");

    // Flaky probe (9router starts after the app): first attempt down, then up.
    let calls = Cell::new(0usize);
    let mut recovered = None;
    for _attempt in 0..3 {
        let report = check_environment_with_probes(&cfg, true, true, true, true, |_url, _key| {
            let n = calls.get() + 1;
            calls.set(n);
            n > 1
        });
        if !needs_api_retry(&report) {
            recovered = Some(report);
            break;
        }
    }
    let recovered = recovered.expect("flaky probe should recover within retries");
    assert!(recovered.ninerouter_ok);
    assert!(recovered.warnings.is_empty(), "expected no warnings after recovery, got {:?}", recovered.warnings);
}
