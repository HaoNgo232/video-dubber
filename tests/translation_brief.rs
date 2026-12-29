use reqwest::blocking::Client;
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use video_dubber::adapters::HttpTranslator;
use video_dubber::engine::DubEngine;
use video_dubber::seams::{
    AppConfig, AudioProcessor, HttpError, LessonItem, Translator, TtsEngine,
};
use video_dubber::server::CompanionServer;
use video_dubber::srt::SrtEntry;

const BRIEF_FIXTURE: &str = "Style: calm instructional tone.\nTerms: Docker -> displayed \"Docker\", spoken \"Đóc-cơ\".\nNever drop: negations, numbers, names.";

// ---------- shared helpers ----------

fn cue(index: usize, text: &str) -> SrtEntry {
    SrtEntry {
        index,
        start_ms: ((index - 1) * 3000) as u64,
        end_ms: ((index - 1) * 3000 + 2000) as u64,
        text: text.to_string(),
        tts_text: None,
        speaker: None,
    }
}

fn cues(n: usize) -> Vec<SrtEntry> {
    (1..=n)
        .map(|i| cue(i, &format!("English line {}", i)))
        .collect()
}

fn http_cfg(url: String) -> AppConfig {
    AppConfig {
        ninerouter_url: url,
        ninerouter_key: "test-key".to_string(),
        chat_model: "test-chat-model".to_string(),
        tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
        ..AppConfig::default()
    }
}

/// Capturing stub LLM server: records every raw request and replies with
/// `handler(request)` as the chat completion body JSON string.
fn spawn_capturing_llm_server<F>(
    expected_requests: usize,
    handler: F,
) -> (String, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>)
where
    F: Fn(&str) -> String + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub llm");
    let addr = listener.local_addr().expect("stub addr");
    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_thread = captured.clone();
    let handle = std::thread::spawn(move || {
        for _ in 0..expected_requests {
            let (mut stream, _) = match listener.accept() {
                Ok(s) => s,
                Err(_) => return,
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let mut buf: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                            let header = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                            let cl: usize = header
                                .lines()
                                .find_map(|l| {
                                    l.strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse().ok())
                                })
                                .unwrap_or(0);
                            if buf.len() >= pos + 4 + cl {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            let raw = String::from_utf8_lossy(&buf).to_string();
            captured_thread.lock().unwrap().push(raw.clone());
            let content = handler(&raw);
            let body = serde_json::json!({
                "choices": [{"message": {"content": content}}]
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{}", addr), captured, handle)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn request_user_content(raw: &str) -> String {
    let body_start = raw.find("\r\n\r\n").map(|p| p + 4).unwrap_or(raw.len());
    let body: Value = serde_json::from_str(&raw[body_start..]).unwrap_or(Value::Null);
    body["messages"]
        .as_array()
        .and_then(|ms| ms.last())
        .and_then(|m| m["content"].as_str())
        .unwrap_or("")
        .to_string()
}

/// Build a valid translation reply by echoing the batch ids found in the prompt.
fn translation_reply(raw: &str) -> String {
    let content = request_user_content(raw);
    let start = content.find("[{\"id\":").expect("batch input in prompt");
    let end = content.rfind(']').expect("batch input end");
    let input: Value = serde_json::from_str(&content[start..=end]).expect("batch input json");
    let out: Vec<Value> = input
        .as_array()
        .expect("batch array")
        .iter()
        .map(|line| {
            serde_json::json!({
                "id": line["id"],
                "text": format!("VI: {}", line["text"].as_str().unwrap_or(""))
            })
        })
        .collect();
    serde_json::to_string(&out).unwrap()
}

// ---------- adapter: prompt injection ----------

#[test]
fn http_translator_injects_brief_into_every_prompt() {
    let (url, captured, handle) = spawn_capturing_llm_server(1, translation_reply);
    let cfg = http_cfg(url);
    let translator = HttpTranslator::new().expect("translator init");
    let input = cues(2);

    let out = translator
        .translate_batch_with_brief(&cfg, &input, Some(BRIEF_FIXTURE))
        .expect("translate under brief");
    let _ = handle.join();

    assert_eq!(out.len(), 2);
    assert_eq!(out[0].text, "VI: English line 1");
    let requests = captured.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let prompt = request_user_content(&requests[0]);
    assert!(
        prompt.contains(BRIEF_FIXTURE),
        "translator prompt must carry the brief verbatim, got: {}",
        prompt
    );
    assert!(prompt.contains("Translate the following"));
}

#[test]
fn http_translator_without_brief_sends_no_brief_block() {
    let (url, captured, handle) = spawn_capturing_llm_server(1, translation_reply);
    let cfg = http_cfg(url);
    let translator = HttpTranslator::new().expect("translator init");
    let input = cues(1);

    let out = translator
        .translate_batch(&cfg, &input)
        .expect("translate without brief");
    let _ = handle.join();

    assert_eq!(out[0].text, "VI: English line 1");
    let requests = captured.lock().unwrap();
    let prompt = request_user_content(&requests[0]);
    assert!(
        !prompt.contains("TRANSLATION BRIEF"),
        "no brief block may appear when no brief was given, got: {}",
        prompt
    );
    assert!(prompt.contains("Translate the following"));
}

#[test]
fn http_translator_generate_brief_uses_title_and_opening_cues() {
    let (url, captured, handle) =
        spawn_capturing_llm_server(1, |_raw| format!("  {}\n", BRIEF_FIXTURE));
    let cfg = http_cfg(url);
    let translator = HttpTranslator::new().expect("translator init");
    let opening = cues(3);

    let brief = translator
        .generate_brief(&cfg, "Docker Deep Dive", &opening)
        .expect("brief generation");
    let _ = handle.join();

    assert_eq!(brief, BRIEF_FIXTURE);
    let requests = captured.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let prompt = request_user_content(&requests[0]);
    assert!(prompt.contains("Docker Deep Dive"), "prompt gets title: {}", prompt);
    assert!(prompt.contains("English line 2"), "prompt gets opening cues: {}", prompt);
    assert!(
        prompt.to_lowercase().contains("never drop"),
        "brief prompt must ask for a never-drop list: {}",
        prompt
    );
    assert!(
        prompt.to_lowercase().contains("terminology"),
        "brief prompt must ask for a terminology table: {}",
        prompt
    );
}

// ---------- recording fake translator ----------

struct RecordingTranslator {
    brief_result: Result<String, String>,
    brief_calls: Mutex<Vec<(String, usize)>>,
    briefs_seen: Mutex<Vec<Option<String>>>,
}

impl RecordingTranslator {
    fn ok() -> Self {
        Self {
            brief_result: Ok("BRIEF-TEXT".to_string()),
            brief_calls: Mutex::new(Vec::new()),
            briefs_seen: Mutex::new(Vec::new()),
        }
    }

    fn failing_brief() -> Self {
        Self {
            brief_result: Err("brief endpoint down".to_string()),
            brief_calls: Mutex::new(Vec::new()),
            briefs_seen: Mutex::new(Vec::new()),
        }
    }

    fn do_translate(
        &self,
        cues: &[SrtEntry],
        brief: Option<&str>,
    ) -> Result<Vec<SrtEntry>, String> {
        self.briefs_seen
            .lock()
            .unwrap()
            .push(brief.map(|s| s.to_string()));
        Ok(cues
            .iter()
            .map(|c| SrtEntry {
                text: format!("[VI] {}", c.text),
                ..c.clone()
            })
            .collect())
    }
}

impl Translator for RecordingTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        self.do_translate(cues, None)
    }

    fn translate_batch_with_brief(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
        brief: Option<&str>,
    ) -> Result<Vec<SrtEntry>, String> {
        self.do_translate(cues, brief)
    }

    fn generate_brief(
        &self,
        _cfg: &AppConfig,
        title: &str,
        opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        self.brief_calls
            .lock()
            .unwrap()
            .push((title.to_string(), opening_cues.len()));
        self.brief_result.clone()
    }
}

struct DummyTts;

impl TtsEngine for DummyTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        _text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        Ok(vec![1, 2, 3])
    }
}

struct DummyAudio;

impl AudioProcessor for DummyAudio {
    fn decode_pcm_s16le(&self, raw: &[u8], _atempo: Option<f32>) -> Result<Vec<i16>, String> {
        Ok(raw.iter().map(|b| *b as i16).collect())
    }
    fn encode_m4a(&self, _pcm: &[i16], out: &Path) -> Result<(), String> {
        fs::write(out, b"fake").map_err(|e| e.to_string())
    }
    fn probe_duration_ms(&self, _video: Option<&Path>, fallback: u64) -> u64 {
        fallback
    }
}

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(1);

struct TempLesson {
    root: PathBuf,
    lesson: LessonItem,
}

impl TempLesson {
    fn new(name: &str, cue_count: usize) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "video_dubber_brief_{}_{}_{}",
            name,
            std::process::id(),
            id
        ));
        let input_dir = root.join("input");
        fs::create_dir_all(&input_dir).unwrap();
        let srt_path = input_dir.join(format!("{}.srt", name));
        let mut content = String::new();
        for c in cues(cue_count) {
            content.push_str(&format!(
                "{}\n00:{:02}:{:02},000 --> 00:{:02}:{:02},500\n{}\n\n",
                c.index,
                c.start_ms / 60_000,
                (c.start_ms / 1000) % 60,
                c.end_ms / 60_000,
                (c.end_ms / 1000) % 60,
                c.text
            ));
        }
        fs::write(&srt_path, content).unwrap();
        let lesson = LessonItem {
            rel_title: name.to_string(),
            srt_path,
            video_path: None,
            out_srt_path: root.join("output").join(format!("{}.vi.srt", name)),
            out_audio_path: root.join("output").join(format!("{}.vi.m4a", name)),
            has_source_srt: true,
            has_srt_vi: false,
            has_audio_vi: false,
            last_error: None,
        };
        Self { root, lesson }
    }
}

impl Drop for TempLesson {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn engine_cfg() -> AppConfig {
    AppConfig {
        ninerouter_url: "http://127.0.0.1:0".to_string(),
        ninerouter_key: "test-key".to_string(),
        chat_model: "fake-chat".to_string(),
        tts_model: "google-tts/vi".to_string(),
        ..AppConfig::default()
    }
}

#[test]
fn engine_generates_one_brief_and_translates_every_batch_under_it() {
    let tmp = TempLesson::new("deep-dive", 65);
    let translator = RecordingTranslator::ok();
    let tts = DummyTts;
    let audio = DummyAudio;
    let engine = DubEngine::new(&translator, &tts, &audio);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut log = |_msg: &str| {};

    let result = engine.process_lesson(&engine_cfg(), &tmp.lesson, true, &cancel, &mut log);

    assert_eq!(result.status, "translated", "error: {:?}", result.error);
    assert_eq!(result.translated_cues, 65);
    let brief_calls = translator.brief_calls.lock().unwrap();
    assert_eq!(brief_calls.len(), 1, "exactly one brief per Lesson");
    assert_eq!(brief_calls[0].0, "deep-dive");
    assert_eq!(brief_calls[0].1, 60, "brief reads the large opening run");
    drop(brief_calls);
    let seen = translator.briefs_seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "65 cues in batches of 30");
    assert!(
        seen.iter().all(|b| b.as_deref() == Some("BRIEF-TEXT")),
        "every batch translated under the same brief: {:?}",
        seen
    );
}

#[test]
fn engine_falls_back_silently_when_brief_generation_fails() {
    let tmp = TempLesson::new("fallback-lesson", 5);
    let translator = RecordingTranslator::failing_brief();
    let tts = DummyTts;
    let audio = DummyAudio;
    let engine = DubEngine::new(&translator, &tts, &audio);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut log = |_msg: &str| {};

    let result = engine.process_lesson(&engine_cfg(), &tmp.lesson, true, &cancel, &mut log);

    assert_eq!(result.status, "translated", "error: {:?}", result.error);
    assert_eq!(result.translated_cues, 5);
    let seen = translator.briefs_seen.lock().unwrap();
    assert!(
        seen.iter().all(|b| b.is_none()),
        "failed brief means batches run brief-less: {:?}",
        seen
    );
}

// ---------- companion server path ----------

fn companion_cfg() -> AppConfig {
    let mut cfg = engine_cfg();
    cfg.tts_model = "edge-tts/vi-VN-NamMinhNeural".to_string();
    cfg
}

fn dub_batch_body(title: Option<&str>, cue_count: usize) -> Value {
    let cue_json: Vec<Value> = (1..=cue_count)
        .map(|i| {
            serde_json::json!({
                "id": i.to_string(),
                "start_ms": (i - 1) * 3000,
                "end_ms": (i - 1) * 3000 + 2000,
                "text": format!("English line {}", i)
            })
        })
        .collect();
    let mut body = serde_json::json!({
        "video_id": "vid-brief-1",
        "target_lang": "vi",
        "synthesize": false,
        "cues": cue_json
    });
    if let Some(t) = title {
        body["title"] = Value::String(t.to_string());
    }
    body
}

#[test]
fn companion_generates_one_brief_and_translates_every_chunk_under_it() {
    let translator = Arc::new(RecordingTranslator::ok());
    let tts = Arc::new(DummyTts);
    let server = CompanionServer::bind(
        "127.0.0.1:0",
        companion_cfg(),
        translator.clone(),
        tts,
    )
    .expect("server bind");

    let resp = Client::new()
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .json(&dub_batch_body(Some("Docker Deep Dive"), 35))
        .send()
        .expect("dub-batch request");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("json response");
    assert_eq!(body["cues"].as_array().map(|a| a.len()), Some(35));
    assert_eq!(body["cues"][0]["translated_text"], "[VI] English line 1");

    let brief_calls = translator.brief_calls.lock().unwrap();
    assert_eq!(brief_calls.len(), 1, "exactly one brief per dub request");
    assert_eq!(brief_calls[0].0, "Docker Deep Dive");
    drop(brief_calls);
    let seen = translator.briefs_seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "35 cues in chunks of 30");
    assert!(
        seen.iter().all(|b| b.as_deref() == Some("BRIEF-TEXT")),
        "every chunk translated under the same brief: {:?}",
        seen
    );
    drop(seen);
    server.shutdown();
}

#[test]
fn companion_falls_back_silently_when_brief_generation_fails() {
    let translator = Arc::new(RecordingTranslator::failing_brief());
    let tts = Arc::new(DummyTts);
    let server = CompanionServer::bind(
        "127.0.0.1:0",
        companion_cfg(),
        translator.clone(),
        tts,
    )
    .expect("server bind");

    // No title field: existing clients must keep working.
    let resp = Client::new()
        .post(format!("http://{}/api/dub-batch", server.addr()))
        .json(&dub_batch_body(None, 3))
        .send()
        .expect("dub-batch request");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().expect("json response");
    assert_eq!(body["cues"][0]["translated_text"], "[VI] English line 1");

    let seen = translator.briefs_seen.lock().unwrap();
    assert!(
        seen.iter().all(|b| b.is_none()),
        "failed brief means chunks run brief-less: {:?}",
        seen
    );
    drop(seen);
    server.shutdown();
}
