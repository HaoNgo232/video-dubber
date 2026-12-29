use crate::srt::SrtEntry;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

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

/// Vietnamese adult displayed-subtitle reading speed (characters per second).
pub const DISPLAY_CHARS_PER_SEC: f64 = 17.0;
pub const DISPLAY_MAX_LINE_CHARS: usize = 42;
pub const DISPLAY_MAX_LINES: usize = 2;

/// Time and text budgets one translated Utterance must fit before synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtteranceBudget {
    pub window_ms: u64,
    pub display_chars: usize,
    pub spoken_syllables: usize,
}

impl UtteranceBudget {
    pub fn for_window(window_ms: u64, syllables_per_sec: f64) -> Self {
        let secs = window_ms as f64 / 1000.0;
        let display_cap = (DISPLAY_MAX_LINE_CHARS * DISPLAY_MAX_LINES) as f64;
        let display_chars = ((secs * DISPLAY_CHARS_PER_SEC).floor() as usize).min(display_cap as usize);
        let spoken_syllables = ((secs * syllables_per_sec).floor() as usize).max(1);
        Self {
            window_ms,
            display_chars,
            spoken_syllables,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairStage {
    MinimalEdit,
    Rewrite,
}

#[derive(Debug, Clone)]
pub struct RepairRequest {
    pub source_text: String,
    pub draft: SrtEntry,
    pub budget: UtteranceBudget,
    pub stage: RepairStage,
}

/// Deterministic defect category flagged before the critic pass audits an
/// utterance. The critic may only confirm categories that were flagged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CriticKind {
    OverBudget,
    DroppedNeverDrop,
    Terminology,
    Respelling,
}

impl CriticKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CriticKind::OverBudget => "over_budget",
            CriticKind::DroppedNeverDrop => "dropped_never_drop",
            CriticKind::Terminology => "terminology",
            CriticKind::Respelling => "respelling",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "over_budget" | "budget" => Some(CriticKind::OverBudget),
            "dropped_never_drop" | "dropped" | "never_drop" => Some(CriticKind::DroppedNeverDrop),
            "terminology" | "glossary" => Some(CriticKind::Terminology),
            "respelling" | "respell" | "spelling" => Some(CriticKind::Respelling),
            _ => None,
        }
    }
}

/// One flagged utterance handed to the critic audit.
#[derive(Debug, Clone)]
pub struct CriticRequest {
    pub source_text: String,
    pub draft: SrtEntry,
    pub budget: UtteranceBudget,
    pub flags: Vec<CriticKind>,
}

/// One proposed defect from the critic audit. `id` is the 1-based position
/// of the request inside the audited batch, `evidence` must quote concrete
/// offending text from the cue, and `hint` is a one-line correction hint.
#[derive(Debug, Clone)]
pub struct CriticFinding {
    pub id: usize,
    pub category: String,
    pub evidence: String,
    pub hint: String,
}

/// One verified defect handed back for guided retranslation.
#[derive(Debug, Clone)]
pub struct GuidedRetranslationRequest {
    pub source_text: String,
    pub draft: SrtEntry,
    pub hint: String,
    pub flags: Vec<CriticKind>,
}

/// Measured speak rates (syllables/sec) per TTS voice, calibrated from this
/// app's own synthesized utterances and reused for later budget checks.
#[derive(Debug, Default)]
pub struct SyllableRateCache {
    totals: Mutex<HashMap<String, (f64, f64)>>,
}

impl SyllableRateCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, model: &str, syllables: f64, seconds: f64) {
        if syllables <= 0.0 || seconds < 0.2 {
            return;
        }
        let mut totals = self.totals.lock().unwrap();
        let entry = totals.entry(model.to_string()).or_insert((0.0, 0.0));
        entry.0 += syllables;
        entry.1 += seconds;
    }

    pub fn rate_for(&self, model: &str, fallback: f64) -> f64 {
        self.measured_rate(model).unwrap_or(fallback)
    }

    pub fn measured_rate(&self, model: &str) -> Option<f64> {
        let totals = self.totals.lock().unwrap();
        match totals.get(model) {
            Some((syllables, seconds)) if *seconds > 0.0 => Some(syllables / seconds),
            _ => None,
        }
    }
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

/// Base URL with trailing slashes and one trailing `/v1` path segment removed,
/// so callers can append their own `/v1/...` paths without doubling the segment.
/// A `/v1` that is part of the host is left alone.
pub fn normalized_base_url(base: &str) -> &str {
    let trimmed = base.trim_end_matches('/');
    let Some(stripped) = trimmed.strip_suffix("/v1") else {
        return trimmed;
    };
    match trimmed.find("://") {
        Some(scheme_end) if !trimmed[scheme_end + 3..].contains('/') => trimmed,
        _ => stripped,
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

    fn translate_batch_with_brief(
        &self,
        cfg: &AppConfig,
        cues: &[SrtEntry],
        _brief: Option<&str>,
    ) -> Result<Vec<SrtEntry>, String> {
        self.translate_batch(cfg, cues)
    }

    fn generate_brief(
        &self,
        _cfg: &AppConfig,
        _title: &str,
        _opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        Err("Translation Brief generation is not supported by this translator".to_string())
    }

    fn translate_batch_with_budgets(
        &self,
        cfg: &AppConfig,
        cues: &[SrtEntry],
        brief: Option<&str>,
        _budgets: &[UtteranceBudget],
    ) -> Result<Vec<SrtEntry>, String> {
        self.translate_batch_with_brief(cfg, cues, brief)
    }

    fn repair_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        _requests: &[RepairRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        Err("budget repair is not supported by this translator".to_string())
    }

    fn critique_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        _requests: &[CriticRequest],
    ) -> Result<Vec<CriticFinding>, String> {
        Err("critic pass is not supported by this translator".to_string())
    }

    fn guided_retranslate_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        _requests: &[GuidedRetranslationRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        Err("guided retranslation is not supported by this translator".to_string())
    }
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

/// Seam 3: Audio decoding, time-stretching, probing, and encoding.
pub trait AudioProcessor: Sync {
    fn decode_pcm_s16le(&self, raw_bytes: &[u8], atempo: Option<f32>) -> Result<Vec<i16>, String>;
    fn encode_m4a(&self, pcm_samples: &[i16], out_path: &Path) -> Result<(), String>;
    fn probe_duration_ms(&self, video_path: Option<&Path>, fallback_ms: u64) -> u64;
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
    let url = cfg.ninerouter_url.trim().to_ascii_lowercase();
    let is_localhost = url.contains("localhost") || url.contains("127.0.0.1");
    if !is_localhost && cfg.ninerouter_key.trim().is_empty() {
        return Err(
            "Thiếu API Key cho endpoint không phải localhost — vui lòng nhập API Key trong tab Cài đặt trước khi chạy."
                .to_string(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::normalized_base_url;

    #[test]
    fn normalized_base_url_keeps_origin_only_bases() {
        assert_eq!(normalized_base_url("http://h"), "http://h");
        assert_eq!(normalized_base_url("http://h/"), "http://h");
        assert_eq!(
            normalized_base_url("http://localhost:20128"),
            "http://localhost:20128"
        );
    }

    #[test]
    fn normalized_base_url_strips_one_trailing_v1_segment() {
        assert_eq!(
            normalized_base_url("http://localhost:20128/v1"),
            "http://localhost:20128"
        );
        assert_eq!(
            normalized_base_url("http://localhost:20128/v1/"),
            "http://localhost:20128"
        );
        assert_eq!(
            normalized_base_url("http://localhost:20128/v1///"),
            "http://localhost:20128"
        );
        assert_eq!(normalized_base_url("http://h/api/v1"), "http://h/api");
        assert_eq!(normalized_base_url("http://h/v1/v1"), "http://h/v1");
    }

    #[test]
    fn normalized_base_url_leaves_hosts_containing_v1_alone() {
        assert_eq!(
            normalized_base_url("http://v1.local:20128"),
            "http://v1.local:20128"
        );
        assert_eq!(normalized_base_url("http://v1"), "http://v1");
    }
}
