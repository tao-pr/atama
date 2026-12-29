//! The `bash` tool.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{Value, json};

use super::{Tool, string_argument, truncate};
use crate::actor::{command_output, run_bash, run_bash_in_sandbox};
use crate::protect::Protect;
use crate::sandbox::{COMMAND_HINT, Sandbox};

/// `bash`: runs a command in bash in the current directory and returns its
/// stdout. With a deadline, it stops the command and its child processes at
/// the deadline (see [`Tool::set_deadline_time`]). With protected paths, it
/// runs the command inside `sandbox-exec`, which denies the writes to them
/// (see [`Tool::set_protect`]). With a sandbox, the command can use only the
/// working directory and has no network (see [`Sandbox::run`]).
#[derive(Default)]
pub struct Bash {
    deadline_time: Option<Instant>,
    protect: Option<Arc<Protect>>,
    sandbox: Option<Arc<Sandbox>>,
}

impl Tool for Bash {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        if self.sandbox.is_some() {
            return "Runs a command in bash in the current directory and returns its stdout. \
                    A command that exits with a non-zero status returns an error with its stderr. \
                    The command runs in a sandbox: it can use only files in the current \
                    directory, and it has no network.";
        }
        "Runs a command in bash in the current directory and returns its stdout. \
         A command that exits with a non-zero status returns an error with its stderr."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"command": {"type": "string", "description": "The command to run."}},
            "required": ["command"],
        })
    }

    fn call(&mut self, arguments: &Value) -> Result<String, String> {
        let command = string_argument(arguments, "command")?;
        if let Some(sandbox) = &self.sandbox {
            let output = sandbox.run(&command, self.protect.as_deref(), self.deadline_time)?;
            let output =
                command_output(output, &command).map_err(|err| format!("{err}\n{COMMAND_HINT}"))?;
            return Ok(truncate(output));
        }
        let output = match &self.protect {
            None => run_bash(&command, &[], "", self.deadline_time)?,
            Some(protect) => {
                run_bash_in_sandbox(&command, &protect.sandbox_profile(), self.deadline_time)?
            }
        };
        Ok(truncate(output))
    }

    fn set_deadline_time(&mut self, deadline_time: Option<Instant>) {
        self.deadline_time = deadline_time;
    }

    fn set_protect(&mut self, protect: Option<Arc<Protect>>) {
        self.protect = protect;
    }

    fn set_sandbox(&mut self, sandbox: Option<Arc<Sandbox>>) {
        self.sandbox = sandbox;
    }
}
