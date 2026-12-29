//! Recovery of the jobs in `running/` that the server did not start
//! (section 7 of the plan): the jobs of an earlier server, and the job
//! files that you put into `running/` by hand (section 3.7).
//!
//! This module decides what a job is. [`examine`] looks at the PID of the
//! job, its process and the newest run of the job in `runs/<id>/`, and
//! gives a [`Found`]. The server (`src/jobserver/server.rs`) then adopts
//! the job, moves it to an ended folder, or starts it again.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use chrono::{DateTime, Duration, FixedOffset};
use serde_json::Value;

use crate::progress::{self, STATE_FILE};

/// The status of a run that succeeded, in its `state.json`.
pub const SUCCEEDED: &str = "succeeded";

/// The process table, so that tests can give a fake one.
pub trait Processes {
    /// Whether a process with the PID `pid` exists.
    fn alive(&self, pid: u32) -> bool;
    /// The command line of the process `pid`, or `None` if no process has
    /// the PID.
    fn command(&self, pid: u32) -> Option<String>;
}

/// The process table of the system: `process_alive` of `progress.rs`, and
/// `ps -o command= -p <pid>`.
pub struct SystemProcesses;

impl Processes for SystemProcesses {
    fn alive(&self, pid: u32) -> bool {
        progress::process_alive(pid)
    }

    fn command(&self, pid: u32) -> Option<String> {
        let output = Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (output.status.success() && !text.is_empty()).then_some(text)
    }
}

/// Sends a signal to the process group of a job, so that tests can give
/// a fake one. The PID of `atama run` is also the ID of its process group
/// (section 2.2 of the plan, decision 4).
pub trait Signaler {
    /// Sends `SIGTERM` to the process group `pid`.
    fn terminate_group(&self, pid: u32) -> io::Result<()>;

    /// Sends `SIGKILL` to the process group `pid`, which no process can
    /// ignore.
    fn kill_group(&self, pid: u32) -> io::Result<()>;
}

/// The signals of the system: `kill(-pid, <signal>)`.
pub struct SystemSignaler;

impl Signaler for SystemSignaler {
    fn terminate_group(&self, pid: u32) -> io::Result<()> {
        signal_group(pid, libc::SIGTERM)
    }

    fn kill_group(&self, pid: u32) -> io::Result<()> {
        signal_group(pid, libc::SIGKILL)
    }
}

/// Sends `signal` to the process group `pid`.
fn signal_group(pid: u32, signal: libc::c_int) -> io::Result<()> {
    let group = i32::try_from(pid).map_err(io::Error::other)?;
    // `kill(-1)` reaches each process of the user, and `kill(0)` the group
    // of the caller. No job has such a PID.
    if group <= 1 {
        return Err(io::Error::other(format!(
            "{pid} is not the process group of a job"
        )));
    }
    // SAFETY: `kill` only sends a signal.
    match unsafe { libc::kill(-group, signal) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// The newest run of a job: the data of its `state.json` that recovery
/// needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunInfo {
    /// The run ID, the name of the run directory.
    pub id: String,
    pub pid: Option<u32>,
    /// The status of the run, as `running` or `succeeded`.
    pub status: String,
    pub ended_at: Option<DateTime<FixedOffset>>,
}

/// The newest run in `dir`, the state directory `runs/<id>/` of a job.
///
/// A run that started before `since`, the start of the job, belongs to an
/// earlier job with the same ID, so it does not count. The state has whole
/// seconds, so a run that started in the second before `since` counts. A
/// state file that does not read is skipped.
pub fn newest_run(dir: &Path, since: Option<DateTime<FixedOffset>>) -> Option<RunInfo> {
    for id in progress::list_runs(dir).into_iter().rev() {
        let Ok(text) = fs::read_to_string(dir.join(&id).join(STATE_FILE)) else {
            continue;
        };
        let Ok(state) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let time = |key: &str| {
            state[key]
                .as_str()
                .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        };
        if let (Some(since), Some(started)) = (since, time("started_at"))
            && started < since - Duration::seconds(1)
        {
            // The names sort by time, so each run before it is older too.
            return None;
        }
        return Some(RunInfo {
            pid: state["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok()),
            status: state["status"].as_str().unwrap_or("").to_string(),
            ended_at: time("ended_at"),
            id,
        });
    }
    None
}

/// What recovery found for a job in `running/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The process of the job runs. The server adopts it.
    Adopt(u32),
    /// The job has no process, and its newest run succeeded: it ended
    /// while no server ran.
    Succeeded { pid: Option<u32>, run: RunInfo },
    /// The job has no process, and its newest run did not succeed, or the
    /// job has no run.
    Lost {
        pid: Option<u32>,
        run: Option<RunInfo>,
    },
}

/// Decides what the job of the job file `job_name` (`running/<id>.md`) is.
///
/// `pid_file` is the PID of `running/<id>.pid`. Without it, the PID is the
/// PID of the newest run, because the server can stop after the start of a
/// job and before it writes the `.pid` file. The server adopts the process
/// only if it exists, if its command line names `job_name`, and if the
/// newest run names no other PID. So a new process that got the PID of a
/// job that is gone does not look like the job. A job that just started
/// can have no run yet, and it is still adopted.
pub fn examine(
    pid_file: Option<u32>,
    run: Option<RunInfo>,
    processes: &dyn Processes,
    job_name: &str,
) -> Found {
    let pid = pid_file.or(run.as_ref().and_then(|run| run.pid));
    if let Some(pid) = pid {
        let same_run = run
            .as_ref()
            .and_then(|run| run.pid)
            .is_none_or(|run_pid| run_pid == pid);
        let is_job = || {
            processes
                .command(pid)
                .is_some_and(|command| command.contains(job_name))
        };
        if same_run && processes.alive(pid) && is_job() {
            return Found::Adopt(pid);
        }
    }
    match run {
        Some(run) if run.status == SUCCEEDED => Found::Succeeded { pid, run },
        run => Found::Lost { pid, run },
    }
}

/// The words for a job that has no process, for the log: `the process
/// <pid> is gone`, or `the job has no process` without a PID.
pub fn gone(pid: Option<u32>) -> String {
    match pid {
        Some(pid) => format!("the process {pid} is gone"),
        None => "the job has no process".to_string(),
    }
}
