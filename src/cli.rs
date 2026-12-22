use crate::adapters::scan_course;
use crate::engine::DubEngine;
use crate::measurement::{
    aggregate_lessons, measure_lesson_files, AggregateMeasurement, LessonMeasurement,
};
use crate::seams::{AppConfig, CourseEvent, LessonItem, LessonResult, LessonStage};
use clap::Parser;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[derive(Parser, Debug)]
#[command(name = "video-dubber", about = "Translate & dub videos via OpenAI-compatible API + TTS")]
pub struct CliArgs {
    /// Run in headless CLI mode instead of opening the Slint GUI
    #[arg(long)]
    pub cli: bool,

    /// Input course directory containing .srt and .mp4 files
    #[arg(long)]
    pub input: Option<String>,

    /// Output directory for .vi.srt and .vi.m4a
    #[arg(long)]
    pub output: Option<String>,

    /// OpenAI-compatible API base URL (falls back to OPENAI_BASE_URL / NINEROUTER_URL)
    #[arg(long)]
    pub url: Option<String>,

    /// API key (falls back to OPENAI_API_KEY / NINEROUTER_KEY env var)
    #[arg(long)]
    pub key: Option<String>,

    /// Chat model for translation (e.g. gpt-4o-mini)
    #[arg(long)]
    pub chat_model: Option<String>,

    /// TTS model (e.g. edge-tts/vi-VN-NamMinhNeural, tts-1, vieneu-tts)
    #[arg(long)]
    pub tts_model: Option<String>,

    /// TTS API base URL (overrides --url for /v1/audio/speech)
    #[arg(long)]
    pub tts_url: Option<String>,

    /// TTS API key (overrides --key for /v1/audio/speech)
    #[arg(long)]
    pub tts_key: Option<String>,

    /// TTS voice name for OpenAI-compatible /v1/audio/speech (e.g. alloy, nova)
    #[arg(long)]
    pub tts_voice: Option<String>,

    /// Max atempo speed factor (1.0 .. 1.5)
    #[arg(long)]
    pub max_speed: Option<f32>,

    /// Only process lessons whose relative title contains this substring (case-insensitive)
    #[arg(long)]
    pub filter: Option<String>,

    /// Translate .vi.srt only without synthesizing audio
    #[arg(long)]
    pub only_translate: bool,

    /// Max number of lessons to process
    #[arg(long)]
    pub limit: Option<usize>,

    /// Emit machine-readable JSON lines and final summary JSON
    #[arg(long)]
    pub json: bool,

    /// Number of parallel lesson jobs (1..8, default from config = 3)
    #[arg(long, short = 'j')]
    pub jobs: Option<usize>,

    /// Run the local HTTP Companion Server on 127.0.0.1:<port>
    #[arg(long)]
    pub serve: bool,

    /// Companion Server port (default from config = 17890)
    #[arg(long)]
    pub port: Option<u16>,

    /// Start silently in the system tray without showing the main window
    #[arg(long)]
    pub tray: bool,

    /// Measure existing .vi.srt artifacts offline (no model calls) and print
    /// a JSON report: per-Lesson display/spoken checks plus an aggregate.
    /// Use together with --cli.
    #[arg(long)]
    pub measure: bool,

    /// Run the paired golden-set experiment (arm A no brief vs arm B frozen
    /// brief) over a frozen golden JSON file and print a JSON report.
    /// Use together with --cli. Endpoint/model come from config/env/flags;
    /// nothing is hardcoded here.
    #[arg(long)]
    pub golden: Option<String>,

    /// Golden split to run: all, dev, or regression (default all)
    #[arg(long)]
    pub golden_split: Option<String>,

    /// Cap the number of golden cues per arm (smoke runs)
    #[arg(long)]
    pub golden_limit: Option<usize>,

    /// Human MQM labels JSON (stage-tagged majors/minors) for the verdict
    #[arg(long)]
    pub mqm_labels: Option<String>,

    /// LLM-judge MQM labels JSON; soft signal only unless calibrated
    #[arg(long)]
    pub judge_labels: Option<String>,

    /// Frozen per-cue candidate texts JSON ({cue_id,a,b,c} list, or an
    /// object with a per_cue_texts list). When supplied, the golden harness
    /// measures these texts for every selected cue and makes no translator
    /// calls; a selected cue missing from the file is a hard error.
    #[arg(long)]
    pub golden_texts: Option<String>,
}

pub fn apply_cli_overrides(cfg: &mut AppConfig, args: &CliArgs) {
    if let Some(v) = &args.input {
        cfg.input_dir = v.clone();
    }
    if let Some(v) = &args.output {
        cfg.output_dir = v.clone();
    }
    if let Some(v) = &args.url {
        cfg.ninerouter_url = v.clone();
    }
    if let Some(v) = &args.key {
        cfg.ninerouter_key = v.clone();
    }
    if let Some(v) = &args.chat_model {
        cfg.chat_model = v.clone();
    }
    if let Some(v) = &args.tts_model {
        cfg.tts_model = v.clone();
    }
    if let Some(v) = &args.tts_url {
        cfg.tts_api_url = v.clone();
    }
    if let Some(v) = &args.tts_key {
        cfg.tts_api_key = v.clone();
    }
    if let Some(v) = &args.tts_voice {
        cfg.tts_voice = v.clone();
    }
    if let Some(v) = args.max_speed {
        cfg.max_speed = v.clamp(1.0, 1.5);
    }
    if let Some(j) = args.jobs {
        cfg.concurrency = j.clamp(1, 8);
    }
    if let Some(p) = args.port {
        cfg.companion_port = p;
    }
}

#[derive(Serialize)]
pub struct MeasureSummary {
    pub lessons: Vec<LessonMeasurement>,
    pub aggregate: AggregateMeasurement,
}

/// Offline measurement over already-emitted artifacts. Lessons without a
/// parseable `.vi.srt` are skipped; spoken fit comes from each Lesson's
/// recorded sidecar when present.
pub fn measure_lessons(lessons: &[LessonItem]) -> MeasureSummary {
    let measured: Vec<LessonMeasurement> = lessons
        .iter()
        .filter_map(|lesson| {
            measure_lesson_files(&lesson.rel_title, &lesson.srt_path, &lesson.out_srt_path).ok()
        })
        .collect();
    let aggregate = aggregate_lessons(&measured);
    MeasureSummary {
        lessons: measured,
        aggregate,
    }
}

#[derive(Serialize)]
pub struct CliSummary {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub results: Vec<LessonResult>,
}

pub fn run_cli_with_engine(args: &CliArgs, engine: &DubEngine<'_>) -> i32 {
    let mut cfg = AppConfig::load();
    apply_cli_overrides(&mut cfg, args);

    if let Some(golden_path) = &args.golden {
        use crate::golden::{
            load_frozen_texts, load_golden_set, load_mqm_labels, run_paired_experiment,
            GoldenRunOptions, SplitFilter,
        };
        let split = match args.golden_split.as_deref() {
            None | Some("all") => SplitFilter::All,
            Some("dev") => SplitFilter::Dev,
            Some("regression") => SplitFilter::Regression,
            Some(other) => {
                eprintln!("unknown --golden-split '{other}' (expected all, dev, or regression)");
                return 1;
            }
        };
        let set = match load_golden_set(std::path::Path::new(golden_path)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        };
        let human = match &args.mqm_labels {
            Some(p) => match load_mqm_labels(std::path::Path::new(p)) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            },
            None => None,
        };
        let judge = match &args.judge_labels {
            Some(p) => match load_mqm_labels(std::path::Path::new(p)) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            },
            None => None,
        };
        let frozen_texts = match &args.golden_texts {
            Some(p) => match load_frozen_texts(std::path::Path::new(p)) {
                Ok(v) => Some(v),
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            },
            None => None,
        };
        let translator = match crate::adapters::HttpTranslator::new() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("HTTP translator init failed: {e}");
                return 1;
            }
        };
        let report = match run_paired_experiment(
            &translator,
            &cfg,
            &set,
            GoldenRunOptions {
                split,
                limit_cues: args.golden_limit.or(args.limit),
                frozen_texts,
                ..GoldenRunOptions::default()
            },
            human.as_deref(),
            judge.as_deref(),
        ) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("golden run failed: {e}");
                return 1;
            }
        };
        if report.smoke_gross_breakage == Some(true) {
            eprintln!("golden smoke run: GROSS BREAKAGE detected");
        }
        println!("{}", serde_json::to_string(&report).unwrap());
        return 0;
    }

    let mut lessons = scan_course(
        PathBuf::from(&cfg.input_dir).as_path(),
        PathBuf::from(&cfg.output_dir).as_path(),
    );

    if let Some(pat) = &args.filter {
        let pat_low = pat.to_lowercase();
        lessons.retain(|l| l.rel_title.to_lowercase().contains(&pat_low));
    }

    if args.measure {
        let summary = measure_lessons(&lessons);
        if summary.lessons.is_empty() {
            eprintln!("No measurable lessons (no .vi.srt artifacts) in {}", cfg.output_dir);
            return 1;
        }
        println!("{}", serde_json::to_string(&summary).unwrap());
        return 0;
    }

    let total = args
        .limit
        .map(|l| l.min(lessons.len()))
        .unwrap_or(lessons.len());

    if total == 0 {
        if args.json {
            let summary = CliSummary {
                total: 0,
                succeeded: 0,
                failed: 0,
                results: vec![],
            };
            println!("{}", serde_json::to_string(&summary).unwrap());
        } else {
            eprintln!("No matching lessons found in {}", cfg.input_dir);
        }
        return 1;
    }

    let target_lessons: Vec<LessonItem> = lessons.into_iter().take(total).collect();
    let workers = cfg.concurrency.clamp(1, 8).min(total);
    let tts_workers = if args.only_translate {
        0
    } else {
        DubEngine::tts_workers_for_model(&cfg.tts_model, workers).min(total)
    };
    if !args.json {
        println!(
            "Processing {} lessons (translate jobs: {}, tts jobs: {}).",
            total, workers, tts_workers
        );
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let print_lock = Mutex::new(());
    let results = engine.process_course(&cfg, &target_lessons, args.only_translate, &cancel, &|ev| {
        let _g = print_lock.lock().unwrap();
        match ev {
            CourseEvent::LessonCompleted(res) => {
                if args.json {
                    println!("{}", serde_json::to_string(&res).unwrap());
                }
            }
            CourseEvent::StageChanged { index, stage } => {
                if args.json {
                    return;
                }
                let title = &target_lessons[index].rel_title;
                match stage {
                    LessonStage::Transcribing => println!("[{}/{}] Transcribing: {}", index + 1, total, title),
                    LessonStage::Translating => println!("[{}/{}] Translating: {}", index + 1, total, title),
                    LessonStage::Synthesizing => println!("[{}/{}] Synthesizing: {}", index + 1, total, title),
                    LessonStage::Done => println!("[{}/{}] DONE: {}", index + 1, total, title),
                    LessonStage::Error(err) => eprintln!("[{}/{}] ERROR [{}]: {}", index + 1, total, title, err),
                    _ => {}
                }
            }
            CourseEvent::Log { title, message, .. } => {
                if !args.json && workers == 1 {
                    println!("[{}] {}", title, message.trim());
                }
            }
        }
    });

    let failed = results.iter().filter(|r| r.error.is_some()).count();

    if args.json {
        let summary = CliSummary {
            total,
            succeeded: total - failed,
            failed,
            results,
        };
        println!("{}", serde_json::to_string(&summary).unwrap());
    } else {
        println!("Done: {}/{} succeeded.", total - failed, total);
    }

    if failed > 0 { 1 } else { 0 }
}
