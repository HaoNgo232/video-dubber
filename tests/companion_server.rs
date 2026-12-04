use clap::Parser;
use reqwest::blocking::Client;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use video_dubber::cli::{apply_cli_overrides, CliArgs};
use video_dubber::engine::FALLBACK_TTS_MODEL;
use video_dubber::seams::{
    AppConfig, HttpError, MediaAudioDownloader, Transcriber, Translator, TtsEngine,
};
use video_dubber::server::{
    CompanionServer, DEFAULT_COMPANION_PORT, MAX_DUB_BATCH_CUES,
};
use video_dubber::srt::SrtEntry;
use video_dubber::store::SettingsStore;

struct MockTranslator {
    calls: AtomicUsize,
}

impl MockTranslator {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}

impl Translator for MockTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(cues
            .iter()
            .map(|c| SrtEntry {
                index: c.index,
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                text: format!("[vi] {}", c.text),
            })
            .collect())
    }
}

struct MockTts {
    calls: AtomicUsize,
}

impl MockTts {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}

impl TtsEngine for MockTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        _text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(b"ID3_FAKE_MP3_BYTES".to_vec())
    }
}

fn test_config() -> AppConfig {
    AppConfig {
        ninerouter_url: "http://127.0.0.1:0".to_string(),
        ninerouter_key: "test-key".to_string(),
        chat_model: "gpt-4o-mini".to_string(),
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        ..AppConfig::default()
    }
}

#[test]
fn health_endpoint_returns_readiness_version_provider_and_cors_headers() {
    let cfg = test_config();
    assert_eq!(cfg.companion_port, DEFAULT_COMPANION_PORT);
    assert_eq!(DEFAULT_COMPANION_PORT, 17890);

    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(MockTts::new());
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts)
        .expect("companion server should bind to ephemeral localhost port");

    let base_url = format!("http://{}", server.addr());
    let client = Client::new();

    let resp = client
        .get(format!("{}/health", base_url))
        .header("Origin", "chrome-extension://abcdefghijklmnop")
        .send()
        .expect("GET /health should succeed");

    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    assert!(resp
        .headers()
        .get("access-control-allow-methods")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("POST"));

    let body: Value = resp.json().expect("health response must be JSON");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["chat_model"], "gpt-4o-mini");
    assert_eq!(body["tts_model"], "edge-tts/vi-VN-NamMinhNeural");
    assert_eq!(body["tts_mode"], "edge-tts");
    assert_eq!(body["capabilities"]["translate"], true);
    assert_eq!(body["capabilities"]["tts"], true);

    let preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/api/dub-batch", base_url),
        )
        .header("Origin", "chrome-extension://abcdefghijklmnop")
        .header("Access-Control-Request-Method", "POST")
        .send()
        .expect("OPTIONS preflight should succeed");
    assert_eq!(preflight.status().as_u16(), 204);
    assert_eq!(
        preflight
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );

    server.shutdown();
}

#[test]
fn dub_batch_translates_cues_without_tts_when_synthesize_false() {
    let cfg = test_config();
    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(MockTts::new());
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator.clone(), tts.clone())
        .expect("server bind");

    let client = Client::new();
    let resp = client
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .json(&serde_json::json!({
            "video_id": "dQw4w9WgXcQ",
            "target_lang": "vi",
            "synthesize": false,
            "cues": [
                { "id": "1", "start_ms": 0, "end_ms": 2000, "text": "Hello world" },
                { "id": 2, "start_ms": 2000, "end_ms": 4500, "text": "How are you?" }
            ]
        }))
        .send()
        .expect("POST /api/dub-batch should succeed");

    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("response must be JSON");
    assert_eq!(body["video_id"], "dQw4w9WgXcQ");
    assert_eq!(body["target_lang"], "vi");
    assert_eq!(body["cancelled"], false);
    assert_eq!(body["cues"].as_array().map(|a| a.len()), Some(2));
    assert_eq!(body["cues"][0]["id"], "1");
    assert_eq!(body["cues"][0]["start_ms"], 0);
    assert_eq!(body["cues"][0]["end_ms"], 2000);
    assert_eq!(body["cues"][0]["source_text"], "Hello world");
    assert_eq!(body["cues"][0]["translated_text"], "[vi] Hello world");
    assert!(body["cues"][0]["audio_base64"].is_null());
    assert_eq!(body["cues"][1]["id"], "2");
    assert_eq!(body["cues"][1]["translated_text"], "[vi] How are you?");
    assert_eq!(translator.calls.load(Ordering::SeqCst), 1);
    assert_eq!(tts.calls.load(Ordering::SeqCst), 0);

    server.shutdown();
}

#[test]
fn dub_batch_rejects_invalid_or_empty_payload_with_400() {
    let cfg = test_config();
    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(MockTts::new());
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts).expect("server bind");
    let client = Client::new();
    let url = format!("http://{}/api/dub-batch", server.addr());

    let bad_json = client
        .post(&url)
        .header("Content-Type", "application/json")
        .body("{not-json")
        .send()
        .expect("bad json request");
    assert_eq!(bad_json.status().as_u16(), 400);

    let empty_cues = client
        .post(&url)
        .json(&serde_json::json!({
            "video_id": "abc",
            "target_lang": "vi",
            "synthesize": false,
            "cues": []
        }))
        .send()
        .expect("empty cues request");
    assert_eq!(empty_cues.status().as_u16(), 400);

    server.shutdown();
}

#[test]
fn dub_batch_rejects_too_many_cues_with_clear_error() {
    let cfg = test_config();
    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(MockTts::new());
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts).expect("server bind");
    let client = Client::new();

    let cues: Vec<Value> = (0..=MAX_DUB_BATCH_CUES)
        .map(|i| {
            serde_json::json!({
                "id": i.to_string(),
                "start_ms": i * 1000,
                "end_ms": i * 1000 + 500,
                "text": "hello"
            })
        })
        .collect();
    let resp = client
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .json(&serde_json::json!({
            "video_id": "abc",
            "target_lang": "vi",
            "synthesize": false,
            "cues": cues
        }))
        .send()
        .expect("too many cues request");

    assert_eq!(resp.status().as_u16(), 400);
    let body: Value = resp.json().expect("error must be JSON");
    let error = body["error"].as_str().unwrap_or("");
    assert!(
        error.contains("too many cues") && error.contains(&MAX_DUB_BATCH_CUES.to_string()),
        "unexpected error: {error}"
    );

    server.shutdown();
}

struct HugeTts;

impl TtsEngine for HugeTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        _text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        Ok(vec![0u8; 1_000_000])
    }
}

#[test]
fn dub_batch_rejects_oversized_response_with_clear_error() {
    let cfg = test_config();
    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(HugeTts);
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts).expect("server bind");
    let client = Client::new();

    let cues: Vec<Value> = (0..20)
        .map(|i| {
            serde_json::json!({
                "id": i.to_string(),
                "start_ms": i * 1000,
                "end_ms": i * 1000 + 500,
                "text": "hello"
            })
        })
        .collect();
    let resp = client
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .json(&serde_json::json!({
            "video_id": "abc",
            "target_lang": "vi",
            "synthesize": true,
            "cues": cues
        }))
        .send()
        .expect("oversized response request");

    assert_eq!(resp.status().as_u16(), 400);
    let body: Value = resp.json().expect("error must be JSON");
    let error = body["error"].as_str().unwrap_or("");
    assert!(
        error.contains("response is") && error.contains("max"),
        "unexpected error: {error}"
    );

    server.shutdown();
}

struct FallbackTts;

impl TtsEngine for FallbackTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        model: &str,
        _text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        if model == FALLBACK_TTS_MODEL {
            Ok(b"RIFF\x00\x00\x00\x00WAVE".to_vec())
        } else {
            Err(HttpError {
                status_code: 429,
                message: "rate limited".to_string(),
            })
        }
    }
}

#[test]
fn dub_batch_synthesizes_audio_and_falls_back_on_retryable_tts_error() {
    let mut cfg = test_config();
    cfg.tts_model = "vieneu-tts".to_string();
    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(FallbackTts);
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts).expect("server bind");

    let client = Client::new();
    let resp = client
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .json(&serde_json::json!({
            "video_id": "vid123",
            "target_lang": "vi",
            "synthesize": true,
            "cues": [
                { "id": "c1", "start_ms": 100, "end_ms": 1900, "text": "Good morning" }
            ]
        }))
        .send()
        .expect("POST /api/dub-batch should succeed");

    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("JSON response");
    assert_eq!(body["active_tts_model"], FALLBACK_TTS_MODEL);
    assert_eq!(body["cues"][0]["audio_mime"], "audio/wav");
    assert_eq!(body["cues"][0]["audio_base64"], "UklGRgAAAABXQVZF");
    assert!(body["cues"][0]["error"].is_null());

    server.shutdown();
}

struct FailingTranslator;

impl Translator for FailingTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        _cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        Err("upstream 500".to_string())
    }
}

#[test]
fn dub_batch_propagates_translator_error_as_502() {
    let cfg = test_config();
    let translator = Arc::new(FailingTranslator);
    let tts = Arc::new(MockTts::new());
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts).expect("server bind");

    let client = Client::new();
    let resp = client
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .json(&serde_json::json!({
            "video_id": "vid_err",
            "target_lang": "vi",
            "synthesize": false,
            "cues": [
                { "id": "1", "start_ms": 0, "end_ms": 1000, "text": "Hello" }
            ]
        }))
        .send()
        .expect("request should return 502");

    assert_eq!(resp.status().as_u16(), 502);
    let body: Value = resp.json().expect("JSON error");
    assert!(body["error"]
        .as_str()
        .unwrap_or("")
        .contains("upstream 500"));

    server.shutdown();
}

struct SlowTts {
    calls: AtomicUsize,
    delay: Duration,
}

impl SlowTts {
    fn new(delay: Duration) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            delay,
        }
    }
}

impl TtsEngine for SlowTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        _text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(self.delay);
        Ok(b"ID3_SLOW".to_vec())
    }
}

#[test]
fn dub_batch_cancels_in_flight_work_on_client_disconnect() {
    let cfg = test_config();
    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(SlowTts::new(Duration::from_millis(80)));
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts.clone())
        .expect("server bind");

    let payload = serde_json::json!({
        "video_id": "vid_disconnect",
        "target_lang": "vi",
        "synthesize": true,
        "cues": [
            { "id": "1", "start_ms": 0, "end_ms": 1000, "text": "One" },
            { "id": "2", "start_ms": 1000, "end_ms": 2000, "text": "Two" },
            { "id": "3", "start_ms": 2000, "end_ms": 3000, "text": "Three" },
            { "id": "4", "start_ms": 3000, "end_ms": 4000, "text": "Four" },
            { "id": "5", "start_ms": 4000, "end_ms": 5000, "text": "Five" },
            { "id": "6", "start_ms": 5000, "end_ms": 6000, "text": "Six" }
        ]
    })
    .to_string();

    let mut stream = TcpStream::connect(server.addr()).expect("tcp connect");
    let req = format!(
        "POST /api/dub-batch HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        server.addr(),
        payload.len(),
        payload
    );
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");

    // Wait until TTS has started at least 1 cue, then drop client connection.
    for _ in 0..40 {
        if tts.calls.load(Ordering::SeqCst) >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(tts.calls.load(Ordering::SeqCst) >= 1);
    drop(stream);

    std::thread::sleep(Duration::from_millis(600));
    let total_calls = tts.calls.load(Ordering::SeqCst);
    assert!(
        total_calls < 6,
        "expected in-flight batch to cancel after client disconnect, got {} TTS calls",
        total_calls
    );

    server.shutdown();
}

#[test]
fn dub_batch_cancels_on_cancellation_token_endpoint() {
    let cfg = test_config();
    let translator = Arc::new(MockTranslator::new());
    let tts = Arc::new(SlowTts::new(Duration::from_millis(80)));
    let server = CompanionServer::bind("127.0.0.1:0", cfg, translator, tts.clone())
        .expect("server bind");
    let base_url = format!("http://{}", server.addr());

    let url_clone = base_url.clone();
    let handle = std::thread::spawn(move || {
        Client::new()
            .post(format!("{}/api/dub-batch", url_clone))
            .json(&serde_json::json!({
                "video_id": "vid_cancel",
                "request_id": "req_cancel_1",
                "target_lang": "vi",
                "synthesize": true,
                "cues": [
                    { "id": "1", "start_ms": 0, "end_ms": 1000, "text": "One" },
                    { "id": "2", "start_ms": 1000, "end_ms": 2000, "text": "Two" },
                    { "id": "3", "start_ms": 2000, "end_ms": 3000, "text": "Three" },
                    { "id": "4", "start_ms": 3000, "end_ms": 4000, "text": "Four" },
                    { "id": "5", "start_ms": 4000, "end_ms": 5000, "text": "Five" },
                    { "id": "6", "start_ms": 5000, "end_ms": 6000, "text": "Six" }
                ]
            }))
            .send()
            .expect("dub-batch request should return")
    });

    for _ in 0..40 {
        if tts.calls.load(Ordering::SeqCst) >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let cancel_resp = Client::new()
        .post(format!("{}/api/cancel", base_url))
        .json(&serde_json::json!({ "request_id": "req_cancel_1" }))
        .send()
        .expect("cancel request should succeed");
    assert_eq!(cancel_resp.status().as_u16(), 200);

    let batch_resp = handle.join().expect("dub-batch thread");
    assert_eq!(batch_resp.status().as_u16(), 200);
    let body: Value = batch_resp.json().expect("JSON response");
    assert_eq!(body["cancelled"], true);
    assert!(tts.calls.load(Ordering::SeqCst) < 6);

    server.shutdown();
}

#[test]
fn cli_parses_serve_and_port_flags_and_overrides_config() {
    let args = CliArgs::try_parse_from(["video-dubber", "--cli", "--serve", "--port", "18123"])
        .expect("CLI should parse --cli --serve --port");
    assert!(args.cli);
    assert!(args.serve);
    assert_eq!(args.port, Some(18123));

    let mut cfg = AppConfig::default();
    assert_eq!(cfg.companion_port, DEFAULT_COMPANION_PORT);
    apply_cli_overrides(&mut cfg, &args);
    assert_eq!(cfg.companion_port, 18123);
}

struct MockDownloader {
    available: bool,
    calls: AtomicUsize,
    delay: Duration,
    subtitle_srt: Option<String>,
}

impl MockDownloader {
    fn new(available: bool) -> Self {
        Self {
            available,
            calls: AtomicUsize::new(0),
            delay: Duration::ZERO,
            subtitle_srt: None,
        }
    }

    fn with_delay(available: bool, delay: Duration) -> Self {
        Self {
            available,
            calls: AtomicUsize::new(0),
            delay,
            subtitle_srt: None,
        }
    }

    fn with_subtitles(available: bool, srt_content: &str) -> Self {
        Self {
            available,
            calls: AtomicUsize::new(0),
            delay: Duration::ZERO,
            subtitle_srt: Some(srt_content.to_string()),
        }
    }
}

impl MediaAudioDownloader for MockDownloader {
    fn is_available(&self) -> bool {
        self.available
    }

    fn download_subtitles(
        &self,
        _url: &str,
        out_dir: &Path,
        _cancel_flag: &Arc<AtomicBool>,
    ) -> Option<PathBuf> {
        let srt = self.subtitle_srt.as_ref()?;
        let srt_path = out_dir.join("subs.srt");
        std::fs::write(&srt_path, srt).ok()?;
        Some(srt_path)
    }

    fn download_audio(
        &self,
        _url: &str,
        out_dir: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<PathBuf, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut elapsed = Duration::ZERO;
        while elapsed < self.delay {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("Cancelled".to_string());
            }
            let step = Duration::from_millis(15).min(self.delay - elapsed);
            std::thread::sleep(step);
            elapsed += step;
        }
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("Cancelled".to_string());
        }
        let audio_file = out_dir.join("audio.m4a");
        std::fs::write(&audio_file, b"FAKE_M4A_AUDIO").map_err(|e| e.to_string())?;
        Ok(audio_file)
    }
}

struct MockTranscriber {
    available: bool,
    calls: AtomicUsize,
}

impl MockTranscriber {
    fn new(available: bool) -> Self {
        Self {
            available,
            calls: AtomicUsize::new(0),
        }
    }
}

impl Transcriber for MockTranscriber {
    fn is_available(&self, _cfg: &AppConfig) -> bool {
        self.available
    }

    fn transcribe(
        &self,
        _cfg: &AppConfig,
        video_path: &Path,
        _cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(
            video_path.exists(),
            "downloaded audio file should exist when transcriber runs"
        );
        Ok(vec![
            SrtEntry {
                index: 1,
                start_ms: 0,
                end_ms: 2100,
                text: "First spoken sentence.".to_string(),
            },
            SrtEntry {
                index: 2,
                start_ms: 2100,
                end_ms: 4800,
                text: "Second spoken sentence.".to_string(),
            },
        ])
    }
}

#[test]
fn health_endpoint_reports_yt_dlp_and_transcriber_capability_flags() {
    let server_both = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        Arc::new(MockDownloader::new(true)),
        Arc::new(MockTranscriber::new(true)),
    )
    .expect("server bind");

    let client = Client::new();
    let body_both: Value = client
        .get(format!("http://{}/health", server_both.addr()))
        .send()
        .expect("GET /health")
        .json()
        .expect("JSON");
    assert_eq!(body_both["capabilities"]["yt_dlp_available"], true);
    assert_eq!(body_both["capabilities"]["transcriber_available"], true);
    server_both.shutdown();

    let server_none = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        Arc::new(MockDownloader::new(false)),
        Arc::new(MockTranscriber::new(false)),
    )
    .expect("server bind");

    let body_none: Value = client
        .get(format!("http://{}/health", server_none.addr()))
        .send()
        .expect("GET /health")
        .json()
        .expect("JSON");
    assert_eq!(body_none["capabilities"]["yt_dlp_available"], false);
    assert_eq!(body_none["capabilities"]["transcriber_available"], false);
    server_none.shutdown();
}

#[test]
fn transcribe_url_downloads_audio_and_returns_cues() {
    let downloader = Arc::new(MockDownloader::new(true));
    let transcriber = Arc::new(MockTranscriber::new(true));
    let server = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        downloader.clone(),
        transcriber.clone(),
    )
    .expect("server bind");

    let client = Client::new();
    let resp = client
        .post(format!("http://{}/api/transcribe-url", server.addr()))
        .json(&serde_json::json!({
            "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "video_id": "dQw4w9WgXcQ",
            "language": "en"
        }))
        .send()
        .expect("POST /api/transcribe-url");

    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("JSON response");
    assert_eq!(body["video_id"], "dQw4w9WgXcQ");
    assert_eq!(body["language"], "en");
    assert_eq!(body["cancelled"], false);
    assert_eq!(body["cues"].as_array().map(|a| a.len()), Some(2));
    assert_eq!(body["cues"][0]["id"], "1");
    assert_eq!(body["cues"][0]["start_ms"], 0);
    assert_eq!(body["cues"][0]["end_ms"], 2100);
    assert_eq!(body["cues"][0]["text"], "First spoken sentence.");
    assert_eq!(body["cues"][1]["id"], "2");
    assert_eq!(body["cues"][1]["text"], "Second spoken sentence.");
    assert_eq!(downloader.calls.load(Ordering::SeqCst), 1);
    assert_eq!(transcriber.calls.load(Ordering::SeqCst), 1);

    server.shutdown();
}

#[test]
fn transcribe_url_uses_subtitle_fast_path_without_downloading_audio_or_transcribing() {
    let srt_content = "1\n00:00:00,000 --> 00:00:01,500\nFast path line one.\n\n2\n00:00:01,600 --> 00:00:03,200\nFast path line two.\n";
    let downloader = Arc::new(MockDownloader::with_subtitles(true, srt_content));
    let transcriber = Arc::new(MockTranscriber::new(true));
    let server = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        downloader.clone(),
        transcriber.clone(),
    )
    .expect("server bind");

    let client = Client::new();
    let resp = client
        .post(format!("http://{}/api/transcribe-url", server.addr()))
        .json(&serde_json::json!({
            "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "video_id": "dQw4w9WgXcQ",
            "language": "en"
        }))
        .send()
        .expect("POST /api/transcribe-url");

    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("JSON response");
    assert_eq!(body["video_id"], "dQw4w9WgXcQ");
    assert_eq!(body["language"], "en");
    assert_eq!(body["cancelled"], false);
    assert_eq!(body["cues"].as_array().map(|a| a.len()), Some(2));
    assert_eq!(body["cues"][0]["id"], "sub-1");
    assert_eq!(body["cues"][0]["start_ms"], 0);
    assert_eq!(body["cues"][0]["end_ms"], 1500);
    assert_eq!(body["cues"][0]["text"], "Fast path line one.");
    assert_eq!(body["cues"][1]["id"], "sub-2");
    assert_eq!(body["cues"][1]["text"], "Fast path line two.");
    assert_eq!(downloader.calls.load(Ordering::SeqCst), 0);
    assert_eq!(transcriber.calls.load(Ordering::SeqCst), 0);

    server.shutdown();
}

#[test]
fn transcribe_url_returns_actionable_503_when_yt_dlp_or_transcriber_missing() {
    let client = Client::new();

    // Missing yt-dlp
    let downloader_missing = Arc::new(MockDownloader::new(false));
    let transcriber_ok = Arc::new(MockTranscriber::new(true));
    let server_no_ytdlp = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        downloader_missing.clone(),
        transcriber_ok.clone(),
    )
    .expect("server bind");

    let resp_no_ytdlp = client
        .post(format!(
            "http://{}/api/transcribe-url",
            server_no_ytdlp.addr()
        ))
        .json(&serde_json::json!({
            "url": "https://www.youtube.com/watch?v=abc",
            "video_id": "abc"
        }))
        .send()
        .expect("request");
    assert_eq!(resp_no_ytdlp.status().as_u16(), 503);
    let body_no_ytdlp: Value = resp_no_ytdlp.json().expect("JSON");
    let err_msg = body_no_ytdlp["error"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("yt-dlp"),
        "expected error mentioning yt-dlp, got: {}",
        err_msg
    );
    assert_eq!(downloader_missing.calls.load(Ordering::SeqCst), 0);
    assert_eq!(transcriber_ok.calls.load(Ordering::SeqCst), 0);
    server_no_ytdlp.shutdown();

    // Missing Transcriber
    let downloader_ok = Arc::new(MockDownloader::new(true));
    let transcriber_missing = Arc::new(MockTranscriber::new(false));
    let server_no_stt = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        downloader_ok.clone(),
        transcriber_missing.clone(),
    )
    .expect("server bind");

    let resp_no_stt = client
        .post(format!(
            "http://{}/api/transcribe-url",
            server_no_stt.addr()
        ))
        .json(&serde_json::json!({
            "url": "https://www.youtube.com/watch?v=abc",
            "video_id": "abc"
        }))
        .send()
        .expect("request");
    assert_eq!(resp_no_stt.status().as_u16(), 503);
    let body_no_stt: Value = resp_no_stt.json().expect("JSON");
    let stt_err = body_no_stt["error"].as_str().unwrap_or("");
    assert!(
        stt_err.to_lowercase().contains("transcriber"),
        "expected error mentioning transcriber, got: {}",
        stt_err
    );
    assert_eq!(downloader_ok.calls.load(Ordering::SeqCst), 0);
    assert_eq!(transcriber_missing.calls.load(Ordering::SeqCst), 0);
    server_no_stt.shutdown();
}

#[test]
fn transcribe_url_cancels_in_flight_download_via_cancel_endpoint() {
    let downloader = Arc::new(MockDownloader::with_delay(true, Duration::from_millis(400)));
    let transcriber = Arc::new(MockTranscriber::new(true));
    let server = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        downloader.clone(),
        transcriber.clone(),
    )
    .expect("server bind");
    let base_url = format!("http://{}", server.addr());

    let url_clone = base_url.clone();
    let handle = std::thread::spawn(move || {
        Client::new()
            .post(format!("{}/api/transcribe-url", url_clone))
            .json(&serde_json::json!({
                "url": "https://www.youtube.com/watch?v=cancel123",
                "video_id": "cancel123",
                "request_id": "req_transcribe_cancel_1"
            }))
            .send()
            .expect("transcribe-url request should return")
    });

    for _ in 0..40 {
        if downloader.calls.load(Ordering::SeqCst) >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(downloader.calls.load(Ordering::SeqCst) >= 1);

    let cancel_resp = Client::new()
        .post(format!("{}/api/cancel", base_url))
        .json(&serde_json::json!({ "request_id": "req_transcribe_cancel_1" }))
        .send()
        .expect("cancel request should succeed");
    assert_eq!(cancel_resp.status().as_u16(), 200);

    let resp = handle.join().expect("transcribe-url thread");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("JSON");
    assert_eq!(body["cancelled"], true);
    assert_eq!(body["cues"].as_array().map(|a| a.len()), Some(0));
    assert_eq!(transcriber.calls.load(Ordering::SeqCst), 0);

    server.shutdown();
}

#[test]
fn style_endpoint_round_trips_and_persists_to_settings_store() {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let db = std::env::temp_dir().join(format!(
        "video_dubber_style_{}_{}.db",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst)
    ));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", db.display(), suffix));
    }

    let server = CompanionServer::bind_with_deps_and_db(
        "127.0.0.1:0",
        test_config(),
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
        Arc::new(MockDownloader::new(true)),
        Arc::new(MockTranscriber::new(true)),
        db.clone(),
    )
    .expect("server bind");
    let base_url = format!("http://{}", server.addr());
    let client = Client::new();

    let defaults: Value = client
        .get(format!("{}/api/style", base_url))
        .send()
        .expect("GET /api/style")
        .json()
        .expect("JSON");
    assert_eq!(defaults["fontSizePx"], 18);
    assert_eq!(defaults["maxCharsPerCue"], 42);
    assert_eq!(defaults["maxLines"], 2);
    assert_eq!(defaults["textColor"], "#ffffff");
    assert_eq!(defaults["backgroundColor"], "#000000");
    assert_eq!(defaults["position"], "bottom");

    let posted = serde_json::json!({
        "fontSizePx": 24,
        "maxCharsPerCue": 30,
        "maxLines": 3,
        "textColor": "#112233",
        "backgroundColor": "#445566",
        "position": "top"
    });
    let resp = client
        .post(format!("{}/api/style", base_url))
        .json(&posted)
        .send()
        .expect("POST /api/style");
    assert_eq!(resp.status().as_u16(), 200);
    let echoed: Value = resp.json().expect("JSON");
    assert_eq!(echoed, posted);

    let reloaded: Value = client
        .get(format!("{}/api/style", base_url))
        .send()
        .expect("GET /api/style after POST")
        .json()
        .expect("JSON");
    assert_eq!(reloaded, posted);

    let saved = SettingsStore::open(&db)
        .expect("reopen settings store")
        .load_style()
        .expect("load persisted style");
    assert_eq!(saved.font_size_px, 24);
    assert_eq!(saved.max_chars_per_cue, 30);
    assert_eq!(saved.max_lines, 3);
    assert_eq!(saved.text_color, "#112233");
    assert_eq!(saved.background_color, "#445566");
    assert_eq!(saved.position, "top");

    server.shutdown();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", db.display(), suffix));
    }
}

#[test]
fn dub_batch_rejects_oversized_body_with_413() {
    let cfg = test_config();
    let server = CompanionServer::bind(
        "127.0.0.1:0",
        cfg,
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
    )
    .expect("server bind");

    let big_body = vec![b'x'; 16 * 1024 * 1024 + 1];
    let resp = Client::new()
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .header("Content-Type", "application/json")
        .body(big_body)
        .send()
        .expect("oversized request should get a response");
    assert_eq!(resp.status().as_u16(), 413);

    server.shutdown();
}

#[test]
fn unterminated_oversized_header_line_is_capped_while_reading() {
    let cfg = test_config();
    let server = CompanionServer::bind(
        "127.0.0.1:0",
        cfg,
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
    )
    .expect("server bind");

    let mut stream = TcpStream::connect(server.addr()).expect("tcp connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nX-Pad: ")
        .expect("write head");
    // Send past the 64KB cap without a newline. A bounded reader must reject
    // as soon as the cap is crossed instead of blocking on read_line.
    stream
        .write_all(&vec![b'x'; 64 * 1024])
        .expect("write oversized line");

    let mut resp = Vec::new();
    stream
        .read_to_end(&mut resp)
        .expect("server must answer before the newline arrives");
    let head = String::from_utf8_lossy(&resp);
    assert!(
        head.starts_with("HTTP/1.1 431"),
        "expected 431 status, got: {}",
        &head[..head.len().min(32)]
    );

    server.shutdown();
}

#[test]
fn cancel_with_empty_request_id_falls_back_to_video_id() {
    let cfg = test_config();
    let server = CompanionServer::bind(
        "127.0.0.1:0",
        cfg,
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
    )
    .expect("server bind");

    let resp = Client::new()
        .post(format!("http://{}/api/cancel", server.addr()))
        .json(&serde_json::json!({ "request_id": "", "video_id": "vid_empty_key_probe" }))
        .send()
        .expect("cancel request should succeed");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("JSON response");
    assert_eq!(body["key"], "vid_empty_key_probe");
    assert_eq!(body["cancelled"], false);

    server.shutdown();
}

#[test]
fn oversized_request_headers_are_rejected_with_431() {
    let cfg = test_config();
    let server = CompanionServer::bind(
        "127.0.0.1:0",
        cfg,
        Arc::new(MockTranslator::new()),
        Arc::new(MockTts::new()),
    )
    .expect("server bind");

    let mut stream = TcpStream::connect(server.addr()).expect("tcp connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set read timeout");
    let pad = "x".repeat(70 * 1024);
    let req = format!(
        "GET /health HTTP/1.1\r\nHost: {}\r\nX-Pad: {}\r\nConnection: close\r\n\r\n",
        server.addr(),
        pad
    );
    stream.write_all(req.as_bytes()).expect("write request");

    let mut resp = Vec::new();
    stream.read_to_end(&mut resp).expect("read response");
    let head = String::from_utf8_lossy(&resp);
    assert!(
        head.starts_with("HTTP/1.1 431"),
        "expected 431 status, got: {}",
        &head[..head.len().min(32)]
    );

    server.shutdown();
}
