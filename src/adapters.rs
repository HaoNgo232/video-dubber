use crate::seams::{
    endpoint_is_local, AppConfig, AudioProcessor, EnvCheckReport, HttpError, LessonItem,
    MediaAudioDownloader, PcmSink, Transcriber, Translator, TtsEngine, TtsProviderMode,
};
use crate::srt::{is_valid_audio_artifact, is_valid_srt_artifact, parse_srt_str, SrtEntry};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::Message;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
}
use walkdir::WalkDir;

#[derive(Debug, Serialize, Deserialize)]
struct BatchLine {
    id: usize,
    text: String,
}

fn strip_code_fences(s: &str) -> &str {
    let s = s.trim();
    let s = s
        .strip_prefix("```json")
        .or_else(|| s.strip_prefix("```"))
        .unwrap_or(s);
    let s = s.strip_suffix("```").unwrap_or(s);
    s.trim()
}

pub struct HttpTranslator {
    pub client: Client,
}

impl HttpTranslator {
    pub fn new() -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }
}

impl Translator for HttpTranslator {
    fn translate_batch(&self, cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        let url = format!(
            "{}/v1/chat/completions",
            cfg.ninerouter_url.trim_end_matches('/')
        );
        let batch_input: Vec<BatchLine> = cues
            .iter()
            .enumerate()
            .map(|(i, e)| BatchLine {
                id: i + 1,
                text: e.text.clone(),
            })
            .collect();

        let prompt = format!(
            "Translate the following video subtitle lines into natural, concise Vietnamese suitable for voiceover dubbing (keep domain-specific and technical terms clear and natural). Return ONLY a valid JSON array of objects with keys \"id\" and \"text\", matching the exact count ({}) and order.\n\n{}",
            cues.len(),
            serde_json::to_string(&batch_input).unwrap()
        );

        let send_chat = |disable_reasoning: bool| -> Result<reqwest::blocking::Response, String> {
            let mut body = json!({
                "model": cfg.chat_model,
                "messages": [
                    {"role": "system", "content": "You are a professional Vietnamese subtitle translator. Output valid JSON array only."},
                    {"role": "user", "content": prompt}
                ],
                "temperature": 0.2,
                "stream": false
            });
            if disable_reasoning {
                body["reasoning_effort"] = json!("none");
            }
            let mut req = self.client.post(&url).json(&body);
            if !cfg.ninerouter_key.trim().is_empty() {
                req = req.bearer_auth(cfg.ninerouter_key.trim());
            }
            req.send()
                .map_err(|e| format!("LLM chat request failed: {}", e))
        };

        let mut resp = send_chat(true)?;
        if resp.status().as_u16() == 400 {
            // Some models/providers reject reasoning_effort="none" (e.g. thinkingCanDisable=false)
            let err_txt = resp.text().unwrap_or_default();
            let retry_resp = send_chat(false)?;
            if retry_resp.status().is_success() {
                resp = retry_resp;
            } else {
                let status = retry_resp.status();
                let retry_err = retry_resp.text().unwrap_or_default();
                return Err(format!(
                    "LLM chat HTTP {}: {} (initial 400: {})",
                    status, retry_err, err_txt
                ));
            }
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let err_txt = resp.text().unwrap_or_default();
            return Err(format!("LLM chat HTTP {}: {}", status, err_txt));
        }

        let resp_json: serde_json::Value = resp
            .json()
            .map_err(|e| format!("Invalid chat JSON response: {}", e))?;
        let content = resp_json["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| "Missing choices[0].message.content in chat response".to_string())?;

        let cleaned = strip_code_fences(content);
        let json_slice = match (cleaned.find('['), cleaned.rfind(']')) {
            (Some(start), Some(end)) if start < end => &cleaned[start..=end],
            _ => cleaned,
        };
        let parsed: Vec<BatchLine> = serde_json::from_str(json_slice).map_err(|e| {
            let mut end = cleaned.len().min(200);
            while !cleaned.is_char_boundary(end) {
                end -= 1;
            }
            format!(
                "Failed to parse translated JSON: {} | raw: {}",
                e,
                &cleaned[..end]
            )
        })?;

        let mut seen = vec![false; cues.len()];
        let mut out = cues.to_vec();
        for item in parsed {
            if item.id < 1 || item.id > cues.len() {
                return Err(format!(
                    "Out-of-range cue id {} in translation response (expected 1..={})",
                    item.id,
                    cues.len()
                ));
            }
            if seen[item.id - 1] {
                return Err(format!(
                    "Duplicate cue id {} in translation response",
                    item.id
                ));
            }
            seen[item.id - 1] = true;
            out[item.id - 1].text = item.text;
        }
        if let Some(missing_idx) = seen.iter().position(|&s| !s) {
            return Err(format!(
                "Missing cue id {} in translation response",
                missing_idx + 1
            ));
        }
        Ok(out)
    }
}

const EDGE_TTS_TRUSTED_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const EDGE_TTS_SEC_MS_GEC_VERSION: &str = "1-130.0.2849.68";

fn generate_sec_ms_gec() -> String {
    const WIN_EPOCH: u64 = 11_644_473_600;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut ticks = now_secs + WIN_EPOCH;
    ticks -= ticks % 300;
    let ticks_100ns = (ticks as u128) * 10_000_000;
    let input = format!("{}{}", ticks_100ns, EDGE_TTS_TRUSTED_TOKEN);
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{:02X}", b);
    }
    hex
}

fn edge_iso_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    // Howard Hinnant's civil_from_days algorithm (days since 1970-01-01)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z",
        y, m, d, hour, min, sec
    )
}

fn xml_escape_edge(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn edge_xml_lang(voice: &str) -> String {
    let mut parts = voice.split('-');
    match (parts.next(), parts.next()) {
        (Some(lang), Some(region)) if !lang.is_empty() && !region.is_empty() => {
            format!("{}-{}", lang, region)
        }
        _ => "en-US".to_string(),
    }
}

pub struct HttpTtsEngine {
    pub client: Client,
}

impl HttpTtsEngine {
    pub fn new() -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }

    pub fn synthesize_edge_tts_ws(
        &self,
        ws_url: &str,
        voice: &str,
        text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        let mut req = ws_url.into_client_request().map_err(|e| HttpError {
            status_code: 0,
            message: format!("Edge TTS invalid WebSocket URL: {}", e),
        })?;
        let headers = req.headers_mut();
        headers.insert("Pragma", "no-cache".parse().unwrap());
        headers.insert("Cache-Control", "no-cache".parse().unwrap());
        headers.insert(
            "Origin",
            "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold"
                .parse()
                .unwrap(),
        );
        headers.insert(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0"
                .parse()
                .unwrap(),
        );
        headers.insert("Accept-Encoding", "gzip, deflate, br".parse().unwrap());
        headers.insert("Accept-Language", "en-US,en;q=0.9".parse().unwrap());
        let muid = uuid::Uuid::new_v4().simple().to_string().to_uppercase();
        if let Ok(cookie_val) = format!("muid={};", muid).parse() {
            headers.insert("Cookie", cookie_val);
        }

        let (mut socket, _) = tungstenite::connect(req).map_err(|e| HttpError {
            status_code: 0,
            message: format!("Edge TTS WebSocket connect failed: {}", e),
        })?;

        let timeout = Some(Duration::from_secs(30));
        match socket.get_mut() {
            MaybeTlsStream::Plain(s) => {
                let _ = s.set_read_timeout(timeout);
                let _ = s.set_write_timeout(timeout);
            }
            MaybeTlsStream::Rustls(s) => {
                let _ = s.get_mut().set_read_timeout(timeout);
                let _ = s.get_mut().set_write_timeout(timeout);
            }
            _ => {}
        }

        let ts = edge_iso_timestamp();
        let config_msg = format!(
            "X-Timestamp:{}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{{\"context\":{{\"synthesis\":{{\"audio\":{{\"metadataoptions\":{{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"}},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}}}}}",
            ts
        );
        socket
            .send(Message::Text(config_msg.into()))
            .map_err(|e| HttpError {
                status_code: 0,
                message: format!("Edge TTS send config failed: {}", e),
            })?;

        let req_id = uuid::Uuid::new_v4().simple().to_string();
        let lang = edge_xml_lang(voice);
        let escaped = xml_escape_edge(text);
        let ssml = format!(
            "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='{}'><voice name='{}'><prosody pitch='+0Hz' rate='+0%' volume='+0%'>{}</prosody></voice></speak>",
            lang, voice, escaped
        );
        let ssml_msg = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{}\r\nPath:ssml\r\n\r\n{}",
            req_id, ts, ssml
        );
        socket
            .send(Message::Text(ssml_msg.into()))
            .map_err(|e| HttpError {
                status_code: 0,
                message: format!("Edge TTS send SSML failed: {}", e),
            })?;

        let mut audio_bytes = Vec::new();
        loop {
            match socket.read() {
                Ok(Message::Text(txt)) => {
                    let header_part = txt.split("\r\n\r\n").next().unwrap_or("");
                    if header_part.contains("Path:turn.end") {
                        break;
                    }
                }
                Ok(Message::Binary(data)) => {
                    if data.len() >= 2 {
                        let header_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                        if data.len() >= 2 + header_len {
                            let header = &data[2..2 + header_len];
                            if header.windows(10).any(|w| w == b"Path:audio") {
                                audio_bytes.extend_from_slice(&data[2 + header_len..]);
                            }
                        }
                    }
                }
                Ok(Message::Ping(p)) => {
                    let _ = socket.send(Message::Pong(p));
                }
                Ok(Message::Close(_)) => break,
                Ok(_) => {}
                Err(e) => {
                    return Err(HttpError {
                        status_code: 0,
                        message: format!("Edge TTS WebSocket read failed: {}", e),
                    });
                }
            }
        }
        let _ = socket.close(None);

        if audio_bytes.is_empty() {
            return Err(HttpError {
                status_code: 0,
                message: "Edge TTS returned empty audio".to_string(),
            });
        }
        Ok(audio_bytes)
    }

    fn synthesize_edge_tts_direct(&self, voice: &str, text: &str) -> Result<Vec<u8>, HttpError> {
        let sec_ms_gec = generate_sec_ms_gec();
        let conn_id = uuid::Uuid::new_v4().simple().to_string();
        let ws_url = format!(
            "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken={}&Sec-MS-GEC={}&Sec-MS-GEC-Version={}&ConnectionId={}",
            EDGE_TTS_TRUSTED_TOKEN, sec_ms_gec, EDGE_TTS_SEC_MS_GEC_VERSION, conn_id
        );
        self.synthesize_edge_tts_ws(&ws_url, voice, text)
    }

    fn synthesize_openai_speech(
        &self,
        cfg: &AppConfig,
        model: &str,
        voice: &str,
        text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        let url = format!(
            "{}/v1/audio/speech",
            cfg.effective_tts_url().trim_end_matches('/')
        );
        let body = json!({
            "model": model,
            "voice": voice,
            "input": text
        });
        let mut req = self.client.post(&url).json(&body);
        let key = cfg.effective_tts_key();
        if !key.is_empty() {
            req = req.bearer_auth(key);
        }
        let resp = req.send().map_err(|e| HttpError {
            status_code: 0,
            message: format!("TTS API request failed: {}", e),
        })?;
        let status = resp.status();
        if !status.is_success() {
            let err_txt = resp.text().unwrap_or_default();
            return Err(HttpError {
                status_code: status.as_u16(),
                message: format!("TTS API HTTP {}: {}", status, err_txt),
            });
        }
        resp.bytes().map(|b| b.to_vec()).map_err(|e| HttpError {
            status_code: 0,
            message: format!("TTS API read bytes failed: {}", e),
        })
    }
}

impl TtsEngine for HttpTtsEngine {
    fn synthesize(&self, cfg: &AppConfig, model: &str, text: &str) -> Result<Vec<u8>, HttpError> {
        match AppConfig::tts_mode(model) {
            TtsProviderMode::VieNeuTts => {
                let voice = model.strip_prefix("vieneu:").unwrap_or("Hải Đăng");
                let body = json!({
                    "model": "vieneu-v3-turbo",
                    "input": text,
                    "voice": voice,
                    "response_format": "wav"
                });
                let vieneu_endpoint = format!(
                    "{}/v1/audio/speech",
                    cfg.vieneu_url.trim_end_matches('/')
                );
                let resp = self
                    .client
                    .post(&vieneu_endpoint)
                    .json(&body)
                    .send()
                    .map_err(|e| HttpError {
                        status_code: 0,
                        message: format!(
                            "VieNeu-TTS không phản hồi tại {} ({}). Hãy bật Docker VieNeu-TTS hoặc đổi sang Edge TTS trong Cài đặt.",
                            cfg.vieneu_url, e
                        ),
                    })?;
                let status = resp.status();
                if !status.is_success() {
                    return Err(HttpError {
                        status_code: status.as_u16(),
                        message: format!("VieNeu-TTS HTTP {}", status),
                    });
                }
                resp.bytes().map(|b| b.to_vec()).map_err(|e| HttpError {
                    status_code: 0,
                    message: format!("VieNeu-TTS read bytes failed: {}", e),
                })
            }
            TtsProviderMode::EdgeTts => {
                let voice = model
                    .strip_prefix("edge-tts/")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| {
                        let v = cfg.tts_voice.trim();
                        if v.is_empty() {
                            "vi-VN-NamMinhNeural"
                        } else {
                            v
                        }
                    });
                if !cfg.tts_api_url.trim().is_empty() {
                    return self.synthesize_openai_speech(cfg, model, voice, text);
                }
                match self.synthesize_edge_tts_direct(voice, text) {
                    Ok(bytes) => Ok(bytes),
                    Err(direct_err) => {
                        match self.synthesize_openai_speech(cfg, model, voice, text) {
                            Ok(bytes) => Ok(bytes),
                            Err(gw_err) => Err(HttpError {
                                status_code: if gw_err.status_code != 0 {
                                    gw_err.status_code
                                } else {
                                    direct_err.status_code
                                },
                                message: format!(
                                    "Edge TTS direct failed ({}); gateway fallback failed ({})",
                                    direct_err.message, gw_err.message
                                ),
                            }),
                        }
                    }
                }
            }
            TtsProviderMode::OpenAiCompatible => {
                let voice = cfg.effective_tts_voice();
                self.synthesize_openai_speech(cfg, model, voice, text)
            }
        }
    }
}

/// Spec deadline: FFmpeg / Whisper / yt-dlp children die after 30 minutes.
pub const MEDIA_CHILD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// PIDs of media children that are still running, so quitting can kill them.
static MEDIA_CHILDREN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

struct MediaChildGuard(u32);

impl MediaChildGuard {
    fn register(pid: u32) -> Self {
        MEDIA_CHILDREN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(pid);
        Self(pid)
    }
}

impl Drop for MediaChildGuard {
    fn drop(&mut self) {
        MEDIA_CHILDREN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|&pid| pid != self.0);
    }
}

#[doc(hidden)]
pub fn is_media_child_tracked(pid: u32) -> bool {
    MEDIA_CHILDREN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&pid)
}

#[doc(hidden)]
pub fn tracked_media_child_pids() -> Vec<u32> {
    MEDIA_CHILDREN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Kill every media child still running. Called on quit so no ffmpeg /
/// whisper / yt-dlp process outlives the app.
pub fn kill_media_children() {
    let pids: Vec<u32> = {
        let mut guard = MEDIA_CHILDREN.lock().unwrap_or_else(|e| e.into_inner());
        guard.drain(..).collect()
    };
    for pid in pids {
        kill_process_tree(pid);
    }
}

#[cfg(windows)]
fn kill_process_tree(pid: u32) {
    let mut cmd = Command::new("taskkill");
    apply_no_window(&mut cmd);
    let _ = cmd
        .arg("/PID")
        .arg(pid.to_string())
        .args(["/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn kill_process_tree(pid: u32) {
    let _ = Command::new("kill")
        .arg("-9")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn read_pipe(pipe: Option<impl Read>) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    if let Some(mut pipe) = pipe {
        pipe.read_to_end(&mut buf)?;
    }
    Ok(buf)
}

fn join_pipe(
    handle: std::thread::JoinHandle<std::io::Result<Vec<u8>>>,
    op_name: &str,
) -> Result<Vec<u8>, String> {
    match handle.join() {
        Ok(Ok(buf)) => Ok(buf),
        Ok(Err(e)) => Err(format!("Failed reading {} output: {}", op_name, e)),
        Err(_) => Err(format!("{} pipe reader panicked", op_name)),
    }
}

/// Wait for a spawned media child, killing it on deadline or cancel.
/// A hung child returns Err instead of blocking the worker forever.
pub fn output_media_child(
    mut child: Child,
    stdin_bytes: Option<&[u8]>,
    op_name: &str,
    deadline: Duration,
    cancel_flag: &AtomicBool,
) -> Result<Output, String> {
    let start = Instant::now();
    let _tracked = MediaChildGuard::register(child.id());
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    std::thread::scope(|s| {
        let writer = s.spawn(move || -> std::io::Result<()> {
            if let (Some(mut stdin), Some(bytes)) = (stdin, stdin_bytes) {
                stdin.write_all(bytes)?;
            }
            Ok(())
        });
        // Drain both pipes while the child runs. A full OS pipe buffer would
        // otherwise block the child and stall this loop until the deadline.
        // Detached from the scope so a killed child's lingering grandchildren
        // (still holding the pipe) cannot block the cancel/timeout return.
        let out_reader = std::thread::spawn(move || read_pipe(stdout));
        let err_reader = std::thread::spawn(move || read_pipe(stderr));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Failed waiting for {}: {}", op_name, e));
                }
            }
            if cancel_flag.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            if start.elapsed() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} timed out after {}s, child killed",
                    op_name,
                    deadline.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        let stdout = join_pipe(out_reader, op_name)?;
        let stderr = join_pipe(err_reader, op_name)?;
        match writer.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                return Err(format!("Failed to write stdin for {}: {}", op_name, e));
            }
            Err(_) => {
                return Err(format!("stdin writer thread panicked for {}", op_name));
            }
        }
        Ok(Output {
            status,
            stdout,
            stderr,
        })
    })
}

fn run_ffmpeg_with_stdin(
    child: std::process::Child,
    input: &[u8],
    op_name: &str,
    cancel_flag: &AtomicBool,
) -> Result<std::process::Output, String> {
    let output =
        output_media_child(child, Some(input), op_name, MEDIA_CHILD_TIMEOUT, cancel_flag)?;
    if !output.status.success() {
        return Err(format!(
            "{} failed: {}",
            op_name,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(output)
}

/// Streaming ffmpeg AAC sink. Holds the child process open so the timeline can be
/// piped in chunks instead of materialised as one full-length PCM buffer.
pub struct FfmpegM4aEncoder {
    child: Arc<Mutex<Option<Child>>>,
    stdin: Option<std::process::ChildStdin>,
    out_path: PathBuf,
    watchdog: Option<std::thread::JoinHandle<()>>,
    done: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
    finished: bool,
    _tracked: MediaChildGuard,
}

impl PcmSink for FfmpegM4aEncoder {
    fn write(&mut self, samples: &[i16]) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "ffmpeg encoder already finalized".to_string())?;
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        stdin
            .write_all(&bytes)
            .map_err(|e| format!("ffmpeg encoder write failed: {}", e))
    }

    fn finish(mut self: Box<Self>) -> Result<(), String> {
        self.stop_watchdog();
        drop(self.stdin.take());
        let child = self.child.lock().unwrap().take();
        let Some(child) = child else {
            self.finished = true;
            let _ = fs::remove_file(&self.out_path);
            return Err("ffmpeg encoder was killed before finishing".to_string());
        };
        let output = child
            .wait_with_output()
            .map_err(|e| format!("Failed waiting for ffmpeg m4a encode: {}", e))?;
        self.finished = true;
        let timed_out = self.timed_out.load(Ordering::Relaxed);
        if !output.status.success() || timed_out {
            let _ = fs::remove_file(&self.out_path);
            let detail = String::from_utf8_lossy(&output.stderr);
            return Err(if timed_out {
                format!(
                    "ffmpeg m4a encode timed out after {}s, child killed",
                    MEDIA_CHILD_TIMEOUT.as_secs()
                )
            } else {
                format!("ffmpeg m4a encode failed: {}", detail.trim())
            });
        }
        let non_empty = fs::metadata(&self.out_path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
        if !non_empty {
            let _ = fs::remove_file(&self.out_path);
            return Err("ffmpeg produced empty m4a output".to_string());
        }
        Ok(())
    }
}

impl FfmpegM4aEncoder {
    fn stop_watchdog(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if let Some(handle) = self.watchdog.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for FfmpegM4aEncoder {
    fn drop(&mut self) {
        self.stop_watchdog();
        if self.finished {
            return;
        }
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_file(&self.out_path);
    }
}

pub struct FfmpegAudioProcessor;

impl AudioProcessor for FfmpegAudioProcessor {
    fn decode_pcm_s16le(
        &self,
        raw_bytes: &[u8],
        atempo: Option<f32>,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<i16>, String> {
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        cmd.args(["-y", "-loglevel", "error", "-i", "pipe:0"]);
        if let Some(factor) = atempo {
            if factor > 1.02 {
                let mut filters = Vec::new();
                let mut rem = factor;
                while rem > 2.0 {
                    filters.push("atempo=2.0".to_string());
                    rem /= 2.0;
                }
                filters.push(format!("atempo={:.4}", rem));
                cmd.args(["-filter:a", &filters.join(",")]);
            }
        }
        cmd.args(["-f", "s16le", "-acodec", "pcm_s16le", "-ac", "1", "-ar", "48000", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg: {}", e))?;
        let output = run_ffmpeg_with_stdin(child, raw_bytes, "ffmpeg decode", cancel_flag)?;

        let mut samples = Vec::with_capacity(output.stdout.len() / 2);
        for &[b0, b1] in output.stdout.as_chunks::<2>().0 {
            samples.push(i16::from_le_bytes([b0, b1]));
        }
        Ok(samples)
    }

    fn open_m4a_encoder(&self, out_path: &Path) -> Result<Box<dyn PcmSink>, String> {
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        let mut child = cmd
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "s16le",
                "-acodec",
                "pcm_s16le",
                "-ac",
                "1",
                "-ar",
                "48000",
                "-i",
                "pipe:0",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-f",
                "mp4",
            ])
            .arg(out_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg encoder: {}", e))?;
        // Track the encoder so quitting can kill an in-flight m4a encode.
        let tracked = MediaChildGuard::register(child.id());

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to open ffmpeg encoder stdin".to_string())?;
        let child = Arc::new(Mutex::new(Some(child)));
        let done = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let watchdog = {
            let child = Arc::clone(&child);
            let done = Arc::clone(&done);
            let timed_out = Arc::clone(&timed_out);
            std::thread::spawn(move || {
                let start = Instant::now();
                loop {
                    if done.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                    if done.load(Ordering::Relaxed) {
                        return;
                    }
                    if start.elapsed() >= MEDIA_CHILD_TIMEOUT {
                        timed_out.store(true, Ordering::Relaxed);
                        if let Some(child) = child.lock().unwrap().as_mut() {
                            let _ = child.kill();
                        }
                        return;
                    }
                }
            })
        };

        Ok(Box::new(FfmpegM4aEncoder {
            child,
            stdin: Some(stdin),
            out_path: out_path.to_path_buf(),
            watchdog: Some(watchdog),
            done,
            timed_out,
            finished: false,
            _tracked: tracked,
        }))
    }

    fn probe_duration_ms(
        &self,
        video_path: Option<&Path>,
        fallback_ms: u64,
        cancel_flag: &AtomicBool,
    ) -> u64 {
        if cancel_flag.load(Ordering::Relaxed) {
            return fallback_ms;
        }
        if let Some(vp) = video_path {
            let mut cmd = Command::new("ffprobe");
            apply_no_window(&mut cmd);
            cmd.args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(vp)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
            if let Ok(child) = cmd.spawn() {
                if let Ok(out) = output_media_child(
                    child,
                    None,
                    "ffprobe",
                    Duration::from_secs(30),
                    cancel_flag,
                ) {
                    if out.status.success() {
                        if let Ok(s) = String::from_utf8(out.stdout) {
                            if let Ok(secs) = s.trim().parse::<f64>() {
                                return (secs * 1000.0) as u64;
                            }
                        }
                    }
                }
            }
        }
        fallback_ms
    }
}

fn leading_numeric_prefix(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy();
    let prefix = stem.split_whitespace().next()?;
    if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
        Some(format!("{} ", prefix))
    } else {
        None
    }
}

fn find_matching_video(srt_path: &Path) -> Option<PathBuf> {
    let parent = srt_path.parent()?;
    let stem = srt_path.file_stem()?.to_string_lossy().to_string();
    let exts = ["mp4", "mkv", "webm"];

    for ext in &exts {
        let candidate = parent.join(format!("{}.{}", stem, ext));
        if candidate.exists() {
            return Some(candidate);
        }
    }

    if let Some(prefix_space) = leading_numeric_prefix(srt_path) {
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                let p = entry.path();
                if is_video_ext(&p) {
                    if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                        if name.starts_with(&prefix_space) {
                            return Some(p);
                        }
                    }
                }
            }
        }
    }
    None
}

fn find_matching_srt(video_path: &Path) -> Option<PathBuf> {
    let exact = video_path.with_extension("srt");
    if exact.is_file() {
        return Some(exact);
    }
    let parent = video_path.parent()?;
    let prefix_space = leading_numeric_prefix(video_path)?;
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("srt"))
                    .unwrap_or(false)
            {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if !name.to_ascii_lowercase().ends_with(".vi.srt")
                        && name.starts_with(&prefix_space)
                    {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn is_video_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            e.eq_ignore_ascii_case("mp4")
                || e.eq_ignore_ascii_case("mkv")
                || e.eq_ignore_ascii_case("webm")
        })
        .unwrap_or(false)
}

pub fn scan_course(input_dir: &Path, output_dir: &Path) -> Vec<LessonItem> {
    let mut items = Vec::new();
    if !input_dir.exists() {
        return items;
    }

    let beside_source = output_dir
        .to_str()
        .map(|s| s.trim().is_empty())
        .unwrap_or_else(|| output_dir.as_os_str().is_empty());

    let mut seen_titles = HashSet::new();
    let mut seen_srt_paths = HashSet::new();
    let mut standalone_srts = Vec::new();

    for entry in WalkDir::new(input_dir)
        .sort_by_file_name()
        .into_iter()
        .flatten()
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if is_video_ext(path) {
            let matched_srt = find_matching_srt(path);
            let rel_no_ext = if let Some(ref msrt) = matched_srt {
                seen_srt_paths.insert(msrt.clone());
                msrt.strip_prefix(input_dir).unwrap_or(msrt).with_extension("")
            } else {
                path.strip_prefix(input_dir).unwrap_or(path).with_extension("")
            };
            let rel_title = rel_no_ext.to_string_lossy().replace('\\', "/");
            if !seen_titles.insert(rel_title.clone()) {
                continue;
            }

            let out_base = if beside_source {
                matched_srt
                    .as_deref()
                    .unwrap_or(path)
                    .with_extension("")
            } else {
                output_dir.join(&rel_no_ext)
            };
            let out_source_srt = PathBuf::from(format!("{}.srt", out_base.display()));
            let out_srt_path = PathBuf::from(format!("{}.vi.srt", out_base.display()));
            let out_audio_path = PathBuf::from(format!("{}.vi.m4a", out_base.display()));

            let (srt_path, has_source_srt) = if let Some(msrt) = matched_srt.filter(|p| is_valid_srt_artifact(p)) {
                (msrt, true)
            } else if is_valid_srt_artifact(&out_source_srt) {
                (out_source_srt, true)
            } else {
                (out_source_srt, false)
            };

            let has_srt_vi = is_valid_srt_artifact(&out_srt_path);
            let has_audio_vi = is_valid_audio_artifact(&out_audio_path);

            items.push(LessonItem {
                rel_title,
                srt_path,
                video_path: Some(path.to_path_buf()),
                out_srt_path,
                out_audio_path,
                has_source_srt,
                has_srt_vi,
                has_audio_vi,
                last_error: None,
            });
            continue;
        }

        let is_srt = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("srt"))
            .unwrap_or(false);
        if is_srt {
            let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !fname.to_ascii_lowercase().ends_with(".vi.srt") {
                standalone_srts.push(path.to_path_buf());
            }
        }
    }

    // Standalone .srt compatibility when no matching video exists
    for path in standalone_srts {
        if seen_srt_paths.contains(&path) {
            continue;
        }
        let rel = path.strip_prefix(input_dir).unwrap_or(&path);
        let rel_no_ext = rel.with_extension("");
        let rel_title = rel_no_ext.to_string_lossy().replace('\\', "/");
        if !seen_titles.insert(rel_title.clone()) {
            continue;
        }

        let out_base = if beside_source {
            path.with_extension("")
        } else {
            output_dir.join(&rel_no_ext)
        };
        let out_srt_path = PathBuf::from(format!("{}.vi.srt", out_base.display()));
        let out_audio_path = PathBuf::from(format!("{}.vi.m4a", out_base.display()));

        let video_path = find_matching_video(&path);
        let has_source_srt = is_valid_srt_artifact(&path);
        let has_srt_vi = is_valid_srt_artifact(&out_srt_path);
        let has_audio_vi = is_valid_audio_artifact(&out_audio_path);

        items.push(LessonItem {
            rel_title,
            srt_path: path,
            video_path,
            out_srt_path,
            out_audio_path,
            has_source_srt,
            has_srt_vi,
            has_audio_vi,
            last_error: None,
        });
    }

    items.sort_by(|a, b| a.rel_title.cmp(&b.rel_title));
    items
}

pub fn find_vlc_exe() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files\VideoLAN\VLC\vlc.exe",
        r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe",
    ];
    for c in &candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    let mut cmd = Command::new("where");
    apply_no_window(&mut cmd);
    if let Ok(out) = cmd.arg("vlc").output() {
        if out.status.success() {
            if let Ok(s) = String::from_utf8(out.stdout) {
                if let Some(first) = s.lines().map(str::trim).find(|l| !l.is_empty()) {
                    return Some(PathBuf::from(first));
                }
            }
        }
    }
    None
}

fn check_cmd_ok(bin: &str, arg: &str) -> bool {
    let mut cmd = Command::new(bin);
    apply_no_window(&mut cmd);
    cmd.arg(arg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn check_http_endpoint_ok(url: &str, key: Option<&str>) -> bool {
    let Ok(client) = Client::builder().timeout(Duration::from_millis(1500)).build() else {
        return false;
    };
    let mut req = client.get(url);
    if let Some(k) = key {
        if !k.trim().is_empty() {
            req = req.bearer_auth(k.trim());
        }
    }
    req.send().map(|r| r.status().is_success()).unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalWhisperBin {
    WhisperCli(PathBuf),
    FasterWhisper(PathBuf),
}

pub fn find_local_whisper_in(managed_dir: Option<&Path>) -> Option<LocalWhisperBin> {
    if check_cmd_ok("whisper-cli", "--help") {
        return Some(LocalWhisperBin::WhisperCli(PathBuf::from("whisper-cli")));
    }
    if let Some(dir) = managed_dir {
        if let Some(cli_path) = crate::whisper_installer::find_managed_whisper_cli_in(dir) {
            return Some(LocalWhisperBin::WhisperCli(cli_path));
        }
    }
    if check_cmd_ok("faster-whisper", "--help") {
        return Some(LocalWhisperBin::FasterWhisper(PathBuf::from("faster-whisper")));
    }
    None
}

pub fn find_local_whisper() -> Option<LocalWhisperBin> {
    find_local_whisper_in(crate::whisper_installer::managed_whisper_dir().as_deref())
}

pub fn resolve_whisper_model_path(cfg: &AppConfig, managed_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = cfg.stt_model.trim();
    if !trimmed.is_empty() {
        let explicit = Path::new(trimmed);
        if explicit.is_file() {
            return Some(explicit.to_path_buf());
        }
    }
    managed_dir.and_then(|dir| {
        crate::whisper_installer::find_managed_ggml_model_in(dir, Some(trimmed))
    })
}

pub fn check_environment_with_probes<F>(
    cfg: &AppConfig,
    has_ffmpeg: bool,
    has_ffprobe: bool,
    has_vlc: bool,
    has_local_whisper: bool,
    mut probe_http: F,
) -> EnvCheckReport
where
    F: FnMut(&str, Option<&str>) -> bool,
{
    let llm_base = cfg.ninerouter_url.trim().trim_end_matches('/');
    let llm_models_url = format!("{}/v1/models", llm_base);
    let ninerouter_ok = probe_http(&llm_models_url, Some(&cfg.ninerouter_key));

    let tts_mode = AppConfig::tts_mode(&cfg.tts_model);
    let vieneu_ok = if tts_mode == crate::seams::TtsProviderMode::VieNeuTts {
        let vieneu_models_url = format!("{}/v1/models", cfg.vieneu_url.trim().trim_end_matches('/'));
        probe_http(&vieneu_models_url, None)
    } else {
        true
    };

    let mut warnings = Vec::new();
    if !has_ffmpeg || !has_ffprobe {
        warnings.push("Thiếu FFmpeg/FFprobe trong PATH — không thể xử lý âm thanh lồng tiếng. Hãy cài đặt FFmpeg trước khi chạy.".to_string());
    }
    if !has_vlc {
        warnings.push("Không tìm thấy VLC Media Player trên máy — vẫn dịch & tạo audio được, nhưng nút Mở VLC sẽ không hoạt động.".to_string());
    }

    let stt_provider = cfg.stt_provider.trim().to_ascii_lowercase();
    if !has_local_whisper && stt_provider != "api" {
        warnings.push("Không tìm thấy Local Whisper (whisper-cli / faster-whisper) — sẽ tự động dùng API Fallback khi video chưa có phụ đề.".to_string());
    }
    if !ninerouter_ok {
        warnings.push(format!(
            "Không kết nối được API tại {} — hãy kiểm tra lại URL/API Key.",
            cfg.ninerouter_url
        ));
    }

    match tts_mode {
        crate::seams::TtsProviderMode::EdgeTts => {}
        crate::seams::TtsProviderMode::VieNeuTts => {
            if !vieneu_ok {
                warnings.push(format!(
                    "VieNeu-TTS chưa chạy trên máy này ({}). Hãy bật Docker VieNeu-TTS hoặc đổi sang Giọng Nam/Nữ (Edge TTS) trong Cài đặt.",
                    cfg.vieneu_url
                ));
            }
        }
        crate::seams::TtsProviderMode::OpenAiCompatible => {
            let tts_base = cfg.effective_tts_url().trim_end_matches('/');
            let tts_key = cfg.effective_tts_key();
            if tts_base != llm_base || tts_key != cfg.ninerouter_key.trim() {
                let tts_models_url = format!("{}/v1/models", tts_base);
                if !probe_http(&tts_models_url, Some(tts_key)) {
                    warnings.push(format!(
                        "Không kết nối được TTS API tại {} — hãy kiểm tra lại TTS API URL/Key.",
                        cfg.effective_tts_url()
                    ));
                }
            }
        }
    }

    let stt_needs_api = stt_provider == "api" || (stt_provider != "local" && !has_local_whisper);
    if stt_needs_api {
        let stt_base = if cfg.stt_api_url.trim().is_empty() {
            llm_base
        } else {
            cfg.stt_api_url.trim().trim_end_matches('/')
        };
        let stt_key = if cfg.stt_api_key.trim().is_empty() {
            cfg.ninerouter_key.trim()
        } else {
            cfg.stt_api_key.trim()
        };
        if stt_base != llm_base || stt_key != cfg.ninerouter_key.trim() {
            let stt_models_url = format!("{}/v1/models", stt_base);
            if !probe_http(&stt_models_url, Some(stt_key)) {
                warnings.push(format!(
                    "Không kết nối được STT API tại {} — hãy kiểm tra lại STT API URL/Key.",
                    stt_base
                ));
            }
        }
    }

    EnvCheckReport {
        has_ffmpeg,
        has_ffprobe,
        has_vlc,
        has_local_whisper,
        ninerouter_ok,
        vieneu_ok,
        warnings,
    }
}

pub fn check_environment_with_managed_dir(
    cfg: &AppConfig,
    managed_dir: Option<&Path>,
) -> EnvCheckReport {
    let has_ffmpeg = check_cmd_ok("ffmpeg", "-version");
    let has_ffprobe = check_cmd_ok("ffprobe", "-version");
    let has_vlc = find_vlc_exe().is_some();
    let has_local_whisper = find_local_whisper_in(managed_dir).is_some();
    check_environment_with_probes(
        cfg,
        has_ffmpeg,
        has_ffprobe,
        has_vlc,
        has_local_whisper,
        check_http_endpoint_ok,
    )
}

pub fn check_environment(cfg: &AppConfig) -> EnvCheckReport {
    check_environment_with_managed_dir(
        cfg,
        crate::whisper_installer::managed_whisper_dir().as_deref(),
    )
}

pub struct HybridTranscriber {
    pub client: Client,
}

impl HybridTranscriber {
    pub fn new() -> Result<Self, String> {
        let client = Client::builder()
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }

    fn extract_wav_16k_mono(
        video_path: &Path,
        wav_path: &Path,
        cancel_flag: &AtomicBool,
    ) -> Result<(), String> {
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        let child = cmd
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(video_path)
            .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "wav"])
            .arg(wav_path)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg for STT audio extraction: {}", e))?;
        let out = output_media_child(
            child,
            None,
            "ffmpeg STT audio extraction",
            MEDIA_CHILD_TIMEOUT,
            cancel_flag,
        )?;
        if !out.status.success() {
            return Err(format!(
                "ffmpeg STT audio extraction failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(())
    }

    fn try_local_whisper(
        bin: &LocalWhisperBin,
        model_path: Option<&Path>,
        wav_path: &Path,
        out_dir: &Path,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<SrtEntry>, String> {
        let mut last_err = String::new();
        let bin_label = match bin {
            LocalWhisperBin::WhisperCli(_) => "whisper-cli",
            LocalWhisperBin::FasterWhisper(_) => "faster-whisper",
        };
        for attempt in 0..2 {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            let out_base = out_dir.join(format!("stt_{}", attempt));
            let expected_srt = PathBuf::from(format!("{}.srt", out_base.display()));
            let _ = fs::remove_file(&expected_srt);

            let mut cmd = match bin {
                LocalWhisperBin::WhisperCli(exe_path) => {
                    let mut c = Command::new(exe_path);
                    c.args(["-f"]).arg(wav_path);
                    if let Some(m) = model_path {
                        c.arg("-m").arg(m);
                    }
                    c.args(["-osrt", "-of"]).arg(&out_base);
                    c
                }
                LocalWhisperBin::FasterWhisper(exe_path) => {
                    let mut c = Command::new(exe_path);
                    c.arg(wav_path)
                        .args(["--output_format", "srt", "--output_dir"])
                        .arg(out_dir);
                    c
                }
            };
            apply_no_window(&mut cmd);
            let spawned = cmd
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Failed to run {}: {}", bin_label, e))?;
            match output_media_child(
                spawned,
                None,
                bin_label,
                MEDIA_CHILD_TIMEOUT,
                cancel_flag,
            ) {
                Ok(out) if out.status.success() => {
                    let srt_candidate = if expected_srt.exists() {
                        expected_srt.clone()
                    } else {
                        let stem = wav_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("audio");
                        out_dir.join(format!("{}.srt", stem))
                    };
                    if let Ok(raw) = fs::read_to_string(&srt_candidate) {
                        let entries = parse_srt_str(&raw);
                        if !entries.is_empty() {
                            return Ok(entries);
                        }
                    }
                    last_err = format!("{} produced empty SRT output", bin_label);
                }
                Ok(out) => {
                    last_err = format!(
                        "{} failed: {}",
                        bin_label,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
                Err(e) => {
                    last_err = format!("Failed to run {}: {}", bin_label, e);
                }
            }
        }
        Err(last_err)
    }

    fn transcribe_via_api(
        &self,
        cfg: &AppConfig,
        wav_path: &Path,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<SrtEntry>, String> {
        let base_url = if cfg.stt_api_url.trim().is_empty() {
            cfg.ninerouter_url.trim()
        } else {
            cfg.stt_api_url.trim()
        };
        let api_key = if cfg.stt_api_key.trim().is_empty() {
            cfg.ninerouter_key.trim()
        } else {
            cfg.stt_api_key.trim()
        };
        let model = if cfg.stt_model.trim().is_empty() {
            "whisper-large-v3-turbo"
        } else {
            cfg.stt_model.trim()
        };
        let endpoint = format!("{}/v1/audio/transcriptions", base_url.trim_end_matches('/'));

        let mut last_err = String::new();
        for attempt in 0..3 {
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("Đã dừng theo yêu cầu".to_string());
            }
            if attempt > 0 {
                let mut remaining = 1000u64 * (1 << (attempt - 1));
                while remaining > 0 {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return Err("Đã dừng theo yêu cầu".to_string());
                    }
                    let step = remaining.min(50);
                    std::thread::sleep(Duration::from_millis(step));
                    remaining -= step;
                }
            }

            let form = reqwest::blocking::multipart::Form::new()
                .text("model", model.to_string())
                .text("response_format", "srt".to_string())
                .file("file", wav_path)
                .map_err(|e| format!("Failed to attach WAV for STT API: {}", e))?;

            let mut req = self.client.post(&endpoint).multipart(form);
            if !api_key.is_empty() {
                req = req.bearer_auth(api_key);
            }
            match req.send() {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        let raw = resp
                            .text()
                            .map_err(|e| format!("Failed reading STT API response: {}", e))?;
                        let entries = parse_srt_str(&raw);
                        if entries.is_empty() {
                            return Err("STT API returned empty SRT".to_string());
                        }
                        return Ok(entries);
                    }
                    let err_txt = resp.text().unwrap_or_default();
                    last_err = format!("STT API HTTP {}: {}", status, err_txt);
                    let code = status.as_u16();
                    if code != 429 && code < 500 {
                        return Err(last_err);
                    }
                }
                Err(e) => {
                    last_err = format!("STT API request failed: {}", e);
                }
            }
        }
        Err(last_err)
    }
}

impl Transcriber for HybridTranscriber {
    fn is_available(&self, cfg: &AppConfig) -> bool {
        transcriber_available(cfg)
    }

    fn transcribe(
        &self,
        cfg: &AppConfig,
        video_path: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String> {
        static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let work_dir = std::env::temp_dir().join(format!("video_dubber_stt_{}_{}", std::process::id(), seq));
        fs::create_dir_all(&work_dir)
            .map_err(|e| format!("Failed to create STT temp dir: {}", e))?;
        struct TempDirCleanup(PathBuf);
        impl Drop for TempDirCleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = TempDirCleanup(work_dir.clone());

        let wav_path = work_dir.join("audio_16k.wav");
        Self::extract_wav_16k_mono(video_path, &wav_path, cancel_flag)?;

        let provider = cfg.stt_provider.trim().to_ascii_lowercase();
        if provider == "api" {
            return self.transcribe_via_api(cfg, &wav_path, cancel_flag);
        }

        if let Some(bin) = find_local_whisper() {
            let model_path = resolve_whisper_model_path(
                cfg,
                crate::whisper_installer::managed_whisper_dir().as_deref(),
            );
            match Self::try_local_whisper(
                &bin,
                model_path.as_deref(),
                &wav_path,
                &work_dir,
                cancel_flag,
            ) {
                Ok(entries) => return Ok(entries),
                Err(local_err) => {
                    if provider == "local" || cancel_flag.load(Ordering::Relaxed) {
                        return Err(local_err);
                    }
                }
            }
        } else if provider == "local" {
            return Err("Không tìm thấy Local Whisper (whisper-cli / faster-whisper) trong PATH hoặc thư mục cài đặt".to_string());
        }

        self.transcribe_via_api(cfg, &wav_path, cancel_flag)
    }
}

fn has_stt_api_config(cfg: &AppConfig) -> bool {
    let base_url = if cfg.stt_api_url.trim().is_empty() {
        cfg.ninerouter_url.trim()
    } else {
        cfg.stt_api_url.trim()
    };
    if base_url.is_empty() {
        return false;
    }
    let api_key = if cfg.stt_api_key.trim().is_empty() {
        cfg.ninerouter_key.trim()
    } else {
        cfg.stt_api_key.trim()
    };
    endpoint_is_local(base_url) || !api_key.is_empty()
}

pub fn transcriber_available(cfg: &AppConfig) -> bool {
    let provider = cfg.stt_provider.trim().to_ascii_lowercase();
    if provider == "local" {
        return find_local_whisper().is_some();
    }
    if provider == "api" {
        return has_stt_api_config(cfg);
    }
    find_local_whisper().is_some() || has_stt_api_config(cfg)
}

pub fn yt_dlp_available() -> bool {
    check_cmd_ok("yt-dlp", "--version")
}

pub struct YtDlpDownloader;

impl MediaAudioDownloader for YtDlpDownloader {
    fn is_available(&self) -> bool {
        yt_dlp_available()
    }

    fn download_subtitles(
        &self,
        url: &str,
        out_dir: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Option<PathBuf> {
        let trimmed_url = url.trim();
        if trimmed_url.is_empty() || cancel_flag.load(Ordering::Relaxed) {
            return None;
        }
        if fs::create_dir_all(out_dir).is_err() {
            return None;
        }
        let out_template = out_dir.join("subs.%(ext)s");
        let mut cmd = Command::new("yt-dlp");
        apply_no_window(&mut cmd);
        cmd.args([
            "--skip-download",
            "--write-subs",
            "--write-auto-subs",
            "--sub-format",
            "srt",
            "--convert-subs",
            "srt",
            "--no-playlist",
            "--no-warnings",
            "-o",
        ])
        .arg(&out_template)
        .arg(trimmed_url)
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        let child = cmd.spawn().ok()?;
        let out = output_media_child(
            child,
            None,
            "yt-dlp subtitles",
            MEDIA_CHILD_TIMEOUT,
            cancel_flag,
        )
        .ok()?;
        if !out.status.success() {
            return None;
        }
        fs::read_dir(out_dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("srt"))
    }

    fn download_audio(
        &self,
        url: &str,
        out_dir: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<PathBuf, String> {
        let trimmed_url = url.trim();
        if trimmed_url.is_empty() {
            return Err("URL must not be empty".to_string());
        }
        if cancel_flag.load(Ordering::Relaxed) {
            return Err("Cancelled".to_string());
        }
        fs::create_dir_all(out_dir)
            .map_err(|e| format!("Failed to create yt-dlp temp dir: {}", e))?;

        let out_template = out_dir.join("audio.%(ext)s");
        let stderr_path = out_dir.join("yt-dlp.stderr.log");
        let stderr_file = fs::File::create(&stderr_path)
            .map_err(|e| format!("Failed to create yt-dlp stderr log: {}", e))?;

        let mut cmd = Command::new("yt-dlp");
        apply_no_window(&mut cmd);
        cmd.args(["-f", "bestaudio/best", "--no-playlist", "--no-warnings", "-o"])
            .arg(&out_template)
            .arg(trimmed_url)
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file));

        let child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "yt-dlp is not installed or not found in PATH. Install yt-dlp to transcribe videos without captions.".to_string()
            } else {
                format!("Failed to start yt-dlp: {}", e)
            }
        })?;

        let out = output_media_child(
            child,
            None,
            "yt-dlp audio",
            MEDIA_CHILD_TIMEOUT,
            cancel_flag,
        )?;
        if !out.status.success() {
            let stderr_msg = fs::read_to_string(&stderr_path).unwrap_or_default();
            let detail = stderr_msg.trim();
            if detail.is_empty() {
                return Err(format!("yt-dlp exited with status {}", out.status));
            }
            return Err(format!("yt-dlp failed: {}", detail));
        }

        let entries = fs::read_dir(out_dir)
            .map_err(|e| format!("Failed to read yt-dlp output dir: {}", e))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name == "yt-dlp.stderr.log" || name.ends_with(".part") || name.ends_with(".ytdl")
                {
                    continue;
                }
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                if !stem.starts_with("audio") || ext.eq_ignore_ascii_case("srt") {
                    continue;
                }
                return Ok(path);
            }
        }

        Err("yt-dlp completed but no audio file was produced".to_string())
    }
}

pub fn launch_vlc(lesson: &LessonItem) -> Result<(), String> {
    let Some(video) = &lesson.video_path else {
        return Err("Không tìm thấy file video gốc tương ứng".to_string());
    };
    let vlc = find_vlc_exe().ok_or_else(|| {
        "Không tìm thấy VLC Media Player trên máy. Hãy cài đặt VLC tại videolan.org để phát video kèm lồng tiếng & phụ đề.".to_string()
    })?;
    let mut cmd = Command::new(vlc);
    cmd.arg(video);
    if lesson.out_audio_path.exists() {
        cmd.arg(format!("--input-slave={}", lesson.out_audio_path.display()));
        cmd.arg("--audio-track=1");
    }
    if lesson.out_srt_path.exists() {
        cmd.arg("--no-sub-autodetect-file");
        cmd.arg(format!("--sub-file={}", lesson.out_srt_path.display()));
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Không thể mở VLC: {}", e))
}

pub fn open_folder_in_explorer(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| e.to_string())?;
    Command::new("explorer")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Không thể mở Explorer: {}", e))
}

pub fn fetch_ninerouter_models(url: &str, key: &str) -> Result<Vec<String>, String> {
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let endpoint = format!("{}/v1/models", url.trim_end_matches('/'));
    let mut req = client.get(&endpoint);
    if !key.trim().is_empty() {
        req = req.bearer_auth(key.trim());
    }
    let resp = req
        .send()
        .map_err(|e| format!("Không thể kết nối /v1/models: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("/v1/models HTTP {}", resp.status()));
    }
    let json: serde_json::Value = resp
        .json()
        .map_err(|e| format!("Lỗi đọc JSON /v1/models: {}", e))?;
    let mut ids: Vec<String> = json["data"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item["id"].as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Err("Danh sách model từ /v1/models đang trống".to_string());
    }
    ids.dedup();
    Ok(ids)
}
