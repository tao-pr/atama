//! The start of a job process (section 6.2 of the plan).
//!
//! [`Launcher`] is a trait, so that tests of the server start no real
//! process. [`ProcessLauncher`] starts `atama run <job file> <args>`.

use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};

/// What a launcher needs to start one job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    /// The job ID.
    pub id: String,
    /// The job file in `running/`.
    pub job_path: PathBuf,
    /// The working directory of the job process. `None` keeps the working
    /// directory of the server.
    pub workdir: Option<PathBuf>,
    /// `args:` of the schedule file, after `run <job file>`.
    pub args: Vec<String>,
    /// The log of the job: stdout and stderr of the process.
    pub log_path: PathBuf,
    /// `ATAMA_STATE_DIR` of the job process.
    pub state_dir: PathBuf,
}

/// A job process that runs.
pub trait JobProcess: Send {
    /// The PID of the process.
    fn pid(&self) -> u32;

    /// The exit code, if the process ended, without waiting. A process that
    /// a signal stopped gets 128 and the number of the signal, as a shell
    /// shows it.
    fn try_wait(&mut self) -> io::Result<Option<i32>>;
}

/// Starts job processes.
pub trait Launcher {
    /// Starts the job of `spec`.
    fn launch(&mut self, spec: &LaunchSpec) -> Result<Box<dyn JobProcess>, String>;
}

/// Starts `<exe> run <job file> <args>`:
///
/// - in the working directory of the job,
/// - with stdout and stderr appended to the log of the job,
/// - with `ATAMA_STATE_DIR` set to the state directory of the job,
/// - with the other environment variables of the server,
/// - in a new session, so that a signal to the server does not reach it.
#[derive(Debug, Clone)]
pub struct ProcessLauncher {
    exe: PathBuf,
}

impl ProcessLauncher {
    /// A launcher that starts `exe`, the `atama` binary.
    pub fn new(exe: impl Into<PathBuf>) -> Self {
        ProcessLauncher { exe: exe.into() }
    }

    /// A launcher that starts the binary of this process, or `atama` of
    /// the `PATH` if the binary is not known.
    pub fn current() -> Self {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("atama"));
        ProcessLauncher::new(exe)
    }
}

impl Launcher for ProcessLauncher {
    fn launch(&mut self, spec: &LaunchSpec) -> Result<Box<dyn JobProcess>, String> {
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&spec.log_path)
            .map_err(|e| format!("cannot open {}: {e}", spec.log_path.display()))?;
        let err_log = log
            .try_clone()
            .map_err(|e| format!("cannot open {}: {e}", spec.log_path.display()))?;
        fs::create_dir_all(&spec.state_dir)
            .map_err(|e| format!("cannot make {}: {e}", spec.state_dir.display()))?;
        let mut command = Command::new(&self.exe);
        command
            .arg("run")
            .arg(&spec.job_path)
            .args(&spec.args)
            .env("ATAMA_STATE_DIR", &spec.state_dir)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(err_log);
        if let Some(workdir) = &spec.workdir {
            command.current_dir(workdir);
        }
        // SAFETY: `setsid` is safe to call between `fork` and `exec`.
        unsafe {
            command.pre_exec(|| {
                (libc::setsid() != -1)
                    .then_some(())
                    .ok_or_else(io::Error::last_os_error)
            });
        }
        let child = command.spawn().map_err(|e| {
            format!(
                "cannot start {} in {}: {e}",
                self.exe.display(),
                describe(&spec.workdir)
            )
        })?;
        Ok(Box::new(ChildProcess { child }))
    }
}

/// The working directory, for an error.
fn describe(workdir: &Option<PathBuf>) -> String {
    workdir
        .as_ref()
        .map_or("the working directory of the server".to_string(), |path| {
            path.display().to_string()
        })
}

/// A job process that [`ProcessLauncher`] started.
struct ChildProcess {
    child: Child,
}

impl JobProcess for ChildProcess {
    fn pid(&self) -> u32 {
        self.child.id()
    }

    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Ok(self.child.try_wait()?.map(exit_code))
    }
}

/// The exit code of `status`, or 128 and the signal that stopped the
/// process.
pub fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}
