use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use video_dubber::adapters::YtDlpDownloader;
use video_dubber::seams::{
    AppConfig, HttpError, MediaAudioDownloader, Transcriber, Translator, TtsEngine,
};
use video_dubber::srt::SrtEntry;
use video_dubber::server::CompanionServer;

struct NoopTranslator;
impl Translator for NoopTranslator {
    fn translate_batch(
        &self,
        _cfg: &AppConfig,
        _entries: &[SrtEntry],
    ) -> Result<Vec<SrtEntry>, String> {
        Ok(vec![])
    }
}

struct NoopTts;
impl TtsEngine for NoopTts {
    fn synthesize(
        &self,
        _cfg: &AppConfig,
        _model: &str,
        _text: &str,
    ) -> Result<Vec<u8>, HttpError> {
        Ok(vec![])
    }
}

struct ReadyTranscriber;
impl Transcriber for ReadyTranscriber {
    fn is_available(&self, _cfg: &AppConfig) -> bool {
        true
    }

    fn transcribe(
        &self,
        _cfg: &AppConfig,
        _audio_path: &Path,
        _cancel_flag: &Arc<AtomicBool>,
    ) -> Result<Vec<SrtEntry>, String> {
        Ok(vec![])
    }
}

fn post_json(addr: std::net::SocketAddr, path: &str, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).expect("connect to companion server");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .expect("set read timeout");
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        path,
        addr,
        body.len(),
        body
    );
    stream.write_all(req.as_bytes()).expect("write request");
    let mut resp = String::new();
    stream.read_to_string(&mut resp).expect("read response");
    let status_line = resp.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body_part = resp.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status_code, body_part)
}

#[test]
fn transcribe_url_rejects_non_youtube_url() {
    struct SpyDownloader {
        called: Arc<AtomicBool>,
    }
    impl MediaAudioDownloader for SpyDownloader {
        fn is_available(&self) -> bool {
            true
        }
        fn download_audio(
            &self,
            _url: &str,
            _out_dir: &Path,
            _cancel_flag: &Arc<AtomicBool>,
        ) -> Result<PathBuf, String> {
            self.called.store(true, Ordering::SeqCst);
            Err("downloader should not have been called".to_string())
        }
    }

    let called = Arc::new(AtomicBool::new(false));
    let server = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        AppConfig::default(),
        Arc::new(NoopTranslator),
        Arc::new(NoopTts),
        Arc::new(SpyDownloader {
            called: called.clone(),
        }),
        Arc::new(ReadyTranscriber),
    )
    .expect("bind server");

    let (status, body) = post_json(
        server.addr(),
        "/api/transcribe-url",
        r#"{"url":"https://evil.example.com/file","video_id":"vid123"}"#,
    );

    assert_eq!(
        status, 400,
        "expected 400 Bad Request for non-YouTube URL, got {} ({})",
        status, body
    );
    assert!(
        !called.load(Ordering::SeqCst),
        "downloader must not be invoked for non-YouTube URL"
    );
}

#[test]
fn active_requests_same_key_does_not_clobber_other_request_cancel() {
    struct TwoPhaseDownloader {
        call_count: AtomicUsize,
        first_started: Arc<(Mutex<bool>, Condvar)>,
        release_first: Arc<(Mutex<bool>, Condvar)>,
        first_saw_cancel: Arc<AtomicBool>,
    }
    impl MediaAudioDownloader for TwoPhaseDownloader {
        fn is_available(&self) -> bool {
            true
        }
        fn download_subtitles(
            &self,
            _url: &str,
            _out_dir: &Path,
            cancel_flag: &Arc<AtomicBool>,
        ) -> Option<PathBuf> {
            let idx = self.call_count.fetch_add(1, Ordering::SeqCst);
            if idx == 0 {
                // Request A: signal it has started, then wait until released, then check cancel_flag.
                {
                    let (lock, cvar) = &*self.first_started;
                    let mut started = lock.lock().unwrap();
                    *started = true;
                    cvar.notify_all();
                }
                {
                    let (lock, cvar) = &*self.release_first;
                    let mut released = lock.lock().unwrap();
                    while !*released {
                        released = cvar.wait(released).unwrap();
                    }
                }
                // Give /api/cancel a moment if needed, or just check immediately after release.
                let deadline = Instant::now() + Duration::from_millis(500);
                while Instant::now() < deadline {
                    if cancel_flag.load(Ordering::Relaxed) {
                        self.first_saw_cancel.store(true, Ordering::SeqCst);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                None
            } else {
                // Request B: finishes immediately, triggering ActiveRequestGuard::drop for the same key.
                None
            }
        }
        fn download_audio(
            &self,
            _url: &str,
            _out_dir: &Path,
            _cancel_flag: &Arc<AtomicBool>,
        ) -> Result<PathBuf, String> {
            Err("unused".to_string())
        }
    }

    let first_started = Arc::new((Mutex::new(false), Condvar::new()));
    let release_first = Arc::new((Mutex::new(false), Condvar::new()));
    let first_saw_cancel = Arc::new(AtomicBool::new(false));

    let server = CompanionServer::bind_with_deps(
        "127.0.0.1:0",
        AppConfig::default(),
        Arc::new(NoopTranslator),
        Arc::new(NoopTts),
        Arc::new(TwoPhaseDownloader {
            call_count: AtomicUsize::new(0),
            first_started: first_started.clone(),
            release_first: release_first.clone(),
            first_saw_cancel: first_saw_cancel.clone(),
        }),
        Arc::new(ReadyTranscriber),
    )
    .expect("bind server");

    let addr = server.addr();
    let req_a = std::thread::spawn(move || {
        post_json(
            addr,
            "/api/transcribe-url",
            r#"{"url":"https://www.youtube.com/watch?v=dQw4w9WgXcQ","video_id":"v1","request_id":"shared-req"}"#,
        )
    });

    // Wait until Request A is inside download_audio.
    {
        let (lock, cvar) = &*first_started;
        let mut started = lock.lock().unwrap();
        while !*started {
            started = cvar.wait(started).unwrap();
        }
    }

    // Run Request B with the exact same request_id; it finishes immediately and drops its guard.
    let (_status_b, _body_b) = post_json(
        addr,
        "/api/transcribe-url",
        r#"{"url":"https://www.youtube.com/watch?v=dQw4w9WgXcQ","video_id":"v2","request_id":"shared-req"}"#,
    );

    // Now cancel "shared-req" while Request A is still active.
    let (cancel_status, cancel_body) =
        post_json(addr, "/api/cancel", r#"{"request_id":"shared-req"}"#);

    // Release Request A.
    {
        let (lock, cvar) = &*release_first;
        let mut released = lock.lock().unwrap();
        *released = true;
        cvar.notify_all();
    }
    let _ = req_a.join();

    assert_eq!(cancel_status, 200);
    assert!(
        cancel_body.contains("\"cancelled\":true"),
        "expected /api/cancel to find active Request A, got: {}",
        cancel_body
    );
    assert!(
        first_saw_cancel.load(Ordering::SeqCst),
        "Request A's cancel_flag should have been set"
    );
}

#[test]
fn download_audio_ignores_preexisting_srt_file() {
    let temp_root = std::env::temp_dir().join(format!(
        "cubic_red_srt_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let bin_dir = temp_root.join("bin");
    let work_dir = temp_root.join("work");
    fs::create_dir_all(&bin_dir).expect("create bin_dir");
    fs::create_dir_all(&work_dir).expect("create work_dir");

    // Pre-existing .srt file in work_dir.
    let srt_path = work_dir.join("existing.srt");
    fs::write(&srt_path, "1\n00:00:00,000 --> 00:00:01,000\nhello\n").expect("write srt");

    // Create a stub yt-dlp that exits 0 without writing any audio file.
    #[cfg(windows)]
    {
        let cmd_path = bin_dir.join("yt-dlp.cmd");
        fs::write(&cmd_path, "@echo off\r\nexit /b 0\r\n").expect("write yt-dlp.cmd");
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let sh_path = bin_dir.join("yt-dlp");
        fs::write(&sh_path, "#!/bin/sh\nexit 0\n").expect("write yt-dlp");
        let mut perms = fs::metadata(&sh_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&sh_path, perms).unwrap();
    }

    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin_dir];
    paths.extend(std::env::split_paths(&orig_path));
    let new_path = std::env::join_paths(paths).expect("join PATH");
    std::env::set_var("PATH", &new_path);

    let cancel_flag = Arc::new(AtomicBool::new(false));
    let res = YtDlpDownloader.download_audio(
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        &work_dir,
        &cancel_flag,
    );

    std::env::set_var("PATH", &orig_path);
    let _ = fs::remove_dir_all(&temp_root);

    if let Ok(returned_path) = &res {
        assert_ne!(
            returned_path.extension().and_then(|e| e.to_str()),
            Some("srt"),
            "download_audio must not return a pre-existing .srt file: {:?}",
            returned_path
        );
    }
}
