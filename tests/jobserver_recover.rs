//! Tests of the recovery of the jobs in `running/` (section 7 of the
//! plan): `src/jobserver/recover.rs` and the recovery steps of
//! `src/jobserver/server.rs`. They use the fake launcher, the fake clock
//! and the fake process table of `tests/jobserver_support/mod.rs`.
#![cfg(unix)]

mod jobserver_support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use atama::jobserver::recover::{
    Found, Processes, RunInfo, SystemProcesses, examine, gone, newest_run,
};
use atama::jobserver::{Folder, JobStatus, ServerConfig};
use jobserver_support::{FakeProcesses, Setup, date, setup, setup_with, time};

/// The start of the job of an earlier server, an hour before the clock.
const STARTED: &str = "2026-12-13T11:00:00+01:00";

impl Setup {
    /// Puts the files of a job that an earlier server started with the
    /// PID `pid` into `running/`: the job file, the schedule file, the
    /// status file and, with `pid_file`, the `.pid` file.
    fn running_job(&self, id: &str, pid: u32, pid_file: bool, schedule: &str) {
        let dir = self.root.dir(Folder::Running);
        fs::write(
            dir.join(format!("{id}.md")),
            format!("# {id}\n\n## Step\n\n- actions:\n  - mock\n"),
        )
        .unwrap();
        fs::write(dir.join(format!("{id}.schedule")), schedule).unwrap();
        let mut status = JobStatus::new(id);
        status.started_at = Some(time(STARTED));
        status.pid = Some(pid);
        status.starts = 1;
        status
            .write(&dir.join(format!("{id}.status.json")))
            .unwrap();
        if pid_file {
            fs::write(dir.join(format!("{id}.pid")), format!("{pid}\n")).unwrap();
        }
    }

    /// Writes the `state.json` of the run `run_id` of the job `id`.
    fn run_state(&self, id: &str, run_id: &str, pid: u32, status: &str, started: &str) {
        let dir = self.root.runs_dir().join(id).join(run_id);
        fs::create_dir_all(&dir).unwrap();
        let ended = match status {
            "running" => serde_json::Value::Null,
            _ => serde_json::json!("2026-12-13T11:30:00+01:00"),
        };
        let state = serde_json::json!({
            "run_id": run_id,
            "pid": pid,
            "status": status,
            "started_at": started,
            "ended_at": ended,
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

    /// The base name of a job `id` that ended today.
    fn ended(&self, id: &str) -> String {
        format!("{}-{id}", date(self.clock.get()))
    }
}

#[test]
fn adopts_a_job_whose_process_runs_and_ends_it_from_its_state() {
    let mut s = setup("recover-adopt", 1, None);
    s.running_job("long", 4242, true, "at: now\n");
    s.run_state("long", "20261213-110000-4242", 4242, "running", STARTED);
    s.processes.add(4242, &s.command("long"));

    s.server.start_up().unwrap();
    s.server.tick();

    assert_eq!(s.server.running(), ["long"]);
    assert!(s.jobs.started().is_empty(), "the job does not start twice");
    assert!(s.server_log().contains("long: adopted, PID 4242"));

    // The process ends, and its state says that it succeeded.
    s.run_state("long", "20261213-110000-4242", 4242, "succeeded", STARTED);
    s.processes.end(4242);
    s.server.tick();

    let base = s.ended("long");
    let status = s.status(Folder::Done, &base);
    assert_eq!(
        status.exit_code, None,
        "no exit code of a process that is not a child"
    );
    assert_eq!(status.run_ids, ["20261213-110000-4242"]);
    assert_eq!(status.ended_at, Some(s.clock.get()));
    let line = "the adopted process 4242 ended after 1h00m, state succeeded";
    assert_eq!(
        s.file(Folder::Done, &format!("{base}.log")),
        format!("atama jobserver: {line}\n")
    );
    assert!(s.server.running().is_empty());
}

#[test]
fn an_adopted_job_that_did_not_succeed_goes_to_failed() {
    let mut s = setup("recover-adopt-failed", 1, None);
    s.running_job("crash", 4242, true, "at: now\n");
    s.processes.add(4242, &s.command("crash"));
    s.server.start_up().unwrap();
    assert_eq!(s.server.running(), ["crash"], "a job without a run yet");

    s.run_state("crash", "20261213-110001-4242", 4242, "failed", STARTED);
    s.processes.end(4242);
    s.server.tick();

    let base = s.ended("crash");
    assert!(
        s.file(Folder::Failed, &format!("{base}.log"))
            .contains("the adopted process 4242 ended after 1h00m, state failed")
    );

    let mut s = setup("recover-adopt-missing", 1, None);
    s.running_job("quiet", 4242, true, "at: now\n");
    s.processes.add(4242, &s.command("quiet"));
    s.server.start_up().unwrap();
    s.processes.end(4242);
    s.server.tick();
    let base = s.ended("quiet");
    assert!(
        s.file(Folder::Failed, &format!("{base}.log"))
            .contains("state missing")
    );
}

#[test]
fn without_a_pid_file_the_pid_comes_from_the_state() {
    let mut s = setup("recover-no-pid", 1, None);
    s.running_job("fresh", 4242, false, "at: now\n");
    s.run_state("fresh", "20261213-110000-4242", 4242, "running", STARTED);
    s.processes.add(4242, &s.command("fresh"));

    s.server.start_up().unwrap();

    assert_eq!(s.server.running(), ["fresh"]);
    assert_eq!(s.file(Folder::Running, "fresh.pid"), "4242\n");
}

#[test]
fn a_new_process_with_the_pid_of_the_job_is_not_adopted() {
    let mut s = setup("recover-reused", 1, None);
    s.running_job("reused", 4242, true, "at: now\nmax_restarts: 2\n");
    s.run_state("reused", "20261213-110000-4242", 4242, "running", STARTED);
    s.processes.add(4242, "/usr/bin/vim notes.txt");

    s.server.start_up().unwrap();

    assert_eq!(s.jobs.started(), ["reused"], "a restart");
    assert_eq!(s.server.running(), ["reused"]);
    let status = s.status(Folder::Running, "reused");
    assert_eq!(status.starts, 2);
    assert_eq!(status.pid, Some(1001));
    assert_eq!(status.run_ids, ["20261213-110000-4242"]);
    let line = "restart 1 of 2, the process 4242 is gone";
    assert_eq!(
        s.file(Folder::Running, "reused.log"),
        format!("atama jobserver: {line}\n")
    );
    assert!(s.server_log().contains(&format!("reused: {line}")));

    // The PID of the job file and the PID of the run differ.
    let mut s = setup("recover-other-run", 1, None);
    s.running_job("other", 4242, true, "at: now\n");
    s.run_state("other", "20261213-110000-5555", 5555, "running", STARTED);
    s.processes.add(4242, &s.command("other"));
    s.server.start_up().unwrap();
    assert_eq!(s.jobs.started(), ["other"]);
}

#[test]
fn a_job_that_succeeded_while_no_server_ran_goes_to_done() {
    let mut s = setup("recover-succeeded", 1, None);
    s.running_job("quick", 4242, true, "at: now\n");
    s.run_state("quick", "20261213-110000-4242", 4242, "succeeded", STARTED);

    s.server.start_up().unwrap();

    assert!(s.jobs.started().is_empty());
    let base = s.ended("quick");
    let status = s.status(Folder::Done, &base);
    assert_eq!(status.ended_at, Some(time("2026-12-13T11:30:00+01:00")));
    assert_eq!(status.run_ids, ["20261213-110000-4242"]);
    assert!(!s.exists(Folder::Done, &format!("{base}.pid")));
    assert!(
        s.file(Folder::Done, &format!("{base}.log"))
            .contains("the job succeeded while no server ran, the process 4242 is gone")
    );
}

#[test]
fn a_run_of_an_earlier_job_with_the_same_id_does_not_count() {
    let mut s = setup("recover-old-run", 1, None);
    s.running_job("daily", 4242, true, "at: now\n");
    s.run_state(
        "daily",
        "20261212-090000-77",
        77,
        "succeeded",
        "2026-12-12T09:00:00+01:00",
    );

    s.server.start_up().unwrap();

    assert_eq!(s.jobs.started(), ["daily"], "a restart, not done/");
    assert!(s.status(Folder::Running, "daily").run_ids.is_empty());
}

#[test]
fn a_job_that_used_its_restarts_goes_to_failed() {
    let mut s = setup("recover-max", 1, None);
    s.running_job("flaky", 4242, true, "at: now\nmax_restarts: 1\n");
    let path = s.root.dir(Folder::Running).join("flaky.status.json");
    let mut status = JobStatus::read(&path).unwrap();
    status.starts = 2;
    status.write(&path).unwrap();

    s.server.start_up().unwrap();

    assert!(s.jobs.started().is_empty());
    let base = s.ended("flaky");
    assert_eq!(s.status(Folder::Failed, &base).starts, 2);
    assert!(
        s.file(Folder::Failed, &format!("{base}.log"))
            .contains("not restarted, the process 4242 is gone, and the job used its 1 restarts")
    );
}

#[test]
fn ignore_failed_job_restarts_no_lost_job() {
    let config = ServerConfig {
        ignore_failed_job: true,
        ..ServerConfig::default()
    };
    let mut s = setup_with("recover-ignore", config, None);
    s.running_job("lost", 4242, true, "at: now\n");

    s.server.start_up().unwrap();

    assert!(s.jobs.started().is_empty());
    let base = s.ended("lost");
    assert!(
        s.file(Folder::Failed, &format!("{base}.log"))
            .contains("not restarted (--ignore-failed-jobs), the process 4242 is gone")
    );
}

#[test]
fn a_job_file_that_you_put_into_running_starts_with_the_defaults() {
    let mut s = setup("recover-by-hand", 1, None);
    s.server.start_up().unwrap();
    fs::write(
        s.root.dir(Folder::Running).join("manual.md"),
        "# manual\n\n## Step\n\n- actions:\n  - mock\n",
    )
    .unwrap();

    s.server.tick();

    assert_eq!(s.jobs.started(), ["manual"]);
    let spec = s.jobs.started.lock().unwrap()[0].clone();
    assert_eq!(spec.workdir, None);
    let log = s.server_log();
    assert!(log.contains("manual: cannot read"), "{log}");
    assert!(log.contains("so the job gets the defaults"), "{log}");
    assert!(
        log.contains("manual: restart 1 of 3, the job has no process"),
        "{log}"
    );
    assert_eq!(s.status(Folder::Running, "manual").starts, 1);
}

#[test]
fn finishes_a_move_that_stopped_halfway() {
    let mut s = setup("recover-move", 1, None);
    // A start that stopped after the job file moved: the schedule file is
    // still in pending/.
    s.running_job("half", 4242, true, "at: now\n");
    fs::rename(
        s.root.dir(Folder::Running).join("half.schedule"),
        s.root.dir(Folder::Pending).join("half.schedule"),
    )
    .unwrap();
    s.processes.add(4242, &s.command("half"));

    s.server.start_up().unwrap();

    assert!(s.exists(Folder::Running, "half.schedule"));
    assert!(!s.exists(Folder::Pending, "half.schedule"));
    assert!(
        s.server_log()
            .contains("half: moved pending/half.schedule to running/, the folder of its job file")
    );
    assert_eq!(s.server.running(), ["half"]);

    // An end that stopped before the move: the status file says that the
    // job ended.
    let mut s = setup("recover-ended", 1, None);
    s.running_job("over", 4242, true, "at: now\n");
    let path = s.root.dir(Folder::Running).join("over.status.json");
    let mut status = JobStatus::read(&path).unwrap();
    status.ended_at = Some(time("2026-12-13T11:40:00+01:00"));
    status.exit_code = Some(0);
    status.write(&path).unwrap();
    s.server.start_up().unwrap();
    let base = s.ended("over");
    assert!(s.exists(Folder::Done, &format!("{base}.md")));
    assert!(!s.exists(Folder::Done, &format!("{base}.pid")));
    assert!(s.server_log().contains(&format!(
        "over: the job ended before the server stopped, moved to done/{base}.md"
    )));

    // An ended job with an exit code other than 0 goes to failed/.
    status.exit_code = Some(2);
    s.running_job("over", 4242, true, "at: now\n");
    status.write(&path).unwrap();
    s.server.tick();
    assert!(s.exists(Folder::Failed, &format!("{base}.md")));
}

#[test]
fn a_job_file_moved_out_of_running_stays_where_you_put_it() {
    // Back to pending/: the other files follow it, and the job does not
    // start again while its process runs.
    let mut s = setup("recover-out-pending", 1, None);
    s.pending("moved", "2026-12-13T11:59:00+01:00");
    s.server.tick();
    fs::rename(
        s.root.dir(Folder::Running).join("moved.md"),
        s.root.dir(Folder::Pending).join("moved.md"),
    )
    .unwrap();
    fs::write(s.root.dir(Folder::Running).join("moved.log"), "output\n").unwrap();
    s.server.tick();
    assert_eq!(s.jobs.started(), ["moved"], "no second start");
    assert!(s.exists(Folder::Pending, "moved.pid"));

    // A job in pending/ waits for its trigger time, so put it tomorrow.
    fs::write(
        s.root.dir(Folder::Pending).join("moved.schedule"),
        "at: 2026-12-14T12:00:00+01:00\n",
    )
    .unwrap();
    s.jobs.exit("moved", 0);
    s.server.tick();
    assert_eq!(s.jobs.started(), ["moved"]);
    assert!(!s.exists(Folder::Pending, "moved.pid"));
    assert_eq!(s.status(Folder::Pending, "moved").exit_code, Some(0));
    assert_eq!(
        s.file(Folder::Pending, "moved.log"),
        "output\natama jobserver: exit 0 after 0s\n"
    );
    assert!(s.server_log().contains(
        "moved: exit 0 after 0s, but its job file is in pending/, so the server moves nothing"
    ));

    // Into done/: the status file stays in running/, and the server moves
    // nothing.
    let mut s = setup("recover-out-done", 1, None);
    s.pending("filed", "2026-12-13T11:59:00+01:00");
    s.server.tick();
    fs::rename(
        s.root.dir(Folder::Running).join("filed.md"),
        s.root.dir(Folder::Done).join("filed.md"),
    )
    .unwrap();
    s.jobs.exit("filed", 1);
    s.server.tick();
    assert!(!s.exists(Folder::Running, "filed.pid"));
    assert!(s.exists(Folder::Running, "filed.status.json"));
    assert!(s.server_log().contains("but its job file is in done/"));

    // Deleted.
    let mut s = setup("recover-out-gone", 1, None);
    s.pending("gone", "2026-12-13T11:59:00+01:00");
    s.server.tick();
    fs::remove_file(s.root.dir(Folder::Running).join("gone.md")).unwrap();
    s.jobs.exit("gone", 0);
    s.server.tick();
    assert!(
        s.server_log().contains(
            "gone: exit 0 after 0s, but its job file is gone, so the server moves nothing"
        )
    );
}

#[test]
fn errors_of_recovery_are_logged_once() {
    // A status file that does not read: the job stays.
    let mut s = setup("recover-bad-status", 1, None);
    s.running_job("odd", 4242, true, "at: now\n");
    fs::write(s.root.dir(Folder::Running).join("odd.status.json"), "{").unwrap();
    s.server.start_up().unwrap();
    s.server.tick();
    assert!(s.jobs.started().is_empty());
    assert!(s.exists(Folder::Running, "odd.md"));
    assert_eq!(
        s.server_log()
            .matches("so the job stays in running/")
            .count(),
        1
    );

    // A file that cannot follow its job file.
    let mut s = setup("recover-no-follow", 1, None);
    s.running_job("stuck", 4242, true, "at: now\n");
    s.processes.add(4242, &s.command("stuck"));
    fs::write(s.root.dir(Folder::Pending).join("stuck.log"), "log\n").unwrap();
    let running = s.root.dir(Folder::Running);
    fs::set_permissions(&running, fs::Permissions::from_mode(0o555)).unwrap();
    s.server.start_up().unwrap();
    s.server.tick();
    fs::set_permissions(&running, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        s.server_log()
            .matches("stuck: cannot move pending/stuck.log")
            .count(),
        1
    );

    // A job file in both folders: no file follows, and the job file in
    // running/ starts again.
    let mut s = setup("recover-twice", 1, None);
    s.pending("twin", "2026-12-14T12:00:00+01:00");
    fs::copy(
        s.root.dir(Folder::Pending).join("twin.md"),
        s.root.dir(Folder::Running).join("twin.md"),
    )
    .unwrap();
    s.server.start_up().unwrap();
    assert!(s.exists(Folder::Pending, "twin.schedule"));
    assert_eq!(s.jobs.started(), ["twin"]);

    // A running/ that does not read.
    let mut s = setup("recover-no-running", 1, None);
    fs::remove_dir(s.root.dir(Folder::Running)).unwrap();
    fs::write(s.root.dir(Folder::Running), "not a folder").unwrap();
    s.server.tick();
    s.server.tick();
    assert_eq!(s.server_log().matches("cannot read running/").count(), 1);
}

#[test]
fn newest_run_skips_states_that_do_not_read() {
    let s = setup("recover-newest", 1, None);
    let dir = s.root.runs_dir().join("job");
    assert_eq!(newest_run(&dir, None), None, "no directory");

    s.run_state("job", "20261213-110000-1", 1, "failed", STARTED);
    let broken = dir.join("20261213-120000-2");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("state.json"), "not json").unwrap();
    let unreadable = dir.join("20261213-130000-3");
    fs::create_dir_all(&unreadable).unwrap();
    fs::write(unreadable.join("state.json"), "{}").unwrap();
    fs::set_permissions(
        unreadable.join("state.json"),
        fs::Permissions::from_mode(0o000),
    )
    .unwrap();

    let run = newest_run(&dir, Some(time(STARTED))).unwrap();
    assert_eq!(
        run,
        RunInfo {
            id: "20261213-110000-1".into(),
            pid: Some(1),
            status: "failed".into(),
            ended_at: Some(time("2026-12-13T11:30:00+01:00")),
        }
    );
    // A run in the second before the start counts.
    assert!(newest_run(&dir, Some(time("2026-12-13T11:00:01+01:00"))).is_some());
    assert_eq!(
        newest_run(&dir, Some(time("2026-12-13T11:00:02+01:00"))),
        None
    );
}

#[test]
fn examine_needs_the_pid_the_command_and_the_same_run() {
    let processes = FakeProcesses::default();
    processes.add(7, "atama run /r/running/job.md");
    let run = |pid: u32, status: &str| RunInfo {
        id: format!("20261213-110000-{pid}"),
        pid: Some(pid),
        status: status.into(),
        ended_at: None,
    };
    let job = "running/job.md";
    assert_eq!(examine(Some(7), None, &processes, job), Found::Adopt(7));
    assert_eq!(
        examine(None, Some(run(7, "running")), &processes, job),
        Found::Adopt(7)
    );
    assert_eq!(
        examine(Some(7), None, &processes, "running/other.md"),
        Found::Lost {
            pid: Some(7),
            run: None
        }
    );
    assert_eq!(
        examine(Some(8), Some(run(8, "succeeded")), &processes, job),
        Found::Succeeded {
            pid: Some(8),
            run: run(8, "succeeded")
        }
    );
    assert_eq!(
        examine(None, None, &processes, job),
        Found::Lost {
            pid: None,
            run: None
        }
    );
    assert_eq!(gone(Some(3)), "the process 3 is gone");
    assert_eq!(gone(None), "the job has no process");
}

#[test]
fn the_system_process_table_reads_ps() {
    let processes = SystemProcesses;
    let me = std::process::id();
    assert!(processes.alive(me));
    let command = processes.command(me).unwrap();
    assert!(command.contains("jobserver_recover"), "{command}");

    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(!processes.alive(pid));
    assert_eq!(processes.command(pid), None);
}

#[test]
fn the_system_signaler_never_signals_group_0_or_1() {
    use atama::jobserver::recover::{Signaler, SystemSignaler};
    for pid in [0, 1, u32::MAX] {
        assert!(SystemSignaler.terminate_group(pid).is_err(), "{pid}");
    }
    // A process group that does not exist.
    let error = SystemSignaler.terminate_group(i32::MAX as u32).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ESRCH));
}
