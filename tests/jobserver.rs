//! Tests of the main loop of the server (`src/jobserver/server.rs`) and of
//! the launcher (`src/jobserver/launch.rs`). The tests of the loop use a
//! fake launcher, so they start no process, and a fake clock.
#![cfg(unix)]

use std::cell::Cell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atama::jobserver::launch::{JobProcess, LaunchSpec, Launcher, ProcessLauncher};
use atama::jobserver::server::JobServer;
use atama::jobserver::{Folder, JobStatus, Root, ServerConfig};
use chrono::{DateTime, FixedOffset, Local};

/// The jobs that a [`FakeLauncher`] started, and the exit codes of the
/// jobs that ended, by ID.
#[derive(Clone, Default)]
struct Jobs {
    started: Arc<Mutex<Vec<LaunchSpec>>>,
    exits: Arc<Mutex<HashMap<String, Result<i32, String>>>>,
}

impl Jobs {
    fn started(&self) -> Vec<String> {
        let started = self.started.lock().unwrap();
        started.iter().map(|spec| spec.id.clone()).collect()
    }

    fn exit(&self, id: &str, code: i32) {
        self.exits.lock().unwrap().insert(id.to_string(), Ok(code));
    }

    fn break_wait(&self, id: &str) {
        let error = "no such process".to_string();
        self.exits
            .lock()
            .unwrap()
            .insert(id.to_string(), Err(error));
    }
}

/// A launcher that starts no process. Each job gets the PID 1000 and the
/// number of its start. With `fail`, each start fails with that error.
struct FakeLauncher {
    jobs: Jobs,
    fail: Option<String>,
}

impl Launcher for FakeLauncher {
    fn launch(&mut self, spec: &LaunchSpec) -> Result<Box<dyn JobProcess>, String> {
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        let mut started = self.jobs.started.lock().unwrap();
        started.push(spec.clone());
        Ok(Box::new(FakeProcess {
            id: spec.id.clone(),
            pid: 1000 + started.len() as u32,
            exits: self.jobs.exits.clone(),
        }))
    }
}

struct FakeProcess {
    id: String,
    pid: u32,
    exits: Arc<Mutex<HashMap<String, Result<i32, String>>>>,
}

impl JobProcess for FakeProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        match self.exits.lock().unwrap().get(&self.id) {
            None => Ok(None),
            Some(Ok(code)) => Ok(Some(*code)),
            Some(Err(error)) => Err(io::Error::other(error.clone())),
        }
    }
}

fn time(text: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

/// The date of `time` in the names of the ended folders.
fn date(time: DateTime<FixedOffset>) -> String {
    time.with_timezone(&Local).format("%Y%m%d").to_string()
}

/// A test root, its server with a fake launcher, the jobs, and the clock.
struct Setup {
    root: Root,
    server: JobServer,
    jobs: Jobs,
    clock: Rc<Cell<DateTime<FixedOffset>>>,
}

fn setup(name: &str, max_jobs_running: usize, fail: Option<&str>) -> Setup {
    let dir = std::env::temp_dir().join(format!("atama-jobserver-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = Root::new(&dir);
    root.create_dirs().unwrap();
    let jobs = Jobs::default();
    let clock = Rc::new(Cell::new(time("2026-12-13T12:00:00+01:00")));
    let config = ServerConfig {
        poll: Duration::from_millis(10),
        max_jobs_running,
    };
    let launcher = FakeLauncher {
        jobs: jobs.clone(),
        fail: fail.map(str::to_string),
    };
    let now = clock.clone();
    let server =
        JobServer::new(Root::new(&dir), config, Box::new(launcher)).clock(move || now.get());
    Setup {
        root,
        server,
        jobs,
        clock,
    }
}

impl Setup {
    /// Puts a job with the title of `id` into `pending/`.
    fn pending(&self, id: &str, at: &str) {
        let dir = self.root.dir(Folder::Pending);
        let title = id.replace('-', " ");
        fs::write(
            dir.join(format!("{id}.md")),
            format!("# {title}\n\n## Step\n\n- actions:\n  - mock\n"),
        )
        .unwrap();
        fs::write(
            dir.join(format!("{id}.schedule")),
            format!("at: {at}\nworkdir: /tmp\nargs: --keep-runs 5\n"),
        )
        .unwrap();
    }

    fn file(&self, folder: Folder, name: &str) -> String {
        fs::read_to_string(self.root.dir(folder).join(name)).unwrap()
    }

    fn exists(&self, folder: Folder, name: &str) -> bool {
        self.root.dir(folder).join(name).exists()
    }

    fn status(&self, folder: Folder, base: &str) -> JobStatus {
        JobStatus::read(&self.root.dir(folder).join(format!("{base}.status.json"))).unwrap()
    }

    fn server_log(&self) -> String {
        fs::read_to_string(self.root.path().join("jobserver.log")).unwrap_or_default()
    }

    fn advance(&self, seconds: i64) {
        self.clock
            .set(self.clock.get() + chrono::Duration::seconds(seconds));
    }
}

#[test]
fn starts_a_due_job_and_not_a_later_one() {
    let mut s = setup("due", 2, None);
    s.pending("first", "2026-12-13T11:00:00+01:00");
    s.pending("later", "2026-12-13T13:00:00+01:00");

    s.server.tick();

    assert_eq!(s.jobs.started(), ["first"]);
    assert_eq!(s.server.running(), ["first"]);
    for name in ["first.md", "first.schedule", "first.status.json"] {
        assert!(s.exists(Folder::Running, name), "{name}");
    }
    assert_eq!(s.file(Folder::Running, "first.pid"), "1001\n");
    assert!(s.exists(Folder::Pending, "later.md"));
    let status = s.status(Folder::Running, "first");
    assert_eq!(status.started_at, Some(time("2026-12-13T12:00:00+01:00")));
    assert_eq!(status.trigger_at, Some(time("2026-12-13T11:00:00+01:00")));
    assert_eq!(
        (status.starts, status.attempt, status.pid),
        (1, 1, Some(1001))
    );
    assert_eq!(status.workdir.as_deref(), Some("/tmp"));
    assert_eq!(status.state_dir.as_deref(), Some("runs/first"));

    let spec = s.jobs.started.lock().unwrap()[0].clone();
    assert_eq!(spec.job_path, s.root.dir(Folder::Running).join("first.md"));
    assert_eq!(spec.log_path, s.root.dir(Folder::Running).join("first.log"));
    assert_eq!(spec.state_dir, s.root.runs_dir().join("first"));
    assert_eq!(spec.args, ["--keep-runs", "5"]);
    assert_eq!(spec.workdir.as_deref(), Some(std::path::Path::new("/tmp")));
    assert!(s.server_log().contains("first: started, PID 1001"));

    s.advance(3600);
    s.server.tick();
    assert_eq!(
        s.jobs.started(),
        ["first", "later"],
        "now the later job is due"
    );
}

#[test]
fn a_job_that_succeeds_goes_to_done() {
    let mut s = setup("done", 1, None);
    s.pending("report", "2026-12-13T11:59:00+01:00");
    s.server.tick();
    let runs = s.root.runs_dir().join("report");
    fs::create_dir_all(runs.join("20261213-120000-1001")).unwrap();
    fs::create_dir_all(runs.join("20261213-120000-1001-2")).unwrap();
    fs::create_dir_all(runs.join("20261213-110000-77")).unwrap();

    s.advance(120);
    s.jobs.exit("report", 0);
    s.server.tick();

    let base = format!("{}-report", date(s.clock.get()));
    for ext in ["md", "schedule", "status.json", "log"] {
        assert!(s.exists(Folder::Done, &format!("{base}.{ext}")), "{ext}");
    }
    assert!(
        s.root.scan(Folder::Running).unwrap().is_empty(),
        "no .pid file stays"
    );
    assert_eq!(
        s.file(Folder::Done, &format!("{base}.log")),
        "atama jobserver: exit 0 after 2m00s\n"
    );
    let status = s.status(Folder::Done, &base);
    assert_eq!(status.exit_code, Some(0));
    assert_eq!(status.ended_at, Some(time("2026-12-13T12:02:00+01:00")));
    assert_eq!(
        status.run_ids,
        ["20261213-120000-1001", "20261213-120000-1001-2"]
    );
    assert!(s.server.running().is_empty());
    assert!(s.server_log().contains(&format!(
        "report: exit 0 after 2m00s, moved to done/{base}.md"
    )));
}

#[test]
fn a_job_that_fails_goes_to_failed_with_a_new_name_if_needed() {
    let mut s = setup("failed", 1, None);
    s.pending("scrape", "2026-12-13T11:59:00+01:00");
    let base = format!("{}-scrape", date(s.clock.get()));
    fs::write(s.root.dir(Folder::Failed).join(format!("{base}.md")), "old").unwrap();
    s.server.tick();

    s.jobs.exit("scrape", 3);
    s.server.tick();

    let status = s.status(Folder::Failed, &format!("{base}_2"));
    assert_eq!(status.exit_code, Some(3));
    assert!(status.run_ids.is_empty(), "no run directory");
    assert_eq!(s.file(Folder::Failed, &format!("{base}.md")), "old");
}

#[test]
fn a_due_job_waits_for_a_free_place() {
    let mut s = setup("wait", 1, None);
    s.pending("b-second", "2026-12-13T11:30:00+01:00");
    s.pending("a-first", "2026-12-13T11:00:00+01:00");
    s.pending("c-third", "2026-12-13T11:30:00+01:00");

    s.server.tick();
    s.server.tick();
    assert_eq!(s.jobs.started(), ["a-first"]);

    s.jobs.exit("a-first", 0);
    s.server.tick();
    assert_eq!(
        s.jobs.started(),
        ["a-first", "b-second"],
        "in the same tick"
    );

    s.jobs.exit("b-second", 1);
    s.server.tick();
    assert_eq!(s.jobs.started(), ["a-first", "b-second", "c-third"]);
}

#[test]
fn a_job_with_a_problem_never_starts() {
    let mut s = setup("problem", 3, None);
    s.pending("good", "2026-12-13T11:59:00+01:00");
    fs::write(s.root.dir(Folder::Pending).join("lonely.md"), "# lonely\n").unwrap();
    s.pending("wrong", "2026-12-13T11:59:00+01:00");
    fs::rename(
        s.root.dir(Folder::Pending).join("wrong.md"),
        s.root.dir(Folder::Pending).join("renamed.md"),
    )
    .unwrap();
    fs::rename(
        s.root.dir(Folder::Pending).join("wrong.schedule"),
        s.root.dir(Folder::Pending).join("renamed.schedule"),
    )
    .unwrap();

    s.server.tick();

    assert_eq!(s.jobs.started(), ["good"]);
    assert!(s.exists(Folder::Pending, "lonely.md"));
    assert!(s.exists(Folder::Pending, "renamed.md"));
}

#[test]
fn a_job_that_cannot_start_goes_to_failed() {
    let mut s = setup("launch-fails", 1, Some("no atama binary"));
    s.pending("broken", "2026-12-13T11:59:00+01:00");

    s.server.tick();

    let base = format!("{}-broken", date(s.clock.get()));
    assert_eq!(
        s.file(Folder::Failed, &format!("{base}.log")),
        "atama jobserver: cannot start: no atama binary\n"
    );
    let status = s.status(Folder::Failed, &base);
    assert_eq!(status.exit_code, None);
    assert_eq!(status.ended_at, status.started_at);
    assert!(s.server.running().is_empty());
}

#[test]
fn a_job_that_cannot_move_waits_and_the_log_names_it_once() {
    let mut s = setup("blocked", 2, None);
    s.pending("twin", "2026-12-13T11:59:00+01:00");
    // A job file of an earlier server, with the same name.
    fs::write(s.root.dir(Folder::Running).join("twin.md"), "# twin\n").unwrap();

    s.server.start_up().unwrap();
    s.server.tick();
    s.server.tick();

    assert!(s.jobs.started().is_empty());
    let log = s.server_log();
    assert!(log.contains("job server started, PID"), "{log}");
    assert!(log.contains("twin: left in running/"), "{log}");
    assert_eq!(
        log.matches("twin: cannot move the job to running/").count(),
        1,
        "{log}"
    );

    fs::remove_file(s.root.dir(Folder::Running).join("twin.md")).unwrap();
    s.server.tick();
    assert_eq!(s.jobs.started(), ["twin"]);
}

#[test]
fn an_error_of_a_process_is_logged_and_the_job_stays() {
    let mut s = setup("wait-error", 1, None);
    s.pending("odd", "2026-12-13T11:59:00+01:00");
    s.server.tick();

    s.jobs.break_wait("odd");
    s.server.tick();

    assert_eq!(s.server.running(), ["odd"]);
    assert!(
        s.server_log()
            .contains("odd: cannot ask whether the job ended: no such process")
    );
}

#[test]
fn run_stops_at_the_flag_and_names_the_jobs_that_still_run() {
    let mut s = setup("run", 1, None);
    s.pending("long", "2026-12-13T11:59:00+01:00");
    let stop = AtomicBool::new(true);

    s.server.run(&stop);

    assert_eq!(s.jobs.started(), ["long"], "one tick before the stop");
    assert!(
        s.server_log()
            .contains("job server stopped, these jobs still run: long")
    );

    let mut s = setup("run-empty", 1, None);
    s.server.run(&stop);
    assert!(s.server_log().ends_with("job server stopped\n"));
}

#[test]
fn run_ticks_until_the_flag_is_set() {
    let mut s = setup("run-ticks", 1, None);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let root = s.root.path().to_path_buf();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        let pending = root.join("pending");
        fs::write(
            pending.join("late.schedule"),
            "at: 2026-12-13T11:59:00+01:00\n",
        )
        .unwrap();
        fs::write(
            pending.join("late.md"),
            "# late\n\n## S\n\n- actions:\n  - mock\n",
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    s.server.run(&stop);
    writer.join().unwrap();

    assert_eq!(s.jobs.started(), ["late"], "a later tick found the job");
}

#[test]
fn echo_prints_the_log_and_a_missing_root_only_warns() {
    let s = setup("echo", 1, None);
    let mut server = s.server.echo(true);
    fs::remove_dir_all(s.root.path()).unwrap();
    fs::write(s.root.path(), "a file, not a directory").unwrap();

    assert!(server.start_up().is_err());
    server.tick();
    assert!(server.running().is_empty());
    fs::remove_file(s.root.path()).unwrap();
}

/// The `atama` binary of this build.
fn atama() -> ProcessLauncher {
    ProcessLauncher::new(env!("CARGO_BIN_EXE_atama"))
}

/// Waits for a process to end, for at most 20 seconds.
fn wait(process: &mut Box<dyn JobProcess>) -> i32 {
    for _ in 0..400 {
        if let Some(code) = process.try_wait().unwrap() {
            return code;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the job did not end");
}

fn launch_dir(name: &str, job: &str) -> (std::path::PathBuf, LaunchSpec) {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-launch-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("work")).unwrap();
    fs::write(dir.join("job.md"), job).unwrap();
    let spec = LaunchSpec {
        id: "job".into(),
        job_path: dir.join("job.md"),
        workdir: Some(dir.join("work")),
        args: vec!["--keep-runs".into(), "3".into()],
        log_path: dir.join("job.log"),
        state_dir: dir.join("runs/job"),
    };
    (dir, spec)
}

#[test]
fn the_launcher_runs_atama_with_the_log_and_the_state_directory() {
    let (dir, spec) = launch_dir(
        "ok",
        "# Job\n\n## Step\n\n- actions:\n  - bash pwd\n  - bash printenv ATAMA_STATE_DIR\n",
    );
    fs::write(&spec.log_path, "earlier line\n").unwrap();

    let mut process = atama().launch(&spec).unwrap();
    let pid = process.pid();
    assert_eq!(wait(&mut process), 0);

    let log = fs::read_to_string(&spec.log_path).unwrap();
    assert!(
        log.starts_with("earlier line\n"),
        "the log is appended: {log}"
    );
    assert!(log.contains("job succeeded"), "{log}");
    let work = fs::canonicalize(dir.join("work")).unwrap();
    assert!(log.contains(&format!("| {}", work.display())), "{log}");
    assert!(
        log.contains(&format!("| {}", spec.state_dir.display())),
        "{log}"
    );
    let runs: Vec<_> = fs::read_dir(&spec.state_dir).unwrap().collect();
    assert_eq!(runs.len(), 1);
    let run = runs[0].as_ref().unwrap().file_name().into_string().unwrap();
    assert!(run.ends_with(&format!("-{pid}")), "{run}");
}

#[test]
fn the_launcher_gives_the_exit_code_of_a_failed_job_and_of_a_signal() {
    let (_dir, spec) = launch_dir("fail", "# Job\n\n## Step\n\n- actions:\n  - mock fail\n");
    let mut process = atama().launch(&spec).unwrap();
    assert_eq!(wait(&mut process), 1);

    let (_dir, spec) = launch_dir(
        "signal",
        "# Job\n\n## Step\n\n- actions:\n  - bash sleep 30\n",
    );
    let mut process = atama().launch(&spec).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    // The job runs in its own session, so its PID is its process group.
    // SAFETY: `kill` only sends a signal.
    assert_eq!(
        unsafe { libc::kill(-(process.pid() as i32), libc::SIGKILL) },
        0
    );
    assert_eq!(wait(&mut process), 128 + libc::SIGKILL);
}

#[test]
fn the_launcher_fails_without_its_directories_or_binary() {
    let (dir, mut spec) = launch_dir("errors", "# Job\n");
    spec.workdir = Some(dir.join("gone"));
    let error = atama().launch(&spec).err().unwrap();
    assert!(error.starts_with("cannot start"), "{error}");
    assert!(error.contains("gone"), "{error}");

    spec.log_path = dir.join("no/such/job.log");
    let error = atama().launch(&spec).err().unwrap();
    assert!(error.starts_with("cannot open"), "{error}");

    let (_dir, mut spec) = launch_dir("errors-state", "# Job\n");
    spec.state_dir = spec.job_path.join("runs");
    let error = atama().launch(&spec).err().unwrap();
    assert!(error.starts_with("cannot make"), "{error}");

    let (_dir, mut spec) = launch_dir("errors-exe", "# Job\n");
    spec.workdir = None;
    let error = ProcessLauncher::new("/no/such/atama")
        .launch(&spec)
        .err()
        .unwrap();
    assert!(
        error.contains("the working directory of the server"),
        "{error}"
    );
    let _ = ProcessLauncher::current();
}

#[test]
fn errors_of_the_files_of_a_job_are_logged() {
    let mut s = setup("file-errors", 1, None);
    s.pending("fragile", "2026-12-13T11:59:00+01:00");
    s.server.tick();
    let running = s.root.dir(Folder::Running);
    // Make each file of the job a directory with a file in it, so that no
    // write, append or delete works, and put a file in place of done/.
    for name in ["fragile.status.json", "fragile.log", "fragile.pid"] {
        let _ = fs::remove_file(running.join(name));
        fs::create_dir_all(running.join(name).join("x")).unwrap();
    }
    fs::remove_dir(s.root.dir(Folder::Done)).unwrap();
    fs::write(s.root.dir(Folder::Done), "not a directory").unwrap();

    s.jobs.exit("fragile", 0);
    s.server.tick();

    let log = s.server_log();
    for name in ["fragile.status.json", "fragile.log", "fragile.pid"] {
        let expected = format!("fragile: cannot change {}", running.join(name).display());
        assert!(log.contains(&expected), "{name}: {log}");
    }
    assert!(
        log.contains("fragile: exit 0 after 0s, but cannot move it to done/"),
        "{log}"
    );
    assert!(s.server.running().is_empty());
}
