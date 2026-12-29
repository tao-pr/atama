//! The sandbox of an `autonomous` agent, from `sandbox=workdir`.
//!
//! The tools and the success check of the agent can use only files in the
//! working directory, and its commands have no network:
//!
//! - `read_file`, `write_file` and `list_files` call [`Sandbox::check_read`]
//!   or [`Sandbox::check_write`] before they use a path.
//! - `bash`, `success_check=` and the `success_check:` of a loop block run
//!   with [`Sandbox::run`], inside `sandbox-exec` with the profile of
//!   `bash-sandbox` ([`SANDBOX_PROFILE`]) and an environment without the
//!   variables of Atama. Only macOS has `sandbox-exec`.
//! - The agent cannot write `.atama/`, so it cannot change the state of its
//!   own run.
//!
//! The actions `read_file`, `write_file` and `download` have the option
//! `sandbox=workdir` too, for a file or a directory that an agent made: an
//! agent can put a link to another place there.
//!
//! `web_search` does not change, because Atama itself sends the search.
//! `protect=` works together with the sandbox: its rules come after the
//! rules of the sandbox (see [`crate::protect`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

use crate::actor::{SANDBOX_PATH, SANDBOX_PROFILE, run_process};
use crate::protect::{Protect, real_path, working_dir};

/// The only value of `sandbox=`.
pub const WORKDIR: &str = "workdir";

/// The directory of the state of Atama, which the agent cannot write.
const STATE_DIR: &str = ".atama";

/// The `HOME` of the commands, in the working directory. `tmp` in it is
/// `TMPDIR`.
pub const HOME_DIR: &str = ".sandbox";

/// The line after the error of a failed `bash` command. It says "if",
/// because Atama cannot know whether the sandbox caused the error.
pub const COMMAND_HINT: &str = "This command ran in a sandbox: files only in the working directory, \
     and no network. If this caused the error, do not try the same access again. Use a file in the \
     working directory, or a different tool. `bash` still works for other commands.";

/// The line after the output of a failed success check.
pub const CHECK_HINT: &str = "The success check ran in a sandbox: files only in the working \
     directory, and no network.";

/// The sandbox of one run.
#[derive(Debug)]
pub struct Sandbox {
    /// The real path of the working directory.
    root: PathBuf,
    /// The rules for [`STATE_DIR`].
    state: Protect,
}

impl Sandbox {
    /// The sandbox of the working directory `cwd`.
    ///
    /// Fails if the real path of `cwd` cannot be read, is `/`, or is not a
    /// path that a sandbox profile can have (see [`Protect::new`]).
    pub fn new(cwd: &Path) -> Result<Self, String> {
        let root = cwd
            .canonicalize()
            .map_err(|err| format!("cannot read the working directory: {err}"))?;
        if root.parent().is_none() {
            return Err("`sandbox=workdir` cannot use `/` as the working directory".to_string());
        }
        let state = Protect::new(&[STATE_DIR.to_string()], &root)?;
        Ok(Sandbox { root, state })
    }

    /// Reads the value of an option `sandbox=`: whether the sandbox is on.
    pub fn parse_option(value: Option<&str>) -> Result<bool, String> {
        match value {
            None => Ok(false),
            Some(WORKDIR) => Ok(true),
            Some(other) => Err(format!("`sandbox={other}` is not `{WORKDIR}`")),
        }
    }

    /// Makes sure that this system can run a command in the sandbox.
    pub fn check_system() -> Result<(), String> {
        if cfg!(target_os = "macos") {
            return Ok(());
        }
        Err(
            "`sandbox=workdir` needs `sandbox-exec` for the `bash` tool and for a success check, \
             which only macOS has"
                .to_string(),
        )
    }

    /// Makes sure that the agent can read `path`, relative to the working
    /// directory of the process. A symbolic link counts as its target.
    ///
    /// Fails if the real path is outside the working directory of the
    /// sandbox, or cannot be resolved.
    pub fn check_read(&self, path: &str) -> Result<(), String> {
        let real = real_path(&working_dir()?.join(path))?;
        if real.starts_with(&self.root) {
            return Ok(());
        }
        Err(format!(
            "`{path}` is outside the working directory. Use a path inside it"
        ))
    }

    /// Makes sure that the agent can write `path`: the rules of
    /// [`Sandbox::check_read`], and not a path in `.atama/`.
    pub fn check_write(&self, path: &str) -> Result<(), String> {
        self.check_read(path)?;
        self.state.check_write(path).map_err(|_| {
            format!(
                "`{path}` is in `{STATE_DIR}/`, the state of Atama, so the agent cannot write it"
            )
        })
    }

    /// The macOS sandbox profile of a command: [`SANDBOX_PROFILE`], then the
    /// rules for `.atama/`, then the rules of `protect`. The last rule that
    /// matches decides, so the later rules can only take rights away.
    pub fn profile(&self, protect: Option<&Protect>) -> String {
        let protect = protect.map(Protect::deny_rules).unwrap_or_default();
        format!("{SANDBOX_PROFILE}\n{}{protect}", self.state.deny_rules())
    }

    /// Runs the bash command `script` in the sandbox, until
    /// `deadline_time`, and returns its exit status, stdout and stderr (see
    /// [`run_process`]).
    ///
    /// The command starts in the working directory. Its environment has only
    /// `PATH`, `LANG`, `HOME` and `TMPDIR`, so it does not see an API key.
    ///
    /// Fails if this system has no `sandbox-exec`, or [`HOME_DIR`] cannot be
    /// made, or the command still runs at `deadline_time`.
    pub fn run(
        &self,
        script: &str,
        protect: Option<&Protect>,
        deadline_time: Option<Instant>,
    ) -> Result<Output, String> {
        Self::check_system()?;
        let home = self.root.join(HOME_DIR);
        let tmp = home.join("tmp");
        // The agent can replace the directory with a link to another place.
        self.check_read(&tmp.to_string_lossy())?;
        fs::create_dir_all(&tmp)
            .map_err(|err| format!("cannot create directory `{}`: {err}", tmp.display()))?;
        let mut command = Command::new("/usr/bin/sandbox-exec");
        command
            .arg("-D")
            .arg(format!("CWD={}", self.root.display()))
            .arg("-p")
            .arg(self.profile(protect))
            .args(["/bin/bash", "-c", script])
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", SANDBOX_PATH)
            .env("LANG", "en_US.UTF-8")
            .env("HOME", &home)
            .env("TMPDIR", &tmp);
        run_process(command, "sandbox-exec", script, "", deadline_time)
    }

    /// Tells the model the limits, for the system prompt.
    pub fn instruction(&self) -> String {
        format!(
            "Sandbox. Your tools can use only files in the working directory, and they cannot \
             write `{STATE_DIR}/`. Commands have no network and no access to other files. A call \
             that tries something else fails, but the tool still works for other calls. Do not \
             try the same access again. Use a file in the working directory, or a different tool."
        )
    }
}
