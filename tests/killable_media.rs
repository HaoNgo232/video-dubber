use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use video_dubber::adapters::{
    is_media_child_tracked, kill_media_children, output_media_child, tracked_media_child_pids,
    FfmpegAudioProcessor,
};
use video_dubber::seams::AudioProcessor;

// kill_media_children() kills every tracked pid, so these tests must not run
// in parallel or one test would reap another test's hanging child.
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
fn hanging_child() -> std::process::Child {
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "ping -n 60 127.0.0.1 > NUL"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.spawn().expect("failed to spawn hanging child")
}

#[cfg(not(windows))]
fn hanging_child() -> std::process::Child {
    let mut cmd = Command::new("sleep");
    cmd.arg("60");
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.spawn().expect("failed to spawn hanging child")
}

#[test]
fn hanging_child_returns_error_on_deadline_instead_of_blocking_forever() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let child = hanging_child();
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let res = output_media_child(child, None, "test hang", Duration::from_secs(2), &cancel);
    let elapsed = start.elapsed();
    assert!(res.is_err(), "hanging child must return Err, got Ok");
    assert!(
        elapsed < Duration::from_secs(20),
        "must return fast, took {:?}",
        elapsed
    );
}

#[test]
fn cancelled_child_returns_error_immediately() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let child = hanging_child();
    let cancel = AtomicBool::new(true);
    let start = Instant::now();
    let res = output_media_child(
        child,
        None,
        "test cancel",
        Duration::from_secs(60),
        &cancel,
    );
    let elapsed = start.elapsed();
    assert!(res.is_err(), "cancelled child must return Err, got Ok");
    assert!(
        elapsed < Duration::from_secs(20),
        "cancel must return fast, took {:?}",
        elapsed
    );
}

#[test]
fn quitting_kills_tracked_media_children() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let child = hanging_child();
    let pid = child.id();
    let handle = std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        output_media_child(child, None, "quit kill", Duration::from_secs(60), &cancel)
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    while !is_media_child_tracked(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        is_media_child_tracked(pid),
        "running media child must be tracked"
    );

    kill_media_children();
    let start = Instant::now();
    let res = handle.join().expect("worker thread panicked");
    assert!(
        res.is_ok(),
        "killed child should be reaped, got {:?}",
        res.err()
    );
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "quit kill must return fast, took {:?}",
        start.elapsed()
    );
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[test]
fn quitting_kills_in_progress_m4a_encoder() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let out = std::env::temp_dir().join(format!(
        "video_dubber_quit_encode_{}.m4a",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&out);
    let out_bg = out.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();

    let handle = std::thread::spawn(move || -> Result<(), String> {
        let mut sink = FfmpegAudioProcessor.open_m4a_encoder(&out_bg)?;
        ready_tx.send(()).expect("ready receiver dropped");
        let chunk = vec![0i16; 4800];
        for _ in 0..5000 {
            std::thread::sleep(Duration::from_millis(20));
            sink.write(&chunk)?;
        }
        sink.finish()
    });

    ready_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("encoder did not start");
    let deadline = Instant::now() + Duration::from_secs(10);
    while tracked_media_child_pids().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !tracked_media_child_pids().is_empty(),
        "in-flight m4a encoder child must be tracked"
    );

    kill_media_children();
    let res = handle.join().expect("encode thread panicked");
    assert!(res.is_err(), "killed encoder must fail, got Ok");
    assert!(!out.exists(), "killed encoder left {}", out.display());
}

#[test]
fn cancelled_encode_leaves_no_partial_tmp_file() {
    if !ffmpeg_available() {
        eprintln!("skipping: ffmpeg not installed");
        return;
    }
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let out = std::env::temp_dir().join(format!(
        "video_dubber_cancel_encode_{}.m4a",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&out);
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_bg = cancel.clone();
    let out_bg = out.clone();

    // Stream 60s of silence so ffmpeg is mid-write when Stop lands.
    let handle = std::thread::spawn(move || -> Result<(), String> {
        let mut sink = FfmpegAudioProcessor.open_m4a_encoder(&out_bg)?;
        let chunk = vec![0i16; 48_000 * 5];
        for _ in 0..12 {
            if cancel_bg.load(Ordering::Relaxed) {
                break;
            }
            sink.write(&chunk)?;
        }
        drop(sink);
        Ok(())
    });
    std::thread::sleep(Duration::from_millis(100));
    cancel.store(true, Ordering::Relaxed);
    let res = handle.join().expect("encode thread panicked");

    assert!(res.is_ok(), "cancelled encode must stop cleanly");
    assert!(!out.exists(), "cancelled encode left {}", out.display());
    let tmp = std::path::PathBuf::from(format!("{}.tmp", out.display()));
    assert!(!tmp.exists(), "cancelled encode left {}", tmp.display());
}

#[cfg(windows)]
fn noisy_stdout_child() -> std::process::Child {
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "for /L %i in (1,1,8000) do @echo 0123456789"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.spawn().expect("failed to spawn noisy child")
}

#[cfg(not(windows))]
fn noisy_stdout_child() -> std::process::Child {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "head -c 200000 /dev/zero | tr '\0' 'A'"]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.spawn().expect("failed to spawn noisy child")
}

// Regression: a child writing more than the OS pipe buffer must not stall the
// parent until the deadline; both pipes are drained while it runs.
#[test]
fn large_stdout_is_drained_without_deadline_stall() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let child = noisy_stdout_child();
    let cancel = AtomicBool::new(false);
    let start = Instant::now();
    let out = output_media_child(
        child,
        None,
        "noisy output",
        Duration::from_secs(15),
        &cancel,
    )
    .expect("large stdout must be drained instead of timing out");
    assert!(out.status.success(), "noisy child failed");
    assert!(out.stdout.len() > 70_000, "got {} bytes", out.stdout.len());
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "draining took {:?}",
        start.elapsed()
    );
}
