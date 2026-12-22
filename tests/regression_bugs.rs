use video_dubber::adapters::{scan_course, HttpTranslator, HybridTranscriber};
use video_dubber::engine::{
    compress_internal_silence, merge_short_entries_for_tts, trim_pcm_silence, DubEngine,
    FALLBACK_TTS_MODEL,
};
use video_dubber::seams::{
    AppConfig, AudioProcessor, CourseEvent, HttpError, LessonItem, LessonStage, NoopTranscriber,
    Transcriber, Translator, TtsEngine,
};
use video_dubber::srt::{parse_srt_file, SrtEntry};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "video_dubber_reg_{}_{}_{}",
            prefix,
            std::process::id(),
            id
        ));
        fs::create_dir_all(&dir).expect("failed to create temp test dir");
        Self { path: dir }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn spawn_single_http_json_server(body_json: String) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body_json.len(),
                body_json
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{}", addr), handle)
}

fn test_config_with_url(url: String) -> AppConfig {
    AppConfig {
        ninerouter_url: url,
        ninerouter_key: "test-key".to_string(),
        chat_model: "fake-chat".to_string(),
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        input_dir: ".".to_string(),
        output_dir: ".".to_string(),
        max_speed: 1.5,
        concurrency: 1,
        vieneu_url: "http://127.0.0.1:0".to_string(),
        ..AppConfig::default()
    }
}

// Bug #2: src/adapters.rs:110 — slicing &cleaned[..cleaned.len().min(200)] panics on multi-byte UTF-8 boundary
#[test]
fn bug2_http_translator_invalid_json_utf8_boundary_does_not_panic() {
    // 199 ASCII bytes + 'á' (2 bytes: 0xC3 0xA1) puts byte index 200 mid-character.
    let invalid_content = format!("{}á invalid json payload", "a".repeat(199));
    let body = serde_json::json!({
        "choices": [{
            "message": {
                "content": invalid_content
            }
        }]
    })
    .to_string();

    let (url, handle) = spawn_single_http_json_server(body);
    let cfg = test_config_with_url(url);
    let translator = HttpTranslator::new().expect("HttpTranslator::new");
    let cues = vec![SrtEntry {
        index: 1,
        start_ms: 0,
        end_ms: 1000,
        text: "Hello".to_string(),
        tts_text: None,
        speaker: None,
    }];

    let res = translator.translate_batch(&cfg, &cues);
    let _ = handle.join();
    assert!(
        res.is_err(),
        "Invalid JSON from LLM must return Err without panicking on UTF-8 boundary"
    );
}

// Bug #7: src/adapters.rs:114-120 — duplicate/out-of-range IDs leave missing cues in untranslated English
#[test]
fn bug7_http_translator_rejects_duplicate_and_missing_ids() {
    let translated_json = serde_json::json!([
        {"id": 1, "text": "Xin chào"},
        {"id": 1, "text": "Bản dịch trùng lặp"}
    ])
    .to_string();
    let body = serde_json::json!({
        "choices": [{
            "message": {
                "content": translated_json
            }
        }]
    })
    .to_string();

    let (url, handle) = spawn_single_http_json_server(body);
    let cfg = test_config_with_url(url);
    let translator = HttpTranslator::new().expect("HttpTranslator::new");
    let cues = vec![
        SrtEntry {
            index: 1,
            start_ms: 0,
            end_ms: 1000,
            text: "Hello".to_string(),
            tts_text: None,
            speaker: None,
        },
        SrtEntry {
            index: 2,
            start_ms: 1000,
            end_ms: 2000,
            text: "Untranslated English cue".to_string(),
            tts_text: None,
            speaker: None,
        },
    ];

    let res = translator.translate_batch(&cfg, &cues);
    let _ = handle.join();
    assert!(
        res.is_err(),
        "Batch with duplicate/missing cue IDs must fail instead of leaving English text: {:?}",
        res
    );
}

// Bug #3a: src/engine.rs:451,455 — trim_pcm_silence panics on i16::MIN due to .abs() overflow
#[test]
fn bug3_trim_pcm_silence_handles_i16_min_without_panic() {
    let samples = [0i16, 0, i16::MIN, 0, 0];
    let trimmed = trim_pcm_silence(&samples);
    assert_eq!(trimmed, &[i16::MIN]);
}

// Bug #3b: src/engine.rs:389,391 — compress_internal_silence panics on i16::MIN due to .abs() overflow
#[test]
fn bug3_compress_internal_silence_handles_i16_min_without_panic() {
    let mut samples = vec![0i16; 10_000];
    samples.push(i16::MIN);
    samples.extend(std::iter::repeat_n(0i16, 10_000));

    let compressed = compress_internal_silence(&samples, 8_000, 48_000);
    assert!(
        compressed.len() < samples.len(),
        "Expected internal silence to be compressed"
    );
    assert!(
        compressed.contains(&i16::MIN),
        "Full-scale negative sample i16::MIN must be preserved, not treated as silence"
    );
}

// Bug #9: src/srt.rs:44 — parse_srt_file fails to split cues separated by whitespace-only blank lines
#[test]
fn bug9_parse_srt_file_splits_cues_with_whitespace_blank_line() {
    let temp = TempDirGuard::new("srt_ws_blank");
    let srt_path = temp.path().join("ws_blank.srt");
    let content = "1\n00:00:00,000 --> 00:00:01,000\nFirst cue\n   \n2\n00:00:02,000 --> 00:00:03,000\nSecond cue\n";
    fs::write(&srt_path, content).unwrap();

    let entries = parse_srt_file(&srt_path).expect("parse_srt_file");
    assert_eq!(entries.len(), 2, "Expected 2 cues, got: {:?}", entries);
    assert_eq!(entries[0].text, "First cue");
    assert_eq!(entries[1].text, "Second cue");
}

// Bug #10: src/engine.rs:485-486 — merge_short_entries_for_tts shrinks end_ms on overlapping cues
#[test]
fn bug10_merge_short_entries_does_not_shrink_end_ms_on_overlap() {
    let entries = vec![
        SrtEntry {
            index: 1,
            start_ms: 1000,
            end_ms: 2500,
            text: "First".to_string(),
            tts_text: None,
            speaker: None,
        },
        SrtEntry {
            index: 2,
            start_ms: 1500,
            end_ms: 2000,
            text: "Second".to_string(),
            tts_text: None,
            speaker: None,
        },
    ];

    let merged = merge_short_entries_for_tts(&entries);
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].end_ms, 2500,
        "Merged end_ms must not shrink below first cue's end_ms (2500)"
    );
}

// --- Round 2 Regression Tests ---

fn write_sample_srt(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let content = format!("1\n00:00:00,000 --> 00:00:02,000\n{}\n\n", text);
    fs::write(path, content).unwrap();
}

fn make_lesson(root: &Path, name: &str) -> LessonItem {
    let srt_path = root.join("input").join(format!("{}.srt", name));
    let out_srt_path = root.join("output").join(format!("{}.vi.srt", name));
    let out_audio_path = root.join("output").join(format!("{}.vi.m4a", name));
    write_sample_srt(&srt_path, &format!("English {}", name));
    LessonItem {
        rel_title: name.to_string(),
        srt_path,
        video_path: None,
        out_srt_path,
        out_audio_path,
        has_source_srt: true,
        has_srt_vi: false,
        has_audio_vi: false,
        last_error: None,
    }
}

struct CountingFakeTranslator {
    translated_count: Arc<AtomicUsize>,
}

impl Translator for CountingFakeTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        let out = cues
            .iter()
            .map(|c| SrtEntry {
                index: c.index,
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                text: format!("[VI] {}", c.text),
                tts_text: None,
                speaker: None,
            })
            .collect();
        self.translated_count.fetch_add(1, Ordering::SeqCst);
        Ok(out)
    }
}

struct FakeAudioOk;

impl AudioProcessor for FakeAudioOk {
    fn decode_pcm_s16le(&self, _raw_bytes: &[u8], _atempo: Option<f32>) -> Result<Vec<i16>, String> {
        Ok(vec![500i16; 4800])
    }

    fn encode_m4a(&self, _pcm_samples: &[i16], out_path: &Path) -> Result<(), String> {
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(out_path, b"fake-m4a").map_err(|e| e.to_string())
    }

    fn probe_duration_ms(&self, _video_path: Option<&Path>, fallback_ms: u64) -> u64 {
        fallback_ms
    }
}

struct CancelOnQueueTts {
    translated_count: Arc<AtomicUsize>,
    expected_queued: usize,
    cancel_flag: Arc<AtomicBool>,
}

impl TtsEngine for CancelOnQueueTts {
    fn synthesize(&self, _cfg: &AppConfig, _model: &str, _text: &str) -> Result<Vec<u8>, HttpError> {
        let start = std::time::Instant::now();
        while self.translated_count.load(Ordering::SeqCst) < self.expected_queued {
            if start.elapsed().as_secs() >= 2 {
                break;
            }
            thread::yield_now();
        }
        self.cancel_flag.store(true, Ordering::SeqCst);
        Ok(vec![1, 2, 3, 4])
    }
}

// Round 2 Bug #1: src/engine.rs:182-235 — process_course must emit LessonStage::Cancelled
// for lessons queued in sync_channel when cancel_flag stops Stage 2 workers.
#[test]
fn r2_bug1_process_course_emits_cancelled_for_queued_lessons() {
    let temp = TempDirGuard::new("r2_bug1_queued_cancel");
    let lessons = vec![
        make_lesson(temp.path(), "lesson_0"),
        make_lesson(temp.path(), "lesson_1"),
        make_lesson(temp.path(), "lesson_2"),
    ];
    let mut cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    cfg.tts_model = "google-tts/vi".to_string();
    cfg.concurrency = 1;

    let translated_count = Arc::new(AtomicUsize::new(0));
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let translator = CountingFakeTranslator {
        translated_count: Arc::clone(&translated_count),
    };
    let tts = CancelOnQueueTts {
        translated_count: Arc::clone(&translated_count),
        expected_queued: lessons.len(),
        cancel_flag: Arc::clone(&cancel_flag),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let events: Mutex<Vec<(usize, LessonStage)>> = Mutex::new(Vec::new());
    let results = engine.process_course(&cfg, &lessons, false, &cancel_flag, &|ev| {
        if let CourseEvent::StageChanged { index, stage } = ev {
            events.lock().unwrap().push((index, stage));
        }
    });

    assert_eq!(results.len(), 3);
    let recorded = events.into_inner().unwrap();
    for (idx, res) in results.iter().enumerate() {
        if res.status == "cancelled" {
            assert!(
                recorded
                    .iter()
                    .any(|(i, s)| *i == idx && *s == LessonStage::Cancelled),
                "Lesson {} has status='cancelled' but no LessonStage::Cancelled event was emitted. Events: {:?}",
                idx,
                recorded
            );
        }
    }
}

struct Fallback401Tts {
    primary_calls: AtomicUsize,
    fallback_calls: AtomicUsize,
}

impl TtsEngine for Fallback401Tts {
    fn synthesize(&self, _cfg: &AppConfig, model: &str, _text: &str) -> Result<Vec<u8>, HttpError> {
        if model == FALLBACK_TTS_MODEL {
            self.fallback_calls.fetch_add(1, Ordering::SeqCst);
            Err(HttpError {
                status_code: 401,
                message: "Unauthorized".to_string(),
            })
        } else {
            self.primary_calls.fetch_add(1, Ordering::SeqCst);
            Err(HttpError {
                status_code: 429,
                message: "Rate limited".to_string(),
            })
        }
    }
}

// Round 2 Bug #2a: src/engine.rs:541-551 — fallback retry loop must fail fast on non-retryable 401
#[test]
fn r2_bug2_fallback_fails_fast_on_non_retryable_401() {
    let temp = TempDirGuard::new("r2_bug2_401");
    let lesson = make_lesson(temp.path(), "lesson_401");
    let mut cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    cfg.tts_model = "google-tts/vi".to_string();

    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let tts = Fallback401Tts {
        primary_calls: AtomicUsize::new(0),
        fallback_calls: AtomicUsize::new(0),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel_flag, &mut |_| {});
    assert_eq!(res.status, "error");
    assert_eq!(
        tts.fallback_calls.load(Ordering::SeqCst),
        1,
        "Fallback model must not retry non-retryable HTTP 401"
    );
}

struct CancelDuringRetryTts {
    calls: AtomicUsize,
    cancel_flag: Arc<AtomicBool>,
}

impl TtsEngine for CancelDuringRetryTts {
    fn synthesize(&self, _cfg: &AppConfig, _model: &str, _text: &str) -> Result<Vec<u8>, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.cancel_flag.store(true, Ordering::SeqCst);
        Err(HttpError {
            status_code: 429,
            message: "Rate limited".to_string(),
        })
    }
}

// Round 2 Bug #2b: src/engine.rs:512-555 — call_tts_with_fallback must abort retries when cancel_flag is set
#[test]
fn r2_bug2_tts_retry_respects_cancel_flag() {
    let temp = TempDirGuard::new("r2_bug2_cancel");
    let lesson = make_lesson(temp.path(), "lesson_cancel");
    let mut cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    cfg.tts_model = "google-tts/vi".to_string();

    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let tts = CancelDuringRetryTts {
        calls: AtomicUsize::new(0),
        cancel_flag: Arc::clone(&cancel_flag),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 10;

    let res = engine.process_lesson(&cfg, &lesson, false, &cancel_flag, &mut |_| {});
    assert_eq!(res.status, "cancelled");
    assert_eq!(
        tts.calls.load(Ordering::SeqCst),
        1,
        "TTS retry loop must stop immediately once cancel_flag is set"
    );
}

// --- Reliable Resume & Atomic Output Validation Spec Tests ---

struct OkTts {
    calls: AtomicUsize,
}

impl TtsEngine for OkTts {
    fn synthesize(&self, _cfg: &AppConfig, _model: &str, _text: &str) -> Result<Vec<u8>, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![1, 2, 3, 4])
    }
}

struct FailingEncodeAudio;

impl AudioProcessor for FailingEncodeAudio {
    fn decode_pcm_s16le(&self, _raw_bytes: &[u8], _atempo: Option<f32>) -> Result<Vec<i16>, String> {
        Ok(vec![500i16; 4800])
    }

    fn encode_m4a(&self, _pcm_samples: &[i16], out_path: &Path) -> Result<(), String> {
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Simulate partial/corrupt write before ffmpeg fails
        fs::write(out_path, b"partial-corrupt-aac").map_err(|e| e.to_string())?;
        Err("simulated encode failure".to_string())
    }

    fn probe_duration_ms(&self, _video_path: Option<&Path>, fallback_ms: u64) -> u64 {
        fallback_ms
    }
}

// Spec 1: Empty (0-byte) or malformed .vi.srt triggers re-translation in DubEngine
#[test]
fn spec_resume_1_empty_or_malformed_vi_srt_triggers_retranslation() {
    let temp = TempDirGuard::new("spec_resume_1");

    // Case A: 0-byte .vi.srt
    let lesson_empty = make_lesson(temp.path(), "lesson_empty");
    fs::create_dir_all(lesson_empty.out_srt_path.parent().unwrap()).unwrap();
    fs::write(&lesson_empty.out_srt_path, b"").unwrap();

    // Case B: malformed .vi.srt (0 parseable cues)
    let lesson_malformed = make_lesson(temp.path(), "lesson_malformed");
    fs::write(&lesson_malformed.out_srt_path, b"not a valid srt\njust garbage\n").unwrap();

    let cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    let translated_count = Arc::new(AtomicUsize::new(0));
    let translator = CountingFakeTranslator {
        translated_count: Arc::clone(&translated_count),
    };
    let tts = OkTts {
        calls: AtomicUsize::new(0),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;
    let cancel_flag = Arc::new(AtomicBool::new(false));

    let res_empty = engine.process_lesson(&cfg, &lesson_empty, true, &cancel_flag, &mut |_| {});
    assert_eq!(res_empty.status, "translated");
    assert_eq!(res_empty.translated_cues, 1);
    assert_eq!(
        translated_count.load(Ordering::SeqCst),
        1,
        "0-byte .vi.srt must trigger re-translation"
    );
    assert_eq!(parse_srt_file(&lesson_empty.out_srt_path).unwrap().len(), 1);

    let res_malformed =
        engine.process_lesson(&cfg, &lesson_malformed, true, &cancel_flag, &mut |_| {});
    assert_eq!(res_malformed.status, "translated");
    assert_eq!(res_malformed.translated_cues, 1);
    assert_eq!(
        translated_count.load(Ordering::SeqCst),
        2,
        "Malformed 0-cue .vi.srt must trigger re-translation"
    );
    assert_eq!(
        parse_srt_file(&lesson_malformed.out_srt_path).unwrap().len(),
        1
    );
}

// Spec 2: Truncated .vi.m4a (<= 512 bytes) triggers re-synthesis in DubEngine
#[test]
fn spec_resume_2_truncated_vi_m4a_triggers_resynthesis() {
    let temp = TempDirGuard::new("spec_resume_2");
    let lesson = make_lesson(temp.path(), "lesson_trunc");
    fs::create_dir_all(lesson.out_srt_path.parent().unwrap()).unwrap();
    write_sample_srt(&lesson.out_srt_path, "[VI] Xin chao");
    fs::write(&lesson.out_audio_path, vec![0u8; 512]).unwrap();

    let cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let tts = OkTts {
        calls: AtomicUsize::new(0),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;
    let cancel_flag = Arc::new(AtomicBool::new(false));

    let res = engine.process_lesson(&cfg, &lesson, false, &cancel_flag, &mut |_| {});
    assert_eq!(res.status, "done");
    assert_eq!(
        tts.calls.load(Ordering::SeqCst),
        1,
        "Truncated <=512-byte .vi.m4a must trigger re-synthesis"
    );
    assert_eq!(res.synthesized_utterances, 1);
}

// Spec 3: Failed AudioProcessor::encode_m4a leaves no final .vi.m4a on disk
#[test]
fn spec_resume_3_failed_encode_m4a_leaves_no_final_file() {
    let temp = TempDirGuard::new("spec_resume_3");
    let lesson = make_lesson(temp.path(), "lesson_fail_encode");

    let cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let tts = OkTts {
        calls: AtomicUsize::new(0),
    };
    let audio = FailingEncodeAudio;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;
    let cancel_flag = Arc::new(AtomicBool::new(false));

    let res = engine.process_lesson(&cfg, &lesson, false, &cancel_flag, &mut |_| {});
    assert_eq!(res.status, "error");
    assert!(
        !lesson.out_audio_path.exists(),
        "Failed encode_m4a must not leave a final .vi.m4a on disk"
    );
}

// Spec 4: scan_course reports has_srt_vi = false and has_audio_vi = false for 0-byte .vi.srt and <= 512-byte .vi.m4a
#[test]
fn spec_resume_4_scan_course_rejects_empty_srt_and_truncated_m4a() {
    let temp = TempDirGuard::new("spec_resume_4");
    let input_dir = temp.path().join("input");
    let output_dir = temp.path().join("output");
    fs::create_dir_all(&input_dir).unwrap();
    fs::create_dir_all(&output_dir).unwrap();

    // Invalid lesson_a: 0-byte .vi.srt and 512-byte .vi.m4a
    write_sample_srt(&input_dir.join("01_bad.srt"), "English 1");
    fs::write(output_dir.join("01_bad.vi.srt"), b"").unwrap();
    fs::write(output_dir.join("01_bad.vi.m4a"), vec![0u8; 512]).unwrap();

    // Valid lesson_b: valid .vi.srt and 513-byte .vi.m4a
    write_sample_srt(&input_dir.join("02_good.srt"), "English 2");
    write_sample_srt(&output_dir.join("02_good.vi.srt"), "[VI] Tiếng Việt 2");
    fs::write(output_dir.join("02_good.vi.m4a"), vec![0u8; 513]).unwrap();

    let items = scan_course(&input_dir, &output_dir);
    assert_eq!(items.len(), 2);

    let bad = items.iter().find(|i| i.rel_title == "01_bad").unwrap();
    assert!(
        !bad.has_srt_vi,
        "0-byte .vi.srt must yield has_srt_vi = false"
    );
    assert!(
        !bad.has_audio_vi,
        "<=512-byte .vi.m4a must yield has_audio_vi = false"
    );

    let good = items.iter().find(|i| i.rel_title == "02_good").unwrap();
    assert!(good.has_srt_vi, "Valid .vi.srt must yield has_srt_vi = true");
    assert!(
        good.has_audio_vi,
        ">512-byte .vi.m4a must yield has_audio_vi = true"
    );
}

// --- Resilience Regression Tests ---

// Resilience 1: HttpTranslator::translate_batch extracts JSON array ignoring leading/trailing prose
#[test]
fn resilience_1_translator_extracts_json_array_ignoring_prose() {
    let content = "Here is your JSON:\n[{\"id\":1,\"text\":\"Xin chao\"}]\nDone!";
    let body = serde_json::json!({
        "choices": [{
            "message": {
                "content": content
            }
        }]
    })
    .to_string();

    let (url, handle) = spawn_single_http_json_server(body);
    let cfg = test_config_with_url(url);
    let translator = HttpTranslator::new().expect("HttpTranslator::new");
    let cues = vec![SrtEntry {
        index: 1,
        start_ms: 0,
        end_ms: 1000,
        text: "Hello".to_string(),
        tts_text: None,
        speaker: None,
    }];

    let res = translator.translate_batch(&cfg, &cues);
    let _ = handle.join();
    let out = res.expect("Translator must extract JSON array ignoring surrounding prose");
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].text, "Xin chao");
}

struct FlakyTranslator {
    calls: AtomicUsize,
}

impl Translator for FlakyTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        let attempt = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if attempt == 1 {
            return Err("transient batch failure: missing cue id".to_string());
        }
        Ok(cues
            .iter()
            .map(|c| SrtEntry {
                index: c.index,
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                text: format!("[VI] {}", c.text),
                tts_text: None,
                speaker: None,
            })
            .collect())
    }
}

// Resilience 2: DubEngine::translate_lesson retries transient batch failure
#[test]
fn resilience_2_translate_lesson_retries_transient_batch_failure() {
    let temp = TempDirGuard::new("resilience_2");
    let lesson = make_lesson(temp.path(), "lesson_flaky_trans");
    let cfg = test_config_with_url("http://127.0.0.1:0".to_string());

    let translator = FlakyTranslator {
        calls: AtomicUsize::new(0),
    };
    let tts = OkTts {
        calls: AtomicUsize::new(0),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, true, &cancel_flag, &mut |_| {});
    assert_eq!(res.status, "translated", "Expected retry to succeed: {:?}", res.error);
    assert_eq!(translator.calls.load(Ordering::SeqCst), 2);
}

struct Flaky502Tts {
    calls: AtomicUsize,
}

impl TtsEngine for Flaky502Tts {
    fn synthesize(&self, _cfg: &AppConfig, _model: &str, _text: &str) -> Result<Vec<u8>, HttpError> {
        let attempt = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if attempt <= 2 {
            Err(HttpError {
                status_code: 502,
                message: "Bad Gateway".to_string(),
            })
        } else {
            Ok(vec![1, 2, 3, 4])
        }
    }
}

// Resilience 3: Primary edge-tts retries at least 3 attempts on HTTP 502
#[test]
fn resilience_3_primary_edge_tts_retries_three_attempts_on_502() {
    let temp = TempDirGuard::new("resilience_3");
    let lesson = make_lesson(temp.path(), "lesson_edge_502");
    let mut cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    cfg.tts_model = "edge-tts/vi-VN-NamMinhNeural".to_string();

    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let tts = Flaky502Tts {
        calls: AtomicUsize::new(0),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel_flag, &mut |_| {});
    assert_eq!(res.status, "done", "Expected 3rd TTS attempt to succeed: {:?}", res.error);
    assert_eq!(tts.calls.load(Ordering::SeqCst), 3);
}

#[test]
fn resilience_4_translator_disables_reasoning_and_falls_back_on_400() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let handle = std::thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req_str = String::from_utf8_lossy(&buf[..n]);

            if attempt == 0 {
                assert!(
                    req_str.contains("\"reasoning_effort\":\"none\""),
                    "First attempt must send reasoning_effort=none, got: {}",
                    req_str
                );
                let body = r#"{"error":{"message":"Unsupported parameter: reasoning_effort"}}"#;
                let resp = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else {
                assert!(
                    !req_str.contains("reasoning_effort"),
                    "Fallback attempt must omit reasoning_effort, got: {}",
                    req_str
                );
                let body = r#"{"choices":[{"message":{"content":"[{\"id\":1,\"text\":\"Xin chao\"}]"}}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let translator = HttpTranslator::new().unwrap();
    let cfg = test_config_with_url(format!("http://{}", addr));
    let cues = vec![SrtEntry {
        index: 1,
        start_ms: 0,
        end_ms: 1000,
        text: "Hello".to_string(),
        tts_text: None,
        speaker: None,
    }];

    let out = translator
        .translate_batch(&cfg, &cues)
        .expect("Expected fallback without reasoning_effort to succeed on 400");
    assert_eq!(out[0].text, "Xin chao");
    handle.join().unwrap();
}

#[test]
fn resilience_5_sanitize_tts_text_escapes_xml_special_chars() {
    let cleaned = video_dubber::engine::sanitize_tts_text("Bấm vào mục Hỏi & Đáp (Q&A) <test>.");
    assert!(!cleaned.contains('&'));
    assert!(!cleaned.contains('<'));
    assert!(!cleaned.contains('>'));
    assert_eq!(cleaned, "Bấm vào mục Hỏi và Đáp (Q và A) test .");
}

#[test]
fn resilience_5b_dub_engine_sanitizes_xml_chars_before_tts() {
    let temp = TempDirGuard::new("resilience_5b");
    let lesson = make_lesson(temp.path(), "lesson_xml_chars");
    fs::create_dir_all(lesson.out_srt_path.parent().unwrap()).unwrap();
    fs::write(
        &lesson.out_srt_path,
        "1\n00:00:00,000 --> 00:00:02,000\nBấm vào mục Hỏi & Đáp (Q&A) <tag>.\n\n",
    )
    .unwrap();

    struct XmlStrictTts;
    impl TtsEngine for XmlStrictTts {
        fn synthesize(&self, _cfg: &AppConfig, _model: &str, text: &str) -> Result<Vec<u8>, HttpError> {
            if text.contains('&') || text.contains('<') || text.contains('>') {
                return Err(HttpError {
                    status_code: 500,
                    message: "Bing TTS failed: 500 (invalid SSML XML)".to_string(),
                });
            }
            Ok(vec![1, 2, 3, 4])
        }
    }

    let cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let tts = XmlStrictTts;
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel_flag, &mut |_| {});
    assert_eq!(res.status, "done", "Expected sanitized TTS call to succeed: {:?}", res.error);
}

// --- Auto-Subtitle Generation (STT) Tests ---

struct FakeTranscriberOk {
    calls: AtomicUsize,
}

impl Transcriber for FakeTranscriberOk {
    fn transcribe(
        &self,
        _cfg: &AppConfig,
        _video_path: &Path,
        _cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![SrtEntry {
            index: 1,
            start_ms: 0,
            end_ms: 1500,
            text: "Transcribed English".to_string(),
            tts_text: None,
            speaker: None,
        }])
    }
}

struct FailingTranscriber;

impl Transcriber for FailingTranscriber {
    fn transcribe(
        &self,
        _cfg: &AppConfig,
        _video_path: &Path,
        _cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String> {
        Err("STT transcription failed".to_string())
    }
}

// Auto-Sub 1: scan_course video-first discovery and has_source_srt detection
#[test]
fn auto_sub_1_scan_course_detects_video_missing_srt() {
    let temp = TempDirGuard::new("auto_sub_1_scan");
    let input_dir = temp.path().join("input");
    let output_dir = temp.path().join("output");
    fs::create_dir_all(&input_dir).unwrap();
    fs::create_dir_all(&output_dir).unwrap();

    // 1. Video with no .srt anywhere -> has_source_srt == false
    fs::write(input_dir.join("01_no_sub.mp4"), b"fake-mp4").unwrap();

    // 2. Video with .srt beside it in input_dir -> has_source_srt == true
    fs::write(input_dir.join("02_in_sub.mp4"), b"fake-mp4").unwrap();
    write_sample_srt(&input_dir.join("02_in_sub.srt"), "Input subtitle");

    // 3. Video with .srt in output_dir -> has_source_srt == true
    fs::write(input_dir.join("03_out_sub.mp4"), b"fake-mp4").unwrap();
    write_sample_srt(&output_dir.join("03_out_sub.srt"), "Generated subtitle");

    // 4. Standalone .srt with no video -> still discovered with has_source_srt == true
    write_sample_srt(&input_dir.join("04_standalone.srt"), "Standalone subtitle");

    let items = scan_course(&input_dir, &output_dir);
    assert_eq!(items.len(), 4, "Expected 4 discovered items, got {}", items.len());

    let no_sub = items.iter().find(|i| i.rel_title == "01_no_sub").unwrap();
    assert!(!no_sub.has_source_srt, "01_no_sub must have has_source_srt == false");
    assert!(no_sub.video_path.is_some());

    let in_sub = items.iter().find(|i| i.rel_title == "02_in_sub").unwrap();
    assert!(in_sub.has_source_srt, "02_in_sub must have has_source_srt == true");
    assert_eq!(in_sub.srt_path, input_dir.join("02_in_sub.srt"));

    let out_sub = items.iter().find(|i| i.rel_title == "03_out_sub").unwrap();
    assert!(out_sub.has_source_srt, "03_out_sub must have has_source_srt == true");
    assert_eq!(out_sub.srt_path, output_dir.join("03_out_sub.srt"));

    let standalone = items.iter().find(|i| i.rel_title == "04_standalone").unwrap();
    assert!(standalone.has_source_srt, "04_standalone must have has_source_srt == true");
    assert!(standalone.video_path.is_none());
}

// Auto-Sub 2: 3-stage pipeline transcribes missing SRT, writes atomically, then translates and synthesizes
#[test]
fn auto_sub_2_three_stage_pipeline_transcribes_then_translates_and_tts() {
    let temp = TempDirGuard::new("auto_sub_2_pipeline");
    let input_dir = temp.path().join("input");
    let output_dir = temp.path().join("output");
    fs::create_dir_all(&input_dir).unwrap();
    fs::create_dir_all(&output_dir).unwrap();

    let video_path = input_dir.join("lesson_no_sub.mp4");
    fs::write(&video_path, b"fake-mp4").unwrap();

    let lesson = LessonItem {
        rel_title: "lesson_no_sub".to_string(),
        srt_path: output_dir.join("lesson_no_sub.srt"),
        video_path: Some(video_path),
        out_srt_path: output_dir.join("lesson_no_sub.vi.srt"),
        out_audio_path: output_dir.join("lesson_no_sub.vi.m4a"),
        has_source_srt: false,
        has_srt_vi: false,
        has_audio_vi: false,
        last_error: None,
    };

    let cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    let transcriber = FakeTranscriberOk {
        calls: AtomicUsize::new(0),
    };
    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let tts = OkTts {
        calls: AtomicUsize::new(0),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio).with_transcriber(&transcriber);
    engine.retry_delay_ms = 0;

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let stages: Mutex<Vec<LessonStage>> = Mutex::new(Vec::new());
    let results = engine.process_course(&cfg, std::slice::from_ref(&lesson), false, &cancel_flag, &|ev| {
        if let CourseEvent::StageChanged { stage, .. } = ev {
            stages.lock().unwrap().push(stage);
        }
    });

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, "done", "Expected done: {:?}", results[0].error);
    assert_eq!(transcriber.calls.load(Ordering::SeqCst), 1);
    assert!(lesson.srt_path.exists(), "Generated .srt must be persisted in output_dir");
    let parsed_src = parse_srt_file(&lesson.srt_path).unwrap();
    assert_eq!(parsed_src.len(), 1);
    assert_eq!(parsed_src[0].text, "Transcribed English");

    let recorded = stages.into_inner().unwrap();
    assert!(recorded.contains(&LessonStage::Transcribing));
    assert!(recorded.contains(&LessonStage::Translating));
    assert!(recorded.contains(&LessonStage::QueuedForTts));
    assert!(recorded.contains(&LessonStage::Synthesizing));
    assert!(recorded.contains(&LessonStage::Done));
}

// Auto-Sub 3: Transcriber error isolates failure, leaves no .srt, and lets other lessons succeed
#[test]
fn auto_sub_3_transcriber_error_isolates_failure_and_leaves_no_srt() {
    let temp = TempDirGuard::new("auto_sub_3_err");
    let input_dir = temp.path().join("input");
    let output_dir = temp.path().join("output");
    fs::create_dir_all(&input_dir).unwrap();
    fs::create_dir_all(&output_dir).unwrap();

    let fail_video = input_dir.join("01_fail.mp4");
    fs::write(&fail_video, b"fake-mp4").unwrap();
    let lesson_fail = LessonItem {
        rel_title: "01_fail".to_string(),
        srt_path: output_dir.join("01_fail.srt"),
        video_path: Some(fail_video),
        out_srt_path: output_dir.join("01_fail.vi.srt"),
        out_audio_path: output_dir.join("01_fail.vi.m4a"),
        has_source_srt: false,
        has_srt_vi: false,
        has_audio_vi: false,
        last_error: None,
    };
    let lesson_ok = make_lesson(temp.path(), "02_ok");

    let cfg = test_config_with_url("http://127.0.0.1:0".to_string());
    let transcriber = FailingTranscriber;
    let translator = CountingFakeTranslator {
        translated_count: Arc::new(AtomicUsize::new(0)),
    };
    let tts = OkTts {
        calls: AtomicUsize::new(0),
    };
    let audio = FakeAudioOk;
    let mut engine = DubEngine::new(&translator, &tts, &audio).with_transcriber(&transcriber);
    engine.retry_delay_ms = 0;

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let results = engine.process_course(
        &cfg,
        &[lesson_fail.clone(), lesson_ok],
        false,
        &cancel_flag,
        &|_| {},
    );

    assert_eq!(results.len(), 2);
    assert_eq!(results[0].status, "error");
    assert!(
        !lesson_fail.srt_path.exists(),
        "Failed transcription must leave no .srt on disk"
    );
    assert_eq!(results[1].status, "done");
}

fn write_minimal_silent_wav(path: &Path) {
    let sample_rate: u32 = 16000;
    let num_samples: u32 = 1600; // 100ms
    let data_bytes: u32 = num_samples * 2;
    let riff_size: u32 = 36 + data_bytes;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(44 + data_bytes as usize, 0);
    fs::write(path, wav).unwrap();
}

// Auto-Sub 4: HybridTranscriber API fallback mock + NoopTranscriber/missing-video error handling
#[test]
fn auto_sub_4_hybrid_transcriber_api_fallback_mock() {
    let temp = TempDirGuard::new("auto_sub_4_hybrid");
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let mut cfg = test_config_with_url("http://127.0.0.1:0".to_string());

    // 1. NoopTranscriber returns clear error
    let noop = NoopTranscriber;
    assert!(noop.transcribe(&cfg, Path::new("missing.mp4"), &cancel_flag).is_err());

    // 2. HybridTranscriber with missing video returns Err without panicking
    let hybrid = HybridTranscriber::new().expect("HybridTranscriber::new");
    let missing_res = hybrid.transcribe(&cfg, &temp.path().join("nonexistent.mp4"), &cancel_flag);
    assert!(missing_res.is_err());

    // 3. HybridTranscriber API mode against local mock /v1/audio/transcriptions (when ffmpeg is installed)
    let wav_path = temp.path().join("silent.wav");
    write_minimal_silent_wav(&wav_path);

    let srt_body = "1\n00:00:00,000 --> 00:00:01,500\nMock API transcript\n\n".to_string();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                srt_body.len(),
                srt_body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    cfg.stt_provider = "api".to_string();
    cfg.stt_api_url = format!("http://{}", addr);
    cfg.stt_api_key = "test-stt-key".to_string();

    let api_res = hybrid.transcribe(&cfg, &wav_path, &cancel_flag);
    match api_res {
        Ok(entries) => {
            let _ = handle.join();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].text, "Mock API transcript");
        }
        Err(err) if err.contains("Failed to spawn ffmpeg") => {
            // Drop listener thread cleanly if ffmpeg is not installed in PATH
            let _ = std::net::TcpStream::connect(addr);
            let _ = handle.join();
        }
        Err(other) => panic!("Unexpected HybridTranscriber API error: {}", other),
    }
}

fn spawn_single_http_speech_mock(
    expected_auth: &'static str,
    expected_model: &'static str,
    expected_voice: &'static str,
    expected_input: &'static str,
    resp_bytes: Vec<u8>,
) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept http");
        let mut buf = [0u8; 8192];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req_str = String::from_utf8_lossy(&buf[..n]);
        assert!(
            req_str.starts_with("POST /v1/audio/speech "),
            "Expected POST /v1/audio/speech, got: {}",
            req_str
        );
        let req_lower = req_str.to_ascii_lowercase();
        assert!(
            req_lower.contains(&format!("authorization: bearer {}", expected_auth).to_ascii_lowercase()),
            "Expected Bearer {}, got headers:\n{}",
            expected_auth,
            req_str
        );
        let body_part = req_str.split("\r\n\r\n").nth(1).unwrap_or("");
        let parsed: serde_json::Value =
            serde_json::from_str(body_part).expect("valid JSON body in /v1/audio/speech");
        assert_eq!(parsed["model"].as_str(), Some(expected_model));
        assert_eq!(parsed["voice"].as_str(), Some(expected_voice));
        assert_eq!(parsed["input"].as_str(), Some(expected_input));

        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            resp_bytes.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(&resp_bytes);
        let _ = stream.flush();
    });
    (format!("http://{}", addr), handle)
}

#[test]
fn ticket01_openai_tts_inherits_primary_url_and_key_when_blank() {
    use video_dubber::adapters::HttpTtsEngine;
    use video_dubber::seams::TtsEngine;

    let (url, handle) =
        spawn_single_http_speech_mock("primary-key", "tts-1", "alloy", "Xin chao", b"FAKE_MP3".to_vec());
    let mut cfg = test_config_with_url(url);
    cfg.ninerouter_key = "primary-key".to_string();
    cfg.tts_model = "tts-1".to_string();
    cfg.tts_api_url = String::new();
    cfg.tts_api_key = String::new();
    cfg.tts_voice = String::new();

    let engine = HttpTtsEngine::new().unwrap();
    let out = engine
        .synthesize(&cfg, &cfg.tts_model, "Xin chao")
        .expect("OpenAI TTS with inherited primary URL/key should succeed");
    handle.join().unwrap();
    assert_eq!(out, b"FAKE_MP3");
}

#[test]
fn ticket01_openai_tts_uses_separate_tts_url_key_voice_override() {
    use video_dubber::adapters::HttpTtsEngine;
    use video_dubber::seams::TtsEngine;

    let (tts_url, handle) = spawn_single_http_speech_mock(
        "tts-secret",
        "gpt-4o-mini-tts",
        "nova",
        "Hello world",
        b"OVERRIDE_MP3".to_vec(),
    );
    let mut cfg = test_config_with_url("http://127.0.0.1:1".to_string());
    cfg.ninerouter_key = "llm-key".to_string();
    cfg.tts_model = "gpt-4o-mini-tts".to_string();
    cfg.tts_api_url = tts_url;
    cfg.tts_api_key = "tts-secret".to_string();
    cfg.tts_voice = "nova".to_string();

    let engine = HttpTtsEngine::new().unwrap();
    let out = engine
        .synthesize(&cfg, &cfg.tts_model, "Hello world")
        .expect("OpenAI TTS with separate override should succeed");
    handle.join().unwrap();
    assert_eq!(out, b"OVERRIDE_MP3");
}

#[test]
fn ticket01_edge_tts_uses_explicit_gateway_when_tts_api_url_configured() {
    use video_dubber::adapters::HttpTtsEngine;
    use video_dubber::seams::TtsEngine;

    let (tts_url, handle) = spawn_single_http_speech_mock(
        "gw-key",
        "edge-tts/vi-VN-HoaiMyNeural",
        "vi-VN-HoaiMyNeural",
        "Chao buoi sang",
        b"GW_EDGE_MP3".to_vec(),
    );
    let mut cfg = test_config_with_url("http://127.0.0.1:1".to_string());
    cfg.tts_model = "edge-tts/vi-VN-HoaiMyNeural".to_string();
    cfg.tts_api_url = tts_url;
    cfg.tts_api_key = "gw-key".to_string();

    let engine = HttpTtsEngine::new().unwrap();
    let out = engine
        .synthesize(&cfg, &cfg.tts_model, "Chao buoi sang")
        .expect("Explicit gateway for Edge TTS should succeed");
    handle.join().unwrap();
    assert_eq!(out, b"GW_EDGE_MP3");
}

#[test]
fn ticket01_native_edge_tts_websocket_protocol() {
    use tungstenite::{accept, Message};
    use video_dubber::adapters::HttpTtsEngine;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ws localhost");
    let addr = listener.local_addr().unwrap();

    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept ws");
        let mut ws = accept(stream).expect("ws handshake");

        let msg1 = ws.read().expect("read speech.config");
        let txt1 = msg1.into_text().expect("speech.config text");
        assert!(txt1.contains("Path:speech.config"), "got: {}", txt1);
        assert!(txt1.contains("audio-24khz-48kbitrate-mono-mp3"));

        let msg2 = ws.read().expect("read ssml");
        let txt2 = msg2.into_text().expect("ssml text");
        assert!(txt2.contains("Path:ssml"), "got: {}", txt2);
        assert!(txt2.contains("xml:lang='vi-VN'"), "got: {}", txt2);
        assert!(txt2.contains("name='vi-VN-NamMinhNeural'"), "got: {}", txt2);
        assert!(txt2.contains("Xin chào &lt;A &amp; B&gt;"), "got: {}", txt2);

        let make_audio_frame = |payload: &[u8]| -> Vec<u8> {
            let hdr = b"X-RequestId:123\r\nContent-Type:audio/mpeg\r\nPath:audio\r\n";
            let len_be = (hdr.len() as u16).to_be_bytes();
            let mut frame = Vec::with_capacity(2 + hdr.len() + payload.len());
            frame.extend_from_slice(&len_be);
            frame.extend_from_slice(hdr);
            frame.extend_from_slice(payload);
            frame
        };

        ws.send(Message::Binary(make_audio_frame(b"MP3CHUNK1").into()))
            .unwrap();
        ws.send(Message::Binary(make_audio_frame(b"MP3CHUNK2").into()))
            .unwrap();
        ws.send(Message::Text("X-RequestId:123\r\nPath:turn.end\r\n\r\n".into()))
            .unwrap();
    });

    let engine = HttpTtsEngine::new().unwrap();
    let ws_url = format!("ws://{}", addr);
    let audio = engine
        .synthesize_edge_tts_ws(&ws_url, "vi-VN-NamMinhNeural", "Xin chào <A & B>")
        .expect("native Edge TTS WS protocol should succeed");
    handle.join().unwrap();
    assert_eq!(audio, b"MP3CHUNK1MP3CHUNK2");
}

#[test]
fn ticket01_vieneu_tts_behavior_intact() {
    use std::io::{Read, Write};
    use video_dubber::adapters::HttpTtsEngine;
    use video_dubber::seams::TtsEngine;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 8192];
        let n = stream.read(&mut buf).unwrap_or(0);
        let req_str = String::from_utf8_lossy(&buf[..n]);
        let body_part = req_str.split("\r\n\r\n").nth(1).unwrap_or("");
        let parsed: serde_json::Value = serde_json::from_str(body_part).unwrap();
        assert_eq!(parsed["model"].as_str(), Some("vieneu-v3-turbo"));
        assert_eq!(parsed["voice"].as_str(), Some("Ngọc Huyền"));
        assert_eq!(parsed["response_format"].as_str(), Some("wav"));
        assert_eq!(parsed["input"].as_str(), Some("Xin chao"));

        let wav = b"RIFF_FAKE_WAV";
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            wav.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(wav);
    });

    let cfg = AppConfig {
        vieneu_url: format!("http://{}", addr),
        tts_model: "vieneu:Ngọc Huyền".to_string(),
        ..Default::default()
    };

    let engine = HttpTtsEngine::new().unwrap();
    let out = engine.synthesize(&cfg, &cfg.tts_model, "Xin chao").unwrap();
    handle.join().unwrap();
    assert_eq!(out, b"RIFF_FAKE_WAV");
}

#[test]
fn http_translator_parses_optional_tts_text_for_vietnamese_edge_tts() {
    let translated_json = serde_json::json!([
        {
            "id": 1,
            "text": "Tôi dùng Claude để chạy workflow",
            "tts_text": "Tôi dùng Clo-đờ để chạy uốc-phờ-lâu"
        },
        {
            "id": 2,
            "text": "Xin chào mọi người"
        }
    ])
    .to_string();
    let body = serde_json::json!({
        "choices": [{
            "message": {
                "content": translated_json
            }
        }]
    })
    .to_string();

    let (url, handle) = spawn_single_http_json_server(body);
    let cfg = AppConfig {
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        ..test_config_with_url(url)
    };
    let translator = HttpTranslator::new().expect("HttpTranslator::new");
    let cues = vec![
        SrtEntry {
            index: 1,
            start_ms: 0,
            end_ms: 1000,
            text: "I use Claude to run workflows".to_string(),
            tts_text: None,
            speaker: None,
        },
        SrtEntry {
            index: 2,
            start_ms: 1000,
            end_ms: 2000,
            text: "Hello everyone".to_string(),
            tts_text: None,
            speaker: None,
        },
    ];

    let out = translator.translate_batch(&cfg, &cues).expect("translate_batch");
    let _ = handle.join();
    assert_eq!(out[0].text, "Tôi dùng Claude để chạy workflow");
    assert_eq!(
        out[0].tts_text.as_deref(),
        Some("Tôi dùng Clo-đờ để chạy uốc-phờ-lâu")
    );
    assert_eq!(out[1].text, "Xin chào mọi người");
    assert_eq!(out[1].tts_text, None);
}
