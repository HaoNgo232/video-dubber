use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use video_dubber::adapters::HttpTranslator;
use video_dubber::engine::{
    budgets_for_entries, check_budgets, count_syllables, repair_over_budget, BudgetRepair,
    rewrap_display_text, DubEngine, DEFAULT_SYLLABLES_PER_SEC,
};
use video_dubber::seams::{
    AppConfig, AudioProcessor, LessonItem, RepairRequest, RepairStage, Translator, TtsEngine,
    UtteranceBudget,
};
use video_dubber::server::CompanionServer;
use video_dubber::srt::{parse_srt_file, SrtEntry};

const LONG_SOURCE_MARKER: &str = "LONG";
const LONG_VI: &str = "đây là câu dịch chứa số 42 và không nên cắt bỏ phần nào cả trong câu dịch này hôm nay thêm một chút nữa cho đủ dài hơn";
const REPAIRED_VI: &str = "Số 42 không đổi.";
const SHORT_VI: &str = "Ngắn gọn.";

fn entry(index: usize, start_ms: u64, end_ms: u64, text: &str) -> SrtEntry {
    SrtEntry {
        index,
        start_ms,
        end_ms,
        text: text.to_string(),
        tts_text: None,
        speaker: None,
    }
}

fn budget(spoken_syllables: usize) -> UtteranceBudget {
    UtteranceBudget {
        window_ms: 4000,
        display_chars: 68,
        spoken_syllables,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RepairMode {
    Shortens,
    DropsNumberThenShortens,
    AlwaysLong,
    Fails,
}

struct FakeBudgetTranslator {
    mode: RepairMode,
    repair_requests: Mutex<Vec<(usize, RepairStage)>>,
    budgets_seen: Mutex<Vec<Vec<UtteranceBudget>>>,
}

impl FakeBudgetTranslator {
    fn new(mode: RepairMode) -> Self {
        Self {
            mode,
            repair_requests: Mutex::new(Vec::new()),
            budgets_seen: Mutex::new(Vec::new()),
        }
    }

    fn scripted(&self, cues: &[SrtEntry]) -> Vec<SrtEntry> {
        cues.iter()
            .map(|c| {
                let mut out = c.clone();
                out.text = if c.text.contains(LONG_SOURCE_MARKER) {
                    let base = LONG_VI.repeat(5);
                    base.trim().to_string()
                } else if c.text.contains("NINE") {
                    "một hai ba bốn năm sáu bảy tám chín".to_string()
                } else {
                    SHORT_VI.to_string()
                };
                out
            })
            .collect()
    }
}

impl Translator for FakeBudgetTranslator {
    fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        Ok(self.scripted(cues))
    }

    fn translate_batch_with_budgets(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
        _brief: Option<&str>,
        budgets: &[UtteranceBudget],
    ) -> Result<Vec<SrtEntry>, String> {
        self.budgets_seen
            .lock()
            .unwrap()
            .push(budgets.to_vec());
        Ok(self.scripted(cues))
    }

    fn generate_brief(
        &self,
        _cfg: &AppConfig,
        _title: &str,
        _opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        Ok(
            "Style: neutral.\nNever drop: negations, numbers, names."
                .to_string(),
        )
    }

    fn repair_batch(
        &self,
        _cfg: &AppConfig,
        _brief: Option<&str>,
        requests: &[RepairRequest],
    ) -> Result<Vec<SrtEntry>, String> {
        if self.mode == RepairMode::Fails {
            for req in requests {
                self.repair_requests
                    .lock()
                    .unwrap()
                    .push((req.draft.index, req.stage));
            }
            return Err("repair endpoint down".to_string());
        }
        let mut out = Vec::with_capacity(requests.len());
        for req in requests {
            self.repair_requests
                .lock()
                .unwrap()
                .push((req.draft.index, req.stage));
            let mut cand = req.draft.clone();
            cand.text = match self.mode {
                RepairMode::Shortens => REPAIRED_VI.to_string(),
                RepairMode::DropsNumberThenShortens => {
                    if req.stage == RepairStage::MinimalEdit {
                        "Không đổi thêm một chút nữa cho đủ dài hơn hôm nay.".to_string()
                    } else {
                        REPAIRED_VI.to_string()
                    }
                }
                RepairMode::AlwaysLong => {
                    format!("{} thêm nữa hôm nay", req.draft.text.trim())
                }
                RepairMode::Fails => unreachable!(),
            };
            cand.tts_text = None;
            out.push(cand);
        }
        Ok(out)
    }
}

struct DummyTts;

impl TtsEngine for DummyTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        _text: &str,
    ) -> Result<Vec<u8>, video_dubber::seams::HttpError> {
        Ok(vec![1, 2, 3])
    }
}

struct FixedAudio {
    samples: usize,
}

impl AudioProcessor for FixedAudio {
    fn decode_pcm_s16le(
        &self,
        _raw_bytes: &[u8],
        _atempo: Option<f32>,
    ) -> Result<Vec<i16>, String> {
        Ok(vec![1000i16; self.samples])
    }

    fn encode_m4a(&self, _pcm_samples: &[i16], out_path: &Path) -> Result<(), String> {
        std::fs::write(out_path, b"fake-audio-bytes").map_err(|e| e.to_string())
    }

    fn probe_duration_ms(&self, _video_path: Option<&Path>, fallback_ms: u64) -> u64 {
        fallback_ms
    }
}

#[test]
fn budget_math_uses_window_cps_cap_and_spoken_rate() {
    let entries = vec![
        entry(1, 0, 2000, "a"),
        entry(2, 3000, 5000, "b"),
        entry(3, 10000, 12000, "c"),
    ];
    let budgets = budgets_for_entries(&entries, 4.5);
    // Windows: 3000-0-30=2970ms, 10000-3000-30=6970ms, last 12000-10000=2000ms.
    assert_eq!(budgets[0].window_ms, 2970);
    assert_eq!(budgets[0].display_chars, 50); // floor(2.97 * 17)
    assert_eq!(budgets[0].spoken_syllables, 13); // floor(2.97 * 4.5)
    assert_eq!(budgets[1].display_chars, 84); // capped at 2 lines * 42
    assert_eq!(budgets[1].spoken_syllables, 31); // floor(6.97 * 4.5)
    assert_eq!(budgets[2].display_chars, 34);
    assert_eq!(budgets[2].spoken_syllables, 9);
}

#[test]
fn syllable_count_handles_vietnamese_and_respelling() {
    assert_eq!(count_syllables("Clo-đờ chạy Docker rất nhanh"), 6);
    assert_eq!(count_syllables("không bao giờ cắt bỏ"), 5);
    assert_eq!(count_syllables("Số 42 không đổi."), 4);
    assert_eq!(count_syllables(""), 0);
}

#[test]
fn display_check_flags_over_cps_and_long_lines() {
    let b = budget(20);
    let fit = entry(1, 0, 4000, &"a ".repeat(20));
    let check = check_budgets(&fit, &b);
    assert!(!check.display_over);
    assert!(!check.display_line_over);

    let over = entry(2, 0, 4000, &"a ".repeat(40));
    let check = check_budgets(&over, &b);
    assert!(check.display_over);
    assert!(check.display_line_over);
}

#[test]
fn display_rewrap_is_lossless_and_respects_line_cap() {
    let text = "Đây là một câu dịch khá dài cần chia thành hai dòng để đọc dễ hơn trên màn hình";
    let wrapped = rewrap_display_text(text);
    assert!(wrapped.contains('\n'), "wrapped: {wrapped}");
    for line in wrapped.lines() {
        assert!(line.chars().count() <= 42, "line too long: {line}");
    }
    assert_eq!(wrapped.replace('\n', " "), text);
    // Too long for two lines: never cut words, keep as-is.
    let huge = "từ ".repeat(60).trim().to_string();
    assert_eq!(rewrap_display_text(&huge), huge);
}

#[test]
fn repair_touches_only_cues_beyond_margin_and_fixes_with_minimal_edit() {
    // Budget 20 syllables, margin 10% -> repair only when > 22 syllables.
    let borderline_vi = "một hai ba bốn năm sáu bảy tám chín mười một hai ba bốn năm sáu bảy tám chín mười thêm phần"; // 22
    let over_vi = "một hai ba bốn năm sáu bảy tám chín mười một hai ba bốn năm sáu bảy tám chín mười thêm phần nữa"; // 23
    assert_eq!(count_syllables(borderline_vi), 22);
    assert_eq!(count_syllables(over_vi), 23);

    let source = vec![
        entry(1, 0, 1000, SHORT_VI),
        entry(2, 4000, 5000, borderline_vi),
        entry(3, 8000, 9000, LONG_SOURCE_MARKER),
    ];
    let mut translated = vec![
        entry(1, 0, 1000, SHORT_VI),
        entry(2, 4000, 5000, borderline_vi),
        entry(3, 8000, 9000, over_vi),
    ];
    let budgets = vec![budget(20), budget(20), budget(20)];
    let translator = FakeBudgetTranslator::new(RepairMode::Shortens);
    let cancel = AtomicBool::new(false);
    let mut logs: Vec<String> = Vec::new();

    let outcomes = repair_over_budget(&BudgetRepair { translator: &translator, cfg: &AppConfig::default(), brief: None, source: &source, budgets: &budgets, cancel_flag: &cancel }, &mut translated, &mut |msg| logs.push(msg.to_string()),
    );

    assert_eq!(translated[0].text, SHORT_VI);
    assert_eq!(translated[1].text, borderline_vi);
    // Repair condensation lands on Spoken Text only; Displayed stays full.
    assert_eq!(translated[2].text, over_vi);
    assert_eq!(translated[2].tts_text.as_deref(), Some(REPAIRED_VI));
    let requests = translator.repair_requests.lock().unwrap().clone();
    assert_eq!(requests, vec![(3, RepairStage::MinimalEdit)]);
    assert!(outcomes[2].repaired);
    assert_eq!(outcomes[2].rounds, 1);
    assert!(!outcomes[2].soft_fail);
    assert!(!outcomes[0].repaired && !outcomes[1].repaired);
    assert!(
        logs.iter().any(|l| l.contains("budget") && l.contains("repaired")),
        "logs: {logs:?}"
    );
}

#[test]
fn repair_rejects_candidate_that_drops_protected_number_then_rewrites() {
    let long_vi = LONG_VI.repeat(2);
    let long_vi = long_vi.trim();
    assert!(count_syllables(long_vi) > 22);
    let source = vec![entry(1, 0, 1000, LONG_SOURCE_MARKER)];
    let mut translated = vec![entry(1, 0, 1000, long_vi)];
    let budgets = vec![budget(20)];
    let translator = FakeBudgetTranslator::new(RepairMode::DropsNumberThenShortens);
    let cancel = AtomicBool::new(false);

    let outcomes = repair_over_budget(&BudgetRepair { translator: &translator, cfg: &AppConfig::default(), brief: None, source: &source, budgets: &budgets, cancel_flag: &cancel }, &mut translated, &mut |_| {},
    );

    assert_eq!(translated[0].text, long_vi, "displayed keeps full wording");
    assert_eq!(translated[0].tts_text.as_deref(), Some(REPAIRED_VI));
    let requests = translator.repair_requests.lock().unwrap().clone();
    assert_eq!(
        requests,
        vec![(1, RepairStage::MinimalEdit), (1, RepairStage::Rewrite)]
    );
    assert!(outcomes[0].repaired);
    assert_eq!(outcomes[0].rounds, 2);
}

#[test]
fn final_overflow_keeps_full_wording_and_flags_soft_fail() {
    let long_vi = LONG_VI.repeat(2);
    let long_vi = long_vi.trim().to_string();
    let source = vec![entry(1, 0, 1000, LONG_SOURCE_MARKER)];
    let mut translated = vec![entry(1, 0, 1000, &long_vi)];
    let budgets = vec![budget(20)];
    let translator = FakeBudgetTranslator::new(RepairMode::AlwaysLong);
    let cancel = AtomicBool::new(false);
    let mut logs: Vec<String> = Vec::new();

    let outcomes = repair_over_budget(&BudgetRepair { translator: &translator, cfg: &AppConfig::default(), brief: None, source: &source, budgets: &budgets, cancel_flag: &cancel }, &mut translated, &mut |msg| logs.push(msg.to_string()),
    );

    assert_eq!(translated[0].text, long_vi, "full wording kept");
    assert!(outcomes[0].soft_fail);
    assert!(!outcomes[0].repaired);
    assert_eq!(outcomes[0].rounds, 2);
    assert!(
        logs.iter().any(|l| l.contains("soft") || l.contains("soft-fail")),
        "logs: {logs:?}"
    );
}

#[test]
fn repair_failure_keeps_wording_and_stops_ladder() {
    let long_vi = LONG_VI.repeat(2);
    let long_vi = long_vi.trim().to_string();
    let source = vec![entry(1, 0, 1000, LONG_SOURCE_MARKER)];
    let mut translated = vec![entry(1, 0, 1000, &long_vi)];
    let budgets = vec![budget(20)];
    let translator = FakeBudgetTranslator::new(RepairMode::Fails);
    let cancel = AtomicBool::new(false);

    let outcomes = repair_over_budget(&BudgetRepair { translator: &translator, cfg: &AppConfig::default(), brief: None, source: &source, budgets: &budgets, cancel_flag: &cancel }, &mut translated, &mut |_| {},
    );

    assert_eq!(translated[0].text, long_vi);
    assert!(outcomes[0].soft_fail);
    let requests = translator.repair_requests.lock().unwrap().clone();
    assert_eq!(requests, vec![(1, RepairStage::MinimalEdit)]);
}

struct TempLesson {
    dir: PathBuf,
}

impl TempLesson {
    fn new(name: &str, srt: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "video_dubber_budget_{}_{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lesson.srt"), srt).unwrap();
        Self { dir }
    }

    fn item(&self) -> LessonItem {
        LessonItem {
            rel_title: "lesson".to_string(),
            srt_path: self.dir.join("lesson.srt"),
            video_path: None,
            out_srt_path: self.dir.join("lesson.vi.srt"),
            out_audio_path: self.dir.join("lesson.vi.m4a"),
            has_source_srt: true,
            has_srt_vi: false,
            has_audio_vi: false,
            last_error: None,
        }
    }
}

impl Drop for TempLesson {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn engine_cfg() -> AppConfig {
    AppConfig::default()
}

#[test]
fn engine_passes_budgets_and_repairs_only_overflowing_cue() {
    let srt = "1\n00:00:00,000 --> 00:00:08,500\nLONG line\n\n\
               2\n00:00:09,000 --> 00:00:11,000\nSHORT line\n";
    let lesson_dir = TempLesson::new("engine", srt);
    let item = lesson_dir.item();
    let translator = FakeBudgetTranslator::new(RepairMode::Shortens);
    let tts = DummyTts;
    let audio = FixedAudio { samples: 4800 };
    let mut engine = DubEngine::new(&translator, &tts, &audio);
    engine.retry_delay_ms = 0;
    let cancel = Arc::new(AtomicBool::new(false));

    let result = engine.process_lesson(&engine_cfg(), &item, true, &cancel, &mut |_| {});
    assert_eq!(result.status, "translated", "error: {:?}", result.error);

    let out = parse_srt_file(&item.out_srt_path).unwrap();
    // The .vi.srt holds Displayed Text: full wording, never the condensation.
    // (Condensed Spoken Text is in-memory only; see repair requests below.)
    let expected_display = LONG_VI.repeat(5);
    assert_eq!(out[0].text, expected_display.trim());
    assert_eq!(out[1].text, SHORT_VI);

    let requests = translator.repair_requests.lock().unwrap().clone();
    assert_eq!(requests, vec![(1, RepairStage::MinimalEdit)]);

    let seen = translator.budgets_seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    // Cue 1 window: 9000-0-30=8970ms -> floor(8.97*4.5)=40 syllables.
    assert_eq!(seen[0][0].spoken_syllables, 40);
    assert_eq!(seen[0][1].spoken_syllables, 9);
}

#[test]
fn engine_measures_syllable_rate_from_synthesized_audio_and_reuses_it() {
    let translator = FakeBudgetTranslator::new(RepairMode::Shortens);
    let tts = DummyTts;
    // 48000 samples = 1s of audio for a 9-syllable utterance -> 9 syllables/sec.
    let audio = FixedAudio { samples: 48_000 };
    let engine = DubEngine::new(&translator, &tts, &audio);
    let cancel = Arc::new(AtomicBool::new(false));

    let srt1 = "1\n00:00:00,000 --> 00:00:09,000\nNINE line\n";
    let lesson1 = TempLesson::new("measured1", srt1);
    let item1 = lesson1.item();
    let r1 = engine.process_lesson(&engine_cfg(), &item1, false, &cancel, &mut |_| {});
    assert_eq!(r1.status, "done", "error: {:?}", r1.error);

    let srt2 = "1\n00:00:00,000 --> 00:00:02,000\nNINE line\n";
    let lesson2 = TempLesson::new("measured2", srt2);
    let item2 = lesson2.item();
    let r2 = engine.process_lesson(&engine_cfg(), &item2, true, &cancel, &mut |_| {});
    assert_eq!(r2.status, "translated", "error: {:?}", r2.error);

    let seen = translator.budgets_seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0][0].spoken_syllables,
        40,
        "first lesson uses fallback rate"
    );
    assert_eq!(
        seen[1][0].spoken_syllables,
        18,
        "second lesson uses measured 9 syllables/sec over a 2s window"
    );
    assert!((DEFAULT_SYLLABLES_PER_SEC - 4.5).abs() < f64::EPSILON);
}

fn http_get(host: &str, path: &str) -> (u16, String) {
    let addr = host.trim_start_matches("http://");
    let mut last_err = None;
    for _ in 0..50 {
        match std::net::TcpStream::connect(addr) {
            Ok(mut stream) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                write!(stream, "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", path, addr).unwrap();
                let mut body = String::new();
                let _ = stream.read_to_string(&mut body);
                let status: u16 = body
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let payload = body.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                return (status, payload);
            }
            Err(e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    panic!("could not connect: {:?}", last_err);
}

#[test]
fn companion_shares_budget_and_repair_seam() {
    let translator = Arc::new(FakeBudgetTranslator::new(RepairMode::Shortens));
    let tts: Arc<dyn TtsEngine + Send + Sync> = Arc::new(DummyTts);
    let downloader = Arc::new(companion_test_downloader());
    let server = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        engine_cfg(),
        translator.clone(),
        tts,
        downloader,
        Arc::new(video_dubber::seams::NoopTranscriber),
    )
    .expect("bind companion");
    let host = format!("http://{}", server.addr());

    let body = serde_json::json!({
        "video_id": "vid-budget-1",
        "title": "Budget Test",
        "cues": [
            {"id":"c1","start_ms":0,"end_ms":8500,"text":"LONG line"},
            {"id":"c2","start_ms":9000,"end_ms":11000,"text":"SHORT line"}
        ],
        "synthesize": false
    })
    .to_string();
    let resp = post_json(&host, "/api/dub-batch", &body);
    server.shutdown();

    let val: serde_json::Value = serde_json::from_str(&resp.1).expect("json response");
    let cues = val["cues"].as_array().expect("cues array");
    assert_eq!(cues.len(), 2);
    let expected_display = LONG_VI.repeat(5);
    assert_eq!(cues[0]["translated_text"], expected_display.trim());
    assert_eq!(cues[0]["tts_text"], REPAIRED_VI);
    assert_eq!(cues[1]["translated_text"], SHORT_VI);

    let requests = translator.repair_requests.lock().unwrap().clone();
    assert_eq!(requests, vec![(1, RepairStage::MinimalEdit)]);
}

struct DockerEchoTranslator;

impl Translator for DockerEchoTranslator {
    fn translate_batch(&self, _cfg: &AppConfig, cues: &[SrtEntry]) -> Result<Vec<SrtEntry>, String> {
        Ok(cues.to_vec())
    }

    fn translate_batch_with_budgets(
        &self,
        _cfg: &AppConfig,
        cues: &[SrtEntry],
        _brief: Option<&str>,
        _budgets: &[UtteranceBudget],
    ) -> Result<Vec<SrtEntry>, String> {
        // Model leaves the English term in the displayed text and gives no
        // tts_text: derivation must respell from the brief table.
        Ok(cues
            .iter()
            .map(|c| entry(c.index, c.start_ms, c.end_ms, "Tôi dùng Docker hôm nay"))
            .collect())
    }

    fn generate_brief(
        &self,
        _cfg: &AppConfig,
        _title: &str,
        _opening_cues: &[SrtEntry],
    ) -> Result<String, String> {
        Ok("Style: neutral.\nTerminology:\n- Docker -> Docker | Đóc-cơ\nNever drop: negations, numbers, names.".to_string())
    }
}

struct RecordingTts {
    inputs: Mutex<Vec<String>>,
}

impl TtsEngine for RecordingTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        text: &str,
    ) -> Result<Vec<u8>, video_dubber::seams::HttpError> {
        self.inputs.lock().unwrap().push(text.to_string());
        Ok(vec![1, 2, 3])
    }
}

#[test]
fn companion_applies_same_spoken_derivation_before_synthesis() {
    let translator: Arc<dyn Translator + Send + Sync> = Arc::new(DockerEchoTranslator);
    let tts = Arc::new(RecordingTts {
        inputs: Mutex::new(Vec::new()),
    });
    let tts_trait: Arc<dyn TtsEngine + Send + Sync> = tts.clone();
    let downloader = Arc::new(companion_test_downloader());
    let server = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        engine_cfg(),
        translator,
        tts_trait,
        downloader,
        Arc::new(video_dubber::seams::NoopTranscriber),
    )
    .expect("bind companion");
    let host = format!("http://{}", server.addr());

    let body = serde_json::json!({
        "video_id": "vid-spoken-1",
        "title": "Spoken Test",
        "cues": [
            {"id":"c1","start_ms":0,"end_ms":4000,"text":"I use Docker today"},
            {"id":"c2","start_ms":5000,"end_ms":9000,"text":"Open the API",
             "translated_text":"Mở API lên","tts_text":null}
        ],
        "synthesize": true
    })
    .to_string();
    let resp = post_json(&host, "/api/dub-batch", &body);
    server.shutdown();

    let val: serde_json::Value = serde_json::from_str(&resp.1).expect("json response");
    let cues = val["cues"].as_array().expect("cues array");
    assert_eq!(cues[0]["translated_text"], "Tôi dùng Docker hôm nay");
    assert_eq!(cues[0]["tts_text"], "Tôi dùng Đóc-cơ hôm nay");
    assert_eq!(cues[1]["translated_text"], "Mở API lên");

    let inputs = tts.inputs.lock().unwrap().clone();
    assert_eq!(
        inputs,
        vec![
            "Tôi dùng Đóc-cơ hôm nay".to_string(),
            "Mở ây-pi-ai lên".to_string()
        ],
        "synthesis must voice derived spoken text, never raw English spelling"
    );
}

fn companion_test_downloader() -> UnavailableDownloader {
    UnavailableDownloader
}

struct UnavailableDownloader;

impl video_dubber::seams::MediaAudioDownloader for UnavailableDownloader {
    fn is_available(&self) -> bool {
        false
    }

    fn download_subtitles(
        &self,
        _url: &str,
        _work_dir: &Path,
        _cancel: &Arc<AtomicBool>,
    ) -> Option<PathBuf> {
        None
    }

    fn download_audio(
        &self,
        _url: &str,
        _work_dir: &Path,
        _cancel: &Arc<AtomicBool>,
    ) -> Result<PathBuf, String> {
        Err("unavailable in test".to_string())
    }
}

fn post_json(host: &str, path: &str, body: &str) -> (u16, String) {
    let addr = host.trim_start_matches("http://");
    let mut last_err = None;
    for _ in 0..50 {
        match std::net::TcpStream::connect(addr) {
            Ok(mut stream) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                write!(
                    stream,
                    "POST {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    path,
                    addr,
                    body.len(),
                    body
                )
                .unwrap();
                let mut raw = String::new();
                let _ = stream.read_to_string(&mut raw);
                let status: u16 = raw
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                let payload = raw.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                return (status, payload);
            }
            Err(e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    panic!("could not connect: {:?}", last_err);
    #[allow(unreachable_code)]
    (0, String::new())
}

struct CapturedServer {
    base_url: String,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl CapturedServer {
    fn spawn(reply_for: impl Fn(&str) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).ok();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let handle = thread::spawn(move || {
            while !stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buf = vec![0u8; 65536];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                        captured.lock().unwrap().push(raw.clone());
                        let content = reply_for(&raw);
                        let payload = serde_json::json!({
                            "choices": [{"message": {"content": content}}]
                        })
                        .to_string();
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url,
            requests,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for CapturedServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn request_user_content(raw: &str) -> String {
    let body = raw.split("\r\n\r\n").nth(1).unwrap_or(raw);
    let val: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    val["messages"][1]["content"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn cfg_for(base: &str) -> AppConfig {
    AppConfig {
        ninerouter_url: base.to_string(),
        ninerouter_key: "test-key".to_string(),
        ..AppConfig::default()
    }
}

#[test]
fn http_translator_prompt_carries_budgets_to_model() {
    let server = CapturedServer::spawn(|raw| {
        let _ = raw;
        "[{\"id\":1,\"text\":\"Xin chào.\"}]".to_string()
    });
    let translator = HttpTranslator::new().unwrap();
    let cues = vec![entry(1, 0, 3000, "Hello there.")];
    let budgets = vec![UtteranceBudget {
        window_ms: 2970,
        display_chars: 50,
        spoken_syllables: 13,
    }];
    translator
        .translate_batch_with_budgets(
            &cfg_for(&server.base_url),
            &cues,
            Some("Style: neutral."),
            &budgets,
        )
        .expect("budget translation");

    let captured = server.requests.lock().unwrap().clone();
    assert_eq!(captured.len(), 1);
    let prompt = request_user_content(&captured[0]);
    assert!(prompt.contains("Style: neutral."), "prompt: {prompt}");
    assert!(prompt.contains("\"spoken_syllables\":13"), "prompt: {prompt}");
    assert!(prompt.contains("\"display_chars\":50"), "prompt: {prompt}");
    assert!(
        prompt.contains("never cut meaning") && prompt.contains("soft reading-speed"),
        "display budget must be framed as a soft signal: {prompt}"
    );
}

#[test]
fn http_translator_without_budgets_keeps_legacy_prompt_shape() {
    let server = CapturedServer::spawn(|_| "[{\"id\":1,\"text\":\"Xin chào.\"}]".to_string());
    let translator = HttpTranslator::new().unwrap();
    let cues = vec![entry(1, 0, 3000, "Hello there.")];
    translator
        .translate_batch_with_brief(&cfg_for(&server.base_url), &cues, None)
        .expect("legacy translation");

    let captured = server.requests.lock().unwrap().clone();
    let prompt = request_user_content(&captured[0]);
    assert!(
        !prompt.contains("spoken_syllables"),
        "legacy prompt must not carry budgets: {prompt}"
    );
}

#[test]
fn http_repair_prompt_carries_must_keep_items_and_applies_result() {
    let server = CapturedServer::spawn(|_| {
        let draft = LONG_VI.repeat(2);
        format!(
            "[{{\"id\":1,\"text\":{},\"tts_text\":\"Số 42 không đổi.\"}}]",
            serde_json::to_string(&draft).unwrap()
        )
    });
    let translator = HttpTranslator::new().unwrap();
    let cfg = cfg_for(&server.base_url);
    let draft = entry(1, 0, 4000, &LONG_VI.repeat(2));
    let requests = vec![RepairRequest {
        source_text: "Never run 42 workers without checking Docker first.".to_string(),
        draft: draft.clone(),
        budget: budget(20),
        stage: RepairStage::MinimalEdit,
    }];

    let out = translator
        .repair_batch(&cfg, Some("Never drop: negations, numbers, names."), &requests)
        .expect("repair");

    // The repair contract: displayed text returns unchanged, the shortened
    // wording comes back as Spoken Text (tts_text).
    assert_eq!(out[0].text, LONG_VI.repeat(2));
    assert_eq!(out[0].tts_text.as_deref(), Some(REPAIRED_VI));
    assert_eq!(out[0].start_ms, draft.start_ms);
    assert_eq!(out[0].index, draft.index);

    let captured = server.requests.lock().unwrap().clone();
    let prompt = request_user_content(&captured[0]);
    assert!(prompt.contains("must_keep"), "prompt: {prompt}");
    assert!(prompt.contains("42"), "prompt: {prompt}");
    assert!(prompt.contains("Docker"), "prompt: {prompt}");
    assert!(
        prompt.to_lowercase().contains("smallest edit"),
        "prompt: {prompt}"
    );
    assert!(
        prompt.contains("exactly unchanged"),
        "repair must keep displayed text unchanged: {prompt}"
    );
    assert!(
        !prompt.contains("display_chars"),
        "repair no longer shortens for the display soft signal: {prompt}"
    );

    let _: HashMap<String, String> = HashMap::new();
    let _ = http_get(&server.base_url, "/health");
}
