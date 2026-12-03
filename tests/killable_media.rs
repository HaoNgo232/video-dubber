use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use video_dubber::adapters::output_media_child;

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
