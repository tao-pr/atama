//! [`Limited`]: a tool with a limit of calls and of failed calls.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use serde_json::Value;

use super::Tool;
use crate::protect::Protect;
use crate::sandbox::Sandbox;

/// The default most calls of each tool in one run, for example of an
/// `autonomous` agent.
pub const DEFAULT_MAX_CALLS: u32 = 50;
/// The default most failed calls of each tool in one run, for example of an
/// `autonomous` agent.
pub const DEFAULT_MAX_FAILURES: u32 = 10;

/// A limit of calls that many runs share, from `max_total_calls=` of a budget
/// block. Each clone uses the same count, also in another thread.
#[derive(Debug, Clone)]
pub struct TotalCalls {
    max: u32,
    used: Arc<AtomicU32>,
}

impl TotalCalls {
    pub fn new(max: u32) -> Self {
        TotalCalls {
            max,
            used: Arc::default(),
        }
    }

    /// Whether no call is left.
    fn is_used(&self) -> bool {
        self.used.load(Ordering::Relaxed) >= self.max
    }

    /// Counts one call. Returns `false` if no call is left. Two threads
    /// cannot both get the last call.
    fn take(&self) -> bool {
        self.used
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                (used < self.max).then_some(used + 1)
            })
            .is_ok()
    }
}

/// Two limits are equal if they allow the same number of calls. The count of
/// the used calls is a state of the run, not a part of the job.
impl PartialEq for TotalCalls {
    fn eq(&self, other: &Self) -> bool {
        self.max == other.max
    }
}

impl Eq for TotalCalls {}

/// A tool with a limit of calls and a limit of failed calls for one run.
///
/// A call at a limit does not run the tool, and fails. A tool at a limit is
/// not available (see [`Tool::available`]), so the next request does not
/// offer it to the model. `None` sets no limit.
pub struct Limited {
    tool: Box<dyn Tool>,
    max_calls: Option<u32>,
    max_failures: Option<u32>,
    /// The limit that this run shares with other runs, if set.
    total: Option<TotalCalls>,
    calls: u32,
    failures: u32,
}

impl Limited {
    pub fn new(tool: Box<dyn Tool>, max_calls: Option<u32>, max_failures: Option<u32>) -> Self {
        Limited {
            tool,
            max_calls,
            max_failures,
            total: None,
            calls: 0,
            failures: 0,
        }
    }

    /// Sets the limit that this run shares with other runs.
    pub fn total(mut self, total: Option<TotalCalls>) -> Self {
        self.total = total;
        self
    }

    /// The error of a call after the shared limit.
    fn total_error(&self, max: u32) -> String {
        format!(
            "tool `{}` used its limit of {max} calls for all actions of the budget block",
            self.tool.name()
        )
    }

    /// The error of a call at a limit, or `None` if the tool can run.
    fn limit_error(&self) -> Option<String> {
        let name = self.tool.name();
        if let Some(max) = self.max_calls
            && self.calls >= max
        {
            return Some(format!("tool `{name}` used its limit of {max} calls"));
        }
        if let Some(max) = self.max_failures
            && self.failures >= max
        {
            return Some(format!(
                "tool `{name}` failed {max} times, which is its limit"
            ));
        }
        if let Some(total) = &self.total
            && total.is_used()
        {
            return Some(self.total_error(total.max));
        }
        None
    }
}

impl Tool for Limited {
    fn name(&self) -> &str {
        self.tool.name()
    }

    fn description(&self) -> &str {
        self.tool.description()
    }

    fn parameters(&self) -> Value {
        self.tool.parameters()
    }

    /// Counts the call, and counts a failed call. A call at a limit fails
    /// and does not count.
    fn call(&mut self, arguments: &Value) -> Result<String, String> {
        if let Some(error) = self.limit_error() {
            return Err(error);
        }
        // Another run can take the last call after the check above.
        if let Some(total) = &self.total
            && !total.take()
        {
            return Err(self.total_error(total.max));
        }
        self.calls += 1;
        let result = self.tool.call(arguments);
        if result.is_err() {
            self.failures += 1;
        }
        result
    }

    fn available(&self) -> bool {
        self.limit_error().is_none()
    }

    fn set_deadline_time(&mut self, deadline_time: Option<Instant>) {
        self.tool.set_deadline_time(deadline_time);
    }

    fn set_protect(&mut self, protect: Option<Arc<Protect>>) {
        self.tool.set_protect(protect);
    }

    fn set_sandbox(&mut self, sandbox: Option<Arc<Sandbox>>) {
        self.tool.set_sandbox(sandbox);
    }

    fn read_only(&self) -> bool {
        self.tool.read_only()
    }
}
