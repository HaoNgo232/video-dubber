use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local_addr").port()
}

#[test]
fn serve_flag_starts_companion_server_and_responds_to_health() {
    let port = pick_free_port();
    let bin = env!("CARGO_BIN_EXE_video-dubber");

    let mut child = Command::new(bin)
        .args(["--cli", "--serve", "--port", &port.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn video-dubber --cli --serve");

    let addr = format!("127.0.0.1:{}", port);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut response_body = String::new();

    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().expect("try_wait") {
            panic!("video-dubber exited prematurely with status: {}", status);
        }
        if let Ok(mut stream) = TcpStream::connect(&addr) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let req = format!("GET /health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", addr);
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut raw = String::new();
                if stream.read_to_string(&mut raw).is_ok() && raw.contains("200 OK") {
                    response_body = raw;
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let mut dub_batch_response = String::new();
    if let Ok(mut stream) = TcpStream::connect(&addr) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let body = r#"{"video_id":"lifecycle-test","target_lang":"vi","synthesize":false,"cues":[]}"#;
        let req = format!(
            "POST /api/dub-batch HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            addr,
            body.len(),
            body
        );
        if stream.write_all(req.as_bytes()).is_ok() {
            let _ = stream.read_to_string(&mut dub_batch_response);
        }
    }

    let _ = child.kill();
    let _ = child.wait();

    assert!(
        response_body.contains(r#""status":"ok""#),
        "Expected /health 200 OK with status ok, got: {}",
        response_body
    );
    assert!(
        response_body.contains("capabilities"),
        "Expected /health payload to include capabilities, got: {}",
        response_body
    );
    assert!(
        dub_batch_response.contains("400 Bad Request")
            && dub_batch_response.contains(r#""error":"cues must not be empty""#),
        "Expected /api/dub-batch empty-cues validation JSON response, got: {}",
        dub_batch_response
    );
}
