//! Sequential job executor.
//!
//! Tasks run one at a time in the order they appear in the job. Before each
//! task its `begin_if` condition is checked against the tasks that already ran;
//! if it is not met the task is skipped. If the file of its
//! `skip_if: exist(<file>)` condition exists, or the file of its
//! `skip_if: exists-nonempty(<file>)` condition is not empty, the task does
//! not run. It succeeds with the content of the file as its output, and no
//! hook runs.
//! After a task finishes, its `if_succeed` or `if_fail` hook runs.
//!
//! Each action gets the output of the action before it as its input. The
//! first action of a task gets the output of the last task that succeeded.
//!
//! The actions of an `actions-parallel` task run at the same time, at most
//! `max` of them with `actions-parallel:max=<n>`, and each gets the input of
//! the task. Such a task passes no output on, so the next
//! task gets an empty input.

use std::fmt;
use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::actor::Actor;
use crate::job::{Event, Hook, Job, Task, Trigger};
use crate::printer::{FAIL, format_hook, paint};
use crate::progress::{ActionProgress, Progress};

/// How many times a `restart` hook may restart a job before it gives up.
pub const DEFAULT_MAX_RESTARTS: u32 = 3;

/// Runs a single action.
pub trait ActionRunner {
    /// Runs the action with `input`, the output of the previous action or
    /// task. Returns the action's output, or an error message if it failed.
    fn run(&mut self, action: &Actor, input: &str) -> Result<String, String>;

    /// Runs the action as [`ActionRunner::run`] does, and reports its
    /// progress, such as the steps of an agent, to `progress`. The executor
    /// reports the start and the end of the action. The default ignores
    /// `progress`.
    fn run_reported(
        &mut self,
        action: &Actor,
        input: &str,
        progress: &ActionProgress,
    ) -> Result<String, String> {
        let _ = progress;
        self.run(action, input)
    }

    /// Runs `actions` as [`ActionRunner::run_parallel`] does, and reports
    /// the progress of each one to the handle at the same index of
    /// `progress`. The executor reports the end of each action that the
    /// runner did not end. The default reports the start of all actions,
    /// then runs them with [`ActionRunner::run_parallel`].
    fn run_parallel_reported(
        &mut self,
        actions: &[Actor],
        input: &str,
        max: Option<usize>,
        progress: &[ActionProgress],
    ) -> Vec<Result<String, String>> {
        for handle in progress {
            handle.start();
        }
        self.run_parallel(actions, input, max)
    }

    /// Runs `actions` at the same time, each with `input`, and returns their
    /// results in the order of `actions`. At most `max` actions run at the
    /// same time, or all of them if `max` is `None`. The default runs them
    /// one after the other with [`ActionRunner::run`].
    fn run_parallel(
        &mut self,
        actions: &[Actor],
        input: &str,
        max: Option<usize>,
    ) -> Vec<Result<String, String>> {
        let _ = max;
        actions
            .iter()
            .map(|action| self.run(action, input))
            .collect()
    }
}

impl<R: ActionRunner + ?Sized> ActionRunner for &mut R {
    fn run(&mut self, action: &Actor, input: &str) -> Result<String, String> {
        (**self).run(action, input)
    }

    fn run_reported(
        &mut self,
        action: &Actor,
        input: &str,
        progress: &ActionProgress,
    ) -> Result<String, String> {
        (**self).run_reported(action, input, progress)
    }

    fn run_parallel_reported(
        &mut self,
        actions: &[Actor],
        input: &str,
        max: Option<usize>,
        progress: &[ActionProgress],
    ) -> Vec<Result<String, String>> {
        (**self).run_parallel_reported(actions, input, max, progress)
    }

    fn run_parallel(
        &mut self,
        actions: &[Actor],
        input: &str,
        max: Option<usize>,
    ) -> Vec<Result<String, String>> {
        (**self).run_parallel(actions, input, max)
    }
}

/// Runner that carries out each action with [`Actor::act_with`].
#[derive(Debug, Default)]
pub struct ActorRunner {
    debug: bool,
}

impl ActorRunner {
    /// Sets whether agent actions write their requests, replies and tool
    /// calls to stderr. Off by default.
    pub fn debug(mut self, debug: bool) -> Self {
        self.debug = debug;
        self
    }
}

impl ActorRunner {
    fn act(
        &self,
        action: &Actor,
        input: &str,
        progress: &ActionProgress,
    ) -> Result<String, String> {
        if self.debug {
            action.act_reported(input, Some(&mut io::stderr()), progress)
        } else {
            action.act_reported(input, None, progress)
        }
    }
}

impl ActionRunner for ActorRunner {
    fn run(&mut self, action: &Actor, input: &str) -> Result<String, String> {
        self.act(action, input, &ActionProgress::disabled())
    }

    fn run_reported(
        &mut self,
        action: &Actor,
        input: &str,
        progress: &ActionProgress,
    ) -> Result<String, String> {
        self.act(action, input, progress)
    }

    fn run_parallel(
        &mut self,
        actions: &[Actor],
        input: &str,
        max: Option<usize>,
    ) -> Vec<Result<String, String>> {
        let progress = vec![ActionProgress::disabled(); actions.len()];
        self.run_parallel_reported(actions, input, max, &progress)
    }

    /// Starts `max` threads, or one per action if `max` is `None`. Each
    /// thread takes the next action that has not started, until none is
    /// left, so at most `max` actions run at the same time. Waits for all
    /// of them. A panic in an action stops the job. Each thread reports
    /// the start and the end of its action.
    fn run_parallel_reported(
        &mut self,
        actions: &[Actor],
        input: &str,
        max: Option<usize>,
        progress: &[ActionProgress],
    ) -> Vec<Result<String, String>> {
        let runner = &*self;
        let workers = max.unwrap_or(actions.len()).min(actions.len());
        let next = AtomicUsize::new(0);
        let results: Vec<Mutex<Option<Result<String, String>>>> =
            actions.iter().map(|_| Mutex::new(None)).collect();
        thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        let Some(action) = actions.get(index) else {
                            break;
                        };
                        let handle = &progress[index];
                        crate::signals::wait_if_stopping();
                        handle.start();
                        let result = runner.act(action, input, handle);
                        handle.end(result.as_ref().map(|_| ()).map_err(String::as_str));
                        *results[index]
                            .lock()
                            .expect("no thread panics with the lock") = Some(result);
                    }
                });
            }
        });
        results
            .into_iter()
            .map(|slot| {
                slot.into_inner()
                    .expect("no thread panics with the lock")
                    .expect("a thread ran every action")
            })
            .collect()
    }
}

/// Runner for a dry run: it runs nothing. Every action succeeds and passes
/// its input through as its output. The executor still logs each action.
#[derive(Debug, Default)]
pub struct DryRunner;

impl ActionRunner for DryRunner {
    fn run(&mut self, _action: &Actor, input: &str) -> Result<String, String> {
        Ok(input.to_string())
    }
}

/// Final state of a task after the job ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    /// The job stopped before reaching the task.
    NotRun,
    /// The task's `begin_if` condition was not met.
    Skipped,
    Succeeded,
    /// An `autonomous` agent of the task used its time limit, and no action
    /// failed. The job goes on as after [`TaskStatus::Succeeded`].
    TimeUp,
    /// The task failed, after any retries.
    Failed,
}

impl TaskStatus {
    /// Whether the task counts as a success, for the hooks and the
    /// `begin_if` conditions.
    pub fn is_success(self) -> bool {
        matches!(self, TaskStatus::Succeeded | TaskStatus::TimeUp)
    }
}

/// What a task that did not fail passes on.
struct TaskOutput {
    text: String,
    /// Whether an agent of the task used its time limit.
    time_up: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskReport {
    pub id: String,
    pub status: TaskStatus,
    /// Number of times the task ran, including retries.
    pub attempts: u32,
}

/// How the job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobOutcome {
    /// Every task either ran or was skipped.
    Completed,
    /// A `die` hook stopped the job.
    Died,
    /// A `restart` hook fired after the restart limit was used up.
    RestartLimitReached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobReport {
    pub outcome: JobOutcome,
    /// Number of times the job was restarted.
    pub restarts: u32,
    /// Task results from the last run through the job, in job order.
    pub tasks: Vec<TaskReport>,
}

impl JobReport {
    /// True if the job completed and no task ended in failure.
    pub fn succeeded(&self) -> bool {
        self.outcome == JobOutcome::Completed
            && self
                .tasks
                .iter()
                .all(|task| task.status != TaskStatus::Failed)
    }
}

/// What the job should do after a pass over its tasks.
enum Pass {
    Completed,
    Died,
    Restart,
}

/// Runs a job's tasks in order, writing a progress log to `out`.
pub struct Executor<'a, R, W> {
    job: &'a Job,
    runner: R,
    out: W,
    max_restarts: u32,
    color: bool,
    /// Returns the timestamp in front of each task line, if set.
    clock: Option<Box<dyn FnMut() -> String + 'a>>,
    /// Receives the start and the end of each task and action.
    progress: Progress,
}

impl<'a, R: ActionRunner, W: Write> Executor<'a, R, W> {
    pub fn new(job: &'a Job, runner: R, out: W) -> Self {
        Executor {
            job,
            runner,
            out,
            max_restarts: DEFAULT_MAX_RESTARTS,
            color: false,
            clock: None,
            progress: Progress::disabled(),
        }
    }

    /// Reports the start and the end of each task and action to
    /// `progress`, for `atama status`. Off by default.
    pub fn progress(mut self, progress: Progress) -> Self {
        self.progress = progress;
        self
    }

    /// Writes the text that `clock` returns, and a space, in front of each
    /// line of a task, for example `2026-10-24 09:15:02 [Build] start`.
    /// Off by default. [`crate::local_timestamp`] is the usual clock.
    pub fn timestamps(mut self, clock: impl FnMut() -> String + 'a) -> Self {
        self.clock = Some(Box::new(clock));
        self
    }

    /// Sets whether the log shows failures in red, using ANSI escape codes.
    /// Off by default.
    pub fn color(mut self, color: bool) -> Self {
        self.color = color;
        self
    }

    /// Sets how many times a `restart` hook may restart the job.
    pub fn max_restarts(mut self, max_restarts: u32) -> Self {
        self.max_restarts = max_restarts;
        self
    }

    /// Runs the job. Only fails if writing the log fails.
    pub fn run(&mut self) -> io::Result<JobReport> {
        let mut restarts = 0;
        loop {
            let mut tasks: Vec<TaskReport> = self
                .job
                .tasks
                .iter()
                .map(|task| TaskReport {
                    id: task.id.clone(),
                    status: TaskStatus::NotRun,
                    attempts: 0,
                })
                .collect();

            self.progress.pass_started(restarts);
            let outcome = match self.run_pass(&mut tasks)? {
                Pass::Completed => JobOutcome::Completed,
                Pass::Died => JobOutcome::Died,
                Pass::Restart if restarts < self.max_restarts => {
                    restarts += 1;
                    writeln!(
                        self.out,
                        "restarting job ({restarts} of {})",
                        self.max_restarts
                    )?;
                    continue;
                }
                Pass::Restart => {
                    writeln!(
                        self.out,
                        "restart limit of {} reached, stopping job",
                        self.max_restarts
                    )?;
                    JobOutcome::RestartLimitReached
                }
            };

            let report = JobReport {
                outcome,
                restarts,
                tasks,
            };
            // After a signal, the job did not fail or succeed: the watcher
            // thread writes `stopped`, and stops Atama.
            crate::signals::wait_if_stopping();
            self.progress.finish(&report);
            let result = if report.succeeded() {
                "succeeded"
            } else {
                "failed"
            };
            writeln!(self.out, "job {result}")?;
            return Ok(report);
        }
    }

    /// Runs every task once, in order, and reports what the job should do next.
    /// Output from the last task is passed on to the next task.
    fn run_pass(&mut self, reports: &mut [TaskReport]) -> io::Result<Pass> {
        let job = self.job;
        // Output of the last task that succeeded, passed to the next task.
        let mut last_output = String::new();
        for (index, task) in job.tasks.iter().enumerate() {
            if !should_begin(&task.begin_if, index, reports) {
                self.log(format_args!("[{}] skipped (begin_if not met)", task.id))?;
                reports[index].status = TaskStatus::Skipped;
                self.report_next(reports, None);
                self.progress.task_ended(index, TaskStatus::Skipped, 0);
                continue;
            }

            if let Some(condition) = task.skip_if.as_ref().filter(|c| c.is_met()) {
                let path = condition.path();
                match std::fs::read_to_string(path) {
                    Ok(content) => {
                        let line = format!(
                            "[{}] skipped ({}), its content is the output",
                            task.id,
                            condition.describe()
                        );
                        self.log(line)?;
                        last_output = content;
                        reports[index].status = TaskStatus::Succeeded;
                    }
                    Err(error) => {
                        let line = format!("[{}] failed: cannot read `{path}`: {error}", task.id);
                        self.log(paint(self.color, FAIL, &line))?;
                        reports[index].status = TaskStatus::Failed;
                    }
                }
                self.report_next(reports, None);
                self.progress.task_ended(index, reports[index].status, 0);
                continue;
            }

            self.report_next(reports, Some(index));
            let (status, attempts, output) = self.run_task(index, task, &last_output)?;
            if task.parallel {
                // An `actions-parallel` task passes no output on.
                last_output.clear();
            } else if let Some(output) = output {
                last_output = output;
            }
            reports[index].status = status;
            reports[index].attempts = attempts;
            self.report_next(reports, None);
            self.progress.task_ended(index, status, attempts);

            let hook = if status.is_success() {
                &task.if_succeed
            } else {
                &task.if_fail
            };
            match hook {
                None => {}
                Some(Hook::Die) => {
                    self.log(format_args!("[{}] hook: die, stopping job", task.id))?;
                    return Ok(Pass::Died);
                }
                Some(Hook::Restart) => {
                    self.log(format_args!("[{}] hook: restart", task.id))?;
                    return Ok(Pass::Restart);
                }
                // Retries already happened in `run_task`.
                Some(Hook::Retry(_)) => {}
                Some(hook) => {
                    self.log(format_args!(
                        "[{}] hook: {} (not implemented yet)",
                        task.id,
                        format_hook(hook)
                    ))?;
                }
            }
        }
        Ok(Pass::Completed)
    }

    /// Runs a task, retrying up to N times if its `if_fail` hook is `retry=N`.
    /// Returns the final status, the number of attempts, and the task's output
    /// if it succeeded.
    fn run_task(
        &mut self,
        index: usize,
        task: &Task,
        input: &str,
    ) -> io::Result<(TaskStatus, u32, Option<String>)> {
        let retries = match task.if_fail {
            Some(Hook::Retry(retries)) => retries,
            _ => 0,
        };

        for attempt in 0..=retries {
            if attempt == 0 {
                self.log(format_args!("[{}] start", task.id))?;
            } else {
                self.log(format_args!("[{}] retry {attempt} of {retries}", task.id))?;
            }
            // After a signal, no new task starts, and the state does not
            // say that it started.
            crate::signals::wait_if_stopping();
            self.progress.task_started(index, attempt + 1);

            let result = if task.parallel {
                self.run_parallel_actions(index, task, input)?
            } else {
                self.run_actions(index, task, input)?
            };
            match result {
                Ok(output) => {
                    let (status, result) = if output.time_up {
                        let result = "time_up: an agent used its time limit, the job goes on \
                                      with its results";
                        (TaskStatus::TimeUp, result)
                    } else {
                        (TaskStatus::Succeeded, "succeeded")
                    };
                    self.log(format_args!("[{}] {result}", task.id))?;
                    return Ok((status, attempt + 1, Some(output.text)));
                }
                Err(message) => {
                    let line = format!("[{}] failed: {message}", task.id);
                    let line = paint(self.color, FAIL, &line);
                    self.log(line)?;
                }
            }
        }
        Ok((TaskStatus::Failed, retries + 1, None))
    }

    /// Runs the task's actions in order, stopping at the first failure.
    /// Logs each line of an action's output with a `| ` prefix.
    /// Each action gets the previous action's output, and the first gets
    /// `input`. Returns the last output, which is `input` if there are no
    /// actions.
    fn run_actions(
        &mut self,
        index: usize,
        task: &Task,
        input: &str,
    ) -> io::Result<Result<TaskOutput, String>> {
        let mut output = input.to_string();
        let mut time_up = false;
        for (number, action) in task.actions.iter().enumerate() {
            let command = action.to_string();
            self.log(format_args!("[{}] $ {command}", task.id))?;
            crate::signals::wait_if_stopping();
            let handle = self.progress.action(index, number);
            handle.start();
            let result = self.runner.run_reported(action, &output, &handle);
            handle.end(result.as_ref().map(|_| ()).map_err(String::as_str));
            time_up |= handle.is_time_up();
            match result {
                Ok(next) => {
                    for line in next.lines() {
                        self.log(format_args!("[{}] | {line}", task.id))?;
                    }
                    output = next;
                }
                Err(message) => return Ok(Err(format!("`{command}`: {message}"))),
            }
        }
        Ok(Ok(TaskOutput {
            text: output,
            time_up,
        }))
    }

    /// Runs the task's actions at the same time, each with `input`, and waits
    /// for all of them. Then logs each action and its output, in the order
    /// of the task. A failed action gets its error right under its own
    /// command, on a line with a `! ` prefix, so that each error stays with
    /// its action. Fails if any action fails, with the errors of all failed
    /// actions. Returns an empty output, because the task passes no output
    /// on.
    fn run_parallel_actions(
        &mut self,
        index: usize,
        task: &Task,
        input: &str,
    ) -> io::Result<Result<TaskOutput, String>> {
        let limit = task
            .max_parallel
            .map_or(String::new(), |max| format!(", at most {max} at a time"));
        self.log(format_args!(
            "[{}] running {} actions in parallel{limit}",
            task.id,
            task.actions.len()
        ))?;
        let handles: Vec<ActionProgress> = (0..task.actions.len())
            .map(|number| self.progress.action(index, number))
            .collect();
        let results =
            self.runner
                .run_parallel_reported(&task.actions, input, task.max_parallel, &handles);
        for (handle, result) in handles.iter().zip(&results) {
            handle.end(result.as_ref().map(|_| ()).map_err(String::as_str));
        }
        let mut errors = Vec::new();
        for (action, result) in task.actions.iter().zip(results) {
            let command = action.to_string();
            self.log(format_args!("[{}] $ {command}", task.id))?;
            match result {
                Ok(output) => {
                    for line in output.lines() {
                        self.log(format_args!("[{}] | {line}", task.id))?;
                    }
                }
                Err(message) => {
                    let line = format!("[{}] ! {message}", task.id);
                    self.log(paint(self.color, FAIL, &line))?;
                    errors.push(format!("`{command}`: {message}"));
                }
            }
        }
        if errors.is_empty() {
            Ok(Ok(TaskOutput {
                text: String::new(),
                time_up: handles.iter().any(ActionProgress::is_time_up),
            }))
        } else {
            Ok(Err(errors.join("; ")))
        }
    }

    /// Sets the pending tasks that can still run, for the next report.
    /// `running` is the index of the task that runs now, if one runs.
    fn report_next(&self, reports: &[TaskReport], running: Option<usize>) {
        self.progress
            .set_next(next_tasks(self.job, reports, running));
    }

    /// Writes one line of a task, after the timestamp if timestamps are on.
    fn log(&mut self, line: impl fmt::Display) -> io::Result<()> {
        match self.clock.as_mut().map(|clock| clock()) {
            Some(now) => writeln!(self.out, "{now} {line}"),
            None => writeln!(self.out, "{line}"),
        }
    }
}

/// Checks a task's `begin_if` condition against the tasks that already ran.
///
/// Tasks run in order, so a `task(id)` condition that points at a later task
/// is never met.
fn should_begin(trigger: &Trigger, index: usize, reports: &[TaskReport]) -> bool {
    match trigger {
        Trigger::PrevTask(event) => index == 0 || event_happened(reports[index - 1].status, *event),
        Trigger::Task { id, on } => reports
            .iter()
            .find(|report| report.id == *id)
            .is_some_and(|report| event_happened(report.status, *on)),
    }
}

/// The IDs of the tasks that did not run yet in this pass, and whose
/// `begin_if` condition can still be met. `running` is the index of the
/// task that runs now, if one runs. Its result is not known, so each
/// condition on it can still be met.
///
/// A task that did not run yet and cannot run is skipped later. So a
/// condition on it is never met.
pub fn next_tasks(job: &Job, reports: &[TaskReport], running: Option<usize>) -> Vec<String> {
    let mut may_run = vec![false; job.tasks.len()];
    let can_happen = |may_run: &[bool], index: usize, event: Event| {
        if Some(index) == running {
            return true;
        }
        match reports[index].status {
            TaskStatus::NotRun => may_run[index],
            status => event_happened(status, event),
        }
    };
    for (index, task) in job.tasks.iter().enumerate() {
        if Some(index) == running || reports[index].status != TaskStatus::NotRun {
            continue;
        }
        may_run[index] = match &task.begin_if {
            Trigger::PrevTask(event) => index == 0 || can_happen(&may_run, index - 1, *event),
            Trigger::Task { id, on } => job.tasks[..index]
                .iter()
                .position(|other| other.id == *id)
                .is_some_and(|other| can_happen(&may_run, other, *on)),
        };
    }
    job.tasks
        .iter()
        .zip(may_run)
        .filter(|(_, may_run)| *may_run)
        .map(|(task, _)| task.id.clone())
        .collect()
}

fn event_happened(status: TaskStatus, event: Event) -> bool {
    match event {
        Event::Succeed => status.is_success(),
        Event::Fail => status == TaskStatus::Failed,
        Event::SucceedOrFail | Event::Begin => status.is_success() || status == TaskStatus::Failed,
    }
}
