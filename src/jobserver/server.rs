//! The server: the main loop that starts the due jobs and ends the jobs
//! that stop (sections 6.1 to 6.4 of the plan).
//!
//! Phase 2 has the steps 1 (reap), 4 (scan), 5 (start) and 7 (log) of the
//! main loop. The server does not recover the jobs of an earlier server
//! yet: it only logs each job file that it finds in `running/` at its
//! start.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, Local};

use super::config::ServerConfig;
use super::launch::{JobProcess, LaunchSpec, Launcher};
use super::root::{Folder, Kind, Root, write_atomic};
use super::schedule::{At, Schedule};
use super::status::JobStatus;
use super::view::{Entry, format_span, read_entry};
use crate::TIMESTAMP_FORMAT;

/// The name of the log of the server in the root.
pub const SERVER_LOG: &str = "jobserver.log";

/// The prefix of each line that the server appends to the log of a job.
pub const LOG_PREFIX: &str = "atama jobserver: ";

/// The longest sleep between two looks at the stop flag.
const STOP_CHECK: Duration = Duration::from_millis(50);

/// A job that the server started and that did not end yet.
struct RunningJob {
    /// The base name of its files in `running/`, which is its job ID.
    base: String,
    process: Box<dyn JobProcess>,
    status: JobStatus,
}

/// The job server of one root.
pub struct JobServer {
    root: Root,
    config: ServerConfig,
    launcher: Box<dyn Launcher>,
    clock: Box<dyn Fn() -> DateTime<FixedOffset>>,
    echo: bool,
    running: Vec<RunningJob>,
    /// The pending jobs that could not move to `running/`, so that the log
    /// names each one once.
    blocked: BTreeSet<String>,
}

impl JobServer {
    /// A server of `root` that starts its jobs with `launcher`.
    pub fn new(root: Root, config: ServerConfig, launcher: Box<dyn Launcher>) -> Self {
        JobServer {
            root,
            config,
            launcher,
            clock: Box::new(|| Local::now().fixed_offset()),
            echo: false,
            running: Vec::new(),
            blocked: BTreeSet::new(),
        }
    }

    /// Replaces the clock, for tests.
    pub fn clock(mut self, clock: impl Fn() -> DateTime<FixedOffset> + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// With `true`, the server also prints each line of its log to stdout.
    pub fn echo(mut self, echo: bool) -> Self {
        self.echo = echo;
        self
    }

    /// The IDs of the jobs that the server started and that did not end
    /// yet, in the order of their starts.
    pub fn running(&self) -> Vec<String> {
        self.running.iter().map(|job| job.base.clone()).collect()
    }

    /// Prepares the root and writes the first lines of the log. It logs
    /// each job file in `running/`, because this server does not recover
    /// the jobs of an earlier server yet.
    pub fn start_up(&mut self) -> io::Result<()> {
        self.root.create_dirs()?;
        self.log(&format!(
            "job server started, PID {}, root {}, {}",
            std::process::id(),
            self.root.path().display(),
            self.config.summary()
        ));
        for files in self.root.scan(Folder::Running)? {
            if files.has(Kind::Job) {
                self.log(&format!(
                    "{}: left in running/, because the server does not recover the jobs \
                     of an earlier server yet",
                    files.base
                ));
            }
        }
        Ok(())
    }

    /// Runs ticks every `poll` until `stop` is true. The server finishes
    /// its tick, and leaves the jobs that run.
    pub fn run(&mut self, stop: &AtomicBool) {
        loop {
            self.tick();
            let deadline = Instant::now() + self.config.poll;
            while !stop.load(Ordering::SeqCst) {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                thread::sleep(left.min(STOP_CHECK));
            }
            if stop.load(Ordering::SeqCst) {
                break;
            }
        }
        let message = match self.running.is_empty() {
            true => "job server stopped".to_string(),
            false => format!(
                "job server stopped, these jobs still run: {}",
                self.running().join(", ")
            ),
        };
        self.log(&message);
    }

    /// One tick: end the jobs that stopped, then start the due jobs while
    /// fewer than `max_jobs_running` jobs run.
    pub fn tick(&mut self) {
        self.reap();
        self.start_due();
    }

    /// Ends each job whose process stopped.
    fn reap(&mut self) {
        let mut index = 0;
        while index < self.running.len() {
            match self.running[index].process.try_wait() {
                Ok(Some(code)) => {
                    let job = self.running.remove(index);
                    self.end(job, code);
                }
                Ok(None) => index += 1,
                Err(error) => {
                    let base = self.running[index].base.clone();
                    self.log(&format!(
                        "{base}: cannot ask whether the job ended: {error}"
                    ));
                    index += 1;
                }
            }
        }
    }

    /// The pending jobs that can start, in the order of their trigger
    /// times. A job with a problem never starts.
    fn queue(&self) -> io::Result<Vec<Entry>> {
        let mut entries: Vec<Entry> = self
            .root
            .scan(Folder::Pending)?
            .iter()
            .filter(|files| files.has(Kind::Job))
            .map(|files| read_entry(&self.root, files))
            .filter(|entry| entry.problem.is_none() && entry.trigger.is_some())
            .collect();
        entries.sort_by(|a, b| (a.trigger, &a.id).cmp(&(b.trigger, &b.id)));
        Ok(entries)
    }

    /// Starts the due jobs while fewer than `max_jobs_running` jobs run.
    fn start_due(&mut self) {
        if self.running.len() >= self.config.max_jobs_running {
            return;
        }
        let queue = match self.queue() {
            Ok(queue) => queue,
            Err(error) => {
                self.log(&format!("cannot read pending/: {error}"));
                return;
            }
        };
        let now = (self.clock)();
        for entry in queue {
            if self.running.len() >= self.config.max_jobs_running
                || entry.trigger.is_some_and(|trigger| trigger > now)
            {
                break;
            }
            self.start(entry);
        }
    }

    /// Starts one pending job (section 6.2 of the plan).
    fn start(&mut self, entry: Entry) {
        let base = entry.base.clone();
        if let Err(error) = self
            .root
            .move_job(Folder::Pending, &base, Folder::Running, &base)
        {
            if self.blocked.insert(base.clone()) {
                self.log(&format!("{base}: cannot move the job to running/: {error}"));
            }
            return;
        }
        self.blocked.remove(&base);
        let now = (self.clock)();
        let running = self.root.dir(Folder::Running);
        let mut status = entry.status.unwrap_or_else(|| JobStatus::new(&base));
        status.id = base.clone();
        status.trigger_at = entry.trigger;
        status.started_at = Some(now);
        status.ended_at = None;
        status.exit_code = None;
        status.pid = None;
        status.starts += 1;
        status.state_dir = Some(format!("runs/{base}"));

        // The scan read the schedule file, and `queue` keeps only the jobs
        // whose schedule file reads.
        let schedule = entry
            .schedule
            .clone()
            .unwrap_or_else(|| Schedule::new(At::Now));
        status.workdir = schedule
            .workdir
            .as_ref()
            .map(|path| path.display().to_string());
        let spec = LaunchSpec {
            id: base.clone(),
            job_path: running.join(Kind::Job.file_name(&base)),
            workdir: schedule.workdir,
            args: schedule.args,
            log_path: running.join(Kind::Log.file_name(&base)),
            state_dir: self.root.runs_dir().join(&base),
        };
        match self.launcher.launch(&spec) {
            Ok(process) => {
                let pid = process.pid();
                status.pid = Some(pid);
                let pid_path = running.join(Kind::Pid.file_name(&base));
                let written = write_atomic(&pid_path, format!("{pid}\n").as_bytes());
                self.report(&base, &pid_path, written);
                self.write_status(&base, &status);
                self.log(&format!("{base}: started, PID {pid}"));
                self.running.push(RunningJob {
                    base,
                    process,
                    status,
                });
            }
            Err(error) => {
                status.ended_at = Some(now);
                self.finish(
                    &base,
                    status,
                    Folder::Failed,
                    &format!("cannot start: {error}"),
                );
            }
        }
    }

    /// Ends a job whose process stopped with `code` (section 6.3 of the
    /// plan).
    fn end(&mut self, job: RunningJob, code: i32) {
        let RunningJob {
            base, mut status, ..
        } = job;
        let now = (self.clock)();
        status.exit_code = Some(code);
        status.ended_at = Some(now);
        if let Some(pid) = status.pid {
            for id in self.run_ids(&base, pid) {
                if !status.run_ids.contains(&id) {
                    status.run_ids.push(id);
                }
            }
        }
        let took = status.started_at.map_or("-".to_string(), |started| {
            format_span((now - started).num_seconds())
        });
        let folder = match code {
            0 => Folder::Done,
            _ => Folder::Failed,
        };
        self.finish(&base, status, folder, &format!("exit {code} after {took}"));
    }

    /// The run IDs in `runs/<base>/` of the process `pid`. A run ID is
    /// `<yyyymmdd>-<hhmmss>-<pid>`, with `-<n>` if the name existed.
    fn run_ids(&self, base: &str, pid: u32) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.root.runs_dir().join(base)) else {
            return Vec::new();
        };
        let pid = pid.to_string();
        let mut ids: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.split('-').nth(2) == Some(pid.as_str()))
            .collect();
        ids.sort();
        ids
    }

    /// Writes the status file of an ended job, appends `line` to its log,
    /// deletes its `.pid` file, and moves the job from `running/` to
    /// `folder`, with the end date in its name.
    fn finish(&mut self, base: &str, status: JobStatus, folder: Folder, line: &str) {
        let running = self.root.dir(Folder::Running);
        self.write_status(base, &status);
        let log_path = running.join(Kind::Log.file_name(base));
        let appended = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .and_then(|mut log| writeln!(log, "{LOG_PREFIX}{line}"));
        self.report(base, &log_path, appended);
        let pid_path = running.join(Kind::Pid.file_name(base));
        let deleted = fs::remove_file(&pid_path).or_else(|error| match error.kind() {
            ErrorKind::NotFound => Ok(()),
            _ => Err(error),
        });
        self.report(base, &pid_path, deleted);
        let ended = status.ended_at.unwrap_or_else(|| (self.clock)());
        let date = ended.with_timezone(&Local).date_naive();
        let new_base = self.root.free_ended_base(folder, date, base);
        match self.root.move_job(Folder::Running, base, folder, &new_base) {
            Ok(()) => self.log(&format!(
                "{base}: {line}, moved to {}/{}",
                folder.name(),
                Kind::Job.file_name(&new_base)
            )),
            Err(error) => self.log(&format!(
                "{base}: {line}, but cannot move it to {}/: {error}",
                folder.name()
            )),
        }
    }

    /// Writes the status file of the job `base` in `running/`.
    fn write_status(&self, base: &str, status: &JobStatus) {
        let path = self
            .root
            .dir(Folder::Running)
            .join(Kind::Status.file_name(base));
        let written = status.write(&path);
        self.report(base, &path, written);
    }

    /// Logs the error of `result`, a change of the file `path` of the job
    /// `base`. The job goes on.
    fn report(&self, base: &str, path: &Path, result: io::Result<()>) {
        if let Err(error) = result {
            self.log(&format!(
                "{base}: cannot change {}: {error}",
                path.display()
            ));
        }
    }

    /// Appends one line with the time to `jobserver.log`, and prints it
    /// with [`JobServer::echo`].
    fn log(&self, message: &str) {
        let time = (self.clock)().with_timezone(&Local);
        let line = format!("{} {message}\n", time.format(TIMESTAMP_FORMAT));
        if self.echo {
            print!("{line}");
            let _ = io::stdout().flush();
        }
        let path: PathBuf = self.root.path().join(SERVER_LOG);
        let written = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        if let Err(error) = written {
            eprintln!("warning: cannot write {}: {error}", path.display());
        }
    }
}

/// The flag that the signal handler of the server sets.
static STOP: AtomicBool = AtomicBool::new(false);

/// Handles `SIGINT`, `SIGTERM` and `SIGHUP`: the handler only sets the
/// flag that it returns. The server then finishes its tick and stops, and
/// the jobs run on (section 6.4 of the plan).
pub fn install_stop_handler() -> &'static AtomicBool {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic, which is safe in a
        // signal handler.
        unsafe { libc::signal(signal, on_signal as *const () as libc::sighandler_t) };
    }
    &STOP
}

extern "C" fn on_signal(_signal: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}
