use crate::adapters::{HybridTranscriber, YtDlpDownloader};
use crate::engine::{sanitize_tts_text, synthesize_tts_with_fallback, translate_batch_with_retry};
use crate::seams::{
    AppConfig, MediaAudioDownloader, NoopTranscriber, Transcriber, Translator, TtsEngine,
    TtsProviderMode,
};
use crate::srt::{SubtitleStyle, SrtEntry};
use crate::store::SettingsStore;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use crate::seams::DEFAULT_COMPANION_PORT;

fn companion_log_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("video-dubber").join("companion.log")
}

fn log_companion_event(level: &str, endpoint: &str, status: u16, duration_ms: u128, detail: &str) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!(
        "[{}] [{}] endpoint={} status={} duration_ms={} detail={}",
        ts, level, endpoint, status, duration_ms, detail
    );
    eprintln!("{}", line);
    let path = companion_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{}", line);
    }
}

fn deserialize_id_as_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    match val {
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        _ => Err(serde::de::Error::custom("id must be a string or number")),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DubBatchCueInput {
    #[serde(deserialize_with = "deserialize_id_as_string")]
    pub id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    #[serde(default)]
    pub translated_text: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DubBatchRequest {
    pub video_id: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default = "default_target_lang")]
    pub target_lang: String,
    pub cues: Vec<DubBatchCueInput>,
    #[serde(default)]
    pub synthesize: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CancelRequest {
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub video_id: Option<String>,
}

fn default_target_lang() -> String {
    "vi".to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct DubBatchCueResult {
    pub id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub source_text: String,
    pub translated_text: String,
    pub audio_base64: Option<String>,
    pub audio_mime: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DubBatchResponse {
    pub video_id: String,
    pub target_lang: String,
    pub active_tts_model: String,
    pub cancelled: bool,
    pub cues: Vec<DubBatchCueResult>,
}

/// Upper bound on cues accepted per dub-batch request.
pub const MAX_DUB_BATCH_CUES: usize = 200;
/// Upper bound on the serialized dub-batch response, including base64 audio.
pub const MAX_DUB_BATCH_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct TranscribeUrlRequest {
    pub url: String,
    pub video_id: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscribeCueOutput {
    pub id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranscribeUrlResponse {
    pub video_id: String,
    pub language: Option<String>,
    pub cancelled: bool,
    pub cues: Vec<TranscribeCueOutput>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompanionCapabilities {
    pub translate: bool,
    pub tts: bool,
    pub yt_dlp_available: bool,
    pub transcriber_available: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub chat_model: String,
    pub tts_model: String,
    pub tts_mode: String,
    pub capabilities: CompanionCapabilities,
}

struct ServerState {
    cfg: AppConfig,
    translator: Arc<dyn Translator + Send + Sync>,
    tts: Arc<dyn TtsEngine + Send + Sync>,
    downloader: Arc<dyn MediaAudioDownloader + Send + Sync>,
    transcriber: Arc<dyn Transcriber + Send + Sync>,
    yt_dlp_available: bool,
    transcriber_available: bool,
    shutdown: Arc<AtomicBool>,
    active_requests: Mutex<HashMap<String, Vec<Arc<AtomicBool>>>>,
    style_db_path: PathBuf,
}

pub struct CompanionServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl CompanionServer {
    pub fn bind(
        bind_addr: &str,
        cfg: AppConfig,
        translator: Arc<dyn Translator + Send + Sync>,
        tts: Arc<dyn TtsEngine + Send + Sync>,
    ) -> Result<Self, String> {
        let downloader: Arc<dyn MediaAudioDownloader + Send + Sync> = Arc::new(YtDlpDownloader);
        let transcriber: Arc<dyn Transcriber + Send + Sync> = match HybridTranscriber::new() {
            Ok(t) => Arc::new(t),
            Err(_) => Arc::new(NoopTranscriber),
        };
        Self::bind_with_deps(bind_addr, cfg, translator, tts, downloader, transcriber)
    }

    pub fn bind_with_deps(
        bind_addr: &str,
        cfg: AppConfig,
        translator: Arc<dyn Translator + Send + Sync>,
        tts: Arc<dyn TtsEngine + Send + Sync>,
        downloader: Arc<dyn MediaAudioDownloader + Send + Sync>,
        transcriber: Arc<dyn Transcriber + Send + Sync>,
    ) -> Result<Self, String> {
        Self::bind_with_deps_and_db(
            bind_addr,
            cfg,
            translator,
            tts,
            downloader,
            transcriber,
            crate::store::default_db_path(),
        )
    }

    pub fn bind_with_deps_and_db(
        bind_addr: &str,
        cfg: AppConfig,
        translator: Arc<dyn Translator + Send + Sync>,
        tts: Arc<dyn TtsEngine + Send + Sync>,
        downloader: Arc<dyn MediaAudioDownloader + Send + Sync>,
        transcriber: Arc<dyn Transcriber + Send + Sync>,
        style_db_path: PathBuf,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind(bind_addr)
            .map_err(|e| format!("Failed to bind Companion Server on {}: {}", bind_addr, e))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed to configure nonblocking listener: {}", e))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("Failed to read local_addr: {}", e))?;

        let yt_dlp_available = downloader.is_available();
        let transcriber_available = transcriber.is_available(&cfg);
        let shutdown = Arc::new(AtomicBool::new(false));
        let state = Arc::new(ServerState {
            cfg,
            translator,
            tts,
            downloader,
            transcriber,
            yt_dlp_available,
            transcriber_available,
            shutdown: shutdown.clone(),
            active_requests: Mutex::new(HashMap::new()),
            style_db_path,
        });

        let accept_thread = std::thread::spawn(move || {
            while !state.shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let st = state.clone();
                        std::thread::spawn(move || handle_connection(stream, st));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            addr,
            shutdown,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CompanionServer {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn tts_mode_label(model: &str) -> &'static str {
    match AppConfig::tts_mode(model) {
        TtsProviderMode::EdgeTts => "edge-tts",
        TtsProviderMode::VieNeuTts => "vieneu-tts",
        TtsProviderMode::OpenAiCompatible => "openai-compatible",
    }
}

/// Reads at most `max` bytes of one line. Unlike `BufRead::read_line`, an
/// unterminated line cannot allocate or read past the remaining header budget.
fn read_line_bounded(
    reader: &mut impl BufRead,
    line: &mut String,
    max: usize,
) -> std::io::Result<usize> {
    reader.take(max as u64).read_line(line)
}

fn reject_oversized_headers(stream: &mut TcpStream) {
    write_json_response(
        stream,
        431,
        "Request Header Fields Too Large",
        r#"{"error":"Request headers too large"}"#,
    );
    // Send FIN before draining so the client can read the 431 as soon as it
    // arrives; a later close with unread request bytes must not RST it away.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let mut discard = [0u8; 8192];
    loop {
        match stream.read(&mut discard) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn handle_connection(mut stream: TcpStream, state: Arc<ServerState>) {
    const MAX_HEADER_BYTES: usize = 64 * 1024;
    const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));

    let mut reader = match stream.try_clone() {
        Ok(cloned) => BufReader::new(cloned),
        Err(_) => return,
    };

    let mut request_line = String::new();
    let mut header_bytes = match read_line_bounded(&mut reader, &mut request_line, MAX_HEADER_BYTES)
    {
        Ok(n) => n,
        Err(_) => return,
    };
    if header_bytes == 0 {
        return;
    }
    if !request_line.ends_with('\n') {
        reject_oversized_headers(&mut stream);
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");
    let path = raw_target.split('?').next().unwrap_or(raw_target);

    let mut content_length: usize = 0;
    loop {
        let remaining = MAX_HEADER_BYTES.saturating_sub(header_bytes);
        if remaining == 0 {
            reject_oversized_headers(&mut stream);
            return;
        }
        let mut line = String::new();
        let n = match read_line_bounded(&mut reader, &mut line, remaining) {
            Ok(n) => n,
            Err(_) => return,
        };
        if n == 0 {
            break;
        }
        header_bytes += n;
        if !line.ends_with('\n') {
            reject_oversized_headers(&mut stream);
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(len) = val.trim().parse::<usize>() {
                    content_length = len;
                }
            }
        }
    }

    let mut body_bytes = Vec::new();
    if content_length > 0 {
        if content_length > MAX_BODY_BYTES {
            // Drain in bounded chunks so the client receives the 413 instead of an RST.
            let mut discard = [0u8; 8192];
            let mut remaining = content_length;
            while remaining > 0 {
                let n = remaining.min(discard.len());
                if reader.read_exact(&mut discard[..n]).is_err() {
                    break;
                }
                remaining -= n;
            }
            write_json_response(
                &mut stream,
                413,
                "Payload Too Large",
                r#"{"error":"Request body too large"}"#,
            );
            return;
        }
        body_bytes = vec![0u8; content_length];
        if reader.read_exact(&mut body_bytes).is_err() {
            write_json_response(&mut stream, 400, "Bad Request", r#"{"error":"Incomplete request body"}"#);
            return;
        }
    }

    match (method, path) {
        ("OPTIONS", _) => write_empty_response(&mut stream, 204, "No Content"),
        ("GET", "/health") => {
            let resp = HealthResponse {
                status: "ok".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                chat_model: state.cfg.chat_model.clone(),
                tts_model: state.cfg.tts_model.clone(),
                tts_mode: tts_mode_label(&state.cfg.tts_model).to_string(),
                capabilities: CompanionCapabilities {
                    translate: true,
                    tts: true,
                    yt_dlp_available: state.yt_dlp_available,
                    transcriber_available: state.transcriber_available,
                },
            };
            let json = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
            write_json_response(&mut stream, 200, "OK", &json);
        }
        ("GET", "/api/style") => handle_get_style(&mut stream, &state),
        ("POST", "/api/style") => handle_post_style(&mut stream, &body_bytes, &state),
        ("POST", "/api/dub-batch") => handle_dub_batch(&mut stream, &body_bytes, &state),
        ("POST", "/api/transcribe-url") => handle_transcribe_url(&mut stream, &body_bytes, &state),
        ("POST", "/api/cancel") => handle_cancel(&mut stream, &body_bytes, &state),
        _ => write_json_response(&mut stream, 404, "Not Found", r#"{"error":"Not found"}"#),
    }
}

fn handle_get_style(stream: &mut TcpStream, state: &ServerState) {
    let style = SettingsStore::open(&state.style_db_path)
        .and_then(|store| store.load_style())
        .unwrap_or_default();
    let json = serde_json::to_string(&style).unwrap_or_else(|_| "{}".to_string());
    write_json_response(stream, 200, "OK", &json);
}

fn handle_post_style(stream: &mut TcpStream, body_bytes: &[u8], state: &ServerState) {
    let style = match serde_json::from_slice::<SubtitleStyle>(body_bytes) {
        Ok(s) => s.normalized(),
        Err(e) => {
            let err_json = serde_json::json!({ "error": format!("Invalid JSON: {}", e) }).to_string();
            write_json_response(stream, 400, "Bad Request", &err_json);
            return;
        }
    };
    let store = match SettingsStore::open(&state.style_db_path) {
        Ok(store) => store,
        Err(e) => {
            let err_json = serde_json::json!({ "error": e }).to_string();
            write_json_response(stream, 500, "Internal Server Error", &err_json);
            return;
        }
    };
    if let Err(e) = store.save_style(&style) {
        let err_json = serde_json::json!({ "error": e }).to_string();
        write_json_response(stream, 500, "Internal Server Error", &err_json);
        return;
    }
    let json = serde_json::to_string(&style).unwrap_or_else(|_| "{}".to_string());
    write_json_response(stream, 200, "OK", &json);
}

struct ActiveRequestGuard<'a> {
    state: &'a ServerState,
    key: String,
    flag: Arc<AtomicBool>,
}

impl Drop for ActiveRequestGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.active_requests.lock() {
            if let Some(flags) = map.get_mut(&self.key) {
                flags.retain(|existing| !Arc::ptr_eq(existing, &self.flag));
                if flags.is_empty() {
                    map.remove(&self.key);
                }
            }
        }
    }
}

fn handle_cancel(stream: &mut TcpStream, body_bytes: &[u8], state: &ServerState) {
    let req: CancelRequest = match serde_json::from_slice(body_bytes) {
        Ok(r) => r,
        Err(e) => {
            let err_json = serde_json::json!({ "error": format!("Invalid JSON: {}", e) }).to_string();
            write_json_response(stream, 400, "Bad Request", &err_json);
            return;
        }
    };

    let key = req
        .request_id
        .filter(|s| !s.is_empty())
        .or(req.video_id)
        .unwrap_or_default();
    if key.is_empty() {
        write_json_response(
            stream,
            400,
            "Bad Request",
            r#"{"error":"request_id or video_id is required"}"#,
        );
        return;
    }

    let cancelled = if let Ok(map) = state.active_requests.lock() {
        if let Some(flags) = map.get(&key) {
            for flag in flags {
                flag.store(true, Ordering::Relaxed);
            }
            !flags.is_empty()
        } else {
            false
        }
    } else {
        false
    };

    let json = serde_json::json!({ "cancelled": cancelled, "key": key }).to_string();
    write_json_response(stream, 200, "OK", &json);
}

struct WatcherGuard {
    done: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn spawn_disconnect_watcher(
    stream: &TcpStream,
    cancel_flag: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
) -> WatcherGuard {
    let watcher_done = Arc::new(AtomicBool::new(false));
    let Ok(peer_stream) = stream.try_clone() else {
        return WatcherGuard {
            done: watcher_done,
            handle: None,
        };
    };
    let _ = peer_stream.set_read_timeout(Some(Duration::from_millis(25)));
    let done_clone = watcher_done.clone();
    let handle = std::thread::spawn(move || {
        let mut buf = [0u8; 1];
        while !done_clone.load(Ordering::Relaxed) {
            if shutdown.load(Ordering::Relaxed) {
                cancel_flag.store(true, Ordering::Relaxed);
                break;
            }
            match peer_stream.peek(&mut buf) {
                Ok(0) => {
                    cancel_flag.store(true, Ordering::Relaxed);
                    break;
                }
                Ok(_) => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(_) => {
                    cancel_flag.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }
    });
    WatcherGuard {
        done: watcher_done,
        handle: Some(handle),
    }
}

fn handle_dub_batch(stream: &mut TcpStream, body_bytes: &[u8], state: &ServerState) {
    let started = Instant::now();
    let req: DubBatchRequest = match serde_json::from_slice(body_bytes) {
        Ok(r) => r,
        Err(e) => {
            log_companion_event("ERROR", "/api/dub-batch", 400, started.elapsed().as_millis(), &format!("invalid_json: {}", e));
            let err_json = serde_json::json!({ "error": format!("Invalid JSON: {}", e) }).to_string();
            write_json_response(stream, 400, "Bad Request", &err_json);
            return;
        }
    };

    if req.cues.is_empty() {
        log_companion_event("ERROR", "/api/dub-batch", 400, started.elapsed().as_millis(), "cues_empty");
        write_json_response(stream, 400, "Bad Request", r#"{"error":"cues must not be empty"}"#);
        return;
    }

    if req.cues.len() > MAX_DUB_BATCH_CUES {
        let detail = format!("too_many_cues: {} > {}", req.cues.len(), MAX_DUB_BATCH_CUES);
        log_companion_event("ERROR", "/api/dub-batch", 400, started.elapsed().as_millis(), &detail);
        let err_json = serde_json::json!({
            "error": format!(
                "too many cues: {} (max {}); split the transcript into smaller batches",
                req.cues.len(),
                MAX_DUB_BATCH_CUES
            )
        })
        .to_string();
        write_json_response(stream, 400, "Bad Request", &err_json);
        return;
    }

    let cancel_key = req
        .request_id
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| req.video_id.clone());
    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut map) = state.active_requests.lock() {
        map.entry(cancel_key.clone())
            .or_default()
            .push(cancel_flag.clone());
    }
    let _guard = ActiveRequestGuard {
        state,
        key: cancel_key,
        flag: cancel_flag.clone(),
    };

    let _watcher = spawn_disconnect_watcher(stream, cancel_flag.clone(), state.shutdown.clone());

    let mut translated_texts: Vec<Option<String>> = req
        .cues
        .iter()
        .map(|c| {
            c.translated_text
                .as_ref()
                .filter(|s| !s.trim().is_empty())
                .cloned()
        })
        .collect();

    let to_translate: Vec<(usize, SrtEntry)> = req
        .cues
        .iter()
        .enumerate()
        .filter(|(i, _)| translated_texts[*i].is_none())
        .map(|(i, c)| {
            (
                i,
                SrtEntry {
                    index: i + 1,
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                    text: c.text.clone(),
                },
            )
        })
        .collect();

    let mut cancelled = false;
    for chunk in to_translate.chunks(30) {
        if cancel_flag.load(Ordering::Relaxed) || state.shutdown.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let entries: Vec<SrtEntry> = chunk.iter().map(|(_, e)| e.clone()).collect();
        match translate_batch_with_retry(
            state.translator.as_ref(),
            &state.cfg,
            &entries,
            200,
            &cancel_flag,
        ) {
            Ok(out) => {
                for ((idx, _), tr) in chunk.iter().zip(out) {
                    translated_texts[*idx] = Some(tr.text);
                }
            }
            Err((status, err)) => {
                if status == "cancelled" {
                    log_companion_event("INFO", "/api/dub-batch", 200, started.elapsed().as_millis(), "cancelled=true");
                    let resp = DubBatchResponse {
                        video_id: req.video_id,
                        target_lang: req.target_lang,
                        active_tts_model: state.cfg.tts_model.clone(),
                        cancelled: true,
                        cues: Vec::new(),
                    };
                    let json = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
                    write_json_response(stream, 200, "OK", &json);
                    return;
                }
                log_companion_event("ERROR", "/api/dub-batch", 502, started.elapsed().as_millis(), &err);
                let err_json = serde_json::json!({ "error": err }).to_string();
                write_json_response(stream, 502, "Bad Gateway", &err_json);
                return;
            }
        }
    }

    let mut active_tts_model = state.cfg.tts_model.clone();
    let mut cues = Vec::with_capacity(translated_texts.len());
    if !cancelled {
        for (input, tr_text) in req.cues.into_iter().zip(translated_texts) {
            let tr_text = tr_text.unwrap_or_default();
            if cancel_flag.load(Ordering::Relaxed) || state.shutdown.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let mut audio_base64 = None;
            let mut audio_mime = None;
            let mut cue_error = None;

            if req.synthesize {
                let clean_text = sanitize_tts_text(&tr_text);
                if !clean_text.is_empty() {
                    match synthesize_tts_with_fallback(
                        state.tts.as_ref(),
                        &state.cfg,
                        &clean_text,
                        &mut active_tts_model,
                        200,
                        &cancel_flag,
                        &mut |_| {},
                    ) {
                        Ok(bytes) => {
                            audio_mime = Some(detect_audio_mime(&bytes).to_string());
                            audio_base64 = Some(encode_base64(&bytes));
                        }
                        Err(err) => {
                            if cancel_flag.load(Ordering::Relaxed) {
                                cancelled = true;
                                break;
                            }
                            cue_error = Some(err);
                        }
                    }
                }
            }

            cues.push(DubBatchCueResult {
                id: input.id,
                start_ms: input.start_ms,
                end_ms: input.end_ms,
                source_text: input.text,
                translated_text: tr_text,
                audio_base64,
                audio_mime,
                error: cue_error,
            });
        }
    }

    drop(_watcher);

    let cue_count = cues.len();
    let resp = DubBatchResponse {
        video_id: req.video_id,
        target_lang: req.target_lang,
        active_tts_model,
        cancelled,
        cues,
    };
    log_companion_event(
        "INFO",
        "/api/dub-batch",
        200,
        started.elapsed().as_millis(),
        &format!("cues={} cancelled={}", cue_count, cancelled),
    );
    let json = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
    if json.len() > MAX_DUB_BATCH_RESPONSE_BYTES {
        let detail = format!(
            "response_too_large: {} > {}",
            json.len(),
            MAX_DUB_BATCH_RESPONSE_BYTES
        );
        log_companion_event("ERROR", "/api/dub-batch", 400, started.elapsed().as_millis(), &detail);
        let err_json = serde_json::json!({
            "error": format!(
                "dub-batch response is {} bytes (max {}); reduce cue count or disable synthesize",
                json.len(),
                MAX_DUB_BATCH_RESPONSE_BYTES
            )
        })
        .to_string();
        write_json_response(stream, 400, "Bad Request", &err_json);
        return;
    }
    write_json_response(stream, 200, "OK", &json);
}

fn write_transcribe_cancelled(
    stream: &mut TcpStream,
    video_id: String,
    language: Option<String>,
) {
    let resp = TranscribeUrlResponse {
        video_id,
        language,
        cancelled: true,
        cues: Vec::new(),
    };
    let json = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
    write_json_response(stream, 200, "OK", &json);
}

fn is_valid_youtube_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    host == "youtube.com"
        || (host.ends_with(".youtube.com") && !host.starts_with('.'))
        || host == "youtu.be"
}

fn handle_transcribe_url(stream: &mut TcpStream, body_bytes: &[u8], state: &ServerState) {
    let started = Instant::now();
    let req: TranscribeUrlRequest = match serde_json::from_slice(body_bytes) {
        Ok(r) => r,
        Err(e) => {
            log_companion_event("ERROR", "/api/transcribe-url", 400, started.elapsed().as_millis(), &format!("invalid_json: {}", e));
            let err_json = serde_json::json!({ "error": format!("Invalid JSON: {}", e) }).to_string();
            write_json_response(stream, 400, "Bad Request", &err_json);
            return;
        }
    };

    if req.url.trim().is_empty() || req.video_id.trim().is_empty() {
        log_companion_event("ERROR", "/api/transcribe-url", 400, started.elapsed().as_millis(), "empty_url_or_video_id");
        write_json_response(
            stream,
            400,
            "Bad Request",
            r#"{"error":"url and video_id must not be empty"}"#,
        );
        return;
    }

    if !is_valid_youtube_url(&req.url) {
        log_companion_event("ERROR", "/api/transcribe-url", 400, started.elapsed().as_millis(), "invalid_youtube_url");
        write_json_response(
            stream,
            400,
            "Bad Request",
            r#"{"error":"url must be a valid http(s) YouTube URL"}"#,
        );
        return;
    }

    if !state.downloader.is_available() {
        log_companion_event("ERROR", "/api/transcribe-url", 503, started.elapsed().as_millis(), "yt_dlp_unavailable");
        write_json_response(
            stream,
            503,
            "Service Unavailable",
            r#"{"error":"yt-dlp is not available. Install yt-dlp and ensure it is in PATH to transcribe videos without captions."}"#,
        );
        return;
    }

    if !state.transcriber.is_available(&state.cfg) {
        log_companion_event("ERROR", "/api/transcribe-url", 503, started.elapsed().as_millis(), "transcriber_unavailable");
        write_json_response(
            stream,
            503,
            "Service Unavailable",
            r#"{"error":"No transcriber is available. Install Local Whisper or configure an STT API endpoint and key in Settings."}"#,
        );
        return;
    }

    let cancel_key = req
        .request_id
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| req.video_id.clone());
    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut map) = state.active_requests.lock() {
        map.entry(cancel_key.clone())
            .or_default()
            .push(cancel_flag.clone());
    }
    let _guard = ActiveRequestGuard {
        state,
        key: cancel_key,
        flag: cancel_flag.clone(),
    };

    let _watcher = spawn_disconnect_watcher(stream, cancel_flag.clone(), state.shutdown.clone());

    static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let work_dir = std::env::temp_dir().join(format!(
        "video_dubber_transcribe_url_{}_{}",
        std::process::id(),
        seq
    ));
    if let Err(e) = fs::create_dir_all(&work_dir) {
        log_companion_event("ERROR", "/api/transcribe-url", 500, started.elapsed().as_millis(), &format!("temp_dir_failed: {}", e));
        let err_json = serde_json::json!({ "error": format!("Failed to create temp dir: {}", e) }).to_string();
        write_json_response(stream, 500, "Internal Server Error", &err_json);
        return;
    }
    struct TempDirCleanup(PathBuf);
    impl Drop for TempDirCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = TempDirCleanup(work_dir.clone());

    if let Some(srt_path) =
        state
            .downloader
            .download_subtitles(req.url.trim(), &work_dir, &cancel_flag)
    {
        if cancel_flag.load(Ordering::Relaxed) || state.shutdown.load(Ordering::Relaxed) {
            log_companion_event("INFO", "/api/transcribe-url", 200, started.elapsed().as_millis(), "subtitle_fast_path cancelled=true");
            write_transcribe_cancelled(stream, req.video_id, req.language);
            return;
        }
        if let Ok(entries) = crate::srt::parse_srt_file(&srt_path) {
            if !entries.is_empty() {
                let cue_count = entries.len();
                let cues: Vec<TranscribeCueOutput> = entries
                    .into_iter()
                    .enumerate()
                    .map(|(i, e)| TranscribeCueOutput {
                        id: format!("sub-{}", i + 1),
                        start_ms: e.start_ms,
                        end_ms: e.end_ms,
                        text: e.text,
                    })
                    .collect();
                let resp = TranscribeUrlResponse {
                    video_id: req.video_id.clone(),
                    language: req.language.clone(),
                    cues,
                    cancelled: false,
                };
                if let Ok(json) = serde_json::to_string(&resp) {
                    log_companion_event(
                        "INFO",
                        "/api/transcribe-url",
                        200,
                        started.elapsed().as_millis(),
                        &format!("subtitle_fast_path cues={}", cue_count),
                    );
                    write_json_response(stream, 200, "OK", &json);
                    return;
                }
            }
        }
    }

    let audio_path = match state
        .downloader
        .download_audio(req.url.trim(), &work_dir, &cancel_flag)
    {
        Ok(p) => p,
        Err(err) => {
            if cancel_flag.load(Ordering::Relaxed) || state.shutdown.load(Ordering::Relaxed) {
                log_companion_event("INFO", "/api/transcribe-url", 200, started.elapsed().as_millis(), "audio_whisper_fallback cancelled=true");
                write_transcribe_cancelled(stream, req.video_id, req.language);
                return;
            }
            log_companion_event("ERROR", "/api/transcribe-url", 502, started.elapsed().as_millis(), &format!("audio_whisper_fallback download_audio_error: {}", err));
            let err_json = serde_json::json!({ "error": err }).to_string();
            write_json_response(stream, 502, "Bad Gateway", &err_json);
            return;
        }
    };

    if cancel_flag.load(Ordering::Relaxed) || state.shutdown.load(Ordering::Relaxed) {
        write_transcribe_cancelled(stream, req.video_id, req.language);
        return;
    }

    let entries = match state
        .transcriber
        .transcribe(&state.cfg, &audio_path, &cancel_flag)
    {
        Ok(e) => e,
        Err(err) => {
            if cancel_flag.load(Ordering::Relaxed) || state.shutdown.load(Ordering::Relaxed) {
                log_companion_event("INFO", "/api/transcribe-url", 200, started.elapsed().as_millis(), "audio_whisper_fallback cancelled=true");
                write_transcribe_cancelled(stream, req.video_id, req.language);
                return;
            }
            log_companion_event("ERROR", "/api/transcribe-url", 502, started.elapsed().as_millis(), &format!("audio_whisper_fallback transcribe_error: {}", err));
            let err_json = serde_json::json!({ "error": err }).to_string();
            write_json_response(stream, 502, "Bad Gateway", &err_json);
            return;
        }
    };

    drop(_watcher);

    if cancel_flag.load(Ordering::Relaxed) || state.shutdown.load(Ordering::Relaxed) {
        write_transcribe_cancelled(stream, req.video_id, req.language);
        return;
    }

    let cues: Vec<TranscribeCueOutput> = entries
        .into_iter()
        .enumerate()
        .map(|(i, e)| TranscribeCueOutput {
            id: if e.index > 0 {
                e.index.to_string()
            } else {
                (i + 1).to_string()
            },
            start_ms: e.start_ms,
            end_ms: e.end_ms,
            text: e.text,
        })
        .collect();

    let cue_count = cues.len();
    let resp = TranscribeUrlResponse {
        video_id: req.video_id,
        language: req.language,
        cancelled: false,
        cues,
    };
    log_companion_event(
        "INFO",
        "/api/transcribe-url",
        200,
        started.elapsed().as_millis(),
        &format!("audio_whisper_fallback cues={}", cue_count),
    );
    let json = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
    write_json_response(stream, 200, "OK", &json);
}

fn detect_audio_mime(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        "audio/wav"
    } else if bytes.len() >= 4 && &bytes[0..4] == b"OggS" {
        "audio/ogg"
    } else {
        "audio/mpeg"
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

// Accepted risk (spec): loopback-only + CORS `*` lets any local web page reach the companion API; kept open for dev convenience, no auth by decision.
const CORS_HEADERS: &str = "\
Access-Control-Allow-Origin: *\r\n\
Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
Access-Control-Max-Age: 86400\r\n";

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: Option<&str>,
    body: &[u8],
) {
    let ct_header = content_type
        .map(|ct| format!("Content-Type: {}\r\n", ct))
        .unwrap_or_default();
    let header = format!(
        "HTTP/1.1 {} {}\r\n{}{}Content-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        reason,
        ct_header,
        CORS_HEADERS,
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    if !body.is_empty() {
        let _ = stream.write_all(body);
    }
    let _ = stream.flush();
}

fn write_empty_response(stream: &mut TcpStream, status: u16, reason: &str) {
    write_http_response(stream, status, reason, None, &[]);
}

fn write_json_response(stream: &mut TcpStream, status: u16, reason: &str, json_body: &str) {
    write_http_response(
        stream,
        status,
        reason,
        Some("application/json; charset=utf-8"),
        json_body.as_bytes(),
    );
}
