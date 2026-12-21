// Regression tests for the startup race: the app launches before the local
// API server (e.g. 9Router) is listening, so the model fetch must keep
// retrying until the server comes up instead of giving up after a few tries.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;
use video_dubber::adapters::fetch_ninerouter_models_with_retry;

/// Reserve a free port, then release it (nothing listens there yet).
fn closed_port() -> u16 {
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    port
}

/// Start listening on `port` only after `delay`, then serve /v1/models.
fn delayed_server(port: u16, delay: Duration) {
    thread::spawn(move || {
        thread::sleep(delay);
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let body = r#"{"data":[{"id":"test-model"}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(resp.as_bytes());
        }
    });
}

#[test]
fn fetch_with_retry_succeeds_when_server_starts_late() {
    let port = closed_port();
    delayed_server(port, Duration::from_millis(3500));
    let url = format!("http://127.0.0.1:{}", port);
    let (models, retries) =
        fetch_ninerouter_models_with_retry(&url, "", 40, Duration::from_millis(200))
            .expect("fetch must succeed once the late server is up");
    assert_eq!(models, vec!["test-model".to_string()]);
    assert!(retries > 0, "server started late, so a retry must have happened");
}

#[test]
fn fetch_with_retry_errors_when_server_never_starts() {
    let url = format!("http://127.0.0.1:{}", closed_port());
    let err = fetch_ninerouter_models_with_retry(&url, "", 3, Duration::from_millis(50))
        .expect_err("fetch must fail when nothing ever listens");
    assert!(
        err.contains("Không thể kết nối"),
        "expected connection error, got: {}",
        err
    );
}
