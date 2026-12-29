//! The server: the main loop that starts the due jobs and ends the jobs
//! that stop (sections 6.1 to 6.4 of the plan), and the recovery of the
//! jobs in `running/` (section 7).
//!
//! The main loop has the steps 1 (reap), 2 (check `running/`), 3 (cancel, and
//! then the time limits, [`JobServer::stop_timed_out`]), 4 (scan), 5 (start), 6 (cleanup) and 7 (log).
//!
//! A job ends in [`JobServer::end`], for a child of the server, or in
//! [`JobServer::end_adopted`], for a job of an earlier server.
//! [`ended_job_states`] gives its ended state: done, failed or cancelled.
//! A job that failed then goes through [`JobServer::fail`], which applies
//! `on_failed_job` (section 6.5 of the plan): `failed/`, a retry or a
//! requeue. A cancelled job, and a job that used its `max_time:`, never get a
//! second attempt.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, Local};

use super::cancel::move_cancelled;
use super::clean::{CLEAN_INTERVAL, clean};
use super::config::{OnFailedJob, ServerConfig};
use super::launch::{JobProcess, LaunchSpec, Launcher};
use super::recover::{self, Found, Processes, RunInfo, Signaler, SystemProcesses, SystemSignaler};
use super::root::{Folder, Kind, Root, write_atomic};
use super::schedule::{At, Schedule};
use super::status::JobStatus;
use super::view::{Entry, format_span, read_entry};
use crate::TIMESTAMP_FORMAT;
use crate::agent_loop_openai_compat::agent_options::format_duration;

/// The name of the log of the server in the root.
pub const SERVER_LOG: &str = "jobserver.log";

/// The prefix of each line that the server appends to the log of a job.
pub const LOG_PREFIX: &str = "atama jobserver: ";

/// The longest sleep between two looks at the stop flag.
const STOP_CHECK: Duration = Duration::from_millis(50);

/// The longest time that the server waits for its cancelled jobs to end
/// after a signal, before it stops (section 6.4 of the plan).
pub const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);

/// The time that a job gets to stop after the `SIGTERM` of its time limit,
/// before the server sends `SIGKILL`. `atama run` needs a few seconds (see
/// [`crate::signals`]).
pub const KILL_WAIT: Duration = Duration::from_secs(30);

/// The ended state of a job, as the folder of that state: cancelled if
/// `cancelled`, else done if `succeeded`, else failed (section 6.3 of the
/// plan). A cancel wins over the result of the job.
pub fn ended_job_states(succeeded: bool, cancelled: bool) -> Folder {
    match (cancelled, succeeded) {
        (true, _) => Folder::Cancelled,
        (false, true) => Folder::Done,
        (false, false) => Folder::Failed,
    }
}

/// A job that the server started or adopted, and that did not end yet.
struct RunningJob {
    /// The base name of its files in `running/`, which is its job ID.
    base: String,
    handle: Handle,
    status: JobStatus,
    /// Whether the server sent `SIGTERM` to the job for its `.cancel`
    /// file. The server sends it once.
    signaled: bool,
    /// `max_time:` of the schedule file at the start or the adoption.
    max_time: Option<Duration>,
    /// The time of the `SIGTERM` for the time limit, if the server sent it.
    timed_out_at: Option<DateTime<FixedOffset>>,
    /// Whether the server sent `SIGKILL` after [`KILL_WAIT`].
    killed: bool,
}

/// The process of a running job.
enum Handle {
    /// A child of the server: the server reads its exit code.
    Child(Box<dyn JobProcess>),
    /// A process of an earlier server, with its PID. It is not a child of
    /// the server, so the server reads the end from its `state.json`.
    Adopted(u32),
}

impl Handle {
    fn pid(&self) -> u32 {
        match self {
            Handle::Child(process) => process.pid(),
            Handle::Adopted(pid) => *pid,
        }
    }
}

/// The job server of one root.
pub struct JobServer {
    root: Root,
    config: ServerConfig,
    launcher: Box<dyn Launcher>,
    clock: Box<dyn Fn() -> DateTime<FixedOffset>>,
    echo: bool,
    processes: Box<dyn Processes>,
    signaler: Box<dyn Signaler>,
    /// The sleep between two looks at the jobs in `shut_down`.
    sleep: Box<dyn FnMut(Duration)>,
    running: Vec<RunningJob>,
    /// The pending jobs that could not move to `running/`, so that the log
    /// names each one once.
    blocked: BTreeSet<String>,
    /// The errors of step 2 that the log named, so that it names each one
    /// once, although the step tries again at each tick.
    stuck: BTreeSet<String>,
    /// The time of the last cleanup, or `None` before the first one.
    last_clean: Option<DateTime<FixedOffset>>,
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
            processes: Box::new(SystemProcesses),
            signaler: Box::new(SystemSignaler),
            sleep: Box::new(thread::sleep),
            running: Vec::new(),
            blocked: BTreeSet::new(),
            stuck: BTreeSet::new(),
            last_clean: None,
        }
    }

    /// Replaces the process table, for tests.
    pub fn processes(mut self, processes: impl Processes + 'static) -> Self {
        self.processes = Box::new(processes);
        self
    }

    /// Replaces the signals, for tests.
    pub fn signaler(mut self, signaler: impl Signaler + 'static) -> Self {
        self.signaler = Box::new(signaler);
        self
    }

    /// Replaces the sleep of `shut_down`, for tests.
    pub fn sleep(mut self, sleep: impl FnMut(Duration) + 'static) -> Self {
        self.sleep = Box::new(sleep);
        self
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

    /// Prepares the root, writes the first line of the log, and recovers
    /// the jobs in `running/` (section 7 of the plan).
    pub fn start_up(&mut self) -> io::Result<()> {
        self.root.create_dirs()?;
        self.log(&format!(
            "job server started, PID {}, root {}, {}",
            std::process::id(),
            self.root.path().display(),
            self.config.summary()
        ));
        self.check_running();
        Ok(())
    }

    /// Runs ticks every `poll` until `stop` is true. The server finishes
    /// its tick, and then cancels the jobs that run (`shut_down`). `force`
    /// ends the wait for these jobs at once.
    pub fn run(&mut self, stop: &AtomicBool, force: &AtomicBool) {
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
        self.shut_down(force);
        let message = match self.running.is_empty() {
            true => "job server stopped".to_string(),
            false => format!(
                "job server stopped, these jobs still run: {}",
                self.running().join(", ")
            ),
        };
        self.log(&message);
    }

    /// Cancels each running job, and waits until all of them are in
    /// `cancelled/`, for at most [`SHUTDOWN_WAIT`] or until `force` is true
    /// (section 6.4 of the plan). The pending jobs do not change. The
    /// `.cancel` file of a job that does not end in time stays, so the next
    /// server finishes its cancel.
    fn shut_down(&mut self, force: &AtomicBool) {
        // A job that ended by itself before the signal keeps its result.
        self.reap();
        if self.running.is_empty() {
            return;
        }
        let ids = self.running();
        self.log(&format!(
            "job server stopping, cancels the running jobs: {}",
            ids.join(", ")
        ));
        for base in &ids {
            let path = self
                .root
                .dir(Folder::Running)
                .join(Kind::Cancel.file_name(base));
            let written = write_atomic(&path, b"");
            self.report(base, &path, written);
        }
        self.signal_cancelled();
        let wait = chrono::Duration::from_std(SHUTDOWN_WAIT).expect("30 seconds fit");
        let deadline = (self.clock)() + wait;
        loop {
            self.reap();
            if self.running.is_empty() || force.load(Ordering::SeqCst) || (self.clock)() >= deadline
            {
                return;
            }
            (self.sleep)(STOP_CHECK);
        }
    }

    /// One tick: end the jobs that stopped, check `running/`, cancel the
    /// jobs with a `.cancel` file, stop the jobs over their time limit, start the due jobs while fewer than
    /// `max_jobs_running` jobs run, and clean up once every
    /// [`CLEAN_INTERVAL`].
    pub fn tick(&mut self) {
        self.reap();
        self.check_running();
        self.cancel_requested();
        self.stop_timed_out();
        self.start_due();
        self.clean_if_due();
    }

    /// Step 3 of the main loop (section 8.7 of the plan): moves each
    /// pending job with a `.cancel` file to `cancelled/`, and sends
    /// `SIGTERM` once to each running job with a `.cancel` file. A running
    /// job goes to `cancelled/` when it ends.
    fn cancel_requested(&mut self) {
        // `start_due` reports a `pending/` that does not read.
        if let Ok(jobs) = self.root.scan(Folder::Pending) {
            for files in jobs {
                // A job file that you moved back to `pending/` while its
                // process runs waits until the process ends.
                if files.has(Kind::Job) && files.has(Kind::Cancel) && !self.is_running(&files.base)
                {
                    self.cancel_pending(&files.base);
                }
            }
        }
        self.signal_cancelled();
    }

    /// Sends `SIGTERM` once to each running job with a `.cancel` file.
    fn signal_cancelled(&mut self) {
        let running = self.root.dir(Folder::Running);
        for index in 0..self.running.len() {
            let job = &self.running[index];
            if job.signaled || !running.join(Kind::Cancel.file_name(&job.base)).exists() {
                continue;
            }
            let (base, pid) = (job.base.clone(), job.handle.pid());
            let sent = self.signaler.terminate_group(pid);
            let now = (self.clock)();
            let job = &mut self.running[index];
            job.signaled = true;
            job.status.cancelled_at.get_or_insert(now);
            job.status.was.get_or_insert_with(|| "running".to_string());
            let status = job.status.clone();
            self.write_status(&base, &status);
            match sent {
                Ok(()) => {
                    let line = format!("cancel, SIGTERM to the process group {pid}");
                    self.append_log(&base, &running, &line);
                    self.log(&format!("{base}: {line}"));
                }
                Err(error) => self.log(&format!(
                    "{base}: cancel, cannot send SIGTERM to the process group {pid}: {error}"
                )),
            }
        }
    }

    /// Sends `SIGTERM` once to each running job that used its `max_time:`,
    /// and `SIGKILL` once if the job still runs after [`KILL_WAIT`]. The job
    /// goes to `failed/` when it ends. A job with a cancel gets only the
    /// signal of the cancel, unless its time ended before the cancel.
    fn stop_timed_out(&mut self) {
        let now = (self.clock)();
        let kill_wait = chrono::Duration::from_std(KILL_WAIT).expect("30 seconds fit");
        let running = self.root.dir(Folder::Running);
        for index in 0..self.running.len() {
            let job = &mut self.running[index];
            let (base, pid) = (job.base.clone(), job.handle.pid());
            let (signal, sent) = match job.timed_out_at {
                None if !job.signaled && job.status.used_time(job.max_time, now) => {
                    job.timed_out_at = Some(now);
                    job.status.timed_out = true;
                    let status = job.status.clone();
                    self.write_status(&base, &status);
                    ("SIGTERM", self.signaler.terminate_group(pid))
                }
                Some(since) if !job.killed && now - since >= kill_wait => {
                    job.killed = true;
                    ("SIGKILL", self.signaler.kill_group(pid))
                }
                _ => continue,
            };
            let max = self.running[index].max_time.unwrap_or_default();
            let limit = format!("time limit of {}", format_duration(max));
            match sent {
                Ok(()) => {
                    let line = format!("{limit}, {signal} to the process group {pid}");
                    self.append_log(&base, &running, &line);
                    self.log(&format!("{base}: {line}"));
                }
                Err(error) => self.log(&format!(
                    "{base}: {limit}, cannot send {signal} to the process group {pid}: {error}"
                )),
            }
        }
    }

    /// Moves the pending job `base` to `cancelled/`, with `was: pending`.
    fn cancel_pending(&mut self, base: &str) {
        let path = self
            .root
            .dir(Folder::Pending)
            .join(Kind::Status.file_name(base));
        let status = match path.exists() {
            false => JobStatus::new(base),
            true => JobStatus::read(&path).unwrap_or_else(|error| {
                self.log(&format!(
                    "{base}: {error}, so the cancel writes a new status file"
                ));
                JobStatus::new(base)
            }),
        };
        let now = (self.clock)();
        let key = format!("{base}.cancel");
        match move_cancelled(
            &self.root,
            Folder::Pending,
            base,
            status,
            now,
            "pending",
            "cancelled",
        ) {
            Ok(new_base) => {
                self.stuck.remove(&key);
                self.log(&format!(
                    "{base}: cancelled while pending, moved to {}/{}",
                    Folder::Cancelled.name(),
                    Kind::Job.file_name(&new_base)
                ));
            }
            Err(error) => self.log_once(&key, &format!("{base}: cannot cancel: {error}")),
        }
    }

    /// Whether the job `base` in `running/` is cancelled: it has a
    /// `.cancel` file, or its status has `cancelled_at`.
    fn is_cancelled(&self, base: &str, status: &JobStatus) -> bool {
        status.cancelled_at.is_some()
            || self
                .root
                .dir(Folder::Running)
                .join(Kind::Cancel.file_name(base))
                .exists()
    }

    /// Step 6 of the main loop: deletes the old jobs of `done/` and
    /// `cancelled/` at the first tick, and then once every
    /// [`CLEAN_INTERVAL`] (section 3.6 of the plan).
    fn clean_if_due(&mut self) {
        let now = (self.clock)();
        let interval = chrono::Duration::from_std(CLEAN_INTERVAL).expect("one hour fits");
        if self.last_clean.is_some_and(|last| now - last < interval) {
            return;
        }
        self.last_clean = Some(now);
        for line in clean(&self.root, &self.config, now) {
            self.log(&line);
        }
    }

    /// Ends each job whose process stopped. It first finds all of them,
    /// and then ends them, so that a job that a retry starts again is not
    /// asked in the same tick.
    fn reap(&mut self) {
        let mut ended_jobs = Vec::new();
        let mut index = 0;
        while index < self.running.len() {
            let job = &mut self.running[index];
            let ended = match &mut job.handle {
                Handle::Child(process) => process.try_wait(),
                Handle::Adopted(pid) => Ok((!self.processes.alive(*pid)).then_some(0)),
            };
            match ended {
                Ok(Some(code)) => ended_jobs.push((self.running.remove(index), code)),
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
        for (job, code) in ended_jobs {
            match job.handle {
                Handle::Child(_) => self.end(job, code),
                Handle::Adopted(pid) => self.end_adopted(job, pid),
            }
        }
    }

    /// Step 2 of the main loop: moves each file of a job to the folder of
    /// its job file, and recovers each job file in `running/` that the
    /// server does not know (section 3.7 of the plan).
    fn check_running(&mut self) {
        self.follow(Folder::Pending, Folder::Running);
        self.follow(Folder::Running, Folder::Pending);
        let jobs = match self.root.scan(Folder::Running) {
            Ok(jobs) => jobs,
            Err(error) => {
                self.log_once("running/", &format!("cannot read running/: {error}"));
                return;
            }
        };
        self.stuck.remove("running/");
        for files in jobs {
            if files.has(Kind::Job) && !self.is_running(&files.base) {
                self.recover(&files.base);
            }
        }
    }

    /// Moves each file in `from` whose job file is in `to` to `to`. A file
    /// that `to` already has stays, and the log names it once.
    fn follow(&mut self, to: Folder, from: Folder) {
        let Ok(jobs) = self.root.scan(to) else {
            // `check_running` reports a folder that does not read.
            return;
        };
        for files in jobs.iter().filter(|files| files.has(Kind::Job)) {
            let base = &files.base;
            // With a job file in both folders, the files have no one
            // folder to follow.
            if self.root.dir(from).join(Kind::Job.file_name(base)).exists() {
                continue;
            }
            for kind in Kind::MOVE_ORDER {
                let name = kind.file_name(base);
                let source = self.root.dir(from).join(&name);
                if kind == Kind::Job || !source.exists() {
                    continue;
                }
                let target = self.root.dir(to).join(&name);
                let key = format!("{}/{name}", from.name());
                if target.exists() {
                    self.log_once(
                        &key,
                        &format!("{base}: {key} stays, because {}/{name} exists", to.name()),
                    );
                    continue;
                }
                match fs::rename(&source, &target) {
                    Ok(()) => self.log(&format!(
                        "{base}: moved {key} to {}/, the folder of its job file",
                        to.name()
                    )),
                    Err(error) => {
                        self.log_once(&key, &format!("{base}: cannot move {key}: {error}"))
                    }
                }
            }
        }
    }

    /// Whether the job `base` is a job that the server started or adopted.
    fn is_running(&self, base: &str) -> bool {
        self.running.iter().any(|job| job.base == base)
    }

    /// Recovers the job file `running/<base>.md` that the server does not
    /// know (section 7 of the plan).
    fn recover(&mut self, base: &str) {
        let running = self.root.dir(Folder::Running);
        let status_path = running.join(Kind::Status.file_name(base));
        let mut status = match status_path.exists() {
            false => JobStatus::new(base),
            true => match JobStatus::read(&status_path) {
                Ok(status) => status,
                // The server does not know whether the job ended, so it
                // leaves the job, and does not start it twice.
                Err(error) => {
                    self.log_once(
                        &format!("{base}.status"),
                        &format!("{base}: {error}, so the job stays in running/"),
                    );
                    return;
                }
            },
        };
        self.stuck.remove(&format!("{base}.status"));
        status.id = base.to_string();

        // 1. Finish a requeue that stopped halfway (section 6.5 of the
        // plan): the server wrote the status file, but did not move the
        // job to `pending/`.
        if status.is_requeued() {
            let line = "requeued, the server stopped before the move to pending/";
            if let Err(error) = self.move_requeued(base, line) {
                self.log_once(
                    base,
                    &format!("{base}: cannot move the requeued job to pending/: {error}"),
                );
            }
            return;
        }
        // 1. Finish a move to an ended folder.
        if let Some(ended) = status.ended_at {
            let cancelled = self.is_cancelled(base, &status);
            let folder = ended_job_states(status.exit_code == Some(0), cancelled);
            if cancelled {
                mark_cancelled(&mut status, ended);
                self.write_status(base, &status);
            }
            self.move_ended(
                base,
                folder,
                ended,
                "the job ended before the server stopped",
            );
            return;
        }

        // 2. A cancelled job is never restarted. A process that still runs
        // is adopted, and `cancel_requested` sends it `SIGTERM`.
        // 3 to 5. Find the PID, and adopt the process if it is the job.
        let pid_file = fs::read_to_string(running.join(Kind::Pid.file_name(base)))
            .ok()
            .and_then(|text| text.trim().parse().ok());
        let run = recover::newest_run(&self.root.runs_dir().join(base), status.started_at);
        let job_name = format!("{}/{}", Folder::Running.name(), Kind::Job.file_name(base));
        match recover::examine(pid_file, run, self.processes.as_ref(), &job_name) {
            Found::Adopt(pid) => self.adopt(base, status, pid, pid_file.is_none()),
            // 6. The job ended while no server ran.
            Found::Succeeded { pid, run } => {
                add_run(&mut status, &run);
                status.pid = pid.or(status.pid);
                status.ended_at = Some(run.ended_at.unwrap_or_else(|| (self.clock)()));
                let line = format!(
                    "the job succeeded while no server ran, {}",
                    recover::gone(pid)
                );
                let folder = ended_job_states(true, self.is_cancelled(base, &status));
                self.finish(base, status, folder, &line);
            }
            // 7 and 8. The job failed or was lost.
            Found::Lost { pid, run } => {
                if let Some(run) = &run {
                    add_run(&mut status, run);
                }
                if self.is_cancelled(base, &status) {
                    status.pid = pid.or(status.pid);
                    let ended = run.and_then(|run| run.ended_at);
                    status.ended_at = Some(ended.unwrap_or_else(|| (self.clock)()));
                    self.finish(base, status, Folder::Cancelled, &recover::gone(pid));
                    return;
                }
                self.restart(base, status, pid);
            }
        }
    }

    /// Adopts the running process `pid` of the job `base`.
    fn adopt(&mut self, base: &str, mut status: JobStatus, pid: u32, write_pid: bool) {
        status.pid = Some(pid);
        if write_pid {
            let path = self
                .root
                .dir(Folder::Running)
                .join(Kind::Pid.file_name(base));
            let written = write_atomic(&path, format!("{pid}\n").as_bytes());
            self.report(base, &path, written);
        }
        self.write_status(base, &status);
        self.log(&format!("{base}: adopted, PID {pid}"));
        let max_time = self.read_schedule(base).max_time;
        self.running.push(RunningJob {
            base: base.to_string(),
            handle: Handle::Adopted(pid),
            status,
            signaled: false,
            max_time,
            timed_out_at: None,
            killed: false,
        });
    }

    /// Starts a lost job again, if `ignore_failed_job` is false and the job
    /// has a restart and time left. Else, the job goes to `failed/`.
    fn restart(&mut self, base: &str, mut status: JobStatus, pid: Option<u32>) {
        let gone = recover::gone(pid);
        status.pid = pid.or(status.pid);
        let schedule = self.read_schedule(base);
        let now = (self.clock)();
        if status.timed_out || status.used_time(schedule.max_time, now) {
            status.timed_out = true;
            status.ended_at = Some(now);
            let line = format!("not restarted, {gone}, and the job used its time limit");
            self.finish(base, status, Folder::Failed, &line);
            return;
        }
        if self.config.ignore_failed_job {
            status.ended_at = Some(now);
            let line = format!("not restarted (--ignore-failed-jobs), {gone}");
            self.finish(base, status, Folder::Failed, &line);
            return;
        }
        let max = schedule.max_restarts;
        if status.starts > max {
            status.ended_at = Some(now);
            let line = format!("not restarted, {gone}, and the job used its {max} restarts");
            self.finish(base, status, Folder::Failed, &line);
            return;
        }
        let line = format!("restart {} of {max}, {gone}", status.starts.max(1));
        self.append_log(base, &self.root.dir(Folder::Running), &line);
        self.log(&format!("{base}: {line}"));
        self.launch(base, status, schedule, None);
    }

    /// The schedule file of the job `base` in `running/`. A job without a
    /// schedule file, or with one that does not read, gets the defaults,
    /// and the log names the error.
    fn read_schedule(&mut self, base: &str) -> Schedule {
        let path = self
            .root
            .dir(Folder::Running)
            .join(Kind::Schedule.file_name(base));
        let read = fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| Schedule::parse(&text));
        read.unwrap_or_else(|error| {
            self.log(&format!(
                "{base}: cannot read {}: {error}, so the job gets the defaults",
                path.display()
            ));
            Schedule::new(At::Now)
        })
    }

    /// The pending jobs that can start, in the order of their trigger
    /// times. A job with a problem never starts.
    fn queue(&self) -> io::Result<Vec<Entry>> {
        let mut entries: Vec<Entry> = self
            .root
            .scan(Folder::Pending)?
            .iter()
            // A job with a `.cancel` file never starts, also if its cancel
            // failed.
            .filter(|files| files.has(Kind::Job) && !files.has(Kind::Cancel))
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
            // A job file that you moved back to `pending/` while its
            // process runs waits until the process ends.
            if !self.is_running(&entry.base) {
                self.start(entry);
            }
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
        let mut status = entry.status.unwrap_or_else(|| JobStatus::new(&base));
        status.id = base.clone();
        match status.requeued_at.filter(|_| status.is_requeued()) {
            // The wait after a requeue does not count for `max_time:`.
            Some(requeued) => {
                let wait = ((self.clock)() - requeued).num_seconds();
                status.requeue_wait_s = u64::try_from(wait).unwrap_or(0);
            }
            // A job that ended before, and that you moved back to
            // `pending/`, gets its whole time again.
            None => {
                status.started_at = None;
                status.first_started_at = None;
                status.requeue_wait_s = 0;
            }
        }
        // The scan read the schedule file, and `queue` keeps only the jobs
        // whose schedule file reads.
        let schedule = entry
            .schedule
            .clone()
            .unwrap_or_else(|| Schedule::new(At::Now));
        // The trigger time of a requeued job is `requeued_at`, but its
        // status keeps the trigger time of its schedule file.
        let trigger = entry.trigger.filter(|_| status.requeued_at.is_none());
        self.launch(&base, status, schedule, trigger);
    }

    /// Starts the job `base`, whose files are in `running/` (section 6.2
    /// of the plan, from step 2). A restart keeps `trigger_at` with
    /// `trigger` `None`.
    fn launch(
        &mut self,
        base: &str,
        mut status: JobStatus,
        schedule: Schedule,
        trigger: Option<DateTime<FixedOffset>>,
    ) {
        let base = base.to_string();
        let now = (self.clock)();
        let running = self.root.dir(Folder::Running);
        if trigger.is_some() {
            status.trigger_at = trigger;
        }
        // A restart of a job from an older server has only `started_at`.
        status.first_started_at = status.first_started_at.or(status.started_at).or(Some(now));
        status.started_at = Some(now);
        status.timed_out = false;
        status.ended_at = None;
        status.exit_code = None;
        status.pid = None;
        status.starts += 1;
        status.state_dir = Some(format!("runs/{base}"));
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
                    handle: Handle::Child(process),
                    status,
                    signaled: false,
                    max_time: schedule.max_time,
                    timed_out_at: None,
                    killed: false,
                });
            }
            Err(error) => {
                status.ended_at = Some(now);
                let folder = ended_job_states(false, self.is_cancelled(&base, &status));
                self.finish(&base, status, folder, &format!("cannot start: {error}"));
            }
        }
    }

    /// Ends a job whose process stopped with `code` (section 6.3 of the
    /// plan).
    fn end(&mut self, job: RunningJob, code: i32) {
        let pid = job.handle.pid();
        let RunningJob {
            base, mut status, ..
        } = job;
        let now = (self.clock)();
        status.exit_code = Some(code);
        status.ended_at = Some(now);
        self.add_run_ids(&base, pid, &mut status);
        let line = format!("exit {code} after {}", took(&status, now));
        let cancelled = self.is_cancelled(&base, &status);
        match ended_job_states(code == 0, cancelled) {
            Folder::Failed => self.fail(&base, status, &line),
            folder => self.finish(&base, status, folder, &line),
        }
    }

    /// Ends an adopted job whose process `pid` stopped. The server is not
    /// its parent, so the status of the newest run decides: `succeeded`
    /// goes to `done/`, each other status to `failed/`. A cancelled job
    /// goes to `cancelled/`.
    fn end_adopted(&mut self, job: RunningJob, pid: u32) {
        let RunningJob {
            base, mut status, ..
        } = job;
        let now = (self.clock)();
        status.ended_at = Some(now);
        self.add_run_ids(&base, pid, &mut status);
        let run = recover::newest_run(&self.root.runs_dir().join(&base), status.started_at);
        let state = run.as_ref().map_or("missing", |run| run.status.as_str());
        let line = format!(
            "the adopted process {pid} ended after {}, state {state}",
            took(&status, now)
        );
        let cancelled = self.is_cancelled(&base, &status);
        match ended_job_states(state == recover::SUCCEEDED, cancelled) {
            Folder::Failed => self.fail(&base, status, &line),
            folder => self.finish(&base, status, folder, &line),
        }
    }

    /// Ends a job that failed, after [`JobServer::end`] or
    /// [`JobServer::end_adopted`] (section 6.5 of the plan). `line` names
    /// the end, as `exit 1 after 2m10s`.
    ///
    /// `on_failed_job` of the schedule file of the job overrides the value
    /// of the server. `fail` reads the file now, so a change of the file
    /// while the job ran counts. If the file does not read, the log names
    /// the error, and the value of the server applies.
    ///
    /// The job goes to `failed/`, unless `on_failed_job` is `retry` or
    /// `requeue`, the job is in its first attempt, and its job file is
    /// still in `running/`. Then it gets its second attempt: `attempt`
    /// becomes 2 and `starts` 0, so that `max_restarts` counts again. A job
    /// that used its `max_time:` gets no second attempt. A cancelled job
    /// never comes here, because `ended_job_states` sends it to
    /// `cancelled/`.
    fn fail(&mut self, base: &str, status: JobStatus, line: &str) {
        let running = self.root.dir(Folder::Running);
        if status.timed_out {
            self.finish(base, status, Folder::Failed, &format!("{line}, timed out"));
            return;
        }
        if status.attempt >= 2 || !running.join(Kind::Job.file_name(base)).exists() {
            self.finish(base, status, Folder::Failed, line);
            return;
        }
        let schedule = self.read_schedule(base);
        let policy = schedule.on_failed_job.unwrap_or(self.config.on_failed_job);
        if policy == OnFailedJob::Ignore {
            self.finish(base, status, Folder::Failed, line);
            return;
        }
        // The job failed by itself, but its time is used now.
        if status.used_time(schedule.max_time, (self.clock)()) {
            let line = format!("{line}, no second attempt, because the time limit is used");
            self.finish(base, status, Folder::Failed, &line);
            return;
        }
        let mut second = status.clone();
        second.attempt = 2;
        second.starts = 0;
        // `Ignore` went to `failed/` above, so the policy is `Retry` or
        // `Requeue`.
        if policy == OnFailedJob::Retry {
            // No status file before the start: `launch` writes it. A status
            // file with `ended_at` in `running/` is a job that ended, for
            // recovery.
            let line = format!("{line}, retry (attempt 2 of 2)");
            self.append_log(base, &running, &line);
            self.log(&format!("{base}: {line}"));
            self.delete_pid(base, Folder::Running);
            self.launch(base, second, schedule, None);
            return;
        }
        // `requeued_at` is `ended_at`, which `end` and `end_adopted` set, so
        // that recovery knows a requeue that stopped before the move.
        second.requeued_at = status.ended_at;
        self.write_status(base, &second);
        let line = format!("{line}, requeued (attempt 2 of 2)");
        if let Err(error) = self.move_requeued(base, &line) {
            let line = format!("{line}, but cannot move it to pending/: {error}");
            self.finish(base, status, Folder::Failed, &line);
        }
    }

    /// Deletes the `.pid` file of the requeued job `base`, moves the job
    /// from `running/` to `pending/`, and appends `line` to its log there.
    /// Recovery calls it too, for a requeue that stopped halfway.
    fn move_requeued(&mut self, base: &str, line: &str) -> io::Result<()> {
        self.delete_pid(base, Folder::Running);
        self.root
            .move_job(Folder::Running, base, Folder::Pending, base)?;
        self.stuck.remove(base);
        self.append_log(base, &self.root.dir(Folder::Pending), line);
        self.log(&format!("{base}: {line}, moved to pending/"));
        Ok(())
    }

    /// Adds the run IDs of the process `pid` of the job to its status.
    fn add_run_ids(&self, base: &str, pid: u32, status: &mut JobStatus) {
        for id in self.run_ids(base, pid) {
            if !status.run_ids.contains(&id) {
                status.run_ids.push(id);
            }
        }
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
    /// `folder`, with the end date in its name. If the job file is no
    /// longer in `running/`, the job stays where it is (section 3.7 of the
    /// plan). A job that goes to `cancelled/` gets `cancelled_at` and
    /// `was: running`, and `, cancelled` at the end of `line`. Only a job
    /// that goes to `failed/` keeps `timed_out`, because the result of a job
    /// that ended before the signal, and a cancel, win over the time limit.
    fn finish(&mut self, base: &str, mut status: JobStatus, folder: Folder, line: &str) {
        status.timed_out &= folder == Folder::Failed;
        let running = self.root.dir(Folder::Running);
        if !running.join(Kind::Job.file_name(base)).exists() {
            self.finish_elsewhere(base, &status, line);
            return;
        }
        let ended = status.ended_at.unwrap_or_else(|| (self.clock)());
        let line = match folder {
            Folder::Cancelled => {
                mark_cancelled(&mut status, ended);
                format!("{line}, cancelled")
            }
            _ => line.to_string(),
        };
        self.write_status(base, &status);
        self.append_log(base, &running, &line);
        self.move_ended(base, folder, ended, &line);
    }

    /// Ends a job whose job file you moved out of `running/` while it ran.
    /// The server writes the status file and the log next to the job file,
    /// if they are there, deletes the `.pid` file, and moves nothing.
    fn finish_elsewhere(&mut self, base: &str, status: &JobStatus, line: &str) {
        self.delete_pid(base, Folder::Running);
        let job_name = Kind::Job.file_name(base);
        let folder = Folder::ALL
            .into_iter()
            .find(|folder| self.root.dir(*folder).join(&job_name).exists());
        let Some(folder) = folder else {
            self.log(&format!(
                "{base}: {line}, but its job file is gone, so the server moves nothing"
            ));
            return;
        };
        let dir = self.root.dir(folder);
        let status_path = dir.join(Kind::Status.file_name(base));
        if status_path.exists() {
            let written = status.write(&status_path);
            self.report(base, &status_path, written);
        }
        if dir.join(Kind::Log.file_name(base)).exists() {
            self.append_log(base, &dir, line);
        }
        self.delete_pid(base, folder);
        // The job ended, so its cancel is over. In `pending/`, the
        // `.cancel` file follows the job file, and the next tick cancels
        // the pending job.
        if folder.is_ended() {
            self.delete(base, Folder::Running, Kind::Cancel);
        }
        self.log(&format!(
            "{base}: {line}, but its job file is in {}/, so the server moves nothing",
            folder.name()
        ));
    }

    /// Deletes the `.pid` file of the job `base` in `running/`, and moves
    /// the job to `folder`, with the date of `ended` in its name. If the
    /// move fails, the log names the error once, because recovery tries
    /// the move again at each tick.
    fn move_ended(&mut self, base: &str, folder: Folder, ended: DateTime<FixedOffset>, line: &str) {
        self.delete_pid(base, Folder::Running);
        let date = ended.with_timezone(&Local).date_naive();
        let new_base = self.root.free_ended_base(folder, date, base);
        match self.root.move_job(Folder::Running, base, folder, &new_base) {
            Ok(()) => {
                self.stuck.remove(base);
                // The `.cancel` file moved with the job, and its work is
                // done.
                self.delete(&new_base, folder, Kind::Cancel);
                self.log(&format!(
                    "{base}: {line}, moved to {}/{}",
                    folder.name(),
                    Kind::Job.file_name(&new_base)
                ));
            }
            Err(error) => self.log_once(
                base,
                &format!(
                    "{base}: {line}, but cannot move it to {}/: {error}",
                    folder.name()
                ),
            ),
        }
    }

    /// Appends `line`, after [`LOG_PREFIX`], to the log of the job `base`
    /// in `dir`.
    fn append_log(&self, base: &str, dir: &Path, line: &str) {
        let log_path = dir.join(Kind::Log.file_name(base));
        let appended = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .and_then(|mut log| writeln!(log, "{LOG_PREFIX}{line}"));
        self.report(base, &log_path, appended);
    }

    /// Deletes the `.pid` file of the job `base` in `folder`, if it is
    /// there.
    fn delete_pid(&self, base: &str, folder: Folder) {
        self.delete(base, folder, Kind::Pid);
    }

    /// Deletes the file of `kind` of the job `base` in `folder`, if it is
    /// there.
    fn delete(&self, base: &str, folder: Folder, kind: Kind) {
        let path = self.root.dir(folder).join(kind.file_name(base));
        let deleted = fs::remove_file(&path).or_else(|error| match error.kind() {
            ErrorKind::NotFound => Ok(()),
            _ => Err(error),
        });
        self.report(base, &path, deleted);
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

    /// Logs `message` once for `key`, until the key is removed from
    /// `stuck`.
    fn log_once(&mut self, key: &str, message: &str) {
        if self.stuck.insert(key.to_string()) {
            self.log(message);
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

/// The time from the start of the job to `now`, as `3m02s`, or `-`
/// without a start.
fn took(status: &JobStatus, now: DateTime<FixedOffset>) -> String {
    status.started_at.map_or("-".to_string(), |started| {
        format_span((now - started).num_seconds())
    })
}

/// Sets `cancelled_at` to `ended` and `was` to `running`, if `status` has
/// none, for a running job that goes to `cancelled/`.
fn mark_cancelled(status: &mut JobStatus, ended: DateTime<FixedOffset>) {
    status.cancelled_at.get_or_insert(ended);
    status.was.get_or_insert_with(|| "running".to_string());
}

/// Adds the ID of `run` to the run IDs of `status`.
fn add_run(status: &mut JobStatus, run: &RunInfo) {
    if !status.run_ids.contains(&run.id) {
        status.run_ids.push(run.id.clone());
    }
}

/// The flag that the signal handler of the server sets.
static STOP: AtomicBool = AtomicBool::new(false);

/// The flag that the signal handler sets at a second signal.
static FORCE: AtomicBool = AtomicBool::new(false);

/// Handles `SIGINT`, `SIGTERM` and `SIGHUP`, and returns the two flags of
/// [`JobServer::run`]. The first signal sets the first flag: the server
/// finishes its tick, cancels its running jobs and stops (section 6.4 of
/// the plan). A second signal sets the second flag, which ends the wait for
/// the jobs. No process can handle `SIGKILL`: after it, the jobs run on,
/// and the next server adopts them.
pub fn install_stop_handler() -> (&'static AtomicBool, &'static AtomicBool) {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only changes atomics, which is safe in a
        // signal handler.
        unsafe { libc::signal(signal, on_signal as *const () as libc::sighandler_t) };
    }
    (&STOP, &FORCE)
}

extern "C" fn on_signal(_signal: libc::c_int) {
    if STOP.swap(true, Ordering::SeqCst) {
        FORCE.store(true, Ordering::SeqCst);
    }
}
