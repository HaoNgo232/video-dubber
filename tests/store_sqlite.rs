use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use video_dubber::adapters::scan_course;
use video_dubber::seams::AppConfig;
use video_dubber::store::{default_db_path, SettingsStore};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("video_dubber_store_{}_{}_{}", prefix, pid, id));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("failed to create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn test_sqlite_schema_wal_and_user_version() {
    let dir = TempDirGuard::new("schema");
    let db_path = dir.path.join("nested").join("sub").join("video-dubber.db");

    let store = SettingsStore::open(&db_path).expect("open store");
    assert!(db_path.exists(), "DB file should be created with parent dirs");

    let journal_mode: String = store
        .connection()
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .expect("query journal_mode");
    assert_eq!(journal_mode.to_lowercase(), "wal");

    let user_version: i64 = store
        .connection()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("query user_version");
    assert_eq!(user_version, 1);

    let tables: Vec<String> = store
        .connection()
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(tables.contains(&"app_settings".to_string()));
    assert!(tables.contains(&"recent_folders".to_string()));
}

#[test]
fn test_save_and_reload_app_config_roundtrip() {
    let dir = TempDirGuard::new("roundtrip");
    let db_path = dir.path.join("video-dubber.db");
    let legacy_path = dir.path.join("video-dubber.config.json");

    let cfg = AppConfig {
        ninerouter_url: "https://example.invalid/v1".to_string(),
        ninerouter_key: "sk-test-123".to_string(),
        chat_model: "custom-model".to_string(),
        tts_model: "vieneu-tts".to_string(),
        input_dir: dir.path.join("videos").display().to_string(),
        output_dir: dir.path.join("out").display().to_string(),
        max_speed: 1.35,
        concurrency: 5,
        vieneu_url: "http://localhost:8123".to_string(),
        stt_provider: "api".to_string(),
        stt_api_url: "https://stt.example.invalid".to_string(),
        stt_api_key: "stt-key-456".to_string(),
        stt_model: "whisper-1".to_string(),
        ..AppConfig::default()
    };

    cfg.save_to(&db_path).expect("save_to");

    let reloaded = AppConfig::load_file_only_from(&db_path, &legacy_path);
    assert_eq!(reloaded.ninerouter_url, cfg.ninerouter_url);
    assert_eq!(reloaded.ninerouter_key, cfg.ninerouter_key);
    assert_eq!(reloaded.chat_model, cfg.chat_model);
    assert_eq!(reloaded.tts_model, cfg.tts_model);
    assert_eq!(reloaded.input_dir, cfg.input_dir);
    assert_eq!(reloaded.output_dir, cfg.output_dir);
    assert!((reloaded.max_speed - 1.35).abs() < f32::EPSILON);
    assert_eq!(reloaded.concurrency, 5);
    assert_eq!(reloaded.vieneu_url, cfg.vieneu_url);
    assert_eq!(reloaded.stt_provider, cfg.stt_provider);
    assert_eq!(reloaded.stt_api_url, cfg.stt_api_url);
    assert_eq!(reloaded.stt_api_key, cfg.stt_api_key);
    assert_eq!(reloaded.stt_model, cfg.stt_model);
}

#[test]
fn test_legacy_json_migration_is_one_time() {
    let dir = TempDirGuard::new("migrate");
    let db_path = dir.path.join("video-dubber.db");
    let legacy_path = dir.path.join("video-dubber.config.json");

    let legacy_cfg = AppConfig {
        ninerouter_url: "https://legacy.example.invalid".to_string(),
        ninerouter_key: "legacy-secret".to_string(),
        chat_model: "legacy-chat".to_string(),
        concurrency: 6,
        ..Default::default()
    };
    fs::write(&legacy_path, serde_json::to_string_pretty(&legacy_cfg).unwrap()).unwrap();

    // First load migrates legacy JSON into SQLite.
    let first = AppConfig::load_file_only_from(&db_path, &legacy_path);
    assert_eq!(first.ninerouter_url, "https://legacy.example.invalid");
    assert_eq!(first.ninerouter_key, "legacy-secret");
    assert_eq!(first.chat_model, "legacy-chat");
    assert_eq!(first.concurrency, 6);

    // Overwrite legacy JSON with different values; SQLite should win on subsequent loads.
    let changed_legacy = AppConfig {
        ninerouter_url: "https://should-be-ignored.invalid".to_string(),
        chat_model: "ignored-model".to_string(),
        ..Default::default()
    };
    fs::write(
        &legacy_path,
        serde_json::to_string_pretty(&changed_legacy).unwrap(),
    )
    .unwrap();

    let second = AppConfig::load_file_only_from(&db_path, &legacy_path);
    assert_eq!(second.ninerouter_url, "https://legacy.example.invalid");
    assert_eq!(second.chat_model, "legacy-chat");
}

#[test]
fn test_recent_folders_ordering_and_dedup() {
    let dir = TempDirGuard::new("recent");
    let db_path = dir.path.join("video-dubber.db");
    let store = SettingsStore::open(&db_path).expect("open store");

    store.record_recent_folder_at("   ", 500).unwrap();
    store.record_recent_folder_at(r"D:\courses\a", 1000).unwrap();
    store.record_recent_folder_at(r"D:\courses\b", 2000).unwrap();
    store.record_recent_folder_at(r"D:\courses\c", 3000).unwrap();

    let list = store.list_recent_folders(10).unwrap();
    assert_eq!(
        list,
        vec![
            r"D:\courses\c".to_string(),
            r"D:\courses\b".to_string(),
            r"D:\courses\a".to_string(),
        ]
    );

    // Re-opening folder a moves it to the top without duplicating.
    store.record_recent_folder_at(r"D:\courses\a", 4000).unwrap();
    let updated = store.list_recent_folders(10).unwrap();
    assert_eq!(
        updated,
        vec![
            r"D:\courses\a".to_string(),
            r"D:\courses\c".to_string(),
            r"D:\courses\b".to_string(),
        ]
    );

    let limited = store.list_recent_folders(2).unwrap();
    assert_eq!(
        limited,
        vec![r"D:\courses\a".to_string(), r"D:\courses\c".to_string()]
    );
}

#[test]
fn test_filesystem_remains_ssot_when_outputs_deleted() {
    let dir = TempDirGuard::new("ssot");
    let input_dir = dir.path.join("in");
    let output_dir = dir.path.join("out");
    let db_path = dir.path.join("video-dubber.db");
    fs::create_dir_all(&input_dir).unwrap();
    fs::create_dir_all(&output_dir).unwrap();

    fs::write(input_dir.join("01_intro.mp4"), b"video").unwrap();
    fs::write(input_dir.join("01_intro.srt"), "1\n00:00:00,000 --> 00:00:01,000\nHi\n").unwrap();
    let out_srt = output_dir.join("01_intro.vi.srt");
    let out_audio = output_dir.join("01_intro.vi.m4a");
    fs::write(&out_srt, "1\n00:00:00,000 --> 00:00:01,000\nChao\n").unwrap();
    fs::write(&out_audio, vec![0u8; 2048]).unwrap();

    let cfg = AppConfig {
        input_dir: input_dir.display().to_string(),
        output_dir: output_dir.display().to_string(),
        ..Default::default()
    };
    cfg.save_to(&db_path).unwrap();

    let first_scan = scan_course(&input_dir, &output_dir);
    assert_eq!(first_scan.len(), 1);
    assert!(first_scan[0].has_srt_vi);
    assert!(first_scan[0].has_audio_vi);

    // Delete generated outputs on disk; scan_course must immediately reflect not done.
    fs::remove_file(&out_srt).unwrap();
    fs::remove_file(&out_audio).unwrap();

    let second_scan = scan_course(&input_dir, &output_dir);
    assert_eq!(second_scan.len(), 1);
    assert!(!second_scan[0].has_srt_vi);
    assert!(!second_scan[0].has_audio_vi);
}

#[test]
fn test_default_db_path_ends_with_video_dubber_db() {
    let path = default_db_path();
    assert_eq!(
        path.file_name().and_then(|n| n.to_str()),
        Some("video-dubber.db")
    );
}
