use clap::Parser;
use std::collections::HashMap;
use std::path::Path;
use video_dubber::cli::CliArgs;
use video_dubber::seams::{AppConfig, DEFAULT_COMPANION_PORT};
use video_dubber::startup::{
    build_startup_command, is_startup_enabled, set_startup_enabled, RegistryStore,
    STARTUP_VALUE_NAME,
};

#[derive(Default)]
struct MockRegistryStore {
    values: HashMap<String, String>,
}

impl RegistryStore for MockRegistryStore {
    fn get_value(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.values.get(name).cloned())
    }

    fn set_value(&mut self, name: &str, value: &str) -> Result<(), String> {
        self.values.insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn delete_value(&mut self, name: &str) -> Result<(), String> {
        self.values.remove(name);
        Ok(())
    }
}

#[test]
fn windows_startup_enable_disable_and_query_use_mock_registry_without_touching_host() {
    let mut store = MockRegistryStore::default();
    let exe_path = Path::new(r"C:\Program Files\Video Dubber\video-dubber.exe");

    assert!(!is_startup_enabled(&store).unwrap());

    set_startup_enabled(&mut store, true, exe_path).unwrap();
    assert!(is_startup_enabled(&store).unwrap());
    assert_eq!(
        store.get_value(STARTUP_VALUE_NAME).unwrap().as_deref(),
        Some(r#""C:\Program Files\Video Dubber\video-dubber.exe" --serve --tray"#)
    );
    assert_eq!(
        build_startup_command(exe_path),
        r#""C:\Program Files\Video Dubber\video-dubber.exe" --serve --tray"#
    );

    set_startup_enabled(&mut store, false, exe_path).unwrap();
    assert!(!is_startup_enabled(&store).unwrap());
    assert_eq!(store.get_value(STARTUP_VALUE_NAME).unwrap(), None);

    // Disabling again when already absent should remain Ok(())
    set_startup_enabled(&mut store, false, exe_path).unwrap();
    assert!(!is_startup_enabled(&store).unwrap());
}

#[test]
fn app_config_defaults_and_roundtrip_companion_and_startup_fields() {
    let legacy_json = r#"{
        "ninerouter_url": "https://api.openai.com",
        "ninerouter_key": "sk-test",
        "chat_model": "gpt-4o-mini",
        "tts_model": "edge-tts/vi-VN-NamMinhNeural",
        "input_dir": "",
        "output_dir": "",
        "max_speed": 1.5
    }"#;
    let parsed: AppConfig = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(parsed.companion_port, DEFAULT_COMPANION_PORT);
    assert!(!parsed.companion_enabled);
    assert!(!parsed.start_on_windows_startup);

    let cfg = AppConfig {
        companion_enabled: true,
        companion_port: 18123,
        start_on_windows_startup: true,
        ..Default::default()
    };
    let serialized = serde_json::to_string(&cfg).unwrap();
    let roundtrip: AppConfig = serde_json::from_str(&serialized).unwrap();
    assert!(roundtrip.companion_enabled);
    assert_eq!(roundtrip.companion_port, 18123);
    assert!(roundtrip.start_on_windows_startup);
}

#[test]
fn cli_parses_serve_and_tray_flags_together() {
    let args = CliArgs::try_parse_from(["video-dubber", "--serve", "--tray", "--port", "18080"])
        .expect("CLI parse should succeed");
    assert!(args.serve);
    assert!(args.tray);
    assert_eq!(args.port, Some(18080));
}
