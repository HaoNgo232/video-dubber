use course_dubber::adapters::HttpTranslator;
use course_dubber::engine::{
    compress_internal_silence, merge_short_entries_for_tts, trim_pcm_silence,
};
use course_dubber::seams::{AppConfig, Translator};
use course_dubber::srt::{parse_srt_file, SrtEntry};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "course_dubber_reg_{}_{}_{}",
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
        },
        SrtEntry {
            index: 2,
            start_ms: 1000,
            end_ms: 2000,
            text: "Untranslated English cue".to_string(),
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
    samples.extend(std::iter::repeat(0i16).take(10_000));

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
        },
        SrtEntry {
            index: 2,
            start_ms: 1500,
            end_ms: 2000,
            text: "Second".to_string(),
        },
    ];

    let merged = merge_short_entries_for_tts(&entries);
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].end_ms, 2500,
        "Merged end_ms must not shrink below first cue's end_ms (2500)"
    );
}
