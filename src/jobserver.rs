//! The job server: a queue of jobs in a directory, the root.
//!
//! `plans/job-server-queue.md` has the plan. Phase 1 is the queue without
//! a server: the layout of the root ([`root`]), the schedule file
//! ([`schedule`]), the status file ([`status`]), `atama jobserver submit`
//! ([`submit`]) and `atama jobserver list` ([`view`]). Phase 2 is the
//! server: its settings ([`config`]), its lock ([`lock`]), the start of a
//! job ([`launch`]) and the main loop ([`server`]). Phase 3 is the
//! recovery of the jobs in `running/` ([`recover`]). Phase 5 is the
//! views: `atama jobserver ps` ([`ps`]), `atama jobserver logs`
//! ([`logs`]), `atama jobserver summary` ([`summary`]), and the cleanup of the old jobs ([`clean`]). Phase 4 adds
//! `atama jobserver cancel` ([`cancel`]). The server
//! uses `flock`, `setsid` and signals, so it is for Unix only.

#[cfg(unix)]
pub mod cancel;
pub mod clean;
pub mod config;
#[cfg(unix)]
pub mod launch;
#[cfg(unix)]
pub mod lock;
pub mod logs;
pub mod ps;
#[cfg(unix)]
pub mod recover;
pub mod root;
pub mod schedule;
#[cfg(unix)]
pub mod server;
pub mod status;
pub mod submit;
pub mod summary;
pub mod view;

use std::path::PathBuf;

pub use config::{OnFailedJob, ServerConfig};
pub use root::{Folder, JobFiles, Kind, Root, job_id};
pub use schedule::{At, Schedule};
pub use status::JobStatus;

/// The environment variable that sets the root, if `--root` does not.
pub const ROOT_VAR: &str = "ATAMA_JOBSERVER_ROOT";

/// The root below the home directory, if neither `--root` nor
/// [`ROOT_VAR`] sets it.
pub const DEFAULT_ROOT: &str = ".atama/jobserver";

/// The root of the job server: `flag` (`--root`), else [`ROOT_VAR`], else
/// [`DEFAULT_ROOT`] in the home directory. `env` reads an environment
/// variable, so that tests can give a fake environment.
pub fn root_path(
    flag: Option<PathBuf>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    if let Some(path) = flag {
        return Ok(path);
    }
    if let Some(path) = env(ROOT_VAR).filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    match env("HOME").filter(|home| !home.is_empty()) {
        Some(home) => Ok(PathBuf::from(home).join(DEFAULT_ROOT)),
        None => Err(format!(
            "cannot find the root of the job server: set --root or {ROOT_VAR}, \
             because HOME is not set"
        )),
    }
}
