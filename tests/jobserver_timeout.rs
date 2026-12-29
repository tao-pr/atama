//! Tests of the time limit of a job, `max_time:` of its schedule file:
//! `JobServer::stop_timed_out` and its rules at a restart, a second attempt
//! and a cancel. They use the fakes of `tests/jobserver_support/mod.rs`, so
//! no test sends a signal.
#![cfg(unix)]

mod jobserver_support;

use std::fs;

use atama::jobserver::view::collect;
use atama::jobserver::{Folder, JobStatus};
use jobserver_support::{Setup, date, setup, time};

/// The start of the job of an earlier server, an hour before the clock.
const STARTED: &str = "2026-12-13T11:00:00+01:00";

const HOUR: i64 = 3600;

impl Setup {
    /// Puts the due job `report` with `lines` in its schedule file into
    /// `pending/`.
    fn limited(&self, lines: &str) {
        self.pending("report", STARTED);
        let path = self.root.dir(Folder::Pending).join("report.schedule");
        fs::write(path, format!("at: {STARTED}\n{lines}")).unwrap();
    }

    /// Puts the job `report` of an earlier server with the PID 4242 into
    /// `running/`.
    fn earlier(&self, lines: &str, change: impl FnOnce(&mut JobStatus)) {
        self.limited(lines);
        for name in ["report.md", "report.schedule"] {
            let to = self.root.dir(Folder::Running).join(name);
            fs::rename(self.root.dir(Folder::Pending).join(name), to).unwrap();
        }
        let mut status = JobStatus::new("report");
        status.started_at = Some(time(STARTED));
        status.first_started_at = Some(time(STARTED));
        status.pid = Some(4242);
        status.starts = 1;
        change(&mut status);
        let dir = self.root.dir(Folder::Running);
        status.write(&dir.join("report.status.json")).unwrap();
        fs::write(dir.join("report.pid"), "4242\n").unwrap();
    }

    fn alive(&self) {
        let root = self.root.path().display();
        self.processes
            .add(4242, &format!("atama run {root}/running/report.md"));
    }

    fn base(&self) -> String {
        format!("{}-report", date(self.clock.get()))
    }

    /// The status file and the log of the job in `folder`.
    fn end(&self, folder: Folder) -> (JobStatus, String) {
        let base = self.base();
        let log = self.file(folder, &format!("{base}.log"));
        (self.status(folder, &base), log)
    }
}

#[test]
fn a_job_over_its_limit_gets_sigterm_once_and_goes_to_failed() {
    let mut s = setup("timeout", 1, None);
    s.limited("max_time: 2h\non_failed_job: retry\n");
    s.server.tick();
    s.advance(2 * HOUR - 1);
    s.server.tick();
    assert!(s.signaler.sent().is_empty());

    s.advance(1);
    s.server.tick();
    s.server.tick();
    assert_eq!(s.signaler.sent(), [1001]);
    assert!(s.status(Folder::Running, "report").timed_out);

    s.advance(5);
    s.jobs.exit("report", 143);
    s.server.tick();
    let (status, log) = s.end(Folder::Failed);
    assert!(status.timed_out);
    assert_eq!((status.exit_code, status.attempt), (Some(143), 1));
    assert_eq!(
        log,
        "atama jobserver: time limit of 2h, SIGTERM to the process group 1001\n\
         atama jobserver: exit 143 after 2h00m, timed out\n"
    );
    // No second attempt, although `on_failed_job` is `retry`.
    assert_eq!(s.jobs.started(), ["report"]);
    assert!(s.signaler.killed().is_empty());

    let listing = collect(&s.root, |_| false).unwrap();
    let json = listing.to_json(s.clock.get(), 10, false);
    assert_eq!(json["failed"][0]["timed_out"], true);
    let text = atama::jobserver::view::render(&listing, s.clock.get(), 10, false);
    assert!(text.contains("143, timed out"), "{text}");
}

#[test]
fn a_job_that_ignores_sigterm_gets_sigkill_once_after_30_seconds() {
    let mut s = setup("timeout-kill", 1, None);
    s.limited("max_time: 1h\n");
    s.server.tick();
    s.advance(HOUR);
    s.server.tick();
    s.advance(29);
    s.server.tick();
    assert!(s.signaler.killed().is_empty());
    s.advance(1);
    s.server.tick();
    s.advance(60);
    s.server.tick();
    assert_eq!(s.signaler.sent(), [1001]);
    assert_eq!(s.signaler.killed(), [1001]);

    s.jobs.exit("report", 137);
    s.server.tick();
    let (status, log) = s.end(Folder::Failed);
    assert!(status.timed_out);
    assert!(
        log.contains("time limit of 1h, SIGKILL to the process group 1001\n"),
        "{log}"
    );
}

#[test]
fn a_job_without_a_limit_runs_on() {
    let mut s = setup("timeout-none", 1, None);
    s.limited("");
    s.server.tick();
    s.advance(1000 * HOUR);
    s.server.tick();
    assert!(s.signaler.sent().is_empty());
    assert_eq!(s.server.running(), ["report"]);
}

#[test]
fn a_job_that_succeeds_keeps_its_result() {
    // The job ends before the server looks at the limit.
    let mut s = setup("timeout-done", 1, None);
    s.limited("max_time: 1h\n");
    s.server.tick();
    s.advance(HOUR);
    s.jobs.exit("report", 0);
    s.server.tick();
    assert!(s.signaler.sent().is_empty());
    assert!(!s.end(Folder::Done).0.timed_out);

    // The job ends at the same moment as the signal.
    let mut s = setup("timeout-done-late", 1, None);
    s.limited("max_time: 1h\n");
    s.server.tick();
    s.advance(HOUR);
    s.server.tick();
    s.jobs.exit("report", 0);
    s.server.tick();
    assert!(!s.end(Folder::Done).0.timed_out);
}

#[test]
fn a_cancel_wins_over_the_time_limit() {
    // First the cancel.
    let mut s = setup("timeout-cancel", 1, None);
    s.limited("max_time: 1h\n");
    s.server.tick();
    let cancel = s.root.dir(Folder::Running).join("report.cancel");
    fs::write(&cancel, "").unwrap();
    s.advance(HOUR);
    s.server.tick();
    s.advance(60);
    s.server.tick();
    assert_eq!(s.signaler.sent(), [1001]);
    assert!(s.signaler.killed().is_empty());
    s.jobs.exit("report", 143);
    s.server.tick();
    assert!(!s.end(Folder::Cancelled).0.timed_out);

    // First the time limit.
    let mut s = setup("timeout-then-cancel", 1, None);
    s.limited("max_time: 1h\n");
    s.server.tick();
    s.advance(HOUR);
    s.server.tick();
    let cancel = s.root.dir(Folder::Running).join("report.cancel");
    fs::write(&cancel, "").unwrap();
    s.jobs.exit("report", 143);
    s.server.tick();
    assert!(!s.end(Folder::Cancelled).0.timed_out);
}

#[test]
fn the_second_attempt_has_only_the_time_that_is_left() {
    let mut s = setup("timeout-retry", 1, None);
    s.limited("max_time: 1h\non_failed_job: retry\n");
    s.server.tick();
    let first = s.clock.get();
    s.advance(HOUR - 60);
    s.jobs.exit("report", 1);
    s.server.tick();
    s.jobs.exits.lock().unwrap().clear();
    assert_eq!(s.jobs.started(), ["report", "report"]);
    let status = s.status(Folder::Running, "report");
    assert_eq!(status.first_started_at, Some(first));
    assert_eq!(status.started_at, Some(s.clock.get()));
    s.advance(60);
    s.server.tick();
    assert_eq!(s.signaler.sent(), [1002]);
}

#[test]
fn a_job_that_fails_after_its_limit_gets_no_second_attempt() {
    let mut s = setup("timeout-fails", 1, None);
    s.limited("max_time: 1h\non_failed_job: requeue\n");
    s.server.tick();
    s.advance(HOUR);
    s.jobs.exit("report", 1);
    s.server.tick();
    let (status, log) = s.end(Folder::Failed);
    // It failed by itself.
    assert!(!status.timed_out);
    assert!(
        log.contains("no second attempt, because the time limit is used"),
        "{log}"
    );
    assert_eq!(s.jobs.started(), ["report"]);
}

#[test]
fn the_wait_after_a_requeue_does_not_count() {
    let mut s = setup("timeout-requeue", 1, None);
    s.limited("max_time: 1h\non_failed_job: requeue\n");
    s.server.tick();
    s.advance(HOUR / 2);
    s.jobs.exit("report", 1);
    // The next job takes the place, and runs for 5 hours.
    s.pending("other", STARTED);
    s.server.tick();
    s.jobs.exits.lock().unwrap().clear();
    assert_eq!(s.jobs.started(), ["report", "other"]);
    s.advance(5 * HOUR);
    s.jobs.exit("other", 0);
    s.server.tick();
    assert_eq!(s.jobs.started(), ["report", "other", "report"]);
    let status = s.status(Folder::Running, "report");
    assert_eq!(status.requeue_wait_s, 5 * HOUR as u64);

    s.advance(HOUR / 2 - 1);
    s.server.tick();
    assert!(s.signaler.sent().is_empty());
    s.advance(1);
    s.server.tick();
    assert_eq!(s.signaler.sent(), [1003]);
}

#[test]
fn a_failed_job_that_you_move_back_to_pending_gets_its_whole_time() {
    let mut s = setup("timeout-again", 1, None);
    s.limited("max_time: 1h\n");
    s.server.tick();
    s.advance(HOUR);
    s.server.tick();
    s.jobs.exit("report", 143);
    s.server.tick();
    s.jobs.exits.lock().unwrap().clear();
    let base = s.base();
    for kind in ["md", "status.json", "log", "schedule"] {
        let from = s.root.dir(Folder::Failed).join(format!("{base}.{kind}"));
        let to = s.root.dir(Folder::Pending).join(format!("report.{kind}"));
        fs::rename(from, to).unwrap();
    }
    s.advance(HOUR);
    s.server.tick();
    let status = s.status(Folder::Running, "report");
    assert_eq!(status.first_started_at, Some(s.clock.get()));
    assert!(!status.timed_out);
    s.server.tick();
    assert_eq!(s.signaler.sent(), [1001]);
}

#[test]
fn the_next_server_stops_an_adopted_job_over_its_limit() {
    let mut s = setup("timeout-adopt", 1, None);
    // The last start was a minute ago, but the first one an hour ago.
    let restarted = s.clock.get() - chrono::Duration::seconds(60);
    s.earlier("max_time: 1h\n", |status| {
        status.started_at = Some(restarted)
    });
    s.alive();
    s.server.start_up().unwrap();
    s.server.tick();
    assert_eq!(s.signaler.sent(), [4242]);
    s.processes.end(4242);
    s.server.tick();
    let (status, log) = s.end(Folder::Failed);
    assert!(status.timed_out);
    assert!(log.ends_with("state missing, timed out\n"), "{log}");
}

#[test]
fn the_next_server_does_not_restart_a_lost_job_over_its_limit() {
    let mut s = setup("timeout-lost", 1, None);
    s.earlier("max_time: 1h\non_failed_job: retry\n", |_| {});
    s.server.start_up().unwrap();
    s.server.tick();
    assert!(s.jobs.started().is_empty());
    let (status, log) = s.end(Folder::Failed);
    assert!(status.timed_out);
    assert!(log.contains("and the job used its time limit"), "{log}");
}

#[test]
fn a_restart_keeps_the_first_start_also_of_an_older_server() {
    let mut s = setup("timeout-restart", 1, None);
    // The status file of an older server has no `first_started_at`.
    s.earlier("max_time: 2h\n", |status| status.first_started_at = None);
    s.server.start_up().unwrap();
    assert_eq!(s.jobs.started(), ["report"]);
    let status = s.status(Folder::Running, "report");
    assert_eq!(status.first_started_at, Some(time(STARTED)));
    s.advance(HOUR);
    s.server.tick();
    assert_eq!(s.signaler.sent(), [1001]);
}
