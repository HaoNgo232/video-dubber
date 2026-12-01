use crate::seams::{
    AppConfig, AudioProcessor, EnvCheckReport, HttpError, LessonItem, Translator, TtsEngine,
};
use crate::srt::SrtEntry;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
}
use std::time::Duration;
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
            "Translate the following course subtitle lines into natural, concise Vietnamese suitable for voiceover dubbing (keep technical terms like Facebook Ads, Meta Business Suite, Pixel, Lookalike, Funnel clear and natural). Return ONLY a valid JSON array of objects with keys \"id\" and \"text\", matching the exact count ({}) and order.\n\n{}",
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
                .map_err(|e| format!("9Router chat request failed: {}", e))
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
                    "9Router chat HTTP {}: {} (initial 400: {})",
                    status, retry_err, err_txt
                ));
            }
        }
        if !resp.status().is_success() {
            let status = resp.status();
            let err_txt = resp.text().unwrap_or_default();
            return Err(format!("9Router chat HTTP {}: {}", status, err_txt));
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
}

impl TtsEngine for HttpTtsEngine {
    fn synthesize(&self, cfg: &AppConfig, model: &str, text: &str) -> Result<Vec<u8>, HttpError> {
        if model.eq_ignore_ascii_case("vieneu-tts") || model.starts_with("vieneu:") {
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
                        "VieNeu-TTS không phản hồi tại {} ({}). Hãy bật Docker VieNeu-TTS hoặc đổi sang Edge TTS / Google TTS trong Cài đặt.",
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
            return resp.bytes().map(|b| b.to_vec()).map_err(|e| HttpError {
                status_code: 0,
                message: format!("VieNeu-TTS read bytes failed: {}", e),
            });
        }

        let url = format!(
            "{}/v1/audio/speech",
            cfg.ninerouter_url.trim_end_matches('/')
        );
        let body = json!({
            "model": model,
            "input": text
        });
        let mut req = self.client.post(&url).json(&body);
        if !cfg.ninerouter_key.trim().is_empty() {
            req = req.bearer_auth(cfg.ninerouter_key.trim());
        }
        let resp = req.send().map_err(|e| HttpError {
            status_code: 0,
            message: format!("9Router TTS request failed: {}", e),
        })?;
        let status = resp.status();
        if !status.is_success() {
            let err_txt = resp.text().unwrap_or_default();
            return Err(HttpError {
                status_code: status.as_u16(),
                message: format!("9Router TTS HTTP {}: {}", status, err_txt),
            });
        }
        resp.bytes().map(|b| b.to_vec()).map_err(|e| HttpError {
            status_code: 0,
            message: format!("9Router TTS read bytes failed: {}", e),
        })
    }
}

fn run_ffmpeg_with_stdin(
    mut child: std::process::Child,
    input: &[u8],
    op_name: &str,
) -> Result<std::process::Output, String> {
    let stdin = child.stdin.take();
    let (write_res, output) = std::thread::scope(|s| {
        let writer = s.spawn(move || -> std::io::Result<()> {
            if let Some(mut stdin) = stdin {
                stdin.write_all(input)?;
            }
            Ok(())
        });
        let output = child.wait_with_output();
        let write_res = match writer.join() {
            Ok(r) => r,
            Err(_) => Err(std::io::Error::other("stdin writer thread panicked")),
        };
        (write_res, output)
    });
    let output = output.map_err(|e| format!("Failed waiting for {}: {}", op_name, e))?;
    if !output.status.success() {
        return Err(format!(
            "{} failed: {}",
            op_name,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    if let Err(e) = write_res {
        return Err(format!("Failed to write stdin for {}: {}", op_name, e));
    }
    Ok(output)
}

pub struct FfmpegAudioProcessor;

impl AudioProcessor for FfmpegAudioProcessor {
    fn decode_pcm_s16le(&self, raw_bytes: &[u8], atempo: Option<f32>) -> Result<Vec<i16>, String> {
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
        let output = run_ffmpeg_with_stdin(child, raw_bytes, "ffmpeg decode")?;

        let mut samples = Vec::with_capacity(output.stdout.len() / 2);
        for chunk in output.stdout.chunks_exact(2) {
            samples.push(i16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Ok(samples)
    }

    fn encode_m4a(&self, pcm_samples: &[i16], out_path: &Path) -> Result<(), String> {
        let tmp_path = PathBuf::from(format!("{}.tmp", out_path.display()));
        let mut cmd = Command::new("ffmpeg");
        apply_no_window(&mut cmd);
        let child = cmd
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
            .arg(&tmp_path)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg encoder: {}", e))?;

        let mut bytes = Vec::with_capacity(pcm_samples.len() * 2);
        for s in pcm_samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if let Err(e) = run_ffmpeg_with_stdin(child, &bytes, "ffmpeg m4a encode") {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        let non_empty = std::fs::metadata(&tmp_path)
            .map(|m| m.len() > 0)
            .unwrap_or(false);
        if !non_empty {
            let _ = std::fs::remove_file(&tmp_path);
            return Err("ffmpeg produced empty m4a output".to_string());
        }
        if let Err(e) = std::fs::rename(&tmp_path, out_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("Failed to finalize {}: {}", out_path.display(), e));
        }
        Ok(())
    }

    fn probe_duration_ms(&self, video_path: Option<&Path>, fallback_ms: u64) -> u64 {
        if let Some(vp) = video_path {
            let mut cmd = Command::new("ffprobe");
            apply_no_window(&mut cmd);
            if let Ok(out) = cmd
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "default=noprint_wrappers=1:nokey=1",
                ])
                .arg(vp)
                .output()
            {
                if out.status.success() {
                    if let Ok(s) = String::from_utf8(out.stdout) {
                        if let Ok(secs) = s.trim().parse::<f64>() {
                            return (secs * 1000.0) as u64;
                        }
                    }
                }
            }
        }
        fallback_ms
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

    let prefix = stem.split_whitespace().next()?;
    if prefix.chars().all(|c| c.is_ascii_digit()) {
        let prefix_space = format!("{} ", prefix);
        if let Ok(entries) = fs::read_dir(parent) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                    if exts.contains(&ext.to_lowercase().as_str()) {
                        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                            if name.starts_with(&prefix_space) {
                                return Some(p);
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn scan_course(input_dir: &Path, output_dir: &Path) -> Vec<LessonItem> {
    let mut items = Vec::new();
    if !input_dir.exists() {
        return items;
    }

    for entry in WalkDir::new(input_dir)
        .sort_by_file_name()
        .into_iter()
        .flatten()
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_srt = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("srt"))
            .unwrap_or(false);
        if !is_srt {
            continue;
        }
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if fname.ends_with(".vi.srt") {
            continue;
        }

        let rel = path.strip_prefix(input_dir).unwrap_or(path);
        let rel_no_ext = rel.with_extension("");
        let out_base = output_dir.join(&rel_no_ext);
        let out_srt_path = PathBuf::from(format!("{}.vi.srt", out_base.display()));
        let out_audio_path = PathBuf::from(format!("{}.vi.m4a", out_base.display()));

        let video_path = find_matching_video(path);
        let has_srt_vi = crate::srt::is_valid_srt_artifact(&out_srt_path);
        let has_audio_vi = crate::srt::is_valid_audio_artifact(&out_audio_path);

        items.push(LessonItem {
            rel_title: rel_no_ext.to_string_lossy().replace('\\', "/"),
            srt_path: path.to_path_buf(),
            video_path,
            out_srt_path,
            out_audio_path,
            has_srt_vi,
            has_audio_vi,
            last_error: None,
        });
    }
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

pub fn check_environment(cfg: &AppConfig) -> EnvCheckReport {
    let has_ffmpeg = check_cmd_ok("ffmpeg", "-version");
    let has_ffprobe = check_cmd_ok("ffprobe", "-version");
    let has_vlc = find_vlc_exe().is_some();

    let ninerouter_models_url = format!("{}/v1/models", cfg.ninerouter_url.trim_end_matches('/'));
    let ninerouter_ok = check_http_endpoint_ok(&ninerouter_models_url, Some(&cfg.ninerouter_key));

    let vieneu_models_url = format!("{}/v1/models", cfg.vieneu_url.trim_end_matches('/'));
    let vieneu_ok = check_http_endpoint_ok(&vieneu_models_url, None);

    let mut warnings = Vec::new();
    if !has_ffmpeg || !has_ffprobe {
        warnings.push("Thiếu FFmpeg/FFprobe trong PATH — không thể xử lý âm thanh lồng tiếng. Hãy cài đặt FFmpeg trước khi chạy.".to_string());
    }
    if !has_vlc {
        warnings.push("Không tìm thấy VLC Media Player trên máy — vẫn dịch & tạo audio được, nhưng nút Mở VLC sẽ không hoạt động.".to_string());
    }
    if !ninerouter_ok {
        warnings.push(format!(
            "Không kết nối được 9Router tại {} — hãy bật 9Router hoặc kiểm tra lại URL/API Key.",
            cfg.ninerouter_url
        ));
    }
    if (cfg.tts_model.eq_ignore_ascii_case("vieneu-tts") || cfg.tts_model.starts_with("vieneu:"))
        && !vieneu_ok
    {
        warnings.push(format!(
            "VieNeu-TTS chưa chạy trên máy này ({}). Hãy bật Docker VieNeu-TTS hoặc đổi sang Giọng Nam/Nữ (Edge TTS) trong Cài đặt.",
            cfg.vieneu_url
        ));
    }

    EnvCheckReport {
        has_ffmpeg,
        has_ffprobe,
        has_vlc,
        ninerouter_ok,
        vieneu_ok,
        warnings,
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
        .map_err(|e| format!("Không thể kết nối 9Router /v1/models: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("9Router /v1/models HTTP {}", resp.status()));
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
        return Err("Danh sách model từ 9Router đang trống".to_string());
    }
    ids.dedup();
    Ok(ids)
}
