use crate::adapters::scan_course;
use crate::engine::DubEngine;
use crate::seams::{AppConfig, LessonResult};
use clap::Parser;
use serde::Serialize;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[derive(Parser, Debug)]
#[command(name = "course-dubber", about = "Translate & dub course videos via 9Router + TTS")]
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

    /// 9Router base URL (e.g. http://localhost:20128)
    #[arg(long)]
    pub url: Option<String>,

    /// 9Router API key (falls back to NINEROUTER_KEY env var)
    #[arg(long)]
    pub key: Option<String>,

    /// Chat model for translation (e.g. ocg/deepseek-v4.1-flash)
    #[arg(long)]
    pub chat_model: Option<String>,

    /// TTS model (e.g. edge-tts/vi-VN-NamMinhNeural, google-tts/vi, vieneu-tts)
    #[arg(long)]
    pub tts_model: Option<String>,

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
    if let Some(v) = args.max_speed {
        cfg.max_speed = v.clamp(1.0, 1.5);
    }
    if let Some(j) = args.jobs {
        cfg.concurrency = j.clamp(1, 8);
    }

    let mut lessons = scan_course(
        PathBuf::from(&cfg.input_dir).as_path(),
        PathBuf::from(&cfg.output_dir).as_path(),
    );

    if let Some(pat) = &args.filter {
        let pat_low = pat.to_lowercase();
        lessons.retain(|l| l.rel_title.to_lowercase().contains(&pat_low));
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

    let workers = cfg.concurrency.clamp(1, 8).min(total);
    if !args.json {
        println!(
            "Found {} matching lessons (processing {} with {} parallel jobs).",
            lessons.len(),
            total,
            workers
        );
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let queue: Mutex<VecDeque<(usize, _ )>> = Mutex::new(
        lessons.iter().take(total).enumerate().collect(),
    );
    let results_slots: Mutex<Vec<Option<LessonResult>>> = Mutex::new(vec![None; total]);
    let print_lock = Mutex::new(());

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let next = { queue.lock().unwrap().pop_front() };
                let Some((idx, lesson)) = next else { break };

                if !args.json {
                    let _g = print_lock.lock().unwrap();
                    println!("[{}/{}] {}", idx + 1, total, lesson.rel_title);
                }
                let res = engine.process_lesson(&cfg, lesson, args.only_translate, &cancel, &mut |msg| {
                    if !args.json && workers == 1 {
                        println!("{}", msg);
                    }
                });
                {
                    let _g = print_lock.lock().unwrap();
                    if let Some(err) = &res.error {
                        if !args.json {
                            eprintln!("  ERROR [{}]: {}", lesson.rel_title, err);
                        }
                    } else if !args.json && workers > 1 {
                        println!("  DONE [{}]", lesson.rel_title);
                    }
                    if args.json {
                        println!("{}", serde_json::to_string(&res).unwrap());
                    }
                }
                results_slots.lock().unwrap()[idx] = Some(res);
            });
        }
    });

    let results: Vec<LessonResult> = results_slots
        .into_inner()
        .unwrap()
        .into_iter()
        .flatten()
        .collect();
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
