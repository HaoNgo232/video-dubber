#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::Parser;
use course_dubber::adapters::{
    launch_vlc, open_folder_in_explorer, scan_course, FfmpegAudioProcessor, HttpTranslator,
    HttpTtsEngine,
};
use course_dubber::cli::{run_cli_with_engine, CliArgs};
use course_dubber::engine::DubEngine;
use course_dubber::seams::{AppConfig, LessonItem};
use slint::{ModelRc, SharedString, VecModel};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

slint::include_modules!();

fn voice_model_from_preset(idx: i32) -> Option<&'static str> {
    match idx {
        0 => Some("edge-tts/vi-VN-NamMinhNeural"),
        1 => Some("edge-tts/vi-VN-HoaiMyNeural"),
        2 => Some("google-tts/vi"),
        3 => Some("vieneu-tts"),
        _ => None,
    }
}

fn preset_from_voice_model(model: &str) -> i32 {
    match model {
        "edge-tts/vi-VN-NamMinhNeural" => 0,
        "edge-tts/vi-VN-HoaiMyNeural" => 1,
        "google-tts/vi" => 2,
        "vieneu-tts" => 3,
        _ => 4,
    }
}

fn chat_model_from_preset(idx: i32) -> Option<&'static str> {
    match idx {
        0 => Some("ocg/deepseek-v4.1-flash"),
        1 => Some("ocg/mimo-v2.6-flash"),
        2 => Some("oc/hy4-flash-free"),
        _ => None,
    }
}

fn preset_from_chat_model(model: &str) -> i32 {
    match model {
        "ocg/deepseek-v4.1-flash" => 0,
        "ocg/mimo-v2.6-flash" => 1,
        "oc/hy4-flash-free" => 2,
        _ => 3,
    }
}

fn lesson_status_info(item: &LessonItem, is_running_idx: Option<usize>, idx: usize) -> (&'static str, i32) {
    if is_running_idx == Some(idx) {
        ("Đang chạy...", 1)
    } else if item.last_error.is_some() {
        ("Lỗi", 3)
    } else if item.has_srt_vi && item.has_audio_vi {
        ("Hoàn tất", 2)
    } else if item.has_srt_vi {
        ("Đã dịch", 0)
    } else {
        ("Chưa làm", 0)
    }
}

fn refresh_visible_lessons(ui: &AppWindow, items: &[LessonItem], running_idx: Option<usize>) {
    let filter_mode = ui.get_filter_mode();
    let query = ui.get_search_query().to_string().to_lowercase();
    let mut err_count = 0i32;
    let mut rows = Vec::new();

    for (idx, it) in items.iter().enumerate() {
        let (label, kind) = lesson_status_info(it, running_idx, idx);
        if kind == 3 {
            err_count += 1;
        }
        let matches_filter = match filter_mode {
            1 => kind == 0,
            2 => kind == 3,
            3 => kind == 2,
            _ => true,
        };
        let matches_query = query.is_empty() || it.rel_title.to_lowercase().contains(&query);
        if matches_filter && matches_query {
            rows.push(LessonRow {
                source_index: idx as i32,
                title: SharedString::from(it.rel_title.as_str()),
                status: SharedString::from(label),
                status_kind: kind,
                has_video: it.video_path.is_some(),
            });
        }
    }

    ui.set_error_count(err_count);
    ui.set_visible_lessons(ModelRc::from(Rc::new(VecModel::from(rows))));
}

fn read_cfg_from_ui(ui: &AppWindow) -> AppConfig {
    let mut cfg = AppConfig::load();
    cfg.ninerouter_url = ui.get_ninerouter_url().to_string();
    let key = ui.get_ninerouter_key().to_string();
    if !key.trim().is_empty() {
        cfg.ninerouter_key = key;
    }
    cfg.tts_model = ui.get_tts_model().to_string();
    cfg.chat_model = ui.get_chat_model().to_string();
    cfg.input_dir = ui.get_input_dir().to_string();
    cfg.output_dir = ui.get_output_dir().to_string();
    cfg.save();
    cfg
}

fn append_log(ui: &AppWindow, line: &str) {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("course-dubber.log"))
            {
                use std::io::Write;
                let _ = writeln!(f, "{}", line);
            }
        }
    }
    let mut current = ui.get_log_text().to_string();
    if !current.is_empty() {
        current.push('\n');
    }
    current.push_str(line);
    if current.len() > 8000 {
        let trim_at = current.len() - 6000;
        if let Some(pos) = current[trim_at..].find('\n') {
            current = current[trim_at + pos + 1..].to_string();
        }
    }
    ui.set_log_text(SharedString::from(current));
}

fn main() {
    let args = CliArgs::parse();
    if args.cli {
        let translator = HttpTranslator::new().expect("HTTP translator init");
        let tts = HttpTtsEngine::new().expect("HTTP TTS init");
        let audio = FfmpegAudioProcessor;
        let engine = DubEngine::new(&translator, &tts, &audio);
        let code = run_cli_with_engine(&args, &engine);
        std::process::exit(code);
    }

    let ui = AppWindow::new().unwrap();
    let cfg = AppConfig::load();
    ui.set_ninerouter_url(SharedString::from(cfg.ninerouter_url.as_str()));
    ui.set_ninerouter_key(SharedString::from(cfg.ninerouter_key.as_str()));
    ui.set_tts_model(SharedString::from(cfg.tts_model.as_str()));
    ui.set_voice_preset_idx(preset_from_voice_model(&cfg.tts_model));
    ui.set_chat_model(SharedString::from(cfg.chat_model.as_str()));
    ui.set_chat_preset_idx(preset_from_chat_model(&cfg.chat_model));
    ui.set_input_dir(SharedString::from(cfg.input_dir.as_str()));
    ui.set_output_dir(SharedString::from(cfg.output_dir.as_str()));
    ui.set_show_settings(cfg.ninerouter_key.trim().is_empty());

    let lessons_state: Arc<Mutex<Vec<LessonItem>>> = Arc::new(Mutex::new(Vec::new()));
    let cancel_flag = Arc::new(AtomicBool::new(false));

    // Presets
    {
        let ui_weak = ui.as_weak();
        ui.on_voice_preset_changed(move |idx| {
            if let (Some(ui), Some(model)) = (ui_weak.upgrade(), voice_model_from_preset(idx)) {
                ui.set_tts_model(SharedString::from(model));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_chat_preset_changed(move |idx| {
            if let (Some(ui), Some(model)) = (ui_weak.upgrade(), chat_model_from_preset(idx)) {
                ui.set_chat_model(SharedString::from(model));
            }
        });
    }

    // Browse folders
    {
        let ui_weak = ui.as_weak();
        ui.on_browse_input(move || {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_input_dir(SharedString::from(folder.display().to_string()));
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_browse_output(move || {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_output_dir(SharedString::from(folder.display().to_string()));
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_open_output_folder(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let dir = PathBuf::from(ui.get_output_dir().to_string());
                if let Err(e) = open_folder_in_explorer(&dir) {
                    append_log(&ui, &e);
                    ui.set_show_logs(true);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_clear_logs(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_log_text(SharedString::from(""));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_open_log_file(move || {
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    let log_path = dir.join("course-dubber.log");
                    if !log_path.exists() {
                        let _ = std::fs::write(&log_path, "");
                    }
                    if let Err(e) = std::process::Command::new("notepad").arg(&log_path).spawn() {
                        if let Some(ui) = ui_weak.upgrade() {
                            append_log(&ui, &format!("Không thể mở Notepad: {}", e));
                        }
                    }
                }
            }
        });
    }

    // Scan
    {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        ui.on_scan_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let cfg = read_cfg_from_ui(&ui);
            let items = scan_course(
                PathBuf::from(&cfg.input_dir).as_path(),
                PathBuf::from(&cfg.output_dir).as_path(),
            );
            let count = items.len();
            let done_count = items.iter().filter(|i| i.has_srt_vi && i.has_audio_vi).count();
            refresh_visible_lessons(&ui, &items, None);
            ui.set_status_text(SharedString::from(format!(
                "Tìm thấy {} bài học ({} đã hoàn tất).",
                count, done_count
            )));
            ui.set_progress(if count > 0 { done_count as f32 / count as f32 } else { 0.0 });
            *lessons_state.lock().unwrap() = items;
        });
    }

    // Filter
    {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        ui.on_filter_changed(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let guard = lessons_state.lock().unwrap();
                refresh_visible_lessons(&ui, &guard, None);
            }
        });
    }

    // Stop
    {
        let cancel_flag = cancel_flag.clone();
        let ui_weak = ui.as_weak();
        ui.on_stop_clicked(move || {
            cancel_flag.store(true, Ordering::Relaxed);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_status_text(SharedString::from("Đang dừng sau câu hiện tại..."));
            }
        });
    }

    // Worker spawner
    let spawn_worker = {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        let cancel_flag = cancel_flag.clone();
        move |indices: Vec<usize>| {
            if indices.is_empty() {
                return;
            }
            let Some(ui) = ui_weak.upgrade() else { return };
            let cfg = read_cfg_from_ui(&ui);
            cancel_flag.store(false, Ordering::Relaxed);
            ui.set_is_running(true);

            let ui_weak_bg = ui_weak.clone();
            let lessons_state_bg = lessons_state.clone();
            let cancel_bg = cancel_flag.clone();

            std::thread::spawn(move || {
                let translator = HttpTranslator::new().expect("HTTP translator init");
                let tts = HttpTtsEngine::new().expect("HTTP TTS init");
                let audio = FfmpegAudioProcessor;
                let engine = DubEngine::new(&translator, &tts, &audio);

                let total = indices.len();
                for (step, &idx) in indices.iter().enumerate() {
                    if cancel_bg.load(Ordering::Relaxed) {
                        break;
                    }
                    let lesson = {
                        let guard = lessons_state_bg.lock().unwrap();
                        guard.get(idx).cloned()
                    };
                    let Some(mut lesson) = lesson else { continue };

                    let title = lesson.rel_title.clone();
                    let ui_w = ui_weak_bg.clone();
                    let ls_w = lessons_state_bg.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_w.upgrade() {
                            ui.set_status_text(SharedString::from(format!(
                                "Đang xử lý ({}/{}): {}",
                                step + 1,
                                total,
                                title
                            )));
                            append_log(&ui, &format!("=== {} ===", title));
                            let guard = ls_w.lock().unwrap();
                            refresh_visible_lessons(&ui, &guard, Some(idx));
                        }
                    });

                    let ui_w_log = ui_weak_bg.clone();
                    let res = engine.process_lesson(&cfg, &lesson, false, &cancel_bg, &mut |msg| {
                        let m = msg.to_string();
                        let ui_w2 = ui_w_log.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_w2.upgrade() {
                                ui.set_detail_text(SharedString::from(m.trim()));
                                append_log(&ui, &m);
                            }
                        });
                    });

                    if let Some(err) = res.error {
                        lesson.last_error = Some(err.clone());
                        if let Some(slot) = lessons_state_bg.lock().unwrap().get_mut(idx) {
                            *slot = lesson;
                        }
                        let ui_w = ui_weak_bg.clone();
                        let ls_w = lessons_state_bg.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_w.upgrade() {
                                append_log(&ui, &format!("  LỖI: {}", err));
                                ui.set_show_logs(true);
                                let guard = ls_w.lock().unwrap();
                                refresh_visible_lessons(&ui, &guard, None);
                            }
                        });
                        if cancel_bg.load(Ordering::Relaxed) {
                            break;
                        }
                    } else {
                        lesson.has_srt_vi = true;
                        lesson.has_audio_vi = true;
                        lesson.last_error = None;
                        if let Some(slot) = lessons_state_bg.lock().unwrap().get_mut(idx) {
                            *slot = lesson;
                        }
                        let ui_w = ui_weak_bg.clone();
                        let ls_w = lessons_state_bg.clone();
                        let prog = (step + 1) as f32 / total.max(1) as f32;
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_w.upgrade() {
                                ui.set_progress(prog);
                                let guard = ls_w.lock().unwrap();
                                refresh_visible_lessons(&ui, &guard, None);
                            }
                        });
                    }
                }

                let ui_w = ui_weak_bg.clone();
                let ls_w = lessons_state_bg.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_is_running(false);
                        ui.set_status_text(SharedString::from("Hoàn thành phiên xử lý."));
                        ui.set_detail_text(SharedString::from(""));
                        let guard = ls_w.lock().unwrap();
                        refresh_visible_lessons(&ui, &guard, None);
                    }
                });
            });
        }
    };

    // Run all / Retry errors / Run one
    {
        let lessons_state = lessons_state.clone();
        let spawn_worker = spawn_worker.clone();
        ui.on_run_all_clicked(move || {
            let count = lessons_state.lock().unwrap().len();
            spawn_worker((0..count).collect());
        });
    }
    {
        let lessons_state = lessons_state.clone();
        let spawn_worker = spawn_worker.clone();
        ui.on_retry_errors_clicked(move || {
            let indices: Vec<usize> = lessons_state
                .lock()
                .unwrap()
                .iter()
                .enumerate()
                .filter(|(_, l)| l.last_error.is_some())
                .map(|(i, _)| i)
                .collect();
            spawn_worker(indices);
        });
    }
    {
        let spawn_worker = spawn_worker.clone();
        ui.on_run_one_clicked(move |idx| {
            if idx >= 0 {
                spawn_worker(vec![idx as usize]);
            }
        });
    }

    // Open VLC
    {
        let lessons_state = lessons_state.clone();
        let ui_weak = ui.as_weak();
        ui.on_open_vlc_clicked(move |idx| {
            let guard = lessons_state.lock().unwrap();
            if let Some(lesson) = guard.get(idx as usize) {
                if let Err(e) = launch_vlc(lesson) {
                    if let Some(ui) = ui_weak.upgrade() {
                        append_log(&ui, &format!("Lỗi mở VLC: {}", e));
                        ui.set_show_logs(true);
                    }
                }
            }
        });
    }

    ui.run().unwrap();
}
