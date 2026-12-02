use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use video_dubber::adapters::{
    check_environment_with_managed_dir, find_local_whisper_in, resolve_whisper_model_path,
    LocalWhisperBin,
};
use video_dubber::seams::AppConfig;
use video_dubber::whisper_installer::{
    extract_whisper_zip_atomic, find_managed_ggml_model_in, find_managed_whisper_cli_in,
    install_local_whisper_with_urls, managed_whisper_dir_from, InstallProgress,
};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn temp_test_dir(label: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "vd_whisper_test_{}_{}_{}",
        label,
        std::process::id(),
        id
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

struct DirGuard(PathBuf);
impl Drop for DirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_test_zip_bytes() -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();
        zw.start_file("Release/whisper-cli.exe", opts).unwrap();
        zw.write_all(b"MZ-fake-whisper-cli").unwrap();
        zw.start_file("Release/whisper.dll", opts).unwrap();
        zw.write_all(b"fake-whisper-dll").unwrap();
        zw.start_file("Release/README.txt", opts).unwrap();
        zw.write_all(b"ignore me").unwrap();
        zw.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn test_managed_whisper_dir_and_discovery() {
    let base = temp_test_dir("discovery");
    let _guard = DirGuard(base.clone());

    assert_eq!(managed_whisper_dir_from(None), None);
    let managed = managed_whisper_dir_from(Some(&base)).unwrap();
    assert_eq!(managed, base.join("video-dubber").join("whisper"));
    fs::create_dir_all(&managed).unwrap();

    assert_eq!(find_managed_whisper_cli_in(&managed), None);

    let cli_path = managed.join("whisper-cli.exe");
    fs::write(&cli_path, b"dummy").unwrap();
    assert_eq!(
        find_managed_whisper_cli_in(&managed),
        Some(cli_path.clone())
    );

    if let Some(LocalWhisperBin::WhisperCli(found)) = find_local_whisper_in(Some(&managed)) {
        // Either found in PATH or in managed dir; if not in PATH, must match managed cli_path.
        if found.as_os_str() != "whisper-cli" {
            assert_eq!(found, cli_path);
        }
    } else {
        panic!("Expected WhisperCli to be discovered");
    }

    let cfg = AppConfig::default();
    let report = check_environment_with_managed_dir(&cfg, Some(&managed));
    assert!(report.has_local_whisper);
}

#[test]
fn test_model_discovery_ignores_tmp_and_prefers_explicit_path() {
    let base = temp_test_dir("model_disc");
    let _guard = DirGuard(base.clone());
    let managed = managed_whisper_dir_from(Some(&base)).unwrap();
    fs::create_dir_all(&managed).unwrap();

    // Partial .tmp must be ignored
    fs::write(managed.join("ggml-small.bin.tmp"), b"partial").unwrap();
    assert_eq!(find_managed_ggml_model_in(&managed, None), None);

    let base_bin = managed.join("ggml-base.bin");
    fs::write(&base_bin, b"base-weights").unwrap();
    assert_eq!(
        find_managed_ggml_model_in(&managed, Some("whisper-large-v3-turbo")),
        Some(base_bin.clone())
    );

    let small_bin = managed.join("ggml-small.bin");
    fs::write(&small_bin, b"small-weights").unwrap();
    assert_eq!(
        find_managed_ggml_model_in(&managed, Some("base")),
        Some(base_bin)
    );
    assert_eq!(
        find_managed_ggml_model_in(&managed, Some("")),
        Some(small_bin.clone())
    );

    let explicit_file = base.join("custom-model.bin");
    fs::write(&explicit_file, b"custom").unwrap();
    let mut cfg = AppConfig {
        stt_model: explicit_file.to_string_lossy().to_string(),
        ..Default::default()
    };
    assert_eq!(
        resolve_whisper_model_path(&cfg, Some(&managed)),
        Some(explicit_file)
    );

    cfg.stt_model = "whisper-large-v3-turbo".to_string();
    assert_eq!(
        resolve_whisper_model_path(&cfg, Some(&managed)),
        Some(small_bin)
    );
}

#[test]
fn test_extract_whisper_zip_atomic_and_cancel_cleanup() {
    let base = temp_test_dir("zip_extract");
    let _guard = DirGuard(base.clone());
    let zip_path = base.join("whisper-bin-x64.zip");
    fs::write(&zip_path, build_test_zip_bytes()).unwrap();

    let cancel = AtomicBool::new(true);
    let cancelled_dir = base.join("cancelled");
    let err = extract_whisper_zip_atomic(&zip_path, &cancelled_dir, &cancel).unwrap_err();
    assert!(err.contains("hủy"));
    assert!(!cancelled_dir.join("whisper-cli.exe").exists());
    assert!(!cancelled_dir.join("whisper-cli.exe.tmp").exists());

    let ok_flag = AtomicBool::new(false);
    let ok_dir = base.join("ok");
    let cli = extract_whisper_zip_atomic(&zip_path, &ok_dir, &ok_flag).unwrap();
    assert_eq!(cli, ok_dir.join("whisper-cli.exe"));
    assert!(ok_dir.join("whisper-cli.exe").is_file());
    assert!(ok_dir.join("whisper.dll").is_file());
    assert!(!ok_dir.join("README.txt").exists());
    assert!(!ok_dir.join("whisper-cli.exe.tmp").exists());
}

#[test]
fn test_install_local_whisper_offline_mock_server_and_cancel_cleanup() {
    let zip_bytes = Arc::new(build_test_zip_bytes());
    let model_bytes = Arc::new(vec![b'M'; 128 * 1024]);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let zip_srv = Arc::clone(&zip_bytes);
    let model_srv = Arc::clone(&model_bytes);
    let server = thread::spawn(move || {
        // Handle up to 4 requests (2 for happy path, 2 for cancel path)
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut req_buf = [0u8; 2048];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let req_str = String::from_utf8_lossy(&req_buf[..n]);
            let body: &[u8] = if req_str.contains("/whisper-bin-x64.zip") {
                &zip_srv
            } else {
                &model_srv
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        }
    });

    let zip_url = format!("http://{}/whisper-bin-x64.zip", addr);
    let model_url = format!("http://{}/ggml-base.bin", addr);

    // 1. Happy path
    let base_ok = temp_test_dir("install_ok");
    let _guard_ok = DirGuard(base_ok.clone());
    let cancel_ok = AtomicBool::new(false);
    let mut progress_events: Vec<InstallProgress> = Vec::new();
    let cli_path = install_local_whisper_with_urls(
        &base_ok,
        "base",
        &zip_url,
        &model_url,
        |p| progress_events.push(p),
        &cancel_ok,
    )
    .expect("offline install should succeed");

    assert_eq!(cli_path, base_ok.join("whisper-cli.exe"));
    assert!(base_ok.join("whisper-cli.exe").is_file());
    assert!(base_ok.join("whisper.dll").is_file());
    assert_eq!(
        fs::read(base_ok.join("ggml-base.bin")).unwrap().len(),
        model_bytes.len()
    );
    assert!(!base_ok.join("whisper-bin-x64.zip").exists());
    assert!(!base_ok.join("whisper-bin-x64.zip.tmp").exists());
    assert!(!base_ok.join("ggml-base.bin.tmp").exists());
    assert!(progress_events.iter().any(|p| p.percent == Some(100)));

    // 2. Cancellation mid-model download leaves no corrupted .bin or .tmp
    let base_cancel = temp_test_dir("install_cancel");
    let _guard_cancel = DirGuard(base_cancel.clone());
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_cb = Arc::clone(&cancel_flag);
    let res = install_local_whisper_with_urls(
        &base_cancel,
        "base",
        &zip_url,
        &model_url,
        move |p| {
            if p.stage == "ggml-base.bin" && p.downloaded_bytes > 0 {
                cancel_cb.store(true, Ordering::Relaxed);
            }
        },
        &cancel_flag,
    );
    assert!(res.is_err());
    assert!(!base_cancel.join("ggml-base.bin").exists());
    assert!(!base_cancel.join("ggml-base.bin.tmp").exists());

    let _ = server.join();
}

#[test]
fn test_resolve_whisper_bin_zip_url_skips_source_only_releases() {
    let releases_json = r#"[
        {
            "tag_name": "v1.9.6",
            "assets": []
        },
        {
            "tag_name": "b5907",
            "assets": [
                {
                    "name": "whisper-bin-Win32.zip",
                    "browser_download_url": "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-Win32.zip"
                },
                {
                    "name": "whisper-bin-x64.zip",
                    "browser_download_url": "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip"
                }
            ]
        }
    ]"#;
    let resolved =
        video_dubber::whisper_installer::resolve_whisper_bin_zip_url_from_releases_json(
            releases_json,
        );
    assert_eq!(
        resolved.as_deref(),
        Some("https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip")
    );
    assert_eq!(
        video_dubber::whisper_installer::resolve_whisper_bin_zip_url_from_releases_json("[]"),
        None
    );
}
