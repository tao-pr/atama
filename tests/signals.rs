//! Tests for `src/signals.rs`: the list of running process groups, and how
//! Atama stops them.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use atama::signals::{GRACE, SLOTS, register, running_groups, terminate_groups};

/// The list of groups is global, so the tests of this file run one at a
/// time.
static LOCK: Mutex<()> = Mutex::new(());

/// Whether the process `pid` still runs, after up to 3 seconds of waiting
/// for it to stop.
fn still_runs(pid: i32) -> bool {
    for _ in 0..300 {
        // SAFETY: signal 0 only asks whether the process exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Starts `script` in bash in its own process group. The script prints the
/// id of a child process on its first line. Then the group goes on the
/// list. Returns the id of the child process. Another thread waits for
/// bash, so that it does not stay a zombie.
fn start_group(script: &str) -> (i32, atama::signals::Registered) {
    let mut child = Command::new("bash")
        .args(["-c", script])
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let registered = register(child.id() as i32);
    thread::spawn(move || child.wait());
    (line.trim().parse().unwrap(), registered)
}

#[test]
fn a_group_is_on_the_list_while_its_guard_lives() {
    let _lock = LOCK.lock().unwrap();
    let guard = register(4_000_001);
    assert!(running_groups().contains(&4_000_001));
    drop(guard);
    assert!(!running_groups().contains(&4_000_001));
}

#[test]
fn a_group_is_not_on_a_full_list() {
    let _lock = LOCK.lock().unwrap();
    let guards: Vec<_> = (0..SLOTS as i32).map(|i| register(4_100_000 + i)).collect();
    let extra = register(4_000_002);
    assert!(!running_groups().contains(&4_000_002));
    drop(extra);
    assert_eq!(running_groups().len(), SLOTS);
    drop(guards);
    assert!(running_groups().is_empty());
}

#[test]
fn passes_the_signal_on_to_the_child_processes() {
    let _lock = LOCK.lock().unwrap();
    let (child, _registered) = start_group("sleep 30 & echo $!; wait");
    let start = Instant::now();
    assert_eq!(terminate_groups(libc::SIGTERM, GRACE), 0);
    assert!(start.elapsed() < GRACE, "{:?}", start.elapsed());
    assert!(!still_runs(child));
}

#[test]
fn kills_a_group_that_ignores_the_signal() {
    let _lock = LOCK.lock().unwrap();
    let (child, _registered) = start_group("trap '' TERM; sleep 30 & echo $!; wait");
    assert_eq!(
        terminate_groups(libc::SIGTERM, Duration::from_millis(300)),
        1
    );
    assert!(!still_runs(child));
}

#[test]
fn passes_the_signal_on_to_a_group_that_starts_during_the_grace_time() {
    let _lock = LOCK.lock().unwrap();
    // This group ignores the signal, so the grace time does not end early.
    let (stubborn, _first) = start_group("trap '' TERM; sleep 30 & echo $!; wait");
    let late = thread::spawn(|| {
        thread::sleep(Duration::from_millis(100));
        start_group("sleep 30 & echo $!; wait")
    });
    assert_eq!(
        terminate_groups(libc::SIGTERM, Duration::from_millis(600)),
        1
    );
    let (late_child, _second) = late.join().unwrap();
    assert!(!still_runs(stubborn));
    assert!(!still_runs(late_child));
}

#[test]
fn wait_for_holds_waits_until_each_hold_ends() {
    use atama::signals::{hold, holds, wait_for_holds};

    let _lock = LOCK.lock().unwrap();
    assert_eq!(holds(), 0);
    assert_eq!(wait_for_holds(Duration::from_secs(1)), 0);

    let first = hold();
    let second = hold();
    assert_eq!(holds(), 2);
    drop(second);
    // A hold that lives makes the wait end at its grace time.
    let start = Instant::now();
    assert_eq!(wait_for_holds(Duration::from_millis(50)), 1);
    assert!(start.elapsed() >= Duration::from_millis(50));

    // A hold that ends during the wait ends the wait.
    let ender = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        drop(first);
    });
    let start = Instant::now();
    assert_eq!(wait_for_holds(Duration::from_secs(5)), 0);
    assert!(start.elapsed() < Duration::from_secs(2));
    ender.join().unwrap();
}
