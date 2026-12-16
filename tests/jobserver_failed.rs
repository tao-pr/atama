//! Tests of `on_failed_job` (section 6.5 of the plan): the policy of
//! `JobServer::fail`, which `end` and `end_adopted` call for a job that
//! failed. They use the fake launcher, the fake clock and the fake process
//! table of `tests/jobserver_support/mod.rs`.
#![cfg(unix)]

mod jobserver_support;

use std::fs;
use std::time::Duration;

use atama::jobserver::{Folder, JobStatus, OnFailedJob, ServerConfig};
use jobserver_support::{Setup, date, setup_with, time};

fn setup(name: &str, policy: OnFailedJob, max_jobs_running: usize) -> Setup {
    let config = ServerConfig {
        poll: Duration::from_millis(10),
        max_jobs_running,
        on_failed_job: policy,
        ..ServerConfig::default()
    };
    setup_with(&format!("failed-{name}"), config, None)
}

impl Setup {
    /// Forgets the exit code of the job `id`, so that its next process
    /// runs until the test gives it an exit code again.
    fn clear_exit(&self, id: &str) {
        self.jobs.exits.lock().unwrap().remove(id);
    }

    fn ended(&self, id: &str) -> String {
        format!("{}-{id}", date(self.clock.get()))
    }

    /// Writes the schedule file of `id` in `folder`, with the line `line`.
    fn schedule(&self, folder: Folder, id: &str, line: &str) {
        let path = self.root.dir(folder).join(format!("{id}.schedule"));
        fs::write(path, format!("at: 2026-12-13T11:00:00+01:00\n{line}\n")).unwrap();
    }

    fn job_log(&self, folder: Folder, base: &str) -> String {
        self.file(folder, &format!("{base}.log"))
    }
}

#[test]
fn ignore_sends_a_failed_job_to_failed() {
    let mut s = setup("ignore", OnFailedJob::Ignore, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.server.tick();
    s.jobs.exit("report", 2);
    s.server.tick();

    let base = s.ended("report");
    assert_eq!(s.status(Folder::Failed, &base).attempt, 1);
    assert_eq!(
        s.job_log(Folder::Failed, &base),
        "atama jobserver: exit 2 after 0s\n"
    );
    assert_eq!(s.jobs.started(), ["report"]);
}

#[test]
fn retry_starts_the_job_again_once() {
    let mut s = setup("retry", OnFailedJob::Retry, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.pending("other", "2026-12-13T11:30:00+01:00");
    s.server.tick();
    assert_eq!(s.jobs.started(), ["report"]);

    s.advance(60);
    s.jobs.exit("report", 1);
    s.server.tick();

    // The retry keeps the place of the job, so `other` still waits.
    assert_eq!(s.jobs.started(), ["report", "report"]);
    assert_eq!(s.server.running(), ["report"]);
    assert!(s.exists(Folder::Pending, "other.md"));
    let status = s.status(Folder::Running, "report");
    assert_eq!((status.attempt, status.starts), (2, 1));
    assert_eq!(status.pid, Some(1002));
    assert_eq!(status.ended_at, None);
    assert_eq!(status.exit_code, None);
    assert_eq!(status.requeued_at, None);
    assert_eq!(status.started_at, Some(s.clock.get()));
    assert_eq!(
        status.trigger_at,
        Some(time("2026-12-13T11:00:00+01:00")),
        "the retry keeps the trigger time"
    );
    assert_eq!(s.file(Folder::Running, "report.pid"), "1002\n");
    assert!(
        s.server_log()
            .contains("report: exit 1 after 1m00s, retry (attempt 2 of 2)")
    );

    // The second failure goes to failed/.
    s.advance(30);
    s.server.tick();
    let base = s.ended("report");
    let status = s.status(Folder::Failed, &base);
    assert_eq!((status.attempt, status.exit_code), (2, Some(1)));
    assert_eq!(
        s.job_log(Folder::Failed, &base),
        "atama jobserver: exit 1 after 1m00s, retry (attempt 2 of 2)\n\
         atama jobserver: exit 1 after 30s\n"
    );
    assert_eq!(s.jobs.started(), ["report", "report", "other"]);
}

#[test]
fn a_retry_that_succeeds_goes_to_done() {
    let mut s = setup("retry-done", OnFailedJob::Retry, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.server.tick();
    s.jobs.exit("report", 1);
    s.server.tick();
    s.jobs.exit("report", 0);
    s.server.tick();

    let status = s.status(Folder::Done, &s.ended("report"));
    assert_eq!((status.attempt, status.exit_code), (2, Some(0)));
}

#[test]
fn requeue_puts_the_job_behind_the_due_jobs() {
    let mut s = setup("requeue", OnFailedJob::Requeue, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.pending("other", "2026-12-13T11:30:00+01:00");
    s.server.tick();
    assert_eq!(s.jobs.started(), ["report"]);

    s.advance(60);
    s.jobs.exit("report", 1);
    s.server.tick();

    // `other` was due before the failure, so it starts first.
    assert_eq!(s.jobs.started(), ["report", "other"]);
    for name in [
        "report.md",
        "report.schedule",
        "report.status.json",
        "report.log",
    ] {
        assert!(s.exists(Folder::Pending, name), "{name}");
    }
    assert!(!s.exists(Folder::Pending, "report.pid"));
    assert!(!s.exists(Folder::Running, "report.pid"));
    let status = s.status(Folder::Pending, "report");
    let now = s.clock.get();
    assert_eq!((status.attempt, status.starts), (2, 0));
    assert_eq!(status.requeued_at, Some(now));
    assert_eq!(status.ended_at, Some(now));
    assert_eq!(status.exit_code, Some(1));
    assert_eq!(
        s.job_log(Folder::Pending, "report"),
        "atama jobserver: exit 1 after 1m00s, requeued (attempt 2 of 2)\n"
    );
    assert!(
        s.server_log()
            .contains("report: exit 1 after 1m00s, requeued (attempt 2 of 2), moved to pending/")
    );

    // The second attempt starts when `other` ends.
    s.clear_exit("report");
    s.advance(60);
    s.jobs.exit("other", 0);
    s.server.tick();
    assert_eq!(s.jobs.started(), ["report", "other", "report"]);
    let status = s.status(Folder::Running, "report");
    assert_eq!((status.attempt, status.starts), (2, 1));
    assert_eq!(status.ended_at, None);
    assert_eq!(
        status.trigger_at,
        Some(time("2026-12-13T11:00:00+01:00")),
        "the second start keeps the trigger time of the schedule file"
    );

    // The second failure goes to failed/, with both lines in the log.
    s.jobs.exit("report", 3);
    s.server.tick();
    let base = s.ended("report");
    assert_eq!(s.status(Folder::Failed, &base).attempt, 2);
    assert_eq!(
        s.job_log(Folder::Failed, &base),
        "atama jobserver: exit 1 after 1m00s, requeued (attempt 2 of 2)\n\
         atama jobserver: exit 3 after 0s\n"
    );
}

#[test]
fn a_requeue_whose_move_fails_goes_to_failed() {
    let mut s = setup("requeue-blocked", OnFailedJob::Requeue, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.server.tick();
    // A file with the same name blocks the move back to pending/.
    fs::write(s.root.dir(Folder::Pending).join("report.status.json"), "{}").unwrap();
    s.jobs.exit("report", 1);
    s.server.tick();

    let base = s.ended("report");
    let status = s.status(Folder::Failed, &base);
    assert_eq!((status.attempt, status.requeued_at), (1, None));
    assert_eq!(status.exit_code, Some(1));
    let log = s.job_log(Folder::Failed, &base);
    assert!(
        log.starts_with(
            "atama jobserver: exit 1 after 0s, requeued (attempt 2 of 2), \
             but cannot move it to pending/: "
        ),
        "{log}"
    );
    assert_eq!(s.jobs.started(), ["report"]);
}

#[test]
fn an_adopted_job_that_fails_gets_its_retry() {
    let mut s = setup("adopted", OnFailedJob::Retry, 1);
    let dir = s.root.dir(Folder::Running);
    fs::write(
        dir.join("crash.md"),
        "# crash\n\n## Step\n\n- actions:\n  - mock\n",
    )
    .unwrap();
    fs::write(dir.join("crash.schedule"), "at: now\n").unwrap();
    let mut status = JobStatus::new("crash");
    status.started_at = Some(time("2026-12-13T11:00:00+01:00"));
    status.pid = Some(4242);
    status.starts = 1;
    status.write(&dir.join("crash.status.json")).unwrap();
    fs::write(dir.join("crash.pid"), "4242\n").unwrap();
    let command = format!(
        "/usr/local/bin/atama run {}/running/crash.md",
        s.root.path().display()
    );
    s.processes.add(4242, &command);

    s.server.start_up().unwrap();
    assert_eq!(s.server.running(), ["crash"]);
    s.processes.end(4242);
    s.server.tick();

    // No `state.json` says `succeeded`, so the job failed.
    assert_eq!(s.jobs.started(), ["crash"]);
    let status = s.status(Folder::Running, "crash");
    assert_eq!((status.attempt, status.starts), (2, 1));
    assert!(s.server_log().contains(
        "crash: the adopted process 4242 ended after 1h00m, state missing, \
         retry (attempt 2 of 2)"
    ));
}

#[test]
fn a_job_with_a_cancel_file_gets_no_second_attempt() {
    let mut s = setup("cancel", OnFailedJob::Retry, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.server.tick();
    fs::write(s.root.dir(Folder::Running).join("report.cancel"), "").unwrap();
    s.jobs.exit("report", 1);
    s.server.tick();

    // A cancelled job goes to `cancelled/`, not to `failed/`.
    assert_eq!(s.jobs.started(), ["report"]);
    assert_eq!(s.status(Folder::Cancelled, &s.ended("report")).attempt, 1);
}

#[test]
fn a_job_file_moved_out_of_running_gets_no_second_attempt() {
    let mut s = setup("moved", OnFailedJob::Requeue, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.server.tick();
    fs::rename(
        s.root.dir(Folder::Running).join("report.md"),
        s.root.dir(Folder::Failed).join("report.md"),
    )
    .unwrap();
    s.jobs.exit("report", 1);
    s.server.tick();

    assert_eq!(s.jobs.started(), ["report"]);
    assert!(!s.exists(Folder::Pending, "report.md"));
    assert!(
        s.server_log()
            .contains("report: exit 1 after 0s, but its job file is in failed/")
    );
}

#[test]
fn recovery_finishes_a_requeue_that_stopped_before_the_move() {
    let mut s = setup("requeue-recover", OnFailedJob::Requeue, 1);
    let dir = s.root.dir(Folder::Running);
    fs::write(
        dir.join("report.md"),
        "# report\n\n## Step\n\n- actions:\n  - mock\n",
    )
    .unwrap();
    fs::write(dir.join("report.schedule"), "at: 2099-01-01 00:00\n").unwrap();
    fs::write(dir.join("report.pid"), "4242\n").unwrap();
    let ended = time("2026-12-13T11:30:00+01:00");
    let mut status = JobStatus::new("report");
    status.started_at = Some(time("2026-12-13T11:00:00+01:00"));
    status.ended_at = Some(ended);
    status.requeued_at = Some(ended);
    status.exit_code = Some(1);
    status.attempt = 2;
    status.write(&dir.join("report.status.json")).unwrap();

    s.server.start_up().unwrap();

    assert!(s.exists(Folder::Pending, "report.md"));
    assert!(!s.exists(Folder::Pending, "report.pid"));
    assert!(!s.exists(Folder::Running, "report.pid"));
    assert_eq!(
        s.job_log(Folder::Pending, "report"),
        "atama jobserver: requeued, the server stopped before the move to pending/\n"
    );
    // The trigger time is `requeued_at`, so the job starts, although its
    // schedule file says 2099.
    s.server.tick();
    assert_eq!(s.jobs.started(), ["report"]);
    assert_eq!(s.status(Folder::Running, "report").attempt, 2);
}

#[test]
fn recovery_logs_a_requeue_that_cannot_move_once() {
    let mut s = setup("requeue-recover-blocked", OnFailedJob::Requeue, 1);
    let dir = s.root.dir(Folder::Running);
    fs::write(
        dir.join("report.md"),
        "# report\n\n## Step\n\n- actions:\n  - mock\n",
    )
    .unwrap();
    let ended = time("2026-12-13T11:30:00+01:00");
    let mut status = JobStatus::new("report");
    status.ended_at = Some(ended);
    status.requeued_at = Some(ended);
    status.write(&dir.join("report.status.json")).unwrap();
    // A file with the same name in pending/ blocks the move.
    fs::write(s.root.dir(Folder::Pending).join("report.status.json"), "{}").unwrap();

    s.server.start_up().unwrap();
    s.server.tick();

    assert!(s.exists(Folder::Running, "report.md"));
    let log = s.server_log();
    assert_eq!(
        log.matches("report: cannot move the requeued job to pending/")
            .count(),
        1,
        "{log}"
    );
    assert!(s.jobs.started().is_empty());
}

#[test]
fn a_lost_process_is_a_restart_and_keeps_the_retry() {
    let mut s = setup("lost", OnFailedJob::Retry, 1);
    let dir = s.root.dir(Folder::Running);
    fs::write(
        dir.join("report.md"),
        "# report\n\n## Step\n\n- actions:\n  - mock\n",
    )
    .unwrap();
    fs::write(dir.join("report.schedule"), "at: now\n").unwrap();
    let mut status = JobStatus::new("report");
    status.started_at = Some(time("2026-12-13T11:00:00+01:00"));
    status.pid = Some(4242);
    status.starts = 1;
    status.write(&dir.join("report.status.json")).unwrap();

    // The process 4242 is gone: recovery restarts the job.
    s.server.start_up().unwrap();
    let status = s.status(Folder::Running, "report");
    assert_eq!((status.attempt, status.starts), (1, 2));

    // The restarted job fails, and still gets its retry.
    s.jobs.exit("report", 1);
    s.server.tick();
    let status = s.status(Folder::Running, "report");
    assert_eq!((status.attempt, status.starts), (2, 1));
    assert_eq!(s.jobs.started(), ["report", "report"]);
}

/// `on_failed_job` of the schedule file overrides the value of the server,
/// in each direction.
#[test]
fn the_policy_of_the_job_overrides_the_server() {
    use OnFailedJob::{Ignore, Requeue, Retry};
    for (server, job, expected) in [
        (Ignore, Retry, Folder::Running),
        (Ignore, Requeue, Folder::Pending),
        (Retry, Ignore, Folder::Failed),
        (Retry, Requeue, Folder::Pending),
        (Requeue, Retry, Folder::Running),
    ] {
        let name = format!("job-{}-{}", server.as_str(), job.as_str());
        let mut s = setup(&name, server, 1);
        s.pending("report", "2026-12-13T11:00:00+01:00");
        let line = format!("on_failed_job: {}", job.as_str());
        s.schedule(Folder::Pending, "report", &line);
        s.server.tick();
        s.jobs.exit("report", 1);
        s.advance(60);
        // The requeued job must not start again in the same tick.
        s.pending("other", "2026-12-13T11:00:00+01:00");
        s.server.tick();

        let base = match expected {
            Folder::Failed => s.ended("report"),
            _ => "report".to_string(),
        };
        assert!(s.exists(expected, &format!("{base}.md")), "{name}");
        let attempt = if expected == Folder::Failed { 1 } else { 2 };
        assert_eq!(s.status(expected, &base).attempt, attempt, "{name}");
    }
}

#[test]
fn the_policy_of_the_job_still_gives_one_second_attempt() {
    let mut s = setup("job-once", OnFailedJob::Ignore, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.schedule(Folder::Pending, "report", "on_failed_job: retry");
    s.server.tick();
    s.jobs.exit("report", 1);
    s.server.tick();
    s.server.tick();

    assert_eq!(s.status(Folder::Failed, &s.ended("report")).attempt, 2);
    assert_eq!(s.jobs.started(), ["report", "report"]);
}

/// The server reads the key when the job fails, so a change while the job
/// runs counts.
#[test]
fn the_policy_of_the_job_can_change_while_it_runs() {
    let mut s = setup("job-change", OnFailedJob::Ignore, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.server.tick();
    s.schedule(Folder::Running, "report", "on_failed_job: retry");
    s.jobs.exit("report", 1);
    s.server.tick();

    assert_eq!(s.status(Folder::Running, "report").attempt, 2);
}

#[test]
fn a_broken_policy_of_a_running_job_uses_the_server() {
    let mut s = setup("job-broken", OnFailedJob::Requeue, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.server.tick();
    s.schedule(Folder::Running, "report", "on_failed_job: again");
    s.jobs.exit("report", 1);
    s.server.tick();

    assert_eq!(s.status(Folder::Pending, "report").attempt, 2);
    let log = s.server_log();
    assert!(
        log.contains("`on_failed_job: again` is not `ignore`, `retry` or `requeue`"),
        "{log}"
    );
}

#[test]
fn a_pending_job_with_a_wrong_policy_does_not_start() {
    let mut s = setup("job-wrong", OnFailedJob::Ignore, 1);
    s.pending("report", "2026-12-13T11:00:00+01:00");
    s.schedule(Folder::Pending, "report", "on_failed_job: again");
    s.server.tick();

    assert!(s.jobs.started().is_empty());
    assert!(s.exists(Folder::Pending, "report.md"));
}
