//! Tests of the cancel (sections 6.3 and 8.7 of the plan): the ended
//! state of a job (`ended_job_states`), the cancel at each end of a job,
//! step 3 of the main loop, and `atama jobserver cancel` without a
//! server and with one (`src/jobserver/cancel.rs`). They use the fake
//! launcher, the fake clock, the fake process table and the fake
//! signaler of `tests/jobserver_support/mod.rs`, so no test sends a
//! signal.
#![cfg(unix)]

mod jobserver_support;

use std::cell::Cell;
use std::fs;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use atama::jobserver::cancel::{CancelError, Cancelled, Canceller, cancel, move_cancelled};
use atama::jobserver::lock::{ServerLock, holder};
use atama::jobserver::server::ended_job_states;
use atama::jobserver::view::{Server, server_state};
use atama::jobserver::{Folder, JobStatus, Root, ServerConfig};
use chrono::{DateTime, FixedOffset};
use jobserver_support::{FakeProcesses, FakeSignaler, Setup, date, setup, setup_with, time};

/// The start of the job of an earlier server, an hour before the clock.
const STARTED: &str = "2026-12-13T11:00:00+01:00";

/// A trigger time after the clock, so that a pending job waits.
const LATER: &str = "2026-12-13T13:00:00+01:00";

/// A trigger time before the clock, so that a pending job is due.
const EARLIER: &str = "2026-12-13T11:00:00+01:00";

impl Setup {
    /// The base name of a job `id` that ended today.
    fn ended(&self, id: &str) -> String {
        format!("{}-{id}", date(self.clock.get()))
    }

    /// Makes `<id>.cancel` in `folder`.
    fn request(&self, folder: Folder, id: &str) {
        fs::write(self.root.dir(folder).join(format!("{id}.cancel")), "").unwrap();
    }

    /// Puts the files of a job that an earlier server started with the
    /// PID `pid` into `running/`, with its `.pid` file.
    fn running_job(&self, id: &str, pid: u32) {
        let dir = self.root.dir(Folder::Running);
        fs::write(
            dir.join(format!("{id}.md")),
            format!("# {id}\n\n## Step\n\n- actions:\n  - mock\n"),
        )
        .unwrap();
        fs::write(dir.join(format!("{id}.schedule")), "at: now\n").unwrap();
        let mut status = JobStatus::new(id);
        status.started_at = Some(time(STARTED));
        status.pid = Some(pid);
        status.starts = 1;
        status
            .write(&dir.join(format!("{id}.status.json")))
            .unwrap();
        fs::write(dir.join(format!("{id}.pid")), format!("{pid}\n")).unwrap();
    }

    /// Changes the status file of the job `id` in `running/`.
    fn change_status(&self, id: &str, change: impl FnOnce(&mut JobStatus)) {
        let path = self
            .root
            .dir(Folder::Running)
            .join(format!("{id}.status.json"));
        let mut status = JobStatus::read(&path).unwrap();
        change(&mut status);
        status.write(&path).unwrap();
    }

    /// Writes the `state.json` of a run of the job `id`.
    fn run_state(&self, id: &str, pid: u32, status: &str) {
        let dir = self
            .root
            .runs_dir()
            .join(id)
            .join(format!("20261213-110000-{pid}"));
        fs::create_dir_all(&dir).unwrap();
        let state = serde_json::json!({
            "pid": pid,
            "status": status,
            "started_at": STARTED,
            "ended_at": "2026-12-13T11:30:00+01:00",
        });
        fs::write(dir.join("state.json"), state.to_string()).unwrap();
    }

    /// The command line of the job `id`, as the launcher starts it.
    fn command(&self, id: &str) -> String {
        format!(
            "/usr/local/bin/atama run {}/running/{id}.md",
            self.root.path().display()
        )
    }

    fn job_log(&self, folder: Folder, base: &str) -> String {
        self.file(folder, &format!("{base}.log"))
    }
}

#[test]
fn ended_job_states_puts_the_cancel_first() {
    assert_eq!(ended_job_states(true, false), Folder::Done);
    assert_eq!(ended_job_states(false, false), Folder::Failed);
    assert_eq!(ended_job_states(true, true), Folder::Cancelled);
    assert_eq!(ended_job_states(false, true), Folder::Cancelled);
}

// Step 3 of the main loop: a pending job.

#[test]
fn a_pending_job_with_a_cancel_file_goes_to_cancelled() {
    let mut s = setup("cancel-pending", 1, None);
    s.pending("report", LATER);
    s.request(Folder::Pending, "report");
    s.server.tick();

    let base = s.ended("report");
    let status = s.status(Folder::Cancelled, &base);
    assert_eq!(status.was.as_deref(), Some("pending"));
    assert_eq!(status.cancelled_at, Some(s.clock.get()));
    assert_eq!((status.starts, status.started_at), (0, None));
    assert_eq!(
        s.job_log(Folder::Cancelled, &base),
        "atama jobserver: cancelled\n"
    );
    assert!(s.exists(Folder::Cancelled, &format!("{base}.md")));
    assert!(!s.exists(Folder::Cancelled, &format!("{base}.cancel")));
    assert!(!s.exists(Folder::Pending, "report.md"));
    assert!(s.server_log().contains(&format!(
        "report: cancelled while pending, moved to cancelled/{base}.md"
    )));
}

#[test]
fn a_due_job_with_a_cancel_file_never_starts() {
    let mut s = setup("cancel-due", 1, None);
    s.pending("report", EARLIER);
    s.request(Folder::Pending, "report");
    s.server.tick();

    assert!(s.jobs.started().is_empty());
    assert!(s.exists(Folder::Cancelled, &format!("{}.md", s.ended("report"))));
}

#[test]
fn a_pending_cancel_that_fails_is_logged_once_and_the_job_waits() {
    let mut s = setup("cancel-pending-fails", 1, None);
    s.pending("report", EARLIER);
    s.request(Folder::Pending, "report");
    // A file in place of `cancelled/` stops the move.
    let cancelled = s.root.dir(Folder::Cancelled);
    fs::remove_dir_all(&cancelled).unwrap();
    fs::write(&cancelled, "").unwrap();
    s.server.tick();
    s.server.tick();

    assert!(s.jobs.started().is_empty());
    assert!(s.exists(Folder::Pending, "report.md"));
    assert_eq!(s.server_log().matches("report: cannot cancel:").count(), 1);

    // The next tick after the fix moves it.
    fs::remove_file(&cancelled).unwrap();
    s.server.tick();
    assert!(s.exists(Folder::Cancelled, &format!("{}.md", s.ended("report"))));
}

#[test]
fn a_pending_job_with_a_bad_status_file_gets_a_new_one_at_the_cancel() {
    let mut s = setup("cancel-pending-status", 1, None);
    s.pending("report", LATER);
    fs::write(s.root.dir(Folder::Pending).join("report.status.json"), "{").unwrap();
    s.request(Folder::Pending, "report");
    s.server.tick();

    let status = s.status(Folder::Cancelled, &s.ended("report"));
    assert_eq!(status.was.as_deref(), Some("pending"));
    assert!(
        s.server_log()
            .contains("so the cancel writes a new status file")
    );
}

// Step 3 of the main loop: a running job.

#[test]
fn a_running_job_gets_sigterm_once_and_goes_to_cancelled_at_its_end() {
    let mut s = setup("cancel-running", 1, None);
    s.pending("report", EARLIER);
    s.server.tick();
    s.request(Folder::Running, "report");
    s.server.tick();
    s.server.tick();

    assert_eq!(s.signaler.sent(), [1001]);
    let status = s.status(Folder::Running, "report");
    assert_eq!(status.cancelled_at, Some(s.clock.get()));
    assert_eq!(status.was.as_deref(), Some("running"));
    assert!(
        s.server_log()
            .contains("report: cancel, SIGTERM to the process group 1001")
    );

    s.advance(5);
    s.jobs.exit("report", 143);
    s.server.tick();

    let base = s.ended("report");
    let status = s.status(Folder::Cancelled, &base);
    assert_eq!(status.exit_code, Some(143));
    assert_eq!(status.was.as_deref(), Some("running"));
    // The time of the signal, not of the end.
    assert_eq!(
        status.cancelled_at,
        Some(s.clock.get() - chrono::Duration::seconds(5))
    );
    assert_eq!(
        s.job_log(Folder::Cancelled, &base),
        "atama jobserver: cancel, SIGTERM to the process group 1001\n\
         atama jobserver: exit 143 after 5s, cancelled\n"
    );
    assert!(!s.exists(Folder::Cancelled, &format!("{base}.cancel")));
    assert!(!s.exists(Folder::Cancelled, &format!("{base}.pid")));
    assert_eq!(s.jobs.started(), ["report"]);
}

#[test]
fn a_job_that_succeeds_with_a_cancel_file_goes_to_cancelled() {
    let mut s = setup("cancel-success", 1, None);
    s.pending("report", EARLIER);
    s.server.tick();
    s.request(Folder::Running, "report");
    s.jobs.exit("report", 0);
    s.server.tick();

    // The job ended before the server read the `.cancel` file.
    assert!(s.signaler.sent().is_empty());
    let status = s.status(Folder::Cancelled, &s.ended("report"));
    assert_eq!(status.exit_code, Some(0));
    assert_eq!(status.cancelled_at, Some(s.clock.get()));
}

#[test]
fn a_signal_that_fails_is_logged_and_not_sent_again() {
    let mut s = setup("cancel-signal-fails", 1, None);
    s.signaler.fail("no such process");
    s.pending("report", EARLIER);
    s.server.tick();
    s.request(Folder::Running, "report");
    s.server.tick();
    s.server.tick();

    assert_eq!(s.signaler.sent(), [1001]);
    assert!(s.server_log().contains(
        "report: cancel, cannot send SIGTERM to the process group 1001: no such process"
    ));
}

#[test]
fn an_adopted_job_with_a_cancel_file_gets_sigterm_and_goes_to_cancelled() {
    let mut s = setup("cancel-adopted", 1, None);
    s.running_job("crash", 4242);
    s.processes.add(4242, &s.command("crash"));
    s.request(Folder::Running, "crash");
    s.server.start_up().unwrap();
    s.server.tick();

    assert_eq!(s.server.running(), ["crash"]);
    assert_eq!(s.signaler.sent(), [4242]);

    s.processes.end(4242);
    s.run_state("crash", 4242, "stopped");
    s.server.tick();

    let base = s.ended("crash");
    assert!(s.job_log(Folder::Cancelled, &base).ends_with(
        "atama jobserver: the adopted process 4242 ended after 1h00m, state stopped, cancelled\n"
    ));
    assert!(s.jobs.started().is_empty());
}

// The cancel in recovery.

#[test]
fn recovery_finishes_the_move_of_a_cancelled_job() {
    let mut s = setup("cancel-recover-move", 1, None);
    s.running_job("report", 4242);
    s.change_status("report", |status| {
        status.ended_at = Some(time("2026-12-13T11:30:00+01:00"));
        status.exit_code = Some(0);
    });
    s.request(Folder::Running, "report");
    s.server.start_up().unwrap();

    let base = format!("{}-report", date(time("2026-12-13T11:30:00+01:00")));
    let status = s.status(Folder::Cancelled, &base);
    assert_eq!(status.was.as_deref(), Some("running"));
    assert_eq!(status.cancelled_at, Some(time("2026-12-13T11:30:00+01:00")));
    assert!(!s.exists(Folder::Cancelled, &format!("{base}.cancel")));
}

#[test]
fn recovery_reads_the_cancel_from_cancelled_at_without_a_cancel_file() {
    let mut s = setup("cancel-recover-status", 1, None);
    s.running_job("report", 4242);
    s.change_status("report", |status| {
        status.ended_at = Some(time("2026-12-13T11:30:00+01:00"));
        status.exit_code = Some(143);
        status.cancelled_at = Some(time("2026-12-13T11:29:00+01:00"));
    });
    s.server.start_up().unwrap();

    let base = format!("{}-report", date(time("2026-12-13T11:30:00+01:00")));
    let status = s.status(Folder::Cancelled, &base);
    assert_eq!(status.cancelled_at, Some(time("2026-12-13T11:29:00+01:00")));
}

#[test]
fn recovery_never_restarts_a_lost_cancelled_job() {
    for ignore_failed_job in [false, true] {
        let config = ServerConfig {
            ignore_failed_job,
            ..ServerConfig::default()
        };
        let name = format!("cancel-recover-lost-{ignore_failed_job}");
        let mut s = setup_with(&name, config, None);
        s.running_job("lost", 4242);
        s.request(Folder::Running, "lost");
        s.server.start_up().unwrap();

        assert!(s.jobs.started().is_empty());
        let base = s.ended("lost");
        assert_eq!(
            s.job_log(Folder::Cancelled, &base),
            "atama jobserver: the process 4242 is gone, cancelled\n"
        );
        let status = s.status(Folder::Cancelled, &base);
        assert_eq!(status.ended_at, Some(s.clock.get()));
    }
}

#[test]
fn recovery_takes_the_end_of_a_lost_cancelled_job_from_its_run() {
    let mut s = setup("cancel-recover-lost-run", 1, None);
    s.running_job("lost", 4242);
    s.run_state("lost", 4242, "stopped");
    s.request(Folder::Running, "lost");
    s.server.start_up().unwrap();

    let base = s.ended("lost");
    let status = s.status(Folder::Cancelled, &base);
    assert_eq!(status.ended_at, Some(time("2026-12-13T11:30:00+01:00")));
    assert_eq!(status.run_ids, ["20261213-110000-4242"]);
}

#[test]
fn recovery_sends_a_job_that_succeeded_with_a_cancel_file_to_cancelled() {
    let mut s = setup("cancel-recover-succeeded", 1, None);
    s.running_job("report", 4242);
    s.run_state("report", 4242, "succeeded");
    s.request(Folder::Running, "report");
    s.server.start_up().unwrap();

    let status = s.status(Folder::Cancelled, &s.ended("report"));
    assert_eq!(status.was.as_deref(), Some("running"));
}

#[test]
fn a_start_that_fails_for_a_cancelled_job_goes_to_cancelled() {
    let mut s = setup("cancel-start-fails", 1, Some("no workdir"));
    s.pending("report", EARLIER);
    // A status with `cancelled_at`, but no `.cancel` file: a cancel that
    // you undid by hand halfway.
    let mut status = JobStatus::new("report");
    status.cancelled_at = Some(time(STARTED));
    status
        .write(&s.root.dir(Folder::Pending).join("report.status.json"))
        .unwrap();
    s.server.tick();

    let base = s.ended("report");
    assert_eq!(
        s.job_log(Folder::Cancelled, &base),
        "atama jobserver: cannot start: no workdir, cancelled\n"
    );
}

// The cancel of a job whose job file you moved (section 3.7 of the plan).

#[test]
fn a_job_file_moved_to_an_ended_folder_drops_the_cancel_file() {
    let mut s = setup("cancel-moved-done", 1, None);
    s.pending("report", EARLIER);
    s.server.tick();
    s.request(Folder::Running, "report");
    fs::rename(
        s.root.dir(Folder::Running).join("report.md"),
        s.root.dir(Folder::Done).join("report.md"),
    )
    .unwrap();
    s.jobs.exit("report", 1);
    s.server.tick();

    assert!(!s.exists(Folder::Running, "report.cancel"));
    assert!(s.exists(Folder::Done, "report.md"));
}

#[test]
fn a_job_file_moved_to_pending_is_cancelled_there() {
    let mut s = setup("cancel-moved-pending", 1, None);
    s.pending("report", EARLIER);
    s.server.tick();
    s.request(Folder::Running, "report");
    s.server.tick();
    fs::rename(
        s.root.dir(Folder::Running).join("report.md"),
        s.root.dir(Folder::Pending).join("report.md"),
    )
    .unwrap();
    s.jobs.exit("report", 1);
    s.server.tick();

    let status = s.status(Folder::Cancelled, &s.ended("report"));
    assert_eq!(status.was.as_deref(), Some("running"));
    assert_eq!(s.jobs.started(), ["report"]);
}

// The lock of `cancel`.

#[test]
fn the_lock_of_cancel_is_not_a_server() {
    let s = setup("cancel-lock", 1, None);
    let lock = ServerLock::acquire_for_cancel(&s.root, s.clock.get()).unwrap();
    assert_eq!(holder(&s.root), None);
    assert_eq!(server_state(&s.root, |_| true), Server::NotRunning);

    let error = ServerLock::acquire(&s.root, s.clock.get(), Duration::ZERO).unwrap_err();
    assert!(
        error.starts_with(&format!(
            "atama jobserver cancel runs with PID {}",
            std::process::id()
        )),
        "{error}"
    );
    drop(lock);
}

// `atama jobserver cancel`.

/// A fake clock and a sleep for `cancel`. Each sleep moves the clock one
/// second on, and calls `step` with the number of the sleep.
struct Waiting {
    clock: Rc<Cell<DateTime<FixedOffset>>>,
    sleeps: Rc<Cell<u32>>,
}

impl Waiting {
    fn new() -> Self {
        Waiting {
            clock: Rc::new(Cell::new(time("2026-12-13T12:00:00+01:00"))),
            sleeps: Rc::new(Cell::new(0)),
        }
    }

    /// Runs `cancel` with these parts. `step` runs at each sleep.
    fn cancel(
        &self,
        root: &Root,
        id: &str,
        no_wait: bool,
        processes: &FakeProcesses,
        signaler: &FakeSignaler,
        mut step: impl FnMut(u32),
    ) -> Result<Cancelled, CancelError> {
        let clock = self.clock.clone();
        let now = move || clock.get();
        let (clock, sleeps) = (self.clock.clone(), self.sleeps.clone());
        let mut sleep = move || {
            clock.set(clock.get() + chrono::Duration::seconds(1));
            sleeps.set(sleeps.get() + 1);
            step(sleeps.get());
        };
        let parts = Canceller {
            clock: &now,
            sleep: &mut sleep,
            processes,
            signaler,
            wait: Duration::from_secs(3),
        };
        cancel(root, id, no_wait, parts)
    }
}

/// Runs `cancel` in the root of `s`, without a step at the sleeps.
fn run_cancel(s: &Setup, id: &str, no_wait: bool) -> Result<Cancelled, CancelError> {
    Waiting::new().cancel(&s.root, id, no_wait, &s.processes, &s.signaler, |_| {})
}

#[test]
fn cancel_fails_with_exit_status_2_for_an_unknown_id() {
    let s = setup("cancel-cmd-unknown", 1, None);
    for id in ["nothing", "../report", ".hidden", ""] {
        let error = run_cancel(&s, id, false).unwrap_err();
        assert_eq!(error, CancelError::NotFound(id.to_string()));
        assert_eq!(error.exit_code(), 2);
    }
    assert_eq!(
        CancelError::NotFound("x".to_string()).to_string(),
        "no job has the ID x"
    );
}

#[test]
fn cancel_fails_for_a_job_that_already_ended() {
    let s = setup("cancel-cmd-ended", 1, None);
    fs::write(
        s.root.dir(Folder::Done).join("20261212-report.md"),
        "# report\n",
    )
    .unwrap();
    let error = run_cancel(&s, "report", false).unwrap_err();

    assert_eq!(error.exit_code(), 1);
    assert_eq!(error.to_string(), "report already ended, in done/");
    assert!(!s.exists(Folder::Done, "report.cancel"));
}

#[test]
fn cancel_with_no_wait_only_makes_the_cancel_file() {
    let s = setup("cancel-cmd-no-wait", 1, None);
    s.pending("report", LATER);
    let result = run_cancel(&s, "report", true);

    assert_eq!(result, Ok(Cancelled::Requested(Folder::Pending)));
    assert!(s.exists(Folder::Pending, "report.cancel"));
    assert!(s.exists(Folder::Pending, "report.md"));
}

#[test]
fn cancel_without_a_server_moves_a_pending_job() {
    let s = setup("cancel-cmd-pending", 1, None);
    s.pending("report", LATER);
    let result = run_cancel(&s, "report", false);

    let base = s.ended("report");
    assert_eq!(result, Ok(Cancelled::Moved(base.clone())));
    let status = s.status(Folder::Cancelled, &base);
    assert_eq!(status.was.as_deref(), Some("pending"));
    assert_eq!(
        s.job_log(Folder::Cancelled, &base),
        "atama jobserver: cancelled\n"
    );
    // The lock is free again.
    assert!(ServerLock::acquire(&s.root, s.clock.get(), Duration::ZERO).is_ok());
}

#[test]
fn cancel_without_a_server_stops_a_running_job() {
    let s = setup("cancel-cmd-running", 1, None);
    s.running_job("report", 4242);
    s.run_state("report", 4242, "running");
    s.processes.add(4242, &s.command("report"));
    let waiting = Waiting::new();
    let processes = s.processes.clone();
    // The process ends at the second sleep.
    let result = waiting.cancel(&s.root, "report", false, &s.processes, &s.signaler, |n| {
        if n == 2 {
            processes.end(4242);
        }
    });

    let base = s.ended("report");
    assert_eq!(result, Ok(Cancelled::Moved(base.clone())));
    assert_eq!(s.signaler.sent(), [4242]);
    let status = s.status(Folder::Cancelled, &base);
    assert_eq!(status.was.as_deref(), Some("running"));
    assert_eq!(status.pid, Some(4242));
    assert_eq!(status.ended_at, Some(waiting.clock.get()));
    assert_eq!(status.run_ids, ["20261213-110000-4242"]);
    assert_eq!(
        s.job_log(Folder::Cancelled, &base),
        "atama jobserver: the process 4242 ended after SIGTERM, cancelled\n"
    );
    assert!(!s.exists(Folder::Cancelled, &format!("{base}.pid")));
    assert!(!s.exists(Folder::Cancelled, &format!("{base}.cancel")));
}

#[test]
fn cancel_without_a_server_moves_a_lost_job_at_once() {
    let s = setup("cancel-cmd-lost", 1, None);
    s.running_job("report", 4242);
    let result = run_cancel(&s, "report", false);

    let base = s.ended("report");
    assert_eq!(result, Ok(Cancelled::Moved(base.clone())));
    assert!(s.signaler.sent().is_empty());
    assert_eq!(
        s.job_log(Folder::Cancelled, &base),
        "atama jobserver: the process 4242 is gone, cancelled\n"
    );
}

#[test]
fn cancel_without_a_server_fails_if_the_job_does_not_stop() {
    let s = setup("cancel-cmd-timeout", 1, None);
    s.running_job("report", 4242);
    s.processes.add(4242, &s.command("report"));
    let error = run_cancel(&s, "report", false).unwrap_err();

    assert_eq!(error.exit_code(), 1);
    assert!(
        error.to_string().starts_with(
            "report did not stop in 3s after SIGTERM to its process group 4242. \
             Its .cancel file stays"
        ),
        "{error}"
    );
    assert!(s.exists(Folder::Running, "report.cancel"));
    assert!(s.exists(Folder::Running, "report.md"));
    assert!(ServerLock::acquire(&s.root, s.clock.get(), Duration::ZERO).is_ok());
}

#[test]
fn cancel_without_a_server_fails_if_the_signal_fails() {
    let s = setup("cancel-cmd-signal", 1, None);
    s.running_job("report", 4242);
    s.processes.add(4242, &s.command("report"));
    s.signaler.fail("not permitted");
    let error = run_cancel(&s, "report", false).unwrap_err();

    assert_eq!(
        error.to_string(),
        "cannot send SIGTERM to the process group 4242 of report: not permitted"
    );
}

#[test]
fn cancel_without_a_server_fails_on_a_bad_status_file() {
    let s = setup("cancel-cmd-status", 1, None);
    s.running_job("report", 4242);
    fs::write(s.root.dir(Folder::Running).join("report.status.json"), "{").unwrap();
    let error = run_cancel(&s, "report", false).unwrap_err();

    assert_eq!(error.exit_code(), 1);
    assert!(s.exists(Folder::Running, "report.md"));
}

#[test]
fn cancel_fails_while_another_cancel_holds_the_lock() {
    let s = setup("cancel-cmd-locked", 1, None);
    s.pending("report", LATER);
    let lock = ServerLock::acquire_for_cancel(&s.root, s.clock.get()).unwrap();
    let error = run_cancel(&s, "report", false).unwrap_err();
    drop(lock);

    assert!(
        error
            .to_string()
            .starts_with("atama jobserver cancel runs with PID"),
        "{error}"
    );
    assert!(s.exists(Folder::Pending, "report.cancel"));
}

#[test]
fn cancel_waits_for_the_server_to_move_the_job() {
    let s = setup("cancel-cmd-server", 1, None);
    s.pending("report", LATER);
    let lock = ServerLock::acquire(&s.root, s.clock.get(), Duration::ZERO).unwrap();
    let root = Root::new(s.root.path());
    let now = s.clock.get();
    // The server moves the job at the second sleep.
    let result = Waiting::new().cancel(&s.root, "report", false, &s.processes, &s.signaler, |n| {
        if n == 2 {
            let status = JobStatus::new("report");
            move_cancelled(
                &root,
                Folder::Pending,
                "report",
                status,
                now,
                "pending",
                "cancelled",
            )
            .unwrap();
        }
    });
    drop(lock);

    assert_eq!(result, Ok(Cancelled::Moved(s.ended("report"))));
}

#[test]
fn cancel_names_the_folder_of_a_job_that_ended_before_the_cancel() {
    let s = setup("cancel-cmd-done", 1, None);
    s.pending("report", LATER);
    let lock = ServerLock::acquire(&s.root, s.clock.get(), Duration::ZERO).unwrap();
    let root = Root::new(s.root.path());
    let base = s.ended("report");
    let target = base.clone();
    let result = Waiting::new().cancel(&s.root, "report", false, &s.processes, &s.signaler, |_| {
        root.move_job(Folder::Pending, "report", Folder::Done, &target)
            .unwrap();
    });
    drop(lock);

    let error = result.unwrap_err();
    assert_eq!(error.exit_code(), 1);
    assert_eq!(
        error.to_string(),
        format!("report ended before the cancel, in done/{base}.md")
    );
}

#[test]
fn cancel_fails_if_the_server_does_not_cancel_in_time() {
    let s = setup("cancel-cmd-server-timeout", 1, None);
    s.pending("report", LATER);
    let lock = ServerLock::acquire(&s.root, s.clock.get(), Duration::ZERO).unwrap();
    let error = run_cancel(&s, "report", false).unwrap_err();
    drop(lock);

    assert_eq!(
        error.to_string(),
        "the job server did not cancel report in 3s. Its .cancel file stays, \
         so the server cancels it later"
    );
}

#[test]
fn cancel_fails_if_the_job_leaves_the_queue_without_an_end() {
    let s = setup("cancel-cmd-gone", 1, None);
    s.pending("report", LATER);
    let lock = ServerLock::acquire(&s.root, s.clock.get(), Duration::ZERO).unwrap();
    let job = s.root.dir(Folder::Pending).join("report.md");
    let result = Waiting::new().cancel(&s.root, "report", false, &s.processes, &s.signaler, |_| {
        let _ = fs::remove_file(&job);
    });
    drop(lock);

    assert_eq!(
        result.unwrap_err().to_string(),
        "report left the queue, but no ended folder has it"
    );
}

#[test]
fn cancel_fails_if_an_ended_folder_does_not_read() {
    let s = setup("cancel-cmd-read", 1, None);
    let done = s.root.dir(Folder::Done);
    fs::remove_dir_all(&done).unwrap();
    fs::write(&done, "").unwrap();
    let error = run_cancel(&s, "report", false).unwrap_err();

    assert_eq!(error.exit_code(), 1);
    assert!(error.to_string().starts_with("cannot read "), "{error}");
}

#[test]
fn cancel_without_a_server_fails_if_a_file_of_the_job_does_not_go() {
    let s = setup("cancel-cmd-pid-dir", 1, None);
    s.running_job("report", 4242);
    // A directory in place of the `.pid` file cannot be deleted as a file.
    let pid = s.root.dir(Folder::Running).join("report.pid");
    fs::remove_file(&pid).unwrap();
    fs::create_dir(&pid).unwrap();
    let error = run_cancel(&s, "report", false).unwrap_err();

    assert!(
        error.to_string().starts_with("cannot cancel report: "),
        "{error}"
    );
    assert!(s.exists(Folder::Running, "report.md"));
}

// The stop of the server (section 6.4 of the plan).

#[test]
fn a_stopping_server_cancels_its_running_jobs_and_keeps_the_pending_ones() {
    let mut s = setup("stop-cancels", 2, None);
    s.pending("one", EARLIER);
    s.running_job("old", 4242);
    s.processes.add(4242, &s.command("old"));
    s.signaler.ends(&s.processes);
    s.pending("later", LATER);
    s.server.start_up().unwrap();
    s.server.tick();
    assert_eq!(s.server.running(), ["old", "one"]);

    // The child ends at the first sleep after the signal.
    let exits = s.jobs.clone();
    let mut server = s.server.sleep(move |_| exits.exit("one", 143));
    server.run(&AtomicBool::new(true), &AtomicBool::new(false));

    assert!(server.running().is_empty());
    let mut sent = s.signaler.sent();
    sent.sort();
    assert_eq!(sent, [1001, 4242]);
    for id in ["one", "old"] {
        let base = format!("{}-{id}", date(s.clock.get()));
        let path = s.root.dir(Folder::Cancelled);
        let status = JobStatus::read(&path.join(format!("{base}.status.json"))).unwrap();
        assert_eq!(status.was.as_deref(), Some("running"), "{id}");
        assert!(!path.join(format!("{base}.cancel")).exists(), "{id}");
    }
    let pending = s.root.dir(Folder::Pending);
    assert!(pending.join("later.md").exists());
    assert!(!pending.join("later.cancel").exists());
    assert!(!pending.join("later.status.json").exists());
    let log = fs::read_to_string(s.root.path().join("jobserver.log")).unwrap();
    assert!(
        log.contains("job server stopping, cancels the running jobs: old, one"),
        "{log}"
    );
    assert!(log.ends_with("job server stopped\n"), "{log}");
}

#[test]
fn a_job_that_does_not_end_at_the_stop_keeps_its_cancel_file() {
    // Without `force`, the server waits `SHUTDOWN_WAIT`. With it, not.
    for (force, waited) in [(false, 30), (true, 0)] {
        let mut s = setup(&format!("stop-stuck-{force}"), 1, None);
        s.pending("stuck", EARLIER);
        s.server.tick();
        let start = s.clock.get();
        s.server
            .run(&AtomicBool::new(true), &AtomicBool::new(force));

        assert_eq!((s.clock.get() - start).num_seconds(), waited);
        assert!(s.exists(Folder::Running, "stuck.cancel"));
        assert!(s.server_log().contains("these jobs still run: stuck"));
    }
}
