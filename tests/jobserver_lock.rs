//! Tests of the lock of the server (`src/jobserver/lock.rs`).
#![cfg(unix)]

use std::fs;
use std::time::{Duration, Instant};

use atama::jobserver::Root;
use atama::jobserver::lock::{ServerLock, holder, stop, terminate};
use chrono::DateTime;

fn temp_root(name: &str) -> Root {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-lock-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    Root::new(dir)
}

fn now() -> chrono::DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339("2026-12-13T10:00:00+01:00").unwrap()
}

#[test]
fn the_lock_holds_the_pid_and_the_start_time() {
    let root = temp_root("content");
    let _lock = ServerLock::acquire(&root, now(), Duration::ZERO).unwrap();
    let text = fs::read_to_string(root.lock_file()).unwrap();
    assert_eq!(
        text,
        format!("{}\n2026-12-13T10:00:00+01:00\n", std::process::id())
    );
}

#[test]
fn a_second_lock_fails_while_the_first_one_is_held() {
    let root = temp_root("twice");
    let lock = ServerLock::acquire(&root, now(), Duration::ZERO).unwrap();

    let start = Instant::now();
    let error = ServerLock::acquire(&root, now(), Duration::from_millis(300)).unwrap_err();

    assert!(
        start.elapsed() >= Duration::from_millis(300),
        "it tried again"
    );
    assert_eq!(
        error,
        format!(
            "another job server runs with PID {} for {}",
            std::process::id(),
            root.path().display()
        )
    );
    assert_eq!(holder(&root), Some(std::process::id()));

    drop(lock);
    assert_eq!(holder(&root), None, "the lock is free");
    let _lock = ServerLock::acquire(&root, now(), Duration::ZERO).unwrap();
}

#[test]
fn the_pid_of_a_dead_server_does_not_count() {
    let root = temp_root("dead");
    assert_eq!(holder(&root), None, "no lock file");
    // The file of a server that ended: nobody holds the lock.
    fs::write(root.lock_file(), "1\n").unwrap();
    assert_eq!(holder(&root), None);
    let _lock = ServerLock::acquire(&root, now(), Duration::ZERO).unwrap();
    let text = fs::read_to_string(root.lock_file()).unwrap();
    assert!(text.starts_with(&format!("{}\n", std::process::id())));
}

#[test]
fn a_job_process_does_not_inherit_the_lock() {
    let root = temp_root("cloexec");
    let lock = ServerLock::acquire(&root, now(), Duration::ZERO).unwrap();
    // SAFETY: `fcntl` only reads the flags of the descriptor.
    let flags = unsafe { libc::fcntl(lock.raw_fd(), libc::F_GETFD) };
    assert_ne!(flags & libc::FD_CLOEXEC, 0, "close-on-exec is set");
}

#[test]
fn acquire_fails_in_a_missing_root() {
    let root = Root::new(temp_root("missing").path().join("no/such/dir"));
    let error = ServerLock::acquire(&root, now(), Duration::ZERO).unwrap_err();
    assert!(error.starts_with("cannot lock"), "{error}");
}

#[test]
fn stop_signals_the_holder_and_waits_for_the_lock() {
    let root = temp_root("stop");
    let error = stop(&root, Duration::ZERO, |_| Ok(())).unwrap_err();
    assert!(error.starts_with("no job server runs for "), "{error}");

    let lock = std::cell::RefCell::new(Some(
        ServerLock::acquire(&root, now(), Duration::ZERO).unwrap(),
    ));
    let error = stop(&root, Duration::from_millis(100), |_| Ok(())).unwrap_err();
    assert_eq!(
        error,
        format!(
            "the job server with PID {} did not stop in 100ms",
            std::process::id()
        )
    );
    let error = stop(&root, Duration::ZERO, |_| {
        Err(std::io::Error::other("denied"))
    })
    .unwrap_err();
    assert!(error.ends_with("denied"), "{error}");

    // The fake signal ends the server: it releases the lock.
    let pid = stop(&root, Duration::from_secs(5), |pid| {
        assert_eq!(pid, std::process::id());
        lock.borrow_mut().take();
        Ok(())
    })
    .unwrap();
    assert_eq!(pid, std::process::id());
}

#[test]
fn terminate_fails_for_a_process_that_does_not_exist() {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    assert!(terminate(pid).is_err());
    assert!(terminate(u32::MAX).is_err());
}
