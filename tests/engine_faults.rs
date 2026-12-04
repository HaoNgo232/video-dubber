use video_dubber::cli::{run_cli_with_engine, CliArgs};
use video_dubber::engine::{DubEngine, FALLBACK_TTS_MODEL, SAMPLE_RATE};
use video_dubber::seams::{
    AppConfig, AudioProcessor, HttpError, LessonItem, PcmSink, Translator, TtsEngine,
};
use video_dubber::srt::{parse_srt_file, SrtEntry};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "video_dubber_faults_{}_{}_{}",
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

fn write_sample_srt(path: &Path, cue_count: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut content = String::new();
    for i in 0..cue_count {
        let start_sec = i * 3;
        let end_sec = start_sec + 2;
        content.push_str(&format!(
            "{}\n00:00:{:02},000 --> 00:00:{:02},500\nEnglish line {}\n\n",
            i + 1,
            start_sec,
            end_sec,
            i + 1
        ));
    }
    fs::write(path, content).unwrap();
}

fn make_lesson(root: &Path, name: &str, cue_count: usize) -> LessonItem {
    let srt_path = root.join("input").join(format!("{}.srt", name));
    let out_srt_path = root.join("output").join(format!("{}.vi.srt", name));
    let out_audio_path = root.join("output").join(format!("{}.vi.m4a", name));
    write_sample_srt(&srt_path, cue_count);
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

fn test_config(root: &Path) -> AppConfig {
    AppConfig {
        ninerouter_url: "http://127.0.0.1:0".to_string(),
        ninerouter_key: "test-key".to_string(),
        chat_model: "fake-chat".to_string(),
        tts_model: "google-tts/vi".to_string(),
        input_dir: root.join("input").to_string_lossy().to_string(),
        output_dir: root.join("output").to_string_lossy().to_string(),
        max_speed: 1.4,
        concurrency: 1,
        vieneu_url: "http://127.0.0.1:0".to_string(),
        ..AppConfig::default()
    }
}

enum TranslatorMode {
    Ok,
    Err(String),
    FewerCues,
    MoreCues,
    CancelAfterFirstBatch(Arc<AtomicBool>),
}

struct FakeTranslator {
    mode: TranslatorMode,
    calls: AtomicUsize,
}

impl FakeTranslator {
    fn ok() -> Self {
        Self {
            mode: TranslatorMode::Ok,
            calls: AtomicUsize::new(0),
        }
    }

    fn with_mode(mode: TranslatorMode) -> Self {
        Self {
            mode,
            calls: AtomicUsize::new(0),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }
}

impl Translator for FakeTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        match &self.mode {
            TranslatorMode::Ok => Ok(cues
                .iter()
                .map(|c| SrtEntry {
                    index: c.index,
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                    text: format!("[VI] {}", c.text),
                })
                .collect()),
            TranslatorMode::Err(msg) => Err(msg.clone()),
            TranslatorMode::FewerCues => {
                let take = cues.len().saturating_sub(1);
                Ok(cues[..take].to_vec())
            }
            TranslatorMode::MoreCues => {
                let mut out = cues.to_vec();
                if let Some(first) = cues.first() {
                    out.push(first.clone());
                }
                Ok(out)
            }
            TranslatorMode::CancelAfterFirstBatch(flag) => {
                flag.store(true, Ordering::Relaxed);
                Ok(cues.to_vec())
            }
        }
    }
}

type TtsHandler = Box<dyn Fn(&str, &str, usize) -> Result<Vec<u8>, HttpError> + Send + Sync>;

struct FakeTtsEngine {
    handler: TtsHandler,
    calls: Mutex<Vec<(String, String)>>,
}

impl FakeTtsEngine {
    fn ok() -> Self {
        Self::with_handler(|_model, _text, _idx| Ok(vec![1, 2, 3, 4]))
    }

    fn with_handler<F>(f: F) -> Self
    where
        F: Fn(&str, &str, usize) -> Result<Vec<u8>, HttpError> + Send + Sync + 'static,
    {
        Self {
            handler: Box::new(f),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn recorded_calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().clone()
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl TtsEngine for FakeTtsEngine {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        model: &str,
        text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        let mut calls = self.calls.lock().unwrap();
        let idx = calls.len();
        calls.push((model.to_string(), text.to_string()));
        drop(calls);
        (self.handler)(model, text, idx)
    }
}

struct FakeAudioProcessor {
    normal_samples: usize,
    stretched_samples: Option<usize>,
    probe_dur_ms: Option<u64>,
    custom_pcm: Option<Vec<i16>>,
    decode_calls: Mutex<Vec<Option<f32>>>,
    encode_calls: Arc<Mutex<Vec<(usize, PathBuf)>>>,
    max_chunk: Arc<AtomicUsize>,
}

struct FakePcmSink {
    out_path: PathBuf,
    total: usize,
    encode_calls: Arc<Mutex<Vec<(usize, PathBuf)>>>,
    max_chunk: Arc<AtomicUsize>,
}

impl PcmSink for FakePcmSink {
    fn write(&mut self, samples: &[i16]) -> Result<(), String> {
        self.total += samples.len();
        self.max_chunk.fetch_max(samples.len(), Ordering::Relaxed);
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<(), String> {
        if let Some(parent) = self.out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&self.out_path, b"FAKE_M4A").map_err(|e| e.to_string())?;
        self.encode_calls
            .lock()
            .unwrap()
            .push((self.total, self.out_path));
        Ok(())
    }
}

impl FakeAudioProcessor {
    fn new(normal_samples: usize) -> Self {
        Self {
            normal_samples,
            stretched_samples: None,
            probe_dur_ms: None,
            custom_pcm: None,
            decode_calls: Mutex::new(Vec::new()),
            encode_calls: Arc::new(Mutex::new(Vec::new())),
            max_chunk: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn with_pcm(pcm: Vec<i16>) -> Self {
        Self {
            normal_samples: pcm.len(),
            stretched_samples: None,
            probe_dur_ms: None,
            custom_pcm: Some(pcm),
            decode_calls: Mutex::new(Vec::new()),
            encode_calls: Arc::new(Mutex::new(Vec::new())),
            max_chunk: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn decode_calls(&self) -> Vec<Option<f32>> {
        self.decode_calls.lock().unwrap().clone()
    }

    fn encode_calls(&self) -> Vec<(usize, PathBuf)> {
        self.encode_calls.lock().unwrap().clone()
    }

    fn max_chunk(&self) -> usize {
        self.max_chunk.load(Ordering::Relaxed)
    }
}

impl AudioProcessor for FakeAudioProcessor {
    fn decode_pcm_s16le(
        &self,
        _raw_bytes: &[u8],
        atempo: Option<f32>,
        _cancel_flag: &AtomicBool,
    ) -> Result<Vec<i16>, String> {
        self.decode_calls.lock().unwrap().push(atempo);
        if atempo.is_none() {
            if let Some(pcm) = &self.custom_pcm {
                return Ok(pcm.clone());
            }
        }
        let len = match atempo {
            Some(factor) => self
                .stretched_samples
                .unwrap_or_else(|| ((self.normal_samples as f32) / factor) as usize),
            None => self.normal_samples,
        };
        Ok(vec![1000i16; len])
    }

    fn open_m4a_encoder(&self, out_path: &Path) -> Result<Box<dyn PcmSink>, String> {
        Ok(Box::new(FakePcmSink {
            out_path: out_path.to_path_buf(),
            total: 0,
            encode_calls: Arc::clone(&self.encode_calls),
            max_chunk: Arc::clone(&self.max_chunk),
        }))
    }

    fn probe_duration_ms(
        &self,
        _video_path: Option<&Path>,
        fallback_ms: u64,
        _cancel_flag: &AtomicBool,
    ) -> u64 {
        self.probe_dur_ms.unwrap_or(fallback_ms)
    }
}

/// Blocks in decode until the shared cancel flag flips, then fails like a
/// killed child would. Proves the live flag reaches the audio seam.
struct NoopPcmSink;

impl PcmSink for NoopPcmSink {
    fn write(&mut self, _samples: &[i16]) -> Result<(), String> {
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<(), String> {
        Ok(())
    }
}

struct CancelBlockingAudio {
    entered: Arc<AtomicBool>,
}

impl AudioProcessor for CancelBlockingAudio {
    fn decode_pcm_s16le(
        &self,
        _raw_bytes: &[u8],
        _atempo: Option<f32>,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<i16>, String> {
        self.entered.store(true, Ordering::SeqCst);
        let start = std::time::Instant::now();
        while !cancel_flag.load(Ordering::Relaxed) {
            if start.elapsed() > std::time::Duration::from_secs(10) {
                return Err("test timeout waiting for cancel".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err("Đã dừng theo yêu cầu".to_string())
    }

    fn open_m4a_encoder(&self, _out_path: &Path) -> Result<Box<dyn PcmSink>, String> {
        Ok(Box::new(NoopPcmSink))
    }

    fn probe_duration_ms(
        &self,
        _video_path: Option<&Path>,
        fallback_ms: u64,
        _cancel_flag: &AtomicBool,
    ) -> u64 {
        fallback_ms
    }
}

fn make_engine<'a>(
    translator: &'a FakeTranslator,
    tts: &'a FakeTtsEngine,
    audio: &'a FakeAudioProcessor,
) -> DubEngine<'a> {
    let mut engine = DubEngine::new(translator, tts, audio);
    engine.retry_delay_ms = 0;
    engine
}

#[test]
fn test_happy_path_full_dubbing() {
    let tmp = TempDirGuard::new("happy_path");
    let cfg = test_config(tmp.path());
    let lesson = make_lesson(tmp.path(), "lesson_01", 2);

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();
    let audio = FakeAudioProcessor::new(SAMPLE_RATE); // 1.0s per utterance
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let mut logs = Vec::new();
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |m| {
        logs.push(m.to_string())
    });

    assert_eq!(res.status, "done");
    assert_eq!(res.error, None);
    assert_eq!(res.translated_cues, 2);
    assert_eq!(res.synthesized_utterances, 2);
    assert_eq!(translator.call_count(), 1);
    assert_eq!(tts.call_count(), 2);
    assert_eq!(audio.encode_calls().len(), 1);
    assert!(lesson.out_srt_path.exists());
    assert!(lesson.out_audio_path.exists());

    let parsed_vi = parse_srt_file(&lesson.out_srt_path).unwrap();
    assert_eq!(parsed_vi.len(), 2);
    assert!(parsed_vi[0].text.starts_with("[VI] "));
}

#[test]
fn long_timeline_streams_with_bounded_chunks() {
    let tmp = TempDirGuard::new("long_timeline");
    let cfg = test_config(tmp.path());
    let lesson = make_lesson(tmp.path(), "lesson_long", 1);

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();
    let mut audio = FakeAudioProcessor::new(SAMPLE_RATE); // 1s utterance
    let four_hours_ms = 4 * 60 * 60 * 1000u64;
    audio.probe_dur_ms = Some(four_hours_ms);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |_| {});

    assert_eq!(res.status, "done");
    assert_eq!(res.error, None);

    let encode_calls = audio.encode_calls();
    assert_eq!(encode_calls.len(), 1);
    let expected_samples =
        ((four_hours_ms as f64 / 1000.0) * SAMPLE_RATE as f64) as usize + SAMPLE_RATE;
    assert_eq!(
        encode_calls[0].0, expected_samples,
        "timeline must still cover the full video duration plus tail"
    );
    let bound = SAMPLE_RATE * 30;
    assert!(
        audio.max_chunk() <= bound,
        "peak PCM chunk {} exceeded configured bound {}",
        audio.max_chunk(),
        bound
    );
}

#[test]
fn test_only_translate_skips_tts_and_audio() {
    let tmp = TempDirGuard::new("only_translate");
    let cfg = test_config(tmp.path());
    let lesson = make_lesson(tmp.path(), "lesson_01", 2);

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, true, &cancel, &mut |_| {});

    assert_eq!(res.status, "translated");
    assert_eq!(res.error, None);
    assert_eq!(res.translated_cues, 2);
    assert_eq!(res.synthesized_utterances, 0);
    assert_eq!(translator.call_count(), 1);
    assert_eq!(tts.call_count(), 0);
    assert_eq!(audio.encode_calls().len(), 0);
    assert!(lesson.out_srt_path.exists());
    assert!(!lesson.out_audio_path.exists());
}

#[test]
fn test_resume_skips_existing_outputs() {
    let tmp = TempDirGuard::new("resume_skip");
    let cfg = test_config(tmp.path());
    let lesson = make_lesson(tmp.path(), "lesson_01", 2);

    // Pre-create both .vi.srt and .vi.m4a
    write_sample_srt(&lesson.out_srt_path, 2);
    fs::create_dir_all(lesson.out_audio_path.parent().unwrap()).unwrap();
    fs::write(&lesson.out_audio_path, vec![0xAA; 1024]).unwrap();

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |_| {});

    assert_eq!(res.status, "done");
    assert_eq!(res.error, None);
    assert_eq!(res.translated_cues, 2);
    assert_eq!(res.synthesized_utterances, 0);
    assert_eq!(translator.call_count(), 0);
    assert_eq!(tts.call_count(), 0);
    assert_eq!(audio.encode_calls().len(), 0);
}

#[test]
fn test_fault_translator_http_error_and_mismatched_cues() {
    let tmp = TempDirGuard::new("translator_faults");
    let cfg = test_config(tmp.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let tts = FakeTtsEngine::ok();
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);

    // 1. HTTP error from translator
    let lesson_err = make_lesson(tmp.path(), "lesson_http_err", 2);
    let translator_err =
        FakeTranslator::with_mode(TranslatorMode::Err("HTTP 502 Bad Gateway".to_string()));
    let engine_err = make_engine(&translator_err, &tts, &audio);
    let res_err = engine_err.process_lesson(&cfg, &lesson_err, false, &cancel, &mut |_| {});
    assert_eq!(res_err.status, "error");
    assert_eq!(res_err.error.as_deref(), Some("HTTP 502 Bad Gateway"));
    assert!(!lesson_err.out_srt_path.exists());

    // 2. Fewer cues returned than input
    let lesson_fewer = make_lesson(tmp.path(), "lesson_fewer", 2);
    let translator_fewer = FakeTranslator::with_mode(TranslatorMode::FewerCues);
    let engine_fewer = make_engine(&translator_fewer, &tts, &audio);
    let res_fewer = engine_fewer.process_lesson(&cfg, &lesson_fewer, false, &cancel, &mut |_| {});
    assert_eq!(res_fewer.status, "error");
    let err_msg = res_fewer.error.as_deref().unwrap_or("");
    assert!(
        err_msg.contains("không khớp"),
        "unexpected error message: {}",
        err_msg
    );
    assert!(!lesson_fewer.out_srt_path.exists());

    // 3. More cues returned than input
    let lesson_more = make_lesson(tmp.path(), "lesson_more", 2);
    let translator_more = FakeTranslator::with_mode(TranslatorMode::MoreCues);
    let engine_more = make_engine(&translator_more, &tts, &audio);
    let res_more = engine_more.process_lesson(&cfg, &lesson_more, false, &cancel, &mut |_| {});
    assert_eq!(res_more.status, "error");
    assert!(res_more
        .error
        .as_deref()
        .unwrap_or("")
        .contains("không khớp"));
    assert_eq!(tts.call_count(), 0);
}

#[test]
fn test_fault_tts_429_triggers_fallback_and_persists_model() {
    let tmp = TempDirGuard::new("tts_429_fallback");
    let mut cfg = test_config(tmp.path());
    cfg.tts_model = "google-tts/vi".to_string();
    let lesson = make_lesson(tmp.path(), "lesson_01", 2);

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::with_handler(|model, _text, _idx| {
        if model == "google-tts/vi" {
            Err(HttpError {
                status_code: 429,
                message: "429 Too Many Requests".to_string(),
            })
        } else if model == FALLBACK_TTS_MODEL {
            Ok(vec![9, 9, 9])
        } else {
            Err(HttpError {
                status_code: 400,
                message: format!("Unexpected model: {}", model),
            })
        }
    });
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |_| {});

    assert_eq!(res.status, "done");
    assert_eq!(res.error, None);
    assert_eq!(res.active_tts_model, FALLBACK_TTS_MODEL);
    assert_eq!(res.synthesized_utterances, 2);

    // 2 primary retries on utterance 0 + 1 fallback on utterance 0 + 1 fallback on utterance 1
    let calls = tts.recorded_calls();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0].0, "google-tts/vi");
    assert_eq!(calls[1].0, "google-tts/vi");
    assert_eq!(calls[2].0, FALLBACK_TTS_MODEL);
    assert_eq!(calls[3].0, FALLBACK_TTS_MODEL);
}

#[test]
fn test_fault_tts_401_non_retryable_fails_immediately_without_fallback() {
    let tmp = TempDirGuard::new("tts_401");
    let mut cfg = test_config(tmp.path());
    cfg.tts_model = "google-tts/vi".to_string();
    let lesson = make_lesson(tmp.path(), "lesson_01", 2);

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::with_handler(|_model, _text, _idx| {
        Err(HttpError {
            status_code: 401,
            message: "401 Unauthorized".to_string(),
        })
    });
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |_| {});

    assert_eq!(res.status, "error");
    assert_eq!(res.error.as_deref(), Some("401 Unauthorized"));
    assert_eq!(res.active_tts_model, "google-tts/vi");
    assert_eq!(tts.call_count(), 1);
    assert!(!lesson.out_audio_path.exists());
}

#[test]
fn test_fault_tts_primary_429_and_fallback_500_returns_error() {
    let tmp = TempDirGuard::new("tts_both_fail");
    let mut cfg = test_config(tmp.path());
    cfg.tts_model = "google-tts/vi".to_string();
    let lesson = make_lesson(tmp.path(), "lesson_01", 1);

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::with_handler(|model, _text, _idx| {
        if model == "google-tts/vi" {
            Err(HttpError {
                status_code: 429,
                message: "429 Rate Limit".to_string(),
            })
        } else {
            Err(HttpError {
                status_code: 500,
                message: "500 Fallback Down".to_string(),
            })
        }
    });
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |_| {});

    assert_eq!(res.status, "error");
    assert_eq!(res.error.as_deref(), Some("500 Fallback Down"));
    assert_eq!(res.active_tts_model, FALLBACK_TTS_MODEL);
    // 2 primary attempts + 3 fallback attempts
    assert_eq!(tts.call_count(), 5);
    assert!(!lesson.out_audio_path.exists());
}

#[test]
fn test_fault_audio_longer_than_window_triggers_clamped_atempo_and_clamps_buffer() {
    let tmp = TempDirGuard::new("audio_atempo_clamp");
    let mut cfg = test_config(tmp.path());
    // Set above 1.5 to also verify engine clamps max_speed to 1.5
    cfg.max_speed = 1.8;

    // 1 cue: 0ms -> 2500ms; fallback probe duration = 4500ms -> allowed_ms = 4470ms
    // Return 10 seconds of PCM (480_000 samples) so dur_ms (10000) > allowed_ms (4470)
    // Required speed ~2.23x, clamped to 1.5x.
    // Even if stretched decode still returns 480_000 samples (longer than timeline),
    // write_len must clamp cleanly without panic/overflow.
    let lesson = make_lesson(tmp.path(), "lesson_01", 1);
    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();
    let mut audio = FakeAudioProcessor::new(SAMPLE_RATE * 10);
    audio.stretched_samples = Some(SAMPLE_RATE * 10);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |_| {});

    assert_eq!(res.status, "done");
    assert_eq!(res.error, None);

    let decode_calls = audio.decode_calls();
    assert_eq!(decode_calls.len(), 2);
    assert_eq!(decode_calls[0], None);
    let atempo = decode_calls[1].expect("expected Some(atempo) on second decode");
    assert!(
        (atempo - 1.5).abs() < 1e-5,
        "expected atempo clamped to 1.5, got {}",
        atempo
    );

    let encode_calls = audio.encode_calls();
    assert_eq!(encode_calls.len(), 1);
    // fallback_dur = 2500 + 2000 = 4500ms -> total_samples = 4.5 * 48000 + 48000 = 264_000
    let expected_timeline_samples = (4.5 * SAMPLE_RATE as f64) as usize + SAMPLE_RATE;
    assert_eq!(encode_calls[0].0, expected_timeline_samples);
}

#[test]
fn test_fault_cancellation_mid_lesson_tts_and_translate() {
    let tmp = TempDirGuard::new("cancel_mid_lesson");
    let cfg = test_config(tmp.path());

    // 1. Cancel mid-TTS after 1st utterance
    let lesson_tts = make_lesson(tmp.path(), "lesson_cancel_tts", 2);
    let cancel_tts = Arc::new(AtomicBool::new(false));
    let cancel_tts_clone = Arc::clone(&cancel_tts);
    let translator_ok = FakeTranslator::ok();
    let tts_cancel = FakeTtsEngine::with_handler(move |_model, _text, _idx| {
        cancel_tts_clone.store(true, Ordering::Relaxed);
        Ok(vec![1, 2, 3])
    });
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);
    let engine = make_engine(&translator_ok, &tts_cancel, &audio);

    let res_tts = engine.process_lesson(&cfg, &lesson_tts, false, &cancel_tts, &mut |_| {});
    assert_eq!(res_tts.status, "cancelled");
    assert_eq!(res_tts.synthesized_utterances, 1);
    assert!(!lesson_tts.out_audio_path.exists());

    // 2. Cancel mid-translation between batch 1 (30 cues) and batch 2 (5 cues)
    let lesson_tr = make_lesson(tmp.path(), "lesson_cancel_tr", 35);
    let cancel_tr = Arc::new(AtomicBool::new(false));
    let translator_cancel =
        FakeTranslator::with_mode(TranslatorMode::CancelAfterFirstBatch(Arc::clone(&cancel_tr)));
    let tts_ok = FakeTtsEngine::ok();
    let engine_tr = make_engine(&translator_cancel, &tts_ok, &audio);

    let res_tr = engine_tr.process_lesson(&cfg, &lesson_tr, false, &cancel_tr, &mut |_| {});
    assert_eq!(res_tr.status, "cancelled");
    assert_eq!(res_tr.translated_cues, 30);
    assert_eq!(translator_cancel.call_count(), 1);
    assert_eq!(tts_ok.call_count(), 0);
}

#[test]
fn test_cli_run_with_engine_filter_limit_only_translate_and_exit_codes() {
    let tmp = TempDirGuard::new("cli_runner");
    let input_dir = tmp.path().join("input");
    let output_dir = tmp.path().join("output");
    write_sample_srt(&input_dir.join("01_intro.srt"), 1);
    write_sample_srt(&input_dir.join("02_setup.srt"), 1);
    write_sample_srt(&input_dir.join("03_setup_advanced.srt"), 1);

    let base_args = || CliArgs {
        cli: true,
        input: Some(input_dir.to_string_lossy().to_string()),
        output: Some(output_dir.to_string_lossy().to_string()),
        url: Some("http://127.0.0.1:0".to_string()),
        key: Some("test-key".to_string()),
        chat_model: Some("fake-chat".to_string()),
        tts_model: Some("google-tts/vi".to_string()),
        tts_url: None,
        tts_key: None,
        tts_voice: None,
        max_speed: Some(1.4),
        filter: None,
        only_translate: false,
        limit: None,
        json: true,
        jobs: Some(1),
        serve: false,
        port: None,
        tray: false,
    };

    // 1. Empty filter match -> exit code 1
    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();
    let audio = FakeAudioProcessor::new(SAMPLE_RATE);
    let engine = make_engine(&translator, &tts, &audio);

    let mut args_empty = base_args();
    args_empty.filter = Some("does_not_exist".to_string());
    assert_eq!(run_cli_with_engine(&args_empty, &engine), 1);
    assert_eq!(translator.call_count(), 0);

    // 2. --filter "setup" --limit 1 --only-translate -> exit code 0, 1 translated, 0 TTS
    let mut args_tr = base_args();
    args_tr.filter = Some("setup".to_string());
    args_tr.limit = Some(1);
    args_tr.only_translate = true;
    assert_eq!(run_cli_with_engine(&args_tr, &engine), 0);
    assert_eq!(translator.call_count(), 1);
    assert_eq!(tts.call_count(), 0);
    assert!(output_dir.join("02_setup.vi.srt").exists());
    assert!(!output_dir.join("02_setup.vi.m4a").exists());
    assert!(!output_dir.join("03_setup_advanced.vi.srt").exists());

    // 3. Full run with --filter "intro" -> exit code 0, produces both .vi.srt and .vi.m4a
    let mut args_full = base_args();
    args_full.filter = Some("intro".to_string());
    assert_eq!(run_cli_with_engine(&args_full, &engine), 0);
    assert!(output_dir.join("01_intro.vi.srt").exists());
    assert!(output_dir.join("01_intro.vi.m4a").exists());

    // 4. Parallel run with --jobs 3 across remaining setup lessons
    let mut args_parallel = base_args();
    args_parallel.jobs = Some(3);
    assert_eq!(run_cli_with_engine(&args_parallel, &engine), 0);
    assert!(output_dir.join("03_setup_advanced.vi.srt").exists());
    assert!(output_dir.join("03_setup_advanced.vi.m4a").exists());
}

#[test]
fn test_internal_silence_compression_avoids_atempo() {
    let tmp = TempDirGuard::new("silence_compress_avoids_atempo");
    let cfg = test_config(tmp.path());

    // Allowed window for cue 0 is ~1000ms - 30ms = 970ms (~46,560 samples)
    let lesson = make_lesson(tmp.path(), "lesson_pause", 2);
    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();

    // Audio has 350ms speech + 500ms internal pause + 350ms speech = 1200ms (> 970ms)
    // Compressing the 500ms pause down to ~270ms makes it fit inside 970ms WITHOUT calling atempo!
    let mut pause_pcm = Vec::new();
    pause_pcm.extend(vec![3000i16; (SAMPLE_RATE * 350) / 1000]);
    pause_pcm.extend(vec![0i16; (SAMPLE_RATE * 500) / 1000]);
    pause_pcm.extend(vec![3000i16; (SAMPLE_RATE * 350) / 1000]);

    let audio = FakeAudioProcessor::with_pcm(pause_pcm);
    let engine = make_engine(&translator, &tts, &audio);

    let cancel = Arc::new(AtomicBool::new(false));
    let res = engine.process_lesson(&cfg, &lesson, false, &cancel, &mut |_| {});

    assert_eq!(res.status, "done");
    assert_eq!(res.error, None);

    // Every decode_pcm_s16le call must have atempo == None (never needed speed-up)
    let decode_calls = audio.decode_calls();
    assert_eq!(decode_calls.len(), 2);
    assert!(decode_calls.iter().all(|c| c.is_none()), "Expected no atempo calls, got: {:?}", decode_calls);
}

#[test]
fn test_two_stage_pipeline_translation_advances_while_tts_blocked() {
    let tmp = TempDirGuard::new("two_stage_overlap");
    let mut cfg = test_config(tmp.path());
    cfg.concurrency = 3;
    cfg.tts_model = "edge-tts/vi-VN-NamMinhNeural".to_string();

    let lessons = vec![
        make_lesson(tmp.path(), "lesson_0", 1),
        make_lesson(tmp.path(), "lesson_1", 1),
        make_lesson(tmp.path(), "lesson_2", 1),
    ];

    let translated_count = Arc::new(AtomicUsize::new(0));
    let tc_clone = translated_count.clone();
    struct CountingTranslator(Arc<AtomicUsize>);
    impl Translator for CountingTranslator {
        fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(cues.iter().map(|c| SrtEntry { text: format!("vi: {}", c.text), ..c.clone() }).collect())
        }
    }

    let translator = CountingTranslator(tc_clone);
    let tts = FakeTtsEngine::with_handler(move |_model, text, _idx| {
        if text.contains("Line 1") {
            for _ in 0..200 {
                if translated_count.load(Ordering::SeqCst) >= 3 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(
                translated_count.load(Ordering::SeqCst) >= 3,
                "Expected translation pool to finish all 3 lessons while TTS was blocked"
            );
        }
        Ok(vec![1, 2, 3])
    });
    let audio = FakeAudioProcessor::new(SAMPLE_RATE / 2);
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let cancel = Arc::new(AtomicBool::new(false));
    let results = engine.process_course(&cfg, &lessons, false, &cancel, &|_| {});
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|r| r.status == "done" && r.error.is_none()));
}

#[test]
fn test_two_stage_pipeline_clamps_tts_workers_for_vieneu_and_google() {
    assert_eq!(DubEngine::tts_workers_for_model("edge-tts/vi-VN-NamMinhNeural", 3), 3);
    assert_eq!(DubEngine::tts_workers_for_model("vieneu-tts", 3), 1);
    assert_eq!(DubEngine::tts_workers_for_model("google-tts/vi", 3), 1);

    let tmp = TempDirGuard::new("two_stage_clamp");
    let mut cfg = test_config(tmp.path());
    cfg.concurrency = 3;
    cfg.tts_model = "vieneu-tts".to_string();

    let lessons = vec![
        make_lesson(tmp.path(), "lesson_0", 1),
        make_lesson(tmp.path(), "lesson_1", 1),
        make_lesson(tmp.path(), "lesson_2", 1),
    ];

    let active_tts = Arc::new(AtomicUsize::new(0));
    let max_active_tts = Arc::new(AtomicUsize::new(0));
    let a_clone = active_tts.clone();
    let m_clone = max_active_tts.clone();

    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::with_handler(move |_model, _text, _idx| {
        let cur = a_clone.fetch_add(1, Ordering::SeqCst) + 1;
        m_clone.fetch_max(cur, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(15));
        a_clone.fetch_sub(1, Ordering::SeqCst);
        Ok(vec![1, 2, 3])
    });
    let audio = FakeAudioProcessor::new(SAMPLE_RATE / 2);
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let cancel = Arc::new(AtomicBool::new(false));
    let results = engine.process_course(&cfg, &lessons, false, &cancel, &|_| {});
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|r| r.status == "done"));
    assert_eq!(max_active_tts.load(Ordering::SeqCst), 1);
}

#[test]
fn test_two_stage_pipeline_isolates_translation_error_and_cancels_cleanly() {
    let tmp = TempDirGuard::new("two_stage_err_cancel");
    let mut cfg = test_config(tmp.path());
    cfg.concurrency = 3;

    let lessons = vec![
        make_lesson(tmp.path(), "lesson_0_ok", 1),
        make_lesson(tmp.path(), "lesson_1_fail", 1),
        make_lesson(tmp.path(), "lesson_2_ok", 1),
    ];
    fs::write(
        &lessons[1].srt_path,
        "1\n00:00:00,000 --> 00:00:02,500\nFAIL_ME\n\n",
    )
    .unwrap();

    struct SelectiveTranslator;
    impl Translator for SelectiveTranslator {
        fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
            if cues.iter().any(|c| c.text.contains("FAIL_ME")) {
                return Err("Simulated batch error".to_string());
            }
            Ok(cues.iter().map(|c| SrtEntry { text: format!("vi: {}", c.text), ..c.clone() }).collect())
        }
    }

    let translator = SelectiveTranslator;
    let tts = FakeTtsEngine::ok();
    let audio = FakeAudioProcessor::new(SAMPLE_RATE / 2);
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;

    let cancel = Arc::new(AtomicBool::new(false));
    let results = engine.process_course(&cfg, &lessons, false, &cancel, &|_| {});
    assert_eq!(results.len(), 3);
    let done_count = results.iter().filter(|r| r.status == "done").count();
    let err_count = results.iter().filter(|r| r.status == "error").count();
    assert_eq!(done_count, 2);
    assert_eq!(err_count, 1);

    let cancel_now = Arc::new(AtomicBool::new(true));
    let cancelled_res = engine.process_course(&cfg, &lessons, false, &cancel_now, &|_| {});
    assert_eq!(cancelled_res.len(), 3);
    assert!(cancelled_res.iter().all(|r| r.status == "cancelled"));
}

#[test]
fn stop_reaches_in_flight_audio_worker_promptly() {
    let tmp = TempDirGuard::new("cancel_audio");
    let cfg = test_config(tmp.path());
    let lesson = make_lesson(tmp.path(), "lesson_cancel", 2);
    let translator = FakeTranslator::ok();
    let tts = FakeTtsEngine::ok();
    let entered = Arc::new(AtomicBool::new(false));
    let audio = CancelBlockingAudio {
        entered: entered.clone(),
    };
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = cancel.clone();

    let (elapsed, res) = std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            engine.process_lesson(&cfg, &lesson, false, &cancel_bg, &mut |_| {})
        });
        let wait_start = std::time::Instant::now();
        while !entered.load(Ordering::SeqCst) {
            assert!(
                wait_start.elapsed() < std::time::Duration::from_secs(10),
                "worker never reached audio decode"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let stop_start = std::time::Instant::now();
        cancel.store(true, Ordering::SeqCst);
        let res = worker.join().expect("worker panicked");
        (stop_start.elapsed(), res)
    });

    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "stop took {:?}",
        elapsed
    );
    assert_ne!(res.status, "done");
}
