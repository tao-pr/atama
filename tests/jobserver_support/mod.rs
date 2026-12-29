//! Helpers of the tests of the server: a fake launcher, a fake process
//! table, a fake signaler, a fake clock and a test root. The tests of the
//! server and of `cancel` use them.
#![allow(dead_code)]

use std::cell::Cell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atama::jobserver::launch::{JobProcess, LaunchSpec, Launcher};
use atama::jobserver::recover::{Processes, Signaler};
use atama::jobserver::server::JobServer;
use atama::jobserver::{Folder, JobStatus, Root, ServerConfig};
use chrono::{DateTime, FixedOffset, Local};

/// A fake process table: the processes that exist, with their command
/// lines. It is empty at first, so no PID of a test is alive.
#[derive(Clone, Default)]
pub struct FakeProcesses {
    pub table: Arc<Mutex<HashMap<u32, String>>>,
}

impl FakeProcesses {
    /// Adds the process `pid` with the command line `command`.
    pub fn add(&self, pid: u32, command: &str) {
        self.table.lock().unwrap().insert(pid, command.to_string());
    }

    /// Removes the process `pid`, as at its end.
    pub fn end(&self, pid: u32) {
        self.table.lock().unwrap().remove(&pid);
    }
}

impl Processes for FakeProcesses {
    fn alive(&self, pid: u32) -> bool {
        self.table.lock().unwrap().contains_key(&pid)
    }

    fn command(&self, pid: u32) -> Option<String> {
        self.table.lock().unwrap().get(&pid).cloned()
    }
}

/// A fake signaler: it records the process groups that got `SIGTERM`, and
/// sends no signal. With `ends`, the process leaves that process table, as
/// a job that stops at once. With `fail`, each signal fails.
#[derive(Clone, Default)]
pub struct FakeSignaler {
    pub sent: Arc<Mutex<Vec<u32>>>,
    /// The process groups that got `SIGKILL`.
    pub killed: Arc<Mutex<Vec<u32>>>,
    pub ends: Arc<Mutex<Option<FakeProcesses>>>,
    pub fail: Arc<Mutex<Option<String>>>,
}

impl FakeSignaler {
    pub fn sent(&self) -> Vec<u32> {
        self.sent.lock().unwrap().clone()
    }

    pub fn killed(&self) -> Vec<u32> {
        self.killed.lock().unwrap().clone()
    }

    /// Ends the process in `processes` at its signal.
    pub fn ends(&self, processes: &FakeProcesses) {
        *self.ends.lock().unwrap() = Some(processes.clone());
    }

    /// Makes each signal fail with `error`.
    pub fn fail(&self, error: &str) {
        *self.fail.lock().unwrap() = Some(error.to_string());
    }
}

impl Signaler for FakeSignaler {
    fn terminate_group(&self, pid: u32) -> io::Result<()> {
        self.sent.lock().unwrap().push(pid);
        if let Some(error) = self.fail.lock().unwrap().as_ref() {
            return Err(io::Error::other(error.clone()));
        }
        if let Some(processes) = self.ends.lock().unwrap().as_ref() {
            processes.end(pid);
        }
        Ok(())
    }

    fn kill_group(&self, pid: u32) -> io::Result<()> {
        self.killed.lock().unwrap().push(pid);
        Ok(())
    }
}

/// The jobs that a [`FakeLauncher`] started, and the exit codes of the
/// jobs that ended, by ID.
#[derive(Clone, Default)]
pub struct Jobs {
    pub started: Arc<Mutex<Vec<LaunchSpec>>>,
    pub exits: Arc<Mutex<HashMap<String, Result<i32, String>>>>,
}

impl Jobs {
    pub fn started(&self) -> Vec<String> {
        let started = self.started.lock().unwrap();
        started.iter().map(|spec| spec.id.clone()).collect()
    }

    pub fn exit(&self, id: &str, code: i32) {
        self.exits.lock().unwrap().insert(id.to_string(), Ok(code));
    }

    pub fn break_wait(&self, id: &str) {
        let error = "no such process".to_string();
        self.exits
            .lock()
            .unwrap()
            .insert(id.to_string(), Err(error));
    }
}

/// A launcher that starts no process. Each job gets the PID 1000 and the
/// number of its start. With `fail`, each start fails with that error.
pub struct FakeLauncher {
    pub jobs: Jobs,
    pub fail: Option<String>,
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

pub struct FakeProcess {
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

pub fn time(text: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

/// The date of `time` in the names of the ended folders.
pub fn date(time: DateTime<FixedOffset>) -> String {
    time.with_timezone(&Local).format("%Y%m%d").to_string()
}

/// A test root, its server with a fake launcher, the jobs, and the clock.
pub struct Setup {
    pub root: Root,
    pub server: JobServer,
    pub jobs: Jobs,
    pub clock: Rc<Cell<DateTime<FixedOffset>>>,
    pub processes: FakeProcesses,
    pub signaler: FakeSignaler,
}

pub fn setup(name: &str, max_jobs_running: usize, fail: Option<&str>) -> Setup {
    let config = ServerConfig {
        poll: Duration::from_millis(10),
        max_jobs_running,
        ..ServerConfig::default()
    };
    setup_with(name, config, fail)
}

/// [`setup`] with the settings `config`.
pub fn setup_with(name: &str, config: ServerConfig, fail: Option<&str>) -> Setup {
    let dir = std::env::temp_dir().join(format!("atama-jobserver-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = Root::new(&dir);
    root.create_dirs().unwrap();
    let jobs = Jobs::default();
    let clock = Rc::new(Cell::new(time("2026-12-13T12:00:00+01:00")));
    let launcher = FakeLauncher {
        jobs: jobs.clone(),
        fail: fail.map(str::to_string),
    };
    let now = clock.clone();
    let processes = FakeProcesses::default();
    // No test sends a real signal: a fake PID can be a real process.
    let signaler = FakeSignaler::default();
    // The sleep of a shutdown only moves the fake clock.
    let slept = clock.clone();
    let server = JobServer::new(Root::new(&dir), config, Box::new(launcher))
        .clock(move || now.get())
        .processes(processes.clone())
        .signaler(signaler.clone())
        .sleep(move |time| slept.set(slept.get() + chrono::Duration::from_std(time).unwrap()));
    Setup {
        root,
        server,
        jobs,
        clock,
        processes,
        signaler,
    }
}

impl Setup {
    /// Puts a job with the title of `id` into `pending/`.
    pub fn pending(&self, id: &str, at: &str) {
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

    pub fn file(&self, folder: Folder, name: &str) -> String {
        fs::read_to_string(self.root.dir(folder).join(name)).unwrap()
    }

    pub fn exists(&self, folder: Folder, name: &str) -> bool {
        self.root.dir(folder).join(name).exists()
    }

    pub fn status(&self, folder: Folder, base: &str) -> JobStatus {
        JobStatus::read(&self.root.dir(folder).join(format!("{base}.status.json"))).unwrap()
    }

    pub fn server_log(&self) -> String {
        fs::read_to_string(self.root.path().join("jobserver.log")).unwrap_or_default()
    }

    pub fn advance(&self, seconds: i64) {
        self.clock
            .set(self.clock.get() + chrono::Duration::seconds(seconds));
    }
}
