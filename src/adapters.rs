use crate::seams::{AppConfig, AudioProcessor, HttpError, LessonItem, Translator, TtsEngine};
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

        let body = json!({
            "model": cfg.chat_model,
            "messages": [
                {"role": "system", "content": "You are a professional Vietnamese subtitle translator. Output valid JSON array only."},
                {"role": "user", "content": prompt}
            ],
            "temperature": 0.2,
            "stream": false
        });

        let mut req = self.client.post(&url).json(&body);
        if !cfg.ninerouter_key.trim().is_empty() {
            req = req.bearer_auth(cfg.ninerouter_key.trim());
        }

        let resp = req
            .send()
            .map_err(|e| format!("9Router chat request failed: {}", e))?;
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
        let parsed: Vec<BatchLine> = serde_json::from_str(cleaned).map_err(|e| {
            format!(
                "Failed to parse translated JSON: {} | raw: {}",
                e,
                &cleaned[..cleaned.len().min(200)]
            )
        })?;

        let mut out = cues.to_vec();
        for item in parsed {
            if item.id >= 1 && item.id <= cues.len() {
                out[item.id - 1].text = item.text;
            }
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
            let resp = self
                .client
                .post("http://localhost:8000/v1/audio/speech")
                .json(&body)
                .send()
                .map_err(|e| HttpError {
                    status_code: 0,
                    message: format!("VieNeu-TTS request failed: {}", e),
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

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg: {}", e))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(raw_bytes)
                .map_err(|e| format!("Failed to write audio to ffmpeg stdin: {}", e))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("Failed waiting for ffmpeg: {}", e))?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("ffmpeg decode failed: {}", err));
        }

        let mut samples = Vec::with_capacity(output.stdout.len() / 2);
        for chunk in output.stdout.chunks_exact(2) {
            samples.push(i16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Ok(samples)
    }

    fn encode_m4a(&self, pcm_samples: &[i16], out_path: &Path) -> Result<(), String> {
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
            ])
            .arg(out_path)
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg encoder: {}", e))?;

        if let Some(mut stdin) = child.stdin.take() {
            let mut bytes = Vec::with_capacity(pcm_samples.len() * 2);
            for s in pcm_samples {
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            stdin.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "ffmpeg m4a encode failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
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
        let has_srt_vi = out_srt_path.exists();
        let has_audio_vi = out_audio_path.exists();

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
    Some(PathBuf::from("vlc"))
}

pub fn launch_vlc(lesson: &LessonItem) -> Result<(), String> {
    let Some(video) = &lesson.video_path else {
        return Err("Không tìm thấy file video gốc tương ứng".to_string());
    };
    let vlc = find_vlc_exe().ok_or_else(|| "Không tìm thấy VLC".to_string())?;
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
