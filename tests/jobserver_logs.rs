//! Tests of `atama jobserver logs` (`src/jobserver/logs.rs`).

use std::fs::{self, OpenOptions};
use std::io::Write;

use atama::jobserver::logs::{Follower, Printed, find, follow, list, print, tail};
use atama::jobserver::{Folder, JobStatus, Root};
use chrono::DateTime;

fn temp_root(name: &str) -> Root {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-logs-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let root = Root::new(dir);
    root.create_dirs().unwrap();
    root
}

/// Writes the job `base` in `folder`, with the log `log` if it is set.
fn job(root: &Root, folder: Folder, base: &str, log: Option<&str>) {
    let dir = root.dir(folder);
    fs::write(dir.join(format!("{base}.md")), "# Job\n").unwrap();
    if let Some(log) = log {
        fs::write(dir.join(format!("{base}.log")), log).unwrap();
    }
}

/// Writes the status file of the ended job `base` with its end time.
fn ended(root: &Root, folder: Folder, base: &str, at: &str) {
    let mut status = JobStatus::new(base);
    status.ended_at = Some(DateTime::parse_from_rfc3339(at).unwrap());
    status
        .write(&root.dir(folder).join(format!("{base}.status.json")))
        .unwrap();
}

fn append(root: &Root, folder: Folder, base: &str, text: &str) {
    let path = root.dir(folder).join(format!("{base}.log"));
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn printed(root: &Root, id: &str, lines: Option<usize>) -> (Printed, String) {
    let mut out = Vec::new();
    let result = print(root, id, lines, &mut out).unwrap();
    (result, String::from_utf8(out).unwrap())
}

#[test]
fn tail_keeps_the_last_lines() {
    assert_eq!(tail(b"a\nb\nc\n", 2), b"b\nc\n");
    assert_eq!(tail(b"a\nb\nc", 2), b"b\nc");
    assert_eq!(tail(b"a\nb\n", 5), b"a\nb\n");
    assert_eq!(tail(b"a\nb\n", 0), b"");
    assert_eq!(tail(b"", 3), b"");
}

#[test]
fn finds_the_running_job_first_then_pending_then_the_newest_ended_job() {
    let root = temp_root("find");
    job(&root, Folder::Done, "20261210-report", Some("old\n"));
    ended(
        &root,
        Folder::Done,
        "20261210-report",
        "2026-12-10T10:00:00+01:00",
    );
    job(&root, Folder::Failed, "20261212-report", Some("failed\n"));
    ended(
        &root,
        Folder::Failed,
        "20261212-report",
        "2026-12-12T10:00:00+01:00",
    );
    job(&root, Folder::Done, "20261212-report_2", Some("newest\n"));
    ended(
        &root,
        Folder::Done,
        "20261212-report_2",
        "2026-12-12T11:00:00+01:00",
    );
    job(&root, Folder::Done, "20261212-other", Some("other\n"));

    let found = find(&root, "report").unwrap();
    let bases: Vec<&str> = found.iter().map(|job| job.base.as_str()).collect();
    assert_eq!(
        bases,
        ["20261212-report_2", "20261212-report", "20261210-report"]
    );
    assert_eq!(
        printed(&root, "report", None),
        (Printed::Log(Folder::Done), "newest\n".to_string())
    );

    job(&root, Folder::Pending, "report", None);
    assert_eq!(
        printed(&root, "report", None),
        (Printed::NoLog(Folder::Pending), String::new())
    );
    job(&root, Folder::Running, "report", Some("1\n2\n3\n"));
    assert_eq!(
        printed(&root, "report", Some(2)),
        (Printed::Log(Folder::Running), "2\n3\n".to_string())
    );
    assert_eq!(
        printed(&root, "missing", None),
        (Printed::NotFound, String::new())
    );

    let lines = list(&root, "report").unwrap();
    assert_eq!(lines[0], "running/report.log  running");
    assert_eq!(lines[1], "pending/report.log  pending  (no log)");
    assert!(
        lines[2].starts_with("done/20261212-report_2.log  ended 2026-12-12 "),
        "{lines:?}"
    );
    assert_eq!(lines.len(), 5);
    assert!(list(&root, "missing").unwrap().is_empty());
}

/// Runs `follow` for `id`. `step` runs at each sleep with its number,
/// from 1. It returns the result and the output.
fn run_follow(
    root: &Root,
    id: &str,
    lines: Option<usize>,
    server: bool,
    mut step: impl FnMut(u32),
) -> (Option<Folder>, String, Vec<String>) {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    let mut count = 0;
    let mut sleep = || {
        count += 1;
        assert!(count < 50, "follow does not end");
        step(count);
    };
    let server_running = || server;
    let mut warn = |text: &str| warnings.push(text.to_string());
    let parts = Follower {
        sleep: &mut sleep,
        server_running: &server_running,
        warn: &mut warn,
    };
    let result = follow(root, id, lines, &mut out, parts).unwrap();
    (result, String::from_utf8(out).unwrap(), warnings)
}

#[test]
fn follow_prints_new_lines_until_the_job_moves_to_done() {
    let root = temp_root("follow-done");
    job(&root, Folder::Running, "build", Some("one\ntwo\n"));
    let (result, out, warnings) = run_follow(&root, "build", Some(1), true, |step| match step {
        1 => append(&root, Folder::Running, "build", "three\n"),
        2 => {
            append(
                &root,
                Folder::Running,
                "build",
                "atama jobserver: exit 0 after 1s\n",
            );
            root.move_job(Folder::Running, "build", Folder::Done, "20261213-build")
                .unwrap();
        }
        _ => {}
    });
    assert_eq!(result, Some(Folder::Done));
    assert_eq!(out, "two\nthree\natama jobserver: exit 0 after 1s\n");
    assert!(warnings.is_empty());
}

#[test]
fn follow_ends_with_the_folder_of_a_failed_job() {
    let root = temp_root("follow-failed");
    // An older job of the same ID in done/ does not count.
    job(&root, Folder::Done, "20261201-build", Some("old\n"));
    job(&root, Folder::Running, "build", Some("start\n"));
    let (result, out, _) = run_follow(&root, "build", None, true, |step| {
        if step == 1 {
            root.move_job(Folder::Running, "build", Folder::Failed, "20261213-build")
                .unwrap();
        }
    });
    assert_eq!(result, Some(Folder::Failed));
    assert_eq!(out, "start\n");
}

#[test]
fn follow_waits_for_a_pending_job_and_warns_once_without_a_server() {
    let root = temp_root("follow-pending");
    job(&root, Folder::Pending, "later", None);
    let (result, out, warnings) = run_follow(&root, "later", None, false, |step| match step {
        // The job starts, and its log comes one look later.
        2 => root
            .move_job(Folder::Pending, "later", Folder::Running, "later")
            .unwrap(),
        3 => fs::write(root.dir(Folder::Running).join("later.log"), "hello\n").unwrap(),
        4 => root
            .move_job(Folder::Running, "later", Folder::Done, "20261213-later")
            .unwrap(),
        _ => {}
    });
    assert_eq!(result, Some(Folder::Done));
    assert_eq!(out, "hello\n");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("later is pending, and no job server runs on "),
        "{warnings:?}"
    );

    // With a server, there is no warning.
    job(&root, Folder::Pending, "next", None);
    let (_, _, warnings) = run_follow(&root, "next", None, true, |step| {
        if step == 1 {
            root.move_job(Folder::Pending, "next", Folder::Cancelled, "20261213-next")
                .unwrap();
        }
    });
    assert!(warnings.is_empty());
}

#[test]
fn follow_of_an_ended_or_unknown_job_prints_and_returns_at_once() {
    let root = temp_root("follow-ended");
    job(&root, Folder::Failed, "20261213-bad", Some("a\nb\n"));
    let (result, out, _) = run_follow(&root, "bad", Some(1), true, |_| panic!("no wait"));
    assert_eq!(result, Some(Folder::Failed));
    assert_eq!(out, "b\n");
    let (result, out, _) = run_follow(&root, "none", None, true, |_| panic!("no wait"));
    assert_eq!(result, None);
    assert_eq!(out, "");

    // A pending job that goes away without a trace ends as not found.
    job(&root, Folder::Pending, "gone", None);
    let (result, _, _) = run_follow(&root, "gone", None, true, |_| {
        fs::remove_file(root.dir(Folder::Pending).join("gone.md")).unwrap();
    });
    assert_eq!(result, None);
}

#[test]
fn follow_without_the_moved_log_takes_the_newest_job() {
    let root = temp_root("follow-deleted");
    job(&root, Folder::Running, "build", Some("start\n"));
    let (result, _, _) = run_follow(&root, "build", None, true, |step| {
        if step == 1 {
            // You delete the log, and the job file goes to failed/.
            fs::remove_file(root.dir(Folder::Running).join("build.log")).unwrap();
            fs::rename(
                root.dir(Folder::Running).join("build.md"),
                root.dir(Folder::Failed).join("20261213-build.md"),
            )
            .unwrap();
        }
    });
    assert_eq!(result, Some(Folder::Failed));
}

#[test]
fn follow_goes_on_across_a_requeue_until_the_job_ends() {
    let root = temp_root("follow-requeue");
    job(&root, Folder::Running, "flaky", Some("first try\n"));
    let (result, out, warnings) = run_follow(&root, "flaky", None, true, |step| match step {
        // The first attempt fails, and the server requeues the job.
        1 => {
            append(
                &root,
                Folder::Running,
                "flaky",
                "atama jobserver: exit 1 after 1s, requeued (attempt 2 of 2)\n",
            );
            root.move_job(Folder::Running, "flaky", Folder::Pending, "flaky")
                .unwrap();
        }
        // The job waits in pending/ for one look, and starts again.
        3 => root
            .move_job(Folder::Pending, "flaky", Folder::Running, "flaky")
            .unwrap(),
        4 => append(&root, Folder::Running, "flaky", "second try\n"),
        5 => root
            .move_job(Folder::Running, "flaky", Folder::Done, "20261213-flaky")
            .unwrap(),
        _ => {}
    });
    assert_eq!(result, Some(Folder::Done));
    assert_eq!(
        out,
        "first try\n\
         atama jobserver: exit 1 after 1s, requeued (attempt 2 of 2)\n\
         second try\n"
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn follow_of_a_requeued_job_warns_once_without_a_server_and_ends_at_a_cancel() {
    let root = temp_root("follow-requeue-cancel");
    job(&root, Folder::Running, "flaky", Some("first try\n"));
    let (result, out, warnings) = run_follow(&root, "flaky", None, false, |step| match step {
        1 => root
            .move_job(Folder::Running, "flaky", Folder::Pending, "flaky")
            .unwrap(),
        4 => root
            .move_job(
                Folder::Pending,
                "flaky",
                Folder::Cancelled,
                "20261213-flaky",
            )
            .unwrap(),
        _ => {}
    });
    assert_eq!(result, Some(Folder::Cancelled));
    assert_eq!(out, "first try\n");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("flaky is pending again, and no job server runs on "),
        "{warnings:?}"
    );
}

#[test]
fn follow_ends_when_you_move_the_job_file_out_of_running() {
    let root = temp_root("follow-hand");
    job(&root, Folder::Running, "build", Some("start\n"));
    let (result, _, _) = run_follow(&root, "build", None, true, |step| {
        if step == 1 {
            // Only the job file moves: the log stays in running/.
            fs::rename(
                root.dir(Folder::Running).join("build.md"),
                root.dir(Folder::Done).join("build.md"),
            )
            .unwrap();
        }
    });
    assert_eq!(result, Some(Folder::Done));

    // A job file that you move back to pending/ waits for its next start.
    job(&root, Folder::Running, "again", Some("start\n"));
    let (result, _, _) = run_follow(&root, "again", None, true, |step| match step {
        1 => fs::rename(
            root.dir(Folder::Running).join("again.md"),
            root.dir(Folder::Pending).join("again.md"),
        )
        .unwrap(),
        3 => fs::rename(
            root.dir(Folder::Pending).join("again.md"),
            root.dir(Folder::Running).join("again.md"),
        )
        .unwrap(),
        4 => root
            .move_job(Folder::Running, "again", Folder::Failed, "20261213-again")
            .unwrap(),
        _ => {}
    });
    assert_eq!(result, Some(Folder::Failed));
}

/// The server can move a job from `pending/` to `running/` between two
/// looks of `find`. The job must never seem to be gone.
#[test]
fn find_never_misses_a_job_that_starts_during_the_look() {
    let root = temp_root("race");
    let pending = root.dir(Folder::Pending).join("report.md");
    let running = root.dir(Folder::Running).join("report.md");
    for _ in 0..500 {
        fs::write(&pending, "# report\n").unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| fs::rename(&pending, &running).unwrap());
            loop {
                let found = find(&root, "report").unwrap();
                assert!(!found.is_empty(), "find missed the job");
                if found[0].folder == Folder::Running {
                    break;
                }
            }
        });
        fs::remove_file(&running).unwrap();
    }
}
