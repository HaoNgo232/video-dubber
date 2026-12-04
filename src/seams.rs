use crate::srt::SrtEntry;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub ninerouter_url: String,
    pub ninerouter_key: String,
    pub chat_model: String,
    pub tts_model: String,
    pub input_dir: String,
    pub output_dir: String,
    pub max_speed: f32,
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default = "default_vieneu_url")]
    pub vieneu_url: String,
    #[serde(default = "default_stt_provider")]
    pub stt_provider: String,
    #[serde(default)]
    pub stt_api_url: String,
    #[serde(default)]
    pub stt_api_key: String,
    #[serde(default = "default_stt_model")]
    pub stt_model: String,
    #[serde(default)]
    pub tts_api_url: String,
    #[serde(default)]
    pub tts_api_key: String,
    #[serde(default)]
    pub tts_voice: String,
    #[serde(default = "default_companion_port")]
    pub companion_port: u16,
    #[serde(default)]
    pub companion_enabled: bool,
    #[serde(default)]
    pub start_on_windows_startup: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsProviderMode {
    EdgeTts,
    VieNeuTts,
    OpenAiCompatible,
}

fn default_concurrency() -> usize {
    3
}

fn default_vieneu_url() -> String {
    std::env::var("VIENEU_URL").unwrap_or_else(|_| "http://localhost:8000".to_string())
}

fn default_stt_provider() -> String {
    "auto".to_string()
}

fn default_stt_model() -> String {
    "whisper-large-v3-turbo".to_string()
}

pub const DEFAULT_COMPANION_PORT: u16 = 17890;

fn default_companion_port() -> u16 {
    DEFAULT_COMPANION_PORT
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LessonStage {
    Pending,
    Transcribing,
    Translating,
    QueuedForTts,
    Synthesizing,
    Done,
    Error(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub enum CourseEvent {
    StageChanged { index: usize, stage: LessonStage },
    Log { index: usize, title: String, message: String },
    LessonCompleted(LessonResult),
}

#[derive(Debug, Clone, Default)]
pub struct EnvCheckReport {
    pub has_ffmpeg: bool,
    pub has_ffprobe: bool,
    pub has_vlc: bool,
    pub has_local_whisper: bool,
    pub ninerouter_ok: bool,
    pub vieneu_ok: bool,
    pub warnings: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            ninerouter_url: std::env::var("OPENAI_BASE_URL")
                .or_else(|_| std::env::var("NINEROUTER_URL"))
                .unwrap_or_else(|_| "https://api.openai.com".to_string()),
            ninerouter_key: std::env::var("OPENAI_API_KEY")
                .or_else(|_| std::env::var("NINEROUTER_KEY"))
                .unwrap_or_default(),
            chat_model: "gpt-4o-mini".to_string(),
            tts_model: "edge-tts/vi-VN-NamMinhNeural".to_string(),
            input_dir: String::new(),
            output_dir: String::new(),
            max_speed: 1.5,
            concurrency: 3,
            vieneu_url: default_vieneu_url(),
            stt_provider: default_stt_provider(),
            stt_api_url: String::new(),
            stt_api_key: String::new(),
            stt_model: default_stt_model(),
            tts_api_url: String::new(),
            tts_api_key: String::new(),
            tts_voice: String::new(),
            companion_port: DEFAULT_COMPANION_PORT,
            companion_enabled: false,
            start_on_windows_startup: false,
        }
    }
}

impl AppConfig {
    pub fn tts_mode(model: &str) -> TtsProviderMode {
        if model.eq_ignore_ascii_case("vieneu-tts") || model.starts_with("vieneu:") {
            TtsProviderMode::VieNeuTts
        } else if model.starts_with("edge-tts/") || model.eq_ignore_ascii_case("edge-tts") {
            TtsProviderMode::EdgeTts
        } else {
            TtsProviderMode::OpenAiCompatible
        }
    }

    pub fn effective_tts_url(&self) -> &str {
        if self.tts_api_url.trim().is_empty() {
            self.ninerouter_url.trim()
        } else {
            self.tts_api_url.trim()
        }
    }

    pub fn effective_tts_key(&self) -> &str {
        if self.tts_api_key.trim().is_empty() {
            self.ninerouter_key.trim()
        } else {
            self.tts_api_key.trim()
        }
    }

    pub fn effective_tts_voice(&self) -> &str {
        let v = self.tts_voice.trim();
        if v.is_empty() {
            "alloy"
        } else {
            v
        }
    }

    /// Legacy JSON config path next to the executable (used only for one-time migration).
    pub fn config_path() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                return dir.join("video-dubber.config.json");
            }
        }
        PathBuf::from("video-dubber.config.json")
    }

    /// Loads config from the SQLite store at `%APPDATA%\video-dubber\video-dubber.db`,
    /// migrating legacy `video-dubber.config.json` once if SQLite is empty.
    pub fn load_file_only() -> Self {
        let db_path = crate::store::default_db_path();
        let legacy_path = Self::config_path();
        Self::load_file_only_from(&db_path, &legacy_path)
    }

    /// Injectable variant of `load_file_only` for deterministic tests.
    pub fn load_file_only_from(db_path: &Path, legacy_json_path: &Path) -> Self {
        let mut cfg = Self::default();
        match crate::store::SettingsStore::open(db_path) {
            Ok(store) => {
                if let Ok(Some(loaded)) = store.load_or_migrate_config(Some(legacy_json_path)) {
                    cfg = loaded;
                }
            }
            Err(_) => {
                if let Ok(data) = fs::read_to_string(legacy_json_path) {
                    if let Ok(loaded) = serde_json::from_str::<Self>(&data) {
                        cfg = loaded;
                    }
                }
            }
        }
        cfg.max_speed = cfg.max_speed.clamp(1.0, 1.5);
        cfg.concurrency = cfg.concurrency.clamp(1, 8);
        cfg
    }

    pub fn apply_env_fallback(&mut self) {
        if self.ninerouter_key.trim().is_empty() {
            if let Ok(env_key) = std::env::var("OPENAI_API_KEY")
                .or_else(|_| std::env::var("NINEROUTER_KEY"))
            {
                if !env_key.trim().is_empty() {
                    self.ninerouter_key = env_key;
                }
            }
        }
    }

    pub fn load() -> Self {
        let mut cfg = Self::load_file_only();
        cfg.apply_env_fallback();
        cfg
    }

    /// Saves config to the SQLite store at `%APPDATA%\video-dubber\video-dubber.db`.
    pub fn save(&self) {
        let db_path = crate::store::default_db_path();
        let _ = self.save_to(&db_path);
    }

    /// Injectable variant of `save` for deterministic tests.
    pub fn save_to(&self, db_path: &Path) -> Result<(), String> {
        let store = crate::store::SettingsStore::open(db_path)?;
        store.save_config(self)
    }
}

#[derive(Debug, Clone)]
pub struct LessonItem {
    pub rel_title: String,
    pub srt_path: PathBuf,
    pub video_path: Option<PathBuf>,
    pub out_srt_path: PathBuf,
    pub out_audio_path: PathBuf,
    pub has_source_srt: bool,
    pub has_srt_vi: bool,
    pub has_audio_vi: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LessonResult {
    pub title: String,
    pub status: String,
    pub translated_cues: usize,
    pub synthesized_utterances: usize,
    pub active_tts_model: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HttpError {
    pub status_code: u16,
    pub message: String,
}

impl HttpError {
    pub fn is_retryable(&self) -> bool {
        self.status_code == 429 || self.status_code >= 500 || self.status_code == 0
    }
}

/// Seam 1: Subtitle batch translator.
pub trait Translator: Sync {
    fn translate_batch(
        &self,
        cfg: &AppConfig,
        cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String>;
}

/// Seam 2: Speech synthesis provider.
pub trait TtsEngine: Sync {
    fn synthesize(
        &self,
        cfg: &AppConfig,
        model: &str,
        text: &str,
    ) -> Result<Vec<u8>, HttpError>;
}

/// Streaming PCM sink: keeps encode memory bounded regardless of timeline length.
pub trait PcmSink {
    fn write(&mut self, samples: &[i16]) -> Result<(), String>;
    fn finish(self: Box<Self>) -> Result<(), String>;
}

/// Seam 3: Audio decoding, time-stretching, probing, and encoding.
pub trait AudioProcessor: Sync {
    fn decode_pcm_s16le(
        &self,
        raw_bytes: &[u8],
        atempo: Option<f32>,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<i16>, String>;
    fn open_m4a_encoder(&self, out_path: &Path) -> Result<Box<dyn PcmSink>, String>;
    fn probe_duration_ms(
        &self,
        video_path: Option<&Path>,
        fallback_ms: u64,
        cancel_flag: &AtomicBool,
    ) -> u64;
}

/// Seam 4: Speech-to-text subtitle generator.
pub trait Transcriber: Sync {
    fn is_available(&self, _cfg: &AppConfig) -> bool {
        true
    }

    fn transcribe(
        &self,
        cfg: &AppConfig,
        video_path: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String>;
}

pub struct NoopTranscriber;

impl Transcriber for NoopTranscriber {
    fn is_available(&self, _cfg: &AppConfig) -> bool {
        false
    }

    fn transcribe(
        &self,
        _cfg: &AppConfig,
        _video_path: &Path,
        _cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String> {
        Err("Không có bộ tạo phụ đề (Transcriber) được cấu hình".to_string())
    }
}

/// Seam 5: Media audio downloader (e.g. yt-dlp).
pub trait MediaAudioDownloader: Sync {
    fn is_available(&self) -> bool;
    fn download_subtitles(
        &self,
        _url: &str,
        _out_dir: &Path,
        _cancel_flag: &Arc<AtomicBool>,
    ) -> Option<PathBuf> {
        None
    }
    fn download_audio(
        &self,
        url: &str,
        out_dir: &Path,
        cancel_flag: &Arc<AtomicBool>,
    ) -> Result<PathBuf, String>;
}

/// True when `url` points at the local machine (key-free endpoints).
pub fn endpoint_is_local(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.contains("localhost") || lower.contains("127.0.0.1")
}

/// True when a non-local endpoint still lacks an API key.
pub fn needs_api_key(url: &str, api_key: &str) -> bool {
    !endpoint_is_local(url) && api_key.trim().is_empty()
}

/// Fail-fast pre-flight check: blocks execution if any queued lesson needs LLM translation
/// and the configured API endpoint is non-localhost with an empty API key.
pub fn check_preflight_api_key(
    cfg: &AppConfig,
    queued_lessons: &[&LessonItem],
) -> Result<(), String> {
    let needs_translation = queued_lessons.iter().any(|l| !l.has_srt_vi);
    if !needs_translation {
        return Ok(());
    }
    if needs_api_key(&cfg.ninerouter_url, &cfg.ninerouter_key) {
        return Err(
            "Thiếu API Key cho endpoint không phải localhost — vui lòng nhập API Key trong tab Cài đặt trước khi chạy."
                .to_string(),
        );
    }
    Ok(())
}
