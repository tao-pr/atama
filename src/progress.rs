//! The progress of a running job, for `atama status`.
//!
//! Each run of a job gets an ID, `<yyyymmdd-hhmmss>-<pid>`, and a directory
//! in the state directory (see [`state_dir`]). The directory holds two
//! files:
//!
//! - [`STATE_FILE`], the current state of the job, its tasks and their
//!   actions, as one JSON document.
//! - [`EVENTS_FILE`], one JSON line for each change, with a timestamp.
//!
//! The executor reports each change through a [`Progress`] handle. Each
//! report of a job, a task or an action writes the state at once. Atama
//! writes the state to a temporary file and renames it, so that a reader
//! never sees half a file. A handle from [`Progress::disabled`] does
//! nothing.
//!
//! The code that runs an action gets an [`ActionProgress`]. An agent
//! reports its steps, tokens and context in an [`AgentState`]. These
//! reports are many, so a writer thread writes them at most every
//! [`WRITE_INTERVAL`], and the agent never waits for the disk. A report of
//! a named agent event, such as a compaction, writes at once.
//!
//! At the end of the job, Atama also writes [`SUMMARY_FILE`], the totals of
//! the run (see [`crate::run_summary`]). A retry or a restart clears the
//! actions of a task in the state, so an `attempt_record` event keeps them
//! for the summary.
//!
//! [`read_state`] reads the state for `atama status`. It marks a run whose
//! process no longer exists as `stale`, and it computes the elapsed time of
//! each running item again.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, SecondsFormat};
use serde_json::{Value, json};

use crate::executor::{JobOutcome, JobReport, TaskStatus};
use crate::job::Job;
use crate::run_summary;

/// The environment variable that moves the state directory.
pub const STATE_DIR_VAR: &str = "ATAMA_STATE_DIR";

/// The state directory without [`STATE_DIR_VAR`], relative to the working
/// directory.
pub const DEFAULT_STATE_DIR: &str = ".atama/runs";

/// The shortest time between two writes of the writer thread.
pub const WRITE_INTERVAL: Duration = Duration::from_millis(500);

/// The most characters of `last_check` in an [`AgentState`].
pub const MAX_CHECK_CHARS: usize = 200;

/// The most tool names of `recent_tools` in an [`AgentState`].
pub const MAX_RECENT_TOOLS: usize = 10;

/// The number of run directories that Atama keeps by default.
pub const DEFAULT_KEEP_RUNS: usize = 20;

/// The file with the current state of a run.
pub const STATE_FILE: &str = "state.json";

/// The file with one JSON line for each change of a run.
pub const EVENTS_FILE: &str = "events.jsonl";

/// The file with the summary of an ended run.
pub const SUMMARY_FILE: &str = "summary.json";

/// The event that keeps the actions of an attempt before a retry or a
/// restart clears them.
pub const ATTEMPT_EVENT: &str = "attempt_record";

/// The version of the format of [`STATE_FILE`]. A change that removes or
/// renames a field increases it.
pub const SCHEMA_VERSION: u64 = 1;

/// The state directory: the value of [`STATE_DIR_VAR`] if `env` has it and
/// it is not empty, else [`DEFAULT_STATE_DIR`].
pub fn state_dir(env: impl Fn(&str) -> Option<String>) -> PathBuf {
    env(STATE_DIR_VAR)
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| PathBuf::from(DEFAULT_STATE_DIR), PathBuf::from)
}

/// The status of a job, a task or an action in the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Not started yet, and the job still runs.
    Pending,
    Running,
    Succeeded,
    /// An `autonomous` agent used its time limit. The job goes on as after
    /// `succeeded`. Only a task or an action has it.
    TimeUp,
    Failed,
    /// The `begin_if` condition of the task was not met.
    Skipped,
    /// The job ended before it reached the task or the action.
    NotRun,
    /// A `die` hook stopped the job.
    Died,
    /// A signal stopped the job.
    Stopped,
    /// The state says `running`, but the process of the run does not exist.
    Stale,
}

impl Status {
    /// The name of the status in the JSON state.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Running => "running",
            Status::Succeeded => "succeeded",
            Status::TimeUp => "time_up",
            Status::Failed => "failed",
            Status::Skipped => "skipped",
            Status::NotRun => "not_run",
            Status::Died => "died",
            Status::Stopped => "stopped",
            Status::Stale => "stale",
        }
    }

    /// The status with the name `name`, if one has it.
    pub fn parse(name: &str) -> Option<Status> {
        [
            Status::Pending,
            Status::Running,
            Status::Succeeded,
            Status::TimeUp,
            Status::Failed,
            Status::Skipped,
            Status::NotRun,
            Status::Died,
            Status::Stopped,
            Status::Stale,
        ]
        .into_iter()
        .find(|status| status.as_str() == name)
    }

    /// The status of a task in the state, from its status in the report.
    fn of_task(status: TaskStatus) -> Status {
        match status {
            TaskStatus::NotRun => Status::NotRun,
            TaskStatus::Skipped => Status::Skipped,
            TaskStatus::Succeeded => Status::Succeeded,
            TaskStatus::TimeUp => Status::TimeUp,
            TaskStatus::Failed => Status::Failed,
        }
    }
}

/// The clock of a [`Progress`]. Tests give a fake clock.
pub type Clock = Arc<dyn Fn() -> DateTime<FixedOffset> + Send + Sync>;

/// The real clock, in the local time zone.
pub fn local_clock() -> Clock {
    Arc::new(|| chrono::Local::now().fixed_offset())
}

/// The progress of an agent that runs an action. Each agent sets the
/// fields that it has. The JSON state has each field, with `null` for
/// `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentState {
    /// The agent type, as in `coder` or `claude-agent`.
    pub agent: String,
    /// The name of the model profile.
    pub profile: Option<String>,
    /// The number of the current step, from 1, and the most steps.
    pub step: Option<u32>,
    pub max_steps: Option<u32>,
    /// The number of the current iteration, from 1, and the most
    /// iterations, of an `autonomous` agent.
    pub iteration: Option<u32>,
    pub max_iterations: Option<u32>,
    /// The number of the current turn, from 1, and the most turns, of a
    /// `claude-agent` action.
    pub turn: Option<u32>,
    pub max_turns: Option<u32>,
    /// The tokens that the run used, and its token budget.
    pub tokens: u64,
    pub token_budget: Option<u64>,
    /// The estimated tokens of the conversation, the limit at which the
    /// agent acts on its context, and the context window of the model.
    pub context_tokens: Option<u64>,
    pub context_limit: Option<u64>,
    pub context_window: Option<u64>,
    /// The number of times that the agent compacted its context.
    pub compactions: u32,
    /// The number of tool calls, and the name of the last tool.
    pub tool_calls: u32,
    pub last_tool: Option<String>,
    /// The names of the last [`MAX_RECENT_TOOLS`] tool calls, oldest first.
    pub recent_tools: VecDeque<String>,
    /// The last failure of a final check on one line, cut after
    /// [`MAX_CHECK_CHARS`] characters.
    pub last_check: Option<String>,
    /// The time limit of the run, in seconds.
    pub time_limit_s: Option<u64>,
    /// The ID of the session of a `claude-agent` action.
    pub session: Option<String>,
    /// The number of the current round, from 1, and the most rounds, of an
    /// action with a long loop.
    pub round: Option<u32>,
    pub max_rounds: Option<u32>,
    /// The rounds in a row without progress.
    pub stalls: u32,
    /// The tokens of all rounds of the loop together.
    pub loop_tokens: Option<u64>,
    /// The time limit of the whole loop, in seconds.
    pub loop_time_limit_s: Option<u64>,
}

impl AgentState {
    /// Sets `last_check` to the lines of `error` that are not blank,
    /// joined with ` / `, and cut after [`MAX_CHECK_CHARS`] characters.
    pub fn set_last_check(&mut self, error: &str) {
        let lines: Vec<&str> = error
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let line = lines.join(" / ");
        let line = line.as_str();
        let mut cut: String = line.chars().take(MAX_CHECK_CHARS).collect();
        if line.chars().count() > MAX_CHECK_CHARS {
            cut.push_str("...");
        }
        self.last_check = Some(cut);
    }

    fn to_json(&self) -> Value {
        json!({
            "agent": self.agent,
            "profile": self.profile,
            "step": self.step,
            "max_steps": self.max_steps,
            "iteration": self.iteration,
            "max_iterations": self.max_iterations,
            "turn": self.turn,
            "max_turns": self.max_turns,
            "tokens": self.tokens,
            "token_budget": self.token_budget,
            "context_tokens": self.context_tokens,
            "context_limit": self.context_limit,
            "context_window": self.context_window,
            "compactions": self.compactions,
            "tool_calls": self.tool_calls,
            "last_tool": self.last_tool,
            "recent_tools": self.recent_tools,
            "last_check": self.last_check,
            "time_limit_s": self.time_limit_s,
            "session": self.session,
            "round": self.round,
            "max_rounds": self.max_rounds,
            "stalls": self.stalls,
            "loop_tokens": self.loop_tokens,
            "loop_time_limit_s": self.loop_time_limit_s,
        })
    }
}

/// The calls of one tool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCount {
    /// All calls, also the failed and the denied ones.
    pub calls: u64,
    /// The calls whose tool returned an error.
    pub failed: u64,
    /// The calls that the guard or the approver did not allow.
    pub denied: u64,
}

/// What the agent of an action used in one attempt. An [`AgentState`]
/// starts again at each round of a long loop and each item of a `foreach`,
/// but these totals go on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentUsage {
    /// The model ID of the profile.
    pub model: Option<String>,
    /// The model IDs of `judge_model=` or `judge_model:`.
    pub judge_models: BTreeSet<String>,
    /// The runs of the agent: 1, or one for each round or item.
    pub agent_runs: u64,
    /// The tokens of all requests, those of the judges included.
    pub tokens: u64,
    /// The cost in cents, if the server sends it.
    pub cost_cents: Option<u64>,
    /// The calls of each tool, by its name.
    pub tools: BTreeMap<String, ToolCount>,
}

impl AgentUsage {
    fn to_json(&self) -> Value {
        let tools: serde_json::Map<String, Value> = self
            .tools
            .iter()
            .map(|(name, count)| {
                let count = json!({
                    "calls": count.calls,
                    "failed": count.failed,
                    "denied": count.denied,
                });
                (name.clone(), count)
            })
            .collect();
        json!({
            "model": self.model,
            "judge_models": self.judge_models,
            "agent_runs": self.agent_runs,
            "tokens": self.tokens,
            "cost_cents": self.cost_cents,
            "tools": tools,
        })
    }
}

#[derive(Debug)]
struct ActionState {
    action: String,
    status: Status,
    started: Option<DateTime<FixedOffset>>,
    ended: Option<DateTime<FixedOffset>>,
    error: Option<String>,
    agent: Option<AgentState>,
    usage: Option<AgentUsage>,
}

impl ActionState {
    /// Applies `change` to the agent state, and adds the new tokens to the
    /// usage.
    fn change_agent(&mut self, change: impl FnOnce(&mut AgentState)) {
        let agent = self.agent.get_or_insert_with(AgentState::default);
        let before = agent.tokens;
        change(agent);
        // Fewer tokens than before: a new run of the agent started at 0.
        let added = agent.tokens.checked_sub(before).unwrap_or(agent.tokens);
        if added > 0 {
            self.usage.get_or_insert_with(AgentUsage::default).tokens += added;
        }
    }
}

#[derive(Debug)]
struct TaskState {
    id: String,
    status: Status,
    attempts: u32,
    started: Option<DateTime<FixedOffset>>,
    /// The start of the current attempt. `started` is that of the first.
    attempt_started: Option<DateTime<FixedOffset>>,
    ended: Option<DateTime<FixedOffset>>,
    actions: Vec<ActionState>,
}

#[derive(Debug)]
struct State {
    run_id: String,
    pid: u32,
    job: String,
    file: String,
    status: Status,
    started: DateTime<FixedOffset>,
    ended: Option<DateTime<FixedOffset>>,
    restarts: u32,
    tasks: Vec<TaskState>,
    next: Vec<String>,
}

struct Inner {
    dir: PathBuf,
    clock: Clock,
    state: Mutex<State>,
    /// Whether Atama already warned that it cannot write the state.
    warned: AtomicBool,
    /// Whether the state has changes that the writer thread did not write.
    dirty: Mutex<bool>,
    /// Wakes the writer thread when `dirty` becomes true.
    wake: Condvar,
}

/// A handle that reports the progress of one run. Clones share the run.
#[derive(Clone, Default)]
pub struct Progress {
    inner: Option<Arc<Inner>>,
}

impl std::fmt::Debug for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Progress")
            .field("dir", &self.inner.as_ref().map(|inner| &inner.dir))
            .finish()
    }
}

impl Progress {
    /// A handle that reports nothing.
    pub fn disabled() -> Self {
        Progress { inner: None }
    }

    /// Starts a run of `job`, read from `file`, in a new directory in
    /// `base`, with the real clock and the ID of this process. Removes the
    /// oldest runs, so that `keep` runs stay (see [`prune`]).
    pub fn start(base: &Path, job: &Job, file: &str, keep: usize) -> io::Result<Self> {
        Self::start_with(base, job, file, keep, std::process::id(), local_clock())
    }

    /// Starts a run as [`Progress::start`] does, with the process ID `pid`
    /// and `clock`.
    pub fn start_with(
        base: &Path,
        job: &Job,
        file: &str,
        keep: usize,
        pid: u32,
        clock: Clock,
    ) -> io::Result<Self> {
        let now = clock();
        fs::create_dir_all(base)?;
        let stem = format!("{}-{pid}", now.format("%Y%m%d-%H%M%S"));
        let (run_id, dir) = new_run_dir(base, &stem)?;
        let tasks = job
            .tasks
            .iter()
            .map(|task| TaskState {
                id: task.id.clone(),
                status: Status::Pending,
                attempts: 0,
                started: None,
                attempt_started: None,
                ended: None,
                actions: task
                    .actions
                    .iter()
                    .map(|action| ActionState {
                        action: action.to_string(),
                        status: Status::Pending,
                        started: None,
                        ended: None,
                        error: None,
                        agent: None,
                        usage: None,
                    })
                    .collect(),
            })
            .collect();
        let state = State {
            run_id: run_id.clone(),
            pid,
            job: job.name.clone(),
            file: file.to_string(),
            status: Status::Running,
            started: now,
            ended: None,
            restarts: 0,
            tasks,
            next: Vec::new(),
        };
        let inner = Arc::new(Inner {
            dir,
            clock,
            state: Mutex::new(state),
            warned: AtomicBool::new(false),
            dirty: Mutex::new(false),
            wake: Condvar::new(),
        });
        spawn_writer(Arc::downgrade(&inner));
        let progress = Progress { inner: Some(inner) };
        if let Some(inner) = &progress.inner {
            // A run that cannot write its first state reports nothing.
            inner.write_state(&inner.lock())?;
        }
        progress.update(json!({"event": "job_started"}), |_| {});
        prune(base, keep.max(1), &run_id, process_alive);
        Ok(progress)
    }

    /// The handle of the action at `action` of the task at `task`, for the
    /// code that runs the action.
    pub fn action(&self, task: usize, action: usize) -> ActionProgress {
        ActionProgress {
            progress: self.clone(),
            task,
            action,
            time_up: Arc::default(),
        }
    }

    /// Writes the state now, with the changes that the writer thread did
    /// not write yet.
    pub fn flush(&self) {
        if let Some(inner) = &self.inner {
            *lock_flag(&inner.dirty) = false;
            let result = inner.write_state(&inner.lock());
            inner.warn_on(result);
        }
    }

    /// The ID of the run, if the handle reports.
    pub fn run_id(&self) -> Option<String> {
        let inner = self.inner.as_ref()?;
        Some(inner.lock().run_id.clone())
    }

    /// The directory of the run, if the handle reports.
    pub fn dir(&self) -> Option<&Path> {
        self.inner.as_ref().map(|inner| inner.dir.as_path())
    }

    /// Sets the pending tasks whose `begin_if` can still be true. The next
    /// report writes them.
    pub fn set_next(&self, next: Vec<String>) {
        if let Some(inner) = &self.inner {
            inner.lock().next = next;
        }
    }

    /// A pass over the tasks starts. Each task becomes pending again.
    /// `restarts` is the number of restarts before this pass.
    pub fn pass_started(&self, restarts: u32) {
        if let Some(inner) = &self.inner {
            let count = inner.lock().tasks.len();
            (0..count).for_each(|index| self.record_attempt(index));
        }
        self.update(
            json!({"event": "pass_started", "restarts": restarts}),
            |state| {
                state.restarts = restarts;
                for task in &mut state.tasks {
                    task.status = Status::Pending;
                    task.attempts = 0;
                    task.started = None;
                    task.attempt_started = None;
                    task.ended = None;
                    reset_actions(task);
                }
            },
        );
    }

    /// Attempt `attempt` (from 1) of the task at `index` starts. Its actions
    /// become pending again.
    pub fn task_started(&self, index: usize, attempt: u32) {
        self.record_attempt(index);
        let now = self.now();
        self.update(
            json!({"event": "task_started", "task": self.task_id(index), "attempt": attempt}),
            |state| {
                let task = &mut state.tasks[index];
                task.status = Status::Running;
                task.attempts = attempt;
                task.started.get_or_insert(now);
                task.attempt_started = Some(now);
                task.ended = None;
                reset_actions(task);
            },
        );
    }

    /// Appends the current attempt of the task at `index` to the events, if
    /// it started, because a new attempt is about to clear it. A task that
    /// still says `running` is before a retry, so its attempt failed.
    fn record_attempt(&self, index: usize) {
        let Some(inner) = &self.inner else {
            return;
        };
        let event = {
            let state = inner.lock();
            let task = &state.tasks[index];
            if task.attempt_started.is_none() {
                return;
            }
            let now = (inner.clock)();
            let mut record = task_json(task, now);
            if task.status == Status::Running {
                record["status"] = json!(Status::Failed.as_str());
                record["ended_at"] = json!(timestamp(now));
            }
            json!({
                "event": ATTEMPT_EVENT,
                "task": task.id,
                "restarts": state.restarts,
                "record": record,
            })
        };
        self.update(event, |_| {});
    }

    /// The task at `index` ended with `status`, after `attempts` attempts.
    pub fn task_ended(&self, index: usize, status: TaskStatus, attempts: u32) {
        let now = self.now();
        let status = Status::of_task(status);
        self.update(
            json!({
                "event": "task_ended",
                "task": self.task_id(index),
                "status": status.as_str(),
                "attempts": attempts,
            }),
            |state| {
                let task = &mut state.tasks[index];
                task.status = status;
                task.attempts = attempts;
                if status != Status::Skipped {
                    task.started.get_or_insert(now);
                    task.ended = Some(now);
                }
            },
        );
    }

    /// The action at `action` of the task at `task` starts.
    pub fn action_started(&self, task: usize, action: usize) {
        let now = self.now();
        self.update(
            json!({"event": "action_started", "task": self.task_id(task), "action": action}),
            |state| {
                let entry = &mut state.tasks[task].actions[action];
                entry.status = Status::Running;
                entry.started = Some(now);
                entry.ended = None;
                entry.error = None;
            },
        );
    }

    /// The action at `action` of the task at `task` ended with `result`:
    /// `Ok` or the error.
    ///
    /// It changes nothing if the action does not run, for example if the
    /// runner already reported its end.
    pub fn action_ended(&self, task: usize, action: usize, result: Result<(), &str>) {
        self.end_action(task, action, result, false);
    }

    /// Ends an action as [`Progress::action_ended`] does. With `time_up`, an
    /// `Ok` action gets the status `time_up`.
    fn end_action(&self, task: usize, action: usize, result: Result<(), &str>, time_up: bool) {
        let running = self.inner.as_ref().is_some_and(|inner| {
            inner.lock().tasks[task].actions[action].status == Status::Running
        });
        if !running {
            return;
        }
        let now = self.now();
        let status = match result {
            Ok(()) if time_up => Status::TimeUp,
            Ok(()) => Status::Succeeded,
            Err(_) => Status::Failed,
        };
        let mut event = json!({
            "event": "action_ended",
            "task": self.task_id(task),
            "action": action,
            "status": status.as_str(),
        });
        if let Err(error) = result {
            event["error"] = json!(error);
        }
        self.update(event, |state| {
            let entry = &mut state.tasks[task].actions[action];
            entry.status = status;
            entry.started.get_or_insert(now);
            entry.ended = Some(now);
            entry.error = result.err().map(str::to_string);
        });
    }

    /// The job ended, as `report` says.
    pub fn finish(&self, report: &JobReport) {
        let status = match (report.outcome, report.succeeded()) {
            (JobOutcome::Died, _) => Status::Died,
            (_, true) => Status::Succeeded,
            (_, false) => Status::Failed,
        };
        self.end(status, None);
    }

    /// A signal stopped the job. The running task and action fail.
    pub fn stopped(&self, signal: i32) {
        self.end(Status::Stopped, Some(format!("stopped by signal {signal}")));
    }

    /// Ends the job with `status`. Each pending item becomes `not_run`, and
    /// each running item fails with `error`.
    fn end(&self, status: Status, error: Option<String>) {
        let now = self.now();
        let mut event = json!({"event": "job_ended", "status": status.as_str()});
        if let Some(error) = &error {
            event["error"] = json!(error);
        }
        let mut summary = None;
        self.update(event, |state| {
            state.status = status;
            state.ended = Some(now);
            state.next.clear();
            for task in &mut state.tasks {
                end_item(&mut task.status, &mut task.ended, now);
                for action in &mut task.actions {
                    if action.status == Status::Running {
                        action.error = error.clone();
                    }
                    end_item(&mut action.status, &mut action.ended, now);
                }
            }
            summary = Some(state_json(state, now));
        });
        // `summary` is `None` if the job already ended.
        if let (Some(inner), Some(state)) = (&self.inner, summary) {
            inner.warn_on(run_summary::write(&inner.dir, &state));
        }
    }

    fn now(&self) -> DateTime<FixedOffset> {
        match &self.inner {
            Some(inner) => (inner.clock)(),
            None => DateTime::UNIX_EPOCH.fixed_offset(),
        }
    }

    fn task_id(&self, index: usize) -> String {
        match &self.inner {
            Some(inner) => inner.lock().tasks[index].id.clone(),
            None => String::new(),
        }
    }

    /// Applies `change` to the state, appends `event` to the events file,
    /// and writes the state. A failed write prints one warning to stderr,
    /// and the job goes on.
    ///
    /// The lock covers the change and both writes, because the signal
    /// watcher thread can end the job while the executor reports. After
    /// the job ended, a report changes nothing.
    fn update(&self, mut event: Value, change: impl FnOnce(&mut State)) {
        let Some(inner) = &self.inner else {
            return;
        };
        let now = (inner.clock)();
        let mut state = inner.lock();
        if state.ended.is_some() {
            return;
        }
        change(&mut state);
        let mut line = json!({"time": timestamp(now)});
        if let (Some(line), Some(event)) = (line.as_object_mut(), event.as_object_mut()) {
            line.append(event);
        }
        let result = inner
            .append_event(&line)
            .and_then(|()| inner.write_state(&state));
        drop(state);
        inner.warn_on(result);
    }

    /// Applies `change` to an action, and wakes the writer thread. After
    /// the job ended, it changes nothing.
    fn action_update(&self, task: usize, action: usize, change: impl FnOnce(&mut ActionState)) {
        let Some(inner) = &self.inner else {
            return;
        };
        let mut state = inner.lock();
        if state.ended.is_some() {
            return;
        }
        change(&mut state.tasks[task].actions[action]);
        drop(state);
        *lock_flag(&inner.dirty) = true;
        inner.wake.notify_one();
    }
}

/// The progress of one action, for the code that runs it. A handle from
/// [`ActionProgress::disabled`] only keeps the mark of
/// [`ActionProgress::mark_time_up`], because the executor needs it also
/// without a run directory.
#[derive(Debug, Clone, Default)]
pub struct ActionProgress {
    progress: Progress,
    task: usize,
    action: usize,
    /// Shared by the clones of the handle.
    time_up: Arc<AtomicBool>,
}

impl ActionProgress {
    /// A handle that reports nothing.
    pub fn disabled() -> Self {
        ActionProgress::default()
    }

    /// Whether the handle reports. An agent can skip the work of a report,
    /// such as an estimate of the context, if it does not.
    pub fn is_enabled(&self) -> bool {
        self.progress.inner.is_some()
    }

    /// The action starts.
    pub fn start(&self) {
        self.progress.action_started(self.task, self.action);
    }

    /// The action ended with `result`: `Ok` or the error. It changes
    /// nothing if the action does not run.
    pub fn end(&self, result: Result<(), &str>) {
        self.progress
            .end_action(self.task, self.action, result, self.is_time_up());
    }

    /// The agent of the action used its time limit, and the action returns
    /// what the agent has. The action and its task then get the status
    /// `time_up` in place of `succeeded`.
    pub fn mark_time_up(&self) {
        self.time_up.store(true, Ordering::SeqCst);
    }

    /// Whether the agent of the action used its time limit.
    pub fn is_time_up(&self) -> bool {
        self.time_up.load(Ordering::SeqCst)
    }

    /// Applies `change` to the agent state of the action. The writer
    /// thread writes it within [`WRITE_INTERVAL`].
    pub fn agent(&self, change: impl FnOnce(&mut AgentState)) {
        self.progress
            .action_update(self.task, self.action, |state| state.change_agent(change));
    }

    /// Applies `change` to the usage of the action. The tokens of
    /// [`AgentState::tokens`] count without it.
    pub fn usage(&self, change: impl FnOnce(&mut AgentUsage)) {
        self.progress
            .action_update(self.task, self.action, |state| {
                change(state.usage.get_or_insert_with(AgentUsage::default));
            });
    }

    /// A run of an agent with the model ID `model` starts, with 0 tokens.
    pub fn agent_run_started(&self, model: Option<&str>) {
        self.agent(|agent| agent.tokens = 0);
        self.usage(|usage| {
            usage.agent_runs += 1;
            if let Some(model) = model {
                usage.model = Some(model.to_string());
            }
        });
    }

    /// The agent calls the tool `name`.
    pub fn tool_called(&self, name: &str) {
        self.agent(|agent| {
            agent.tool_calls += 1;
            agent.last_tool = Some(name.to_string());
            if agent.recent_tools.len() == MAX_RECENT_TOOLS {
                agent.recent_tools.pop_front();
            }
            agent.recent_tools.push_back(name.to_string());
        });
        self.usage(|usage| usage.tools.entry(name.to_string()).or_default().calls += 1);
    }

    /// A call of the tool `name` failed.
    pub fn tool_failed(&self, name: &str) {
        self.usage(|usage| usage.tools.entry(name.to_string()).or_default().failed += 1);
    }

    /// The guard or the approver did not allow a call of the tool `name`.
    pub fn tool_denied(&self, name: &str) {
        self.usage(|usage| usage.tools.entry(name.to_string()).or_default().denied += 1);
    }

    /// Writes `text`, the handoff of round `round` of a long loop, to
    /// `handoff-<task>-<action>-<round>.md` in the run directory. The task
    /// and the action are numbers from 1. A failed write prints one warning.
    pub fn write_handoff(&self, round: u32, text: &str) {
        let Some(inner) = &self.progress.inner else {
            return;
        };
        let name = format!("handoff-{}-{}-{round}.md", self.task + 1, self.action + 1);
        inner.warn_on(fs::write(inner.dir.join(name), format!("{text}\n")));
    }

    /// Applies `change` to the agent state of the action, and writes the
    /// event `event` with the fields `fields` (a JSON object) and the state
    /// at once.
    pub fn agent_event(&self, event: &str, fields: Value, change: impl FnOnce(&mut AgentState)) {
        if !self.is_enabled() {
            return;
        }
        let (task, action) = (self.task, self.action);
        let mut line = json!({
            "event": event,
            "task": self.progress.task_id(task),
            "action": action,
        });
        if let (Some(line), Value::Object(mut fields)) = (line.as_object_mut(), fields) {
            line.append(&mut fields);
        }
        self.progress.update(line, |state| {
            state.tasks[task].actions[action].change_agent(change);
        });
    }
}

/// Locks a flag. A panic with the lock leaves a valid flag.
fn lock_flag(flag: &Mutex<bool>) -> std::sync::MutexGuard<'_, bool> {
    flag.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts the writer thread of a run. It waits until the state has
/// changes, writes the state, and then waits [`WRITE_INTERVAL`]. It stops
/// when the last handle of the run is gone.
fn spawn_writer(inner: Weak<Inner>) {
    thread::spawn(move || {
        loop {
            let Some(strong) = inner.upgrade() else {
                return;
            };
            let dirty = {
                let flag = lock_flag(&strong.dirty);
                // The timeout lets the thread see that the run is gone.
                let (mut flag, _) = strong
                    .wake
                    .wait_timeout_while(flag, Duration::from_secs(1), |dirty| !*dirty)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                std::mem::take(&mut *flag)
            };
            if dirty {
                let result = strong.write_state(&strong.lock());
                strong.warn_on(result);
            }
            drop(strong);
            thread::sleep(WRITE_INTERVAL);
        }
    });
}

impl Inner {
    /// Prints one warning for the first failed write. The job goes on.
    fn warn_on(&self, result: io::Result<()>) {
        if let Err(error) = result
            && !self.warned.swap(true, Ordering::SeqCst)
        {
            crate::printer::print_warning(&format!(
                "cannot write the progress of the job to {}: {error}",
                self.dir.display()
            ));
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // A panic with the lock leaves a state that is still valid JSON.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Writes `state` to a temporary file, and renames it to
    /// [`STATE_FILE`].
    fn write_state(&self, state: &State) -> io::Result<()> {
        let json = state_json(state, (self.clock)());
        let text = serde_json::to_string_pretty(&json).map_err(io::Error::other)?;
        let tmp = self.dir.join(format!("{STATE_FILE}.tmp"));
        fs::write(&tmp, text + "\n")?;
        fs::rename(&tmp, self.dir.join(STATE_FILE))
    }

    fn append_event(&self, line: &Value) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(EVENTS_FILE))?;
        // One write for each line, so that lines do not mix.
        file.write_all(format!("{line}\n").as_bytes())
    }
}

fn reset_actions(task: &mut TaskState) {
    for action in &mut task.actions {
        action.status = Status::Pending;
        action.started = None;
        action.ended = None;
        action.error = None;
        action.agent = None;
        action.usage = None;
    }
}

/// At the end of the job: a pending item becomes `not_run`, and a running
/// item fails at `now`.
fn end_item(
    status: &mut Status,
    ended: &mut Option<DateTime<FixedOffset>>,
    now: DateTime<FixedOffset>,
) {
    match status {
        Status::Pending => *status = Status::NotRun,
        Status::Running => {
            *status = Status::Failed;
            *ended = Some(now);
        }
        _ => {}
    }
}

/// Makes a new directory `<stem>` in `base`, or `<stem>-2`, `<stem>-3` and
/// so on if it exists. Returns its name and its path.
fn new_run_dir(base: &Path, stem: &str) -> io::Result<(String, PathBuf)> {
    for n in 1u32.. {
        let id = match n {
            1 => stem.to_string(),
            n => format!("{stem}-{n}"),
        };
        let dir = base.join(&id);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok((id, dir)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!("a run directory name is free")
}

/// A date and time in RFC 3339, with seconds, as in
/// `2026-11-30T09:15:02+01:00`.
pub fn timestamp(time: DateTime<FixedOffset>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// The whole seconds from `started` to `ended`, or to `now` if the item
/// did not end. `None` if the item did not start.
fn elapsed(
    started: Option<DateTime<FixedOffset>>,
    ended: Option<DateTime<FixedOffset>>,
    now: DateTime<FixedOffset>,
) -> Value {
    match started {
        Some(started) => json!((ended.unwrap_or(now) - started).num_seconds().max(0)),
        None => Value::Null,
    }
}

fn optional_time(time: Option<DateTime<FixedOffset>>) -> Value {
    time.map_or(Value::Null, |time| json!(timestamp(time)))
}

/// The JSON object of `task` at `now`.
fn task_json(task: &TaskState, now: DateTime<FixedOffset>) -> Value {
    let actions: Vec<Value> = task
        .actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let mut json = json!({
                "index": index,
                "action": action.action,
                "status": action.status.as_str(),
                "started_at": optional_time(action.started),
                "ended_at": optional_time(action.ended),
                "elapsed_s": elapsed(action.started, action.ended, now),
            });
            if let Some(error) = &action.error {
                json["error"] = json!(error);
            }
            if let Some(agent) = &action.agent {
                json["agent"] = agent.to_json();
            }
            if let Some(usage) = &action.usage {
                json["usage"] = usage.to_json();
            }
            json
        })
        .collect();
    json!({
        "id": task.id,
        "status": task.status.as_str(),
        "attempts": task.attempts,
        "started_at": optional_time(task.started),
        "attempt_started_at": optional_time(task.attempt_started),
        "ended_at": optional_time(task.ended),
        "elapsed_s": elapsed(task.started, task.ended, now),
        "actions": actions,
    })
}

/// The JSON document of `state` at `now`.
fn state_json(state: &State, now: DateTime<FixedOffset>) -> Value {
    let tasks: Vec<Value> = state
        .tasks
        .iter()
        .map(|task| task_json(task, now))
        .collect();
    json!({
        "schema": SCHEMA_VERSION,
        "run_id": state.run_id,
        "pid": state.pid,
        "job": state.job,
        "file": state.file,
        "status": state.status.as_str(),
        "started_at": timestamp(state.started),
        "ended_at": optional_time(state.ended),
        "elapsed_s": elapsed(Some(state.started), state.ended, now),
        "restarts": state.restarts,
        "cpu": cpu_json(),
        "tasks": tasks,
        "next": state.next,
    })
}

/// The CPU time in seconds of this process and of its child processes that
/// ended, or `null` on a system without `getrusage`. A child that still
/// runs does not count yet.
fn cpu_json() -> Value {
    #[cfg(unix)]
    {
        let (mut user, mut system) = (0.0, 0.0);
        for who in [libc::RUSAGE_SELF, libc::RUSAGE_CHILDREN] {
            // SAFETY: `rusage` has only numbers, so zeros are valid, and
            // `getrusage` only writes to it.
            let usage = unsafe {
                let mut usage: libc::rusage = std::mem::zeroed();
                if libc::getrusage(who, &mut usage) != 0 {
                    return Value::Null;
                }
                usage
            };
            let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
            user += seconds(usage.ru_utime);
            system += seconds(usage.ru_stime);
        }
        json!({
            "user_s": run_summary::round_seconds(user),
            "system_s": run_summary::round_seconds(system),
        })
    }
    #[cfg(not(unix))]
    Value::Null
}

/// Whether the process `pid` exists. On a system without signals, it is
/// always true.
pub fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 only asks whether the process exists.
        let result = unsafe { libc::kill(pid, 0) };
        result == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// The IDs of the runs in `base` that have a state file, oldest first.
/// The ID starts with the start time, so the names sort by time.
pub fn list_runs(base: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(base) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join(STATE_FILE).is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    ids.sort();
    ids
}

/// Reads the state of the run `id` in `base`, at `now`.
///
/// If the state is `running` and `alive` says that its process does not
/// exist, the status becomes `stale`. For a running job, the elapsed time
/// of the job and of each running task and action counts to `now`.
pub fn read_state(
    base: &Path,
    id: &str,
    now: DateTime<FixedOffset>,
    alive: impl Fn(u32) -> bool,
) -> Result<Value, String> {
    let path = base.join(id).join(STATE_FILE);
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut state: Value = serde_json::from_str(&text)
        .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
    if state["status"] != Status::Running.as_str() {
        return Ok(state);
    }
    let pid = state["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok());
    if !pid.is_some_and(alive) {
        state["status"] = json!(Status::Stale.as_str());
        return Ok(state);
    }
    refresh_elapsed(&mut state, now);
    if let Some(tasks) = state["tasks"].as_array_mut() {
        for task in tasks {
            if task["status"] == Status::Running.as_str() {
                refresh_elapsed(task, now);
            }
            if let Some(actions) = task["actions"].as_array_mut() {
                for action in actions {
                    if action["status"] == Status::Running.as_str() {
                        refresh_elapsed(action, now);
                    }
                }
            }
        }
    }
    Ok(state)
}

/// Sets `elapsed_s` of `item` to the seconds from its `started_at` to
/// `now`.
fn refresh_elapsed(item: &mut Value, now: DateTime<FixedOffset>) {
    let started = item["started_at"]
        .as_str()
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok());
    if let Some(started) = started {
        item["elapsed_s"] = json!((now - started).num_seconds().max(0));
    }
}

/// The exit status of `atama status` for a state: 0 for a running or
/// succeeded job, 1 for each other job.
pub fn exit_code(state: &Value) -> u8 {
    let status = state["status"].as_str().and_then(Status::parse);
    match status {
        Some(Status::Running | Status::Succeeded) => 0,
        _ => 1,
    }
}

/// One line of `atama status --list`: the ID, the status, the elapsed
/// seconds and the name of the job.
pub fn list_line(state: &Value) -> String {
    let elapsed = state["elapsed_s"]
        .as_i64()
        .map_or_else(|| "-".to_string(), |seconds| format!("{seconds}s"));
    format!(
        "{}  {}  {}  {}",
        state["run_id"].as_str().unwrap_or("?"),
        state["status"].as_str().unwrap_or("?"),
        elapsed,
        state["job"].as_str().unwrap_or("")
    )
}

/// Removes the oldest runs in `base`, so that at most `keep` runs stay.
/// It never removes the run `current`, or a run whose state is `running`
/// and whose process exists (`alive`).
pub fn prune(base: &Path, keep: usize, current: &str, alive: impl Fn(u32) -> bool) {
    let ids = list_runs(base);
    let mut extra = ids.len().saturating_sub(keep);
    for id in ids {
        if extra == 0 {
            break;
        }
        if id == current {
            continue;
        }
        let now = DateTime::UNIX_EPOCH.fixed_offset();
        let running = read_state(base, &id, now, &alive)
            .is_ok_and(|state| state["status"] == Status::Running.as_str());
        if running {
            continue;
        }
        if fs::remove_dir_all(base.join(&id)).is_ok() {
            extra -= 1;
        }
    }
}
