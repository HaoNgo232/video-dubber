#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::Parser;
use video_dubber::adapters::{
    check_environment, fetch_ninerouter_models, launch_vlc, needs_api_retry,
    open_folder_in_explorer, scan_course, FfmpegAudioProcessor, HttpTranslator, HttpTtsEngine,
    HybridTranscriber,
};
use video_dubber::cli::{apply_cli_overrides, run_cli_with_engine, CliArgs};
use video_dubber::engine::DubEngine;
use video_dubber::seams::{
    check_preflight_api_key, AppConfig, CourseEvent, LessonItem, LessonStage,
};
use video_dubber::server::CompanionServer;
use video_dubber::store::{default_db_path, SettingsStore};
use video_dubber::whisper_installer::install_local_whisper;
use slint::{CloseRequestResponse, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use video_dubber::seams::DEFAULT_COMPANION_PORT;
use video_dubber::startup::{is_startup_enabled, set_startup_enabled, WindowsRunRegistry};

thread_local! {
    static TRAY_ICON_SLOT: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
}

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

fn apply_models_to_ui(ui: &AppWindow, mut models: Vec<String>) {
    let current = ui.get_chat_model().to_string();
    if !current.trim().is_empty() && !models.iter().any(|m| m == &current) {
        models.insert(0, current.clone());
    }
    models.push("Tùy chỉnh...".to_string());

    let selected_idx = models
        .iter()
        .position(|m| m == &current)
        .unwrap_or_else(|| models.len().saturating_sub(1)) as i32;

    let slint_models: Vec<SharedString> = models.into_iter().map(SharedString::from).collect();
    ui.set_chat_models(ModelRc::from(Rc::new(VecModel::from(slint_models))));
    ui.set_chat_preset_idx(selected_idx);
}

fn jobs_from_preset(idx: i32) -> usize {
    (idx + 1).clamp(1, 8) as usize
}

fn preset_from_jobs(jobs: usize) -> i32 {
    (jobs.clamp(1, 8) - 1) as i32
}

fn stt_provider_from_idx(idx: i32) -> &'static str {
    match idx {
        1 => "local",
        2 => "api",
        _ => "auto",
    }
}

fn idx_from_stt_provider(provider: &str) -> i32 {
    match provider.trim().to_ascii_lowercase().as_str() {
        "local" => 1,
        "api" => 2,
        _ => 0,
    }
}

fn lesson_status_info(
    item: &LessonItem,
    stage_map: &HashMap<usize, LessonStage>,
    idx: usize,
) -> (&'static str, i32) {
    if let Some(stage) = stage_map.get(&idx) {
        return match stage {
            LessonStage::Transcribing => ("Đang tạo phụ đề...", 1),
            LessonStage::Translating => ("Đang dịch...", 1),
            LessonStage::QueuedForTts => ("Chờ lồng tiếng", 4),
            LessonStage::Synthesizing => ("Đang lồng tiếng...", 1),
            LessonStage::Done => ("Hoàn tất", 2),
            LessonStage::Error(_) => ("Lỗi", 3),
            LessonStage::Cancelled | LessonStage::Pending => {
                if item.has_source_srt {
                    ("Chưa làm", 0)
                } else {
                    ("Chưa có phụ đề", 5)
                }
            }
        };
    }
    if item.last_error.is_some() {
        ("Lỗi", 3)
    } else if item.has_srt_vi && item.has_audio_vi {
        ("Hoàn tất", 2)
    } else if item.has_srt_vi {
        ("Đã dịch", 0)
    } else if !item.has_source_srt {
        ("Chưa có phụ đề", 5)
    } else {
        ("Chưa làm", 0)
    }
}

fn refresh_visible_lessons(
    ui: &AppWindow,
    items: &[LessonItem],
    stage_map: &HashMap<usize, LessonStage>,
) {
    let filter_mode = ui.get_filter_mode();
    let query = ui.get_search_query().to_string().to_lowercase();
    let mut err_count = 0i32;
    let mut rows = Vec::new();

    for (idx, it) in items.iter().enumerate() {
        let (label, kind) = lesson_status_info(it, stage_map, idx);
        if kind == 3 {
            err_count += 1;
        }
        let matches_filter = match filter_mode {
            1 => kind == 0,
            2 => kind == 3,
            3 => kind == 2,
            4 => kind == 5,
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

fn parse_companion_port(raw: &str) -> u16 {
    raw.trim()
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_COMPANION_PORT)
}

fn load_tray_icon() -> tray_icon::Icon {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes)
        .expect("embedded icon.png should decode")
        .into_rgba8();
    let (width, height) = img.dimensions();
    tray_icon::Icon::from_rgba(img.into_raw(), width, height)
        .expect("tray icon RGBA should be valid")
}

fn apply_companion_server_state(
    ui: &AppWindow,
    server_slot: &Arc<Mutex<Option<CompanionServer>>>,
    status_item: &MenuItem,
    enabled: bool,
    cfg: &AppConfig,
) {
    if let Some(existing) = server_slot.lock().unwrap().take() {
        existing.shutdown();
    }
    if !enabled {
        ui.set_companion_running(false);
        ui.set_companion_status_text(SharedString::from("Chưa bật (Off)"));
        status_item.set_text("Server: Off");
        return;
    }

    let bind_addr = format!("127.0.0.1:{}", cfg.companion_port);
    let translator = match HttpTranslator::new() {
        Ok(t) => Arc::new(t),
        Err(e) => {
            ui.set_companion_running(false);
            ui.set_companion_status_text(SharedString::from(format!("Lỗi: {}", e)));
            status_item.set_text("Server: Error");
            append_log(ui, &format!("Lỗi khởi tạo Translator cho Companion Server: {}", e));
            return;
        }
    };
    let tts = match HttpTtsEngine::new() {
        Ok(t) => Arc::new(t),
        Err(e) => {
            ui.set_companion_running(false);
            ui.set_companion_status_text(SharedString::from(format!("Lỗi: {}", e)));
            status_item.set_text("Server: Error");
            append_log(ui, &format!("Lỗi khởi tạo TTS cho Companion Server: {}", e));
            return;
        }
    };

    match CompanionServer::bind(&bind_addr, cfg.clone(), translator, tts) {
        Ok(srv) => {
            let addr = srv.addr();
            *server_slot.lock().unwrap() = Some(srv);
            ui.set_companion_running(true);
            ui.set_companion_status_text(SharedString::from(format!("Đang chạy ({})", addr)));
            status_item.set_text(format!("Server: Running ({})", addr));
            append_log(ui, &format!("Companion Server listening on http://{}", addr));
        }
        Err(e) => {
            ui.set_companion_running(false);
            ui.set_companion_status_text(SharedString::from(format!("Lỗi: {}", e)));
            status_item.set_text("Server: Error");
            append_log(ui, &format!("Lỗi khởi động Companion Server: {}", e));
        }
    }
}

fn read_cfg_from_ui_no_save(ui: &AppWindow) -> AppConfig {
    let mut cfg = AppConfig::load_file_only();
    cfg.ninerouter_url = ui.get_ninerouter_url().to_string();
    cfg.ninerouter_key = ui.get_ninerouter_key().to_string();
    cfg.vieneu_url = ui.get_vieneu_url().to_string();
    cfg.tts_model = ui.get_tts_model().to_string();
    cfg.tts_api_url = ui.get_tts_api_url().to_string();
    cfg.tts_api_key = ui.get_tts_api_key().to_string();
    cfg.tts_voice = ui.get_tts_voice().to_string();
    cfg.chat_model = ui.get_chat_model().to_string();
    cfg.concurrency = jobs_from_preset(ui.get_jobs_preset_idx());
    cfg.stt_provider = stt_provider_from_idx(ui.get_stt_provider_idx()).to_string();
    cfg.stt_api_url = ui.get_stt_api_url().to_string();
    cfg.stt_api_key = ui.get_stt_api_key().to_string();
    cfg.stt_model = ui.get_stt_model().to_string();
    cfg.input_dir = ui.get_input_dir().to_string();
    cfg.output_dir = ui.get_output_dir().to_string();
    cfg.companion_enabled = ui.get_companion_enabled();
    cfg.companion_port = parse_companion_port(&ui.get_companion_port());
    cfg.start_on_windows_startup = ui.get_start_on_windows_startup();
    cfg
}

fn read_cfg_from_ui(ui: &AppWindow) -> AppConfig {
    let mut cfg = read_cfg_from_ui_no_save(ui);
    cfg.save();
    cfg.apply_env_fallback();
    cfg
}

fn record_recent_input_dir(input_dir: &str) {
    if input_dir.trim().is_empty() {
        return;
    }
    if let Ok(store) = SettingsStore::open(&default_db_path()) {
        let _ = store.record_recent_folder(input_dir);
    }
}

fn perform_scan(ui: &AppWindow, lessons_state: &Arc<Mutex<Vec<LessonItem>>>) {
    let cfg = read_cfg_from_ui_no_save(ui);
    if cfg.input_dir.trim().is_empty() {
        refresh_visible_lessons(ui, &[], &HashMap::new());
        ui.set_status_text(SharedString::from("Chọn thư mục video để tự động quét."));
        ui.set_progress(0.0);
        *lessons_state.lock().unwrap() = Vec::new();
        return;
    }
    let items = scan_course(
        PathBuf::from(&cfg.input_dir).as_path(),
        PathBuf::from(&cfg.output_dir).as_path(),
    );
    let count = items.len();
    let done_count = items.iter().filter(|i| i.has_srt_vi && i.has_audio_vi).count();
    refresh_visible_lessons(ui, &items, &HashMap::new());
    ui.set_status_text(SharedString::from(format!(
        "Tìm thấy {} video ({} đã hoàn tất).",
        count, done_count
    )));
    ui.set_progress(if count > 0 { done_count as f32 / count as f32 } else { 0.0 });
    *lessons_state.lock().unwrap() = items;
}

fn append_log(ui: &AppWindow, line: &str) {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("video-dubber.log"))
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
        let mut trim_at = current.len().saturating_sub(6000);
        while trim_at < current.len() && !current.is_char_boundary(trim_at) {
            trim_at += 1;
        }
        if let Some(pos) = current[trim_at..].find('\n') {
            current = current[trim_at + pos + 1..].to_string();
        } else {
            current = current[trim_at..].to_string();
        }
    }
    ui.set_log_text(SharedString::from(current));
}

fn main() {
    let args = CliArgs::parse();
    if args.serve && !args.tray {
        let mut cfg = AppConfig::load();
        apply_cli_overrides(&mut cfg, &args);
        let bind_addr = format!("127.0.0.1:{}", cfg.companion_port);
        let translator = Arc::new(HttpTranslator::new().expect("HTTP translator init"));
        let tts = Arc::new(HttpTtsEngine::new().expect("HTTP TTS init"));
        let server = match CompanionServer::bind(&bind_addr, cfg, translator, tts) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{}", e);
                std::process::exit(1);
            }
        };
        println!("Companion Server listening on http://{}", server.addr());
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }
    if args.cli {
        let translator = HttpTranslator::new().expect("HTTP translator init");
        let tts = HttpTtsEngine::new().expect("HTTP TTS init");
        let audio = FfmpegAudioProcessor;
        let transcriber = HybridTranscriber::new().expect("HTTP transcriber init");
        let engine = DubEngine::new(&translator, &tts, &audio).with_transcriber(&transcriber);
        let code = run_cli_with_engine(&args, &engine);
        std::process::exit(code);
    }

    let start_in_tray = args.tray;
    let ui = AppWindow::new().unwrap();
    let file_cfg = AppConfig::load_file_only();
    let mut cfg = AppConfig::load();
    apply_cli_overrides(&mut cfg, &args);
    if args.serve {
        cfg.companion_enabled = true;
    }
    ui.set_ninerouter_url(SharedString::from(cfg.ninerouter_url.as_str()));
    ui.set_ninerouter_key(SharedString::from(file_cfg.ninerouter_key.as_str()));
    ui.set_vieneu_url(SharedString::from(cfg.vieneu_url.as_str()));
    ui.set_tts_model(SharedString::from(cfg.tts_model.as_str()));
    ui.set_tts_api_url(SharedString::from(cfg.tts_api_url.as_str()));
    ui.set_tts_api_key(SharedString::from(file_cfg.tts_api_key.as_str()));
    ui.set_tts_voice(SharedString::from(cfg.tts_voice.as_str()));
    ui.set_voice_preset_idx(preset_from_voice_model(&cfg.tts_model));
    ui.set_chat_model(SharedString::from(cfg.chat_model.as_str()));
    apply_models_to_ui(&ui, vec![cfg.chat_model.clone()]);
    ui.set_jobs_preset_idx(preset_from_jobs(cfg.concurrency));
    ui.set_stt_provider_idx(idx_from_stt_provider(&cfg.stt_provider));
    ui.set_stt_api_url(SharedString::from(cfg.stt_api_url.as_str()));
    ui.set_stt_api_key(SharedString::from(file_cfg.stt_api_key.as_str()));
    ui.set_stt_model(SharedString::from(cfg.stt_model.as_str()));
    ui.set_input_dir(SharedString::from(cfg.input_dir.as_str()));
    ui.set_output_dir(SharedString::from(cfg.output_dir.as_str()));
    ui.set_companion_enabled(cfg.companion_enabled);
    ui.set_companion_port(SharedString::from(cfg.companion_port.to_string()));
    let startup_checked = is_startup_enabled(&WindowsRunRegistry).unwrap_or(cfg.start_on_windows_startup);
    ui.set_start_on_windows_startup(startup_checked);
    if cfg.ninerouter_key.trim().is_empty() && !start_in_tray {
        ui.set_active_tab(1);
    }

    // System Tray & Companion Server lifecycle
    let tray_menu = Menu::new();
    let tray_status_item = MenuItem::new("Server: Off", false, None);
    let tray_show_hide_item = MenuItem::new("Show / Hide Window", true, None);
    let tray_quit_item = MenuItem::new("Quit", true, None);
    let _ = tray_menu.append_items(&[
        &tray_status_item,
        &PredefinedMenuItem::separator(),
        &tray_show_hide_item,
        &PredefinedMenuItem::separator(),
        &tray_quit_item,
    ]);
    let show_hide_id = tray_show_hide_item.id().clone();
    let quit_id = tray_quit_item.id().clone();
    let tray_icon_built = TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("Video Dubber")
        .with_icon(load_tray_icon())
        .build()
        .ok();
    TRAY_ICON_SLOT.with(|slot| {
        *slot.borrow_mut() = tray_icon_built;
    });

    let companion_server: Arc<Mutex<Option<CompanionServer>>> = Arc::new(Mutex::new(None));
    apply_companion_server_state(
        &ui,
        &companion_server,
        &tray_status_item,
        cfg.companion_enabled,
        &cfg,
    );

    {
        let ui_weak = ui.as_weak();
        let server_slot = companion_server.clone();
        let status_item = tray_status_item.clone();
        ui.on_companion_toggled(move |enabled| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_companion_enabled(enabled);
                let updated_cfg = read_cfg_from_ui(&ui);
                apply_companion_server_state(&ui, &server_slot, &status_item, enabled, &updated_cfg);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let server_slot = companion_server.clone();
        let status_item = tray_status_item.clone();
        ui.on_companion_port_applied(move |port_str| {
            if let Some(ui) = ui_weak.upgrade() {
                let port = parse_companion_port(&port_str);
                ui.set_companion_port(SharedString::from(port.to_string()));
                let updated_cfg = read_cfg_from_ui(&ui);
                if updated_cfg.companion_enabled {
                    apply_companion_server_state(&ui, &server_slot, &status_item, true, &updated_cfg);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_windows_startup_toggled(move |enabled| {
            if let Some(ui) = ui_weak.upgrade() {
                match std::env::current_exe() {
                    Ok(exe_path) => {
                        if let Err(e) = set_startup_enabled(&mut WindowsRunRegistry, enabled, &exe_path) {
                            ui.set_start_on_windows_startup(!enabled);
                            append_log(&ui, &format!("Lỗi cài đặt khởi động cùng Windows: {}", e));
                        } else {
                            ui.set_start_on_windows_startup(enabled);
                            let _ = read_cfg_from_ui(&ui);
                        }
                    }
                    Err(e) => {
                        ui.set_start_on_windows_startup(!enabled);
                        append_log(&ui, &format!("Không thể xác định đường dẫn ứng dụng: {}", e));
                    }
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let server_slot = companion_server.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if event.id == show_hide_id {
                let ui_w = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_w.upgrade() {
                        if ui.window().is_visible() {
                            let _ = ui.hide();
                        } else {
                            let _ = ui.show();
                        }
                    }
                });
            } else if event.id == quit_id {
                let srv_slot = server_slot.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(srv) = srv_slot.lock().unwrap().take() {
                        srv.shutdown();
                    }
                    TRAY_ICON_SLOT.with(|slot| {
                        let _ = slot.borrow_mut().take();
                    });
                    let _ = slint::quit_event_loop();
                });
            }
        }));
    }
    {
        let ui_weak = ui.as_weak();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            }
            | TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let ui_w = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_w.upgrade() {
                        if ui.window().is_visible() {
                            let _ = ui.hide();
                        } else {
                            let _ = ui.show();
                        }
                    }
                });
            }
        }));
    }

    let lessons_state: Arc<Mutex<Vec<LessonItem>>> = Arc::new(Mutex::new(Vec::new()));
    let stage_map: Arc<Mutex<HashMap<usize, LessonStage>>> = Arc::new(Mutex::new(HashMap::new()));
    let cancel_flag = Arc::new(AtomicBool::new(false));

    let env_gen: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));

    let spawn_fetch_models = {
        let ui_weak = ui.as_weak();
        move |url: String, key: String, show_err_in_log: bool| {
            let ui_w = ui_weak.clone();
            std::thread::spawn(move || {
                let mut last_err = String::new();
                for attempt in 0..5 {
                    match fetch_ninerouter_models(&url, &key) {
                        Ok(models) => {
                            let count = models.len();
                            let retried = attempt > 0;
                            let ui_a = ui_w.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_a.upgrade() {
                                    apply_models_to_ui(&ui, models);
                                    if retried {
                                        append_log(
                                            &ui,
                                            &format!(
                                                "Đã tải {} model từ API (sau {} lần thử lại).",
                                                count, attempt
                                            ),
                                        );
                                    } else {
                                        append_log(&ui, &format!("Đã tải {} model từ API.", count));
                                    }
                                }
                            });
                            return;
                        }
                        Err(err) => {
                            last_err = err;
                            if attempt + 1 < 5 {
                                std::thread::sleep(Duration::from_secs(3));
                            }
                        }
                    }
                }
                if show_err_in_log {
                    let ui_e = ui_w.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_e.upgrade() {
                            append_log(&ui, &last_err);
                            ui.set_active_tab(2);
                        }
                    });
                }
            });
        }
    };

    let spawn_env_check = {
        let ui_weak = ui.as_weak();
        let env_gen = env_gen.clone();
        move |check_cfg: AppConfig, log_ok: bool, auto_retry: bool| {
            let ui_w = ui_weak.clone();
            let gen = env_gen.clone();
            let my_gen = gen.fetch_add(1, Ordering::Relaxed) + 1;
            std::thread::spawn(move || {
                let max_attempts = if auto_retry { 20 } else { 1 };
                for attempt in 0..max_attempts {
                    if gen.load(Ordering::Relaxed) != my_gen {
                        return;
                    }
                    let report = check_environment(&check_cfg);
                    let recovered = !needs_api_retry(&report);
                    let attempt_no = attempt;
                    let ui_c = ui_w.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_c.upgrade() {
                            ui.set_has_local_whisper(report.has_local_whisper);
                            if report.warnings.is_empty() {
                                ui.set_env_warning(SharedString::from(""));
                                if log_ok {
                                    append_log(&ui, "Kiểm tra môi trường: Tất cả thành phần (FFmpeg, VLC, API, TTS) đều sẵn sàng.");
                                } else if attempt_no > 0 {
                                    append_log(&ui, "API đã sẵn sàng, đã tự kết nối lại.");
                                }
                            } else {
                                let joined = report.warnings.join("\n• ");
                                let msg = format!("• {}", joined);
                                ui.set_env_warning(SharedString::from(msg.as_str()));
                                if attempt_no == 0 {
                                    for w in &report.warnings {
                                        append_log(&ui, &format!("[Cảnh báo môi trường] {}", w));
                                    }
                                }
                            }
                        }
                    });
                    if recovered {
                        return;
                    }
                    if attempt + 1 < max_attempts {
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
            });
        }
    };

    // Auto-scan course on startup + preflight environment check + fetch models
    record_recent_input_dir(&cfg.input_dir);
    perform_scan(&ui, &lessons_state);
    spawn_env_check(cfg.clone(), false, true);
    spawn_fetch_models(cfg.ninerouter_url.clone(), cfg.ninerouter_key.clone(), false);

    // Presets & Settings auto-save
    {
        let ui_weak = ui.as_weak();
        let spawn_env = spawn_env_check.clone();
        ui.on_voice_preset_changed(move |idx| {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(model) = voice_model_from_preset(idx) {
                    ui.set_tts_model(SharedString::from(model));
                }
                let updated_cfg = read_cfg_from_ui(&ui);
                spawn_env(updated_cfg, false, false);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_settings_changed(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let _ = read_cfg_from_ui(&ui);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let spawn_env = spawn_env_check.clone();
        ui.on_check_env_clicked(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let updated_cfg = read_cfg_from_ui(&ui);
                spawn_env(updated_cfg, true, false);
            }
        });
    }
    {
        let whisper_cancel = Arc::new(AtomicBool::new(false));
        let ui_weak = ui.as_weak();
        let spawn_env = spawn_env_check.clone();
        let cancel_start = whisper_cancel.clone();
        ui.on_install_whisper_clicked(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_is_installing_whisper() {
                return;
            }
            cancel_start.store(false, Ordering::Relaxed);
            ui.set_is_installing_whisper(true);
            let variant = if ui.get_whisper_install_model_idx() == 1 {
                "base"
            } else {
                "small"
            };
            ui.set_whisper_install_status(SharedString::from(format!(
                "Đang chuẩn bị cài Local Whisper ({})...",
                variant
            )));

            let ui_w = ui_weak.clone();
            let cancel_bg = cancel_start.clone();
            let spawn_env_bg = spawn_env.clone();
            let variant_owned = variant.to_string();
            std::thread::spawn(move || {
                let mut last_stage = String::new();
                let mut last_pct: Option<u8> = Some(255);
                let result = install_local_whisper(
                    &variant_owned,
                    |p| {
                        let changed = p.stage != last_stage || p.percent != last_pct;
                        if !changed {
                            return;
                        }
                        last_stage = p.stage.clone();
                        last_pct = p.percent;
                        let dl_mb = p.downloaded_bytes as f64 / (1024.0 * 1024.0);
                        let msg = if let (Some(pct), Some(total)) = (p.percent, p.total_bytes) {
                            let total_mb = total as f64 / (1024.0 * 1024.0);
                            format!("Đang tải {}: {}% ({:.1} / {:.1} MB)", p.stage, pct, dl_mb, total_mb)
                        } else {
                            format!("Đang xử lý {}: {:.1} MB", p.stage, dl_mb)
                        };
                        let ui_p = ui_w.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_p.upgrade() {
                                ui.set_whisper_install_status(SharedString::from(msg.as_str()));
                            }
                        });
                    },
                    &cancel_bg,
                );

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_w.upgrade() {
                        ui.set_is_installing_whisper(false);
                        match result {
                            Ok(_cli_path) => {
                                ui.set_has_local_whisper(true);
                                ui.set_whisper_install_status(SharedString::from(
                                    "Đã cài Local Whisper thành công.",
                                ));
                                append_log(&ui, "Đã cài Local Whisper thành công.");
                                let updated_cfg = read_cfg_from_ui_no_save(&ui);
                                spawn_env_bg(updated_cfg, true, false);
                            }
                            Err(err) => {
                                let msg = format!("Cài Local Whisper: {}", err);
                                ui.set_whisper_install_status(SharedString::from(msg.as_str()));
                                append_log(&ui, &format!("[Local Whisper] {}", err));
                            }
                        }
                    }
                });
            });
        });

        let ui_weak_cancel = ui.as_weak();
        ui.on_cancel_install_whisper_clicked(move || {
            whisper_cancel.store(true, Ordering::Relaxed);
            if let Some(ui) = ui_weak_cancel.upgrade() {
                ui.set_whisper_install_status(SharedString::from(
                    "Đang hủy cài đặt Local Whisper...",
                ));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_chat_preset_changed(move |idx| {
            if let Some(ui) = ui_weak.upgrade() {
                let models = ui.get_chat_models();
                let count = models.row_count();
                if idx >= 0 && (idx as usize) + 1 < count {
                    if let Some(val) = models.row_data(idx as usize) {
                        ui.set_chat_model(val);
                    }
                }
                let _ = read_cfg_from_ui(&ui);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_jobs_preset_changed(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                let _ = read_cfg_from_ui(&ui);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let spawn_env = spawn_env_check.clone();
        ui.on_stt_provider_changed(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                let updated_cfg = read_cfg_from_ui(&ui);
                spawn_env(updated_cfg, false, false);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let spawn_fetch = spawn_fetch_models.clone();
        ui.on_refresh_models_clicked(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let updated_cfg = read_cfg_from_ui(&ui);
                spawn_fetch(updated_cfg.ninerouter_url, updated_cfg.ninerouter_key, true);
            }
        });
    }

    // Browse folders (auto-scan immediately after selecting folder)
    {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        ui.on_browse_input(move || {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Some(ui) = ui_weak.upgrade() {
                    let path_str = folder.display().to_string();
                    ui.set_input_dir(SharedString::from(path_str.as_str()));
                    let _ = read_cfg_from_ui(&ui);
                    record_recent_input_dir(&path_str);
                    perform_scan(&ui, &lessons_state);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        ui.on_browse_output(move || {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_output_dir(SharedString::from(folder.display().to_string()));
                    let _ = read_cfg_from_ui(&ui);
                    perform_scan(&ui, &lessons_state);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        ui.on_clear_output(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_output_dir(SharedString::from(""));
                let _ = read_cfg_from_ui(&ui);
                perform_scan(&ui, &lessons_state);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_open_output_folder(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let out = ui.get_output_dir().to_string();
                let target = if out.trim().is_empty() {
                    ui.get_input_dir().to_string()
                } else {
                    out
                };
                if target.trim().is_empty() {
                    append_log(&ui, "Chưa chọn thư mục video hoặc thư mục xuất.");
                    ui.set_active_tab(2);
                    return;
                }
                let dir = PathBuf::from(target);
                if let Err(e) = open_folder_in_explorer(&dir) {
                    append_log(&ui, &e);
                    ui.set_active_tab(2);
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
                    let log_path = dir.join("video-dubber.log");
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
            if let Some(ui) = ui_weak.upgrade() {
                let saved = read_cfg_from_ui(&ui);
                record_recent_input_dir(&saved.input_dir);
                perform_scan(&ui, &lessons_state);
            }
        });
    }

    // Filter
    {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        let stage_map = stage_map.clone();
        ui.on_filter_changed(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let guard = lessons_state.lock().unwrap();
                let smap = stage_map.lock().unwrap();
                refresh_visible_lessons(&ui, &guard, &smap);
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
                ui.set_is_stopping(true);
                ui.set_status_text(SharedString::from("Đang dừng sau câu hiện tại..."));
            }
        });
    }

    // Worker spawner (delegates to DubEngine::process_course)
    let spawn_worker = {
        let ui_weak = ui.as_weak();
        let lessons_state = lessons_state.clone();
        let stage_map = stage_map.clone();
        let cancel_flag = cancel_flag.clone();
        move |indices: Vec<usize>| {
            if indices.is_empty() {
                return;
            }
            let Some(ui) = ui_weak.upgrade() else { return };
            let cfg = read_cfg_from_ui(&ui);
            let queued_lessons: Vec<LessonItem> = {
                let ls = lessons_state.lock().unwrap();
                indices
                    .iter()
                    .filter_map(|&orig_idx| ls.get(orig_idx).cloned())
                    .collect()
            };
            let queued_refs: Vec<&LessonItem> = queued_lessons.iter().collect();
            if let Err(msg) = check_preflight_api_key(&cfg, &queued_refs) {
                append_log(&ui, &msg);
                ui.set_status_text(SharedString::from(msg.as_str()));
                ui.set_active_tab(1);
                return;
            }
            cancel_flag.store(false, Ordering::Relaxed);
            ui.set_is_stopping(false);
            ui.set_is_running(true);
            ui.set_progress(0.0);

            let ui_weak_bg = ui_weak.clone();
            let lessons_state_bg = lessons_state.clone();
            let stage_map_bg = stage_map.clone();
            let cancel_bg = cancel_flag.clone();

            std::thread::spawn(move || {
                struct RunningGuard {
                    ui_weak: slint::Weak<AppWindow>,
                    lessons_state: Arc<Mutex<Vec<LessonItem>>>,
                    stage_map: Arc<Mutex<HashMap<usize, LessonStage>>>,
                    cancel_flag: Arc<AtomicBool>,
                    panicked: bool,
                }
                impl Drop for RunningGuard {
                    fn drop(&mut self) {
                        if let Ok(mut smap) = self.stage_map.lock() {
                            smap.clear();
                        }
                        let ui_w = self.ui_weak.clone();
                        let ls_w = self.lessons_state.clone();
                        let panicked = self.panicked;
                        let cancelled = self.cancel_flag.load(Ordering::Relaxed);
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_w.upgrade() {
                                ui.set_is_running(false);
                                ui.set_is_stopping(false);
                                ui.set_status_text(SharedString::from(if panicked {
                                    "Lỗi nội bộ trong luồng xử lý."
                                } else if cancelled {
                                    "Đã dừng theo yêu cầu."
                                } else {
                                    "Hoàn thành phiên xử lý."
                                }));
                                ui.set_detail_text(SharedString::from(""));
                                let guard = ls_w.lock().unwrap();
                                refresh_visible_lessons(&ui, &guard, &HashMap::new());
                            }
                        });
                    }
                }

                let mut guard = RunningGuard {
                    ui_weak: ui_weak_bg.clone(),
                    lessons_state: lessons_state_bg.clone(),
                    stage_map: stage_map_bg.clone(),
                    cancel_flag: cancel_bg.clone(),
                    panicked: true,
                };

                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let translator = HttpTranslator::new().expect("HTTP translator init");
                    let tts = HttpTtsEngine::new().expect("HTTP TTS init");
                    let audio = FfmpegAudioProcessor;
                    let transcriber = HybridTranscriber::new().expect("HTTP transcriber init");
                    let engine = DubEngine::new(&translator, &tts, &audio).with_transcriber(&transcriber);

                    let selected: Vec<(usize, LessonItem)> = {
                        let ls = lessons_state_bg.lock().unwrap();
                        indices
                            .iter()
                            .filter_map(|&orig_idx| ls.get(orig_idx).cloned().map(|it| (orig_idx, it)))
                            .collect()
                    };
                    let target_lessons: Vec<LessonItem> = selected.iter().map(|(_, l)| l.clone()).collect();
                    let total = target_lessons.len();
                    let completed_count = AtomicUsize::new(0);

                    engine.process_course(&cfg, &target_lessons, false, &cancel_bg, &|ev| {
                        match ev {
                            CourseEvent::StageChanged { index, stage } => {
                                let Some((orig_idx, _)) = selected.get(index) else { return };
                                let orig_idx = *orig_idx;

                                match &stage {
                                    LessonStage::Done => {
                                        if let Some(slot) = lessons_state_bg.lock().unwrap().get_mut(orig_idx) {
                                            slot.has_srt_vi = true;
                                            slot.has_audio_vi = true;
                                            slot.last_error = None;
                                        }
                                        completed_count.fetch_add(1, Ordering::Relaxed);
                                    }
                                    LessonStage::Error(err) => {
                                        if let Some(slot) = lessons_state_bg.lock().unwrap().get_mut(orig_idx) {
                                            slot.last_error = Some(err.clone());
                                        }
                                        completed_count.fetch_add(1, Ordering::Relaxed);
                                    }
                                    LessonStage::Cancelled => {
                                        if let Some(slot) = lessons_state_bg.lock().unwrap().get_mut(orig_idx) {
                                            slot.last_error = None;
                                        }
                                        completed_count.fetch_add(1, Ordering::Relaxed);
                                    }
                                    LessonStage::Translating => {
                                        if let Some(slot) = lessons_state_bg.lock().unwrap().get_mut(orig_idx) {
                                            slot.has_source_srt = true;
                                        }
                                    }
                                    LessonStage::QueuedForTts => {
                                        if let Some(slot) = lessons_state_bg.lock().unwrap().get_mut(orig_idx) {
                                            slot.has_source_srt = true;
                                            slot.has_srt_vi = true;
                                        }
                                    }
                                    _ => {}
                                }

                                let (active_stt, active_trans, active_tts) = {
                                    let mut smap = stage_map_bg.lock().unwrap();
                                    smap.insert(orig_idx, stage.clone());
                                    let stt = smap.values().filter(|s| matches!(s, LessonStage::Transcribing)).count();
                                    let t = smap.values().filter(|s| matches!(s, LessonStage::Translating)).count();
                                    let s = smap.values().filter(|s| matches!(s, LessonStage::Synthesizing)).count();
                                    (stt, t, s)
                                };

                                let done_now = completed_count.load(Ordering::Relaxed);
                                let prog = done_now as f32 / total.max(1) as f32;
                                let ui_w = ui_weak_bg.clone();
                                let ls_w = lessons_state_bg.clone();
                                let sm_w = stage_map_bg.clone();
                                let cancel_ui = cancel_bg.clone();
                                let title = target_lessons[index].rel_title.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = ui_w.upgrade() {
                                        ui.set_progress(prog);
                                        if !cancel_ui.load(Ordering::Relaxed) {
                                            let stt_part = if active_stt > 0 {
                                                format!("Tạo phụ đề: {}, ", active_stt)
                                            } else {
                                                String::new()
                                            };
                                            ui.set_status_text(SharedString::from(format!(
                                                "Tiến độ {}/{} xong ({}Đang dịch: {}, Đang lồng tiếng: {})",
                                                done_now, total, stt_part, active_trans, active_tts
                                            )));
                                        }
                                        if let LessonStage::Error(err) = &stage {
                                            append_log(&ui, &format!("  LỖI [{}]: {}", title, err));
                                        }
                                        let ls = ls_w.lock().unwrap();
                                        let smap = sm_w.lock().unwrap();
                                        refresh_visible_lessons(&ui, &ls, &smap);
                                    }
                                });
                            }
                            CourseEvent::Log { title, message, .. } => {
                                let m = format!("[{}] {}", title, message.trim());
                                let ui_w = ui_weak_bg.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = ui_w.upgrade() {
                                        ui.set_detail_text(SharedString::from(m.as_str()));
                                        append_log(&ui, &m);
                                    }
                                });
                            }
                            CourseEvent::LessonCompleted(_) => {}
                        }
                    });
                }));
                guard.panicked = res.is_err();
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
        let lessons_state = lessons_state.clone();
        let spawn_worker = spawn_worker.clone();
        ui.on_run_one_clicked(move |idx| {
            if idx >= 0 {
                let uidx = idx as usize;
                if let Some(lesson) = lessons_state.lock().unwrap().get_mut(uidx) {
                    if lesson.has_srt_vi && lesson.has_audio_vi {
                        let _ = std::fs::remove_file(&lesson.out_audio_path);
                        lesson.has_audio_vi = false;
                    }
                }
                spawn_worker(vec![uidx]);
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
                        ui.set_active_tab(2);
                    }
                }
            }
        });
    }

    // Save settings on window close; hide to tray when Companion Server is active
    {
        let ui_weak = ui.as_weak();
        let server_slot = companion_server.clone();
        ui.window().on_close_requested(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let _ = read_cfg_from_ui(&ui);
            }
            let server_active = server_slot.lock().unwrap().is_some();
            if !server_active {
                TRAY_ICON_SLOT.with(|slot| {
                    let _ = slot.borrow_mut().take();
                });
                let _ = slint::quit_event_loop();
            }
            CloseRequestResponse::HideWindow
        });
    }

    if !start_in_tray {
        ui.show().unwrap();
    }
    slint::run_event_loop_until_quit().unwrap();
}
