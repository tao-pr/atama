//! Tests of the progress of a job run (`src/progress.rs`) and of the
//! reports of the executor.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use atama::executor::next_tasks;
use atama::progress::{
    self, ActionProgress, AgentState, Clock, DEFAULT_STATE_DIR, EVENTS_FILE, MAX_CHECK_CHARS,
    STATE_DIR_VAR, STATE_FILE, Status,
};
use atama::{
    ActionRunner, Actor, ActorRunner, Executor, JobOutcome, JobReport, Progress, TaskReport,
    TaskStatus, parse_job,
};
use chrono::{DateTime, Duration, FixedOffset};
use serde_json::Value;

/// An empty directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atama-progress-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Removes the directory of a test. The writer thread of a run can still
/// write the state for a moment, so a failed removal tries again.
fn remove_dir(dir: &std::path::Path) {
    for _ in 0..20 {
        if fs::remove_dir_all(dir).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    fs::remove_dir_all(dir).unwrap();
}

fn time(text: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

/// A clock that starts at 2026-11-30 09:15:02 +01:00, and goes 1 second
/// forward at each call.
fn ticking_clock() -> Clock {
    let now = Mutex::new(time("2026-11-30T09:15:02+01:00"));
    Arc::new(move || {
        let mut now = now.lock().unwrap();
        let current = *now;
        *now += Duration::seconds(1);
        current
    })
}

/// A clock that always returns `text`.
fn fixed_clock(text: &str) -> Clock {
    let now = time(text);
    Arc::new(move || now)
}

/// Runner whose `bash <name>` actions succeed, except `bash fail`.
struct Runner;

impl ActionRunner for Runner {
    fn run(&mut self, action: &Actor, input: &str) -> Result<String, String> {
        match action {
            Actor::BashScript { cmd, .. } if cmd == "fail" => Err("it failed".to_string()),
            Actor::BashScript { cmd, .. } => Ok(format!("{input}{cmd} ")),
            other => Ok(other.to_string()),
        }
    }
}

/// Runs `job` with [`Runner`] and a progress in `dir`, and returns the
/// report and the state.
fn run_job(dir: &std::path::Path, job: &str) -> (JobReport, Value) {
    let job = parse_job(job).unwrap();
    let progress = Progress::start_with(dir, &job, "job.md", 20, 4242, ticking_clock()).unwrap();
    let run_dir = progress.dir().unwrap().to_path_buf();
    let mut out = Vec::new();
    let report = Executor::new(&job, Runner, &mut out)
        .progress(progress)
        .run()
        .unwrap();
    let state = fs::read_to_string(run_dir.join(STATE_FILE)).unwrap();
    (report, serde_json::from_str(&state).unwrap())
}

fn statuses(state: &Value) -> Vec<(String, String)> {
    state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| {
            (
                task["id"].as_str().unwrap().to_string(),
                task["status"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn state_dir_uses_the_variable_if_it_is_set() {
    assert_eq!(
        progress::state_dir(|_| None),
        PathBuf::from(DEFAULT_STATE_DIR)
    );
    assert_eq!(
        progress::state_dir(|_| Some(String::new())),
        PathBuf::from(DEFAULT_STATE_DIR)
    );
    let dir = progress::state_dir(|name| (name == STATE_DIR_VAR).then(|| "/tmp/x".to_string()));
    assert_eq!(dir, PathBuf::from("/tmp/x"));
}

#[test]
fn status_names_parse_back() {
    for name in [
        "pending",
        "running",
        "succeeded",
        "failed",
        "skipped",
        "not_run",
        "died",
        "stopped",
        "stale",
    ] {
        assert_eq!(Status::parse(name).unwrap().as_str(), name);
    }
    assert_eq!(Status::parse("unknown"), None);
}

#[test]
fn a_run_gets_an_id_from_its_start_time_and_its_process() {
    let dir = temp_dir("id");
    let job = parse_job("# Job\n## A\n- actions:\n  - bash a\n").unwrap();
    let clock = fixed_clock("2026-11-30T09:15:02+01:00");
    let first = Progress::start_with(&dir, &job, "job.md", 20, 7, clock.clone()).unwrap();
    let second = Progress::start_with(&dir, &job, "job.md", 20, 7, clock).unwrap();

    assert_eq!(first.run_id().unwrap(), "20261130-091502-7");
    assert_eq!(second.run_id().unwrap(), "20261130-091502-7-2");
    assert_eq!(
        progress::list_runs(&dir),
        ["20261130-091502-7", "20261130-091502-7-2"]
    );
    assert!(Progress::disabled().run_id().is_none());
    assert!(Progress::disabled().dir().is_none());
    remove_dir(&dir);
}

#[test]
fn a_new_run_is_running_and_each_task_is_pending() {
    let dir = temp_dir("new");
    let job =
        parse_job("# Job\n## A\n- actions:\n  - bash a\n## B\n- actions:\n  - bash b\n").unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    let state = fs::read_to_string(progress.dir().unwrap().join(STATE_FILE)).unwrap();
    let state: Value = serde_json::from_str(&state).unwrap();

    assert_eq!(state["schema"], 1);
    assert_eq!(state["job"], "Job");
    assert_eq!(state["file"], "job.md");
    assert_eq!(state["pid"], 7);
    assert_eq!(state["status"], "running");
    assert_eq!(state["started_at"], "2026-11-30T09:15:02+01:00");
    assert_eq!(state["ended_at"], Value::Null);
    assert_eq!(
        statuses(&state),
        pairs(&[("A", "pending"), ("B", "pending")])
    );
    assert_eq!(state["tasks"][0]["actions"][0]["action"], "bash a");
    assert_eq!(state["tasks"][0]["elapsed_s"], Value::Null);
    remove_dir(&dir);
}

#[test]
fn a_finished_job_has_the_result_of_each_task_and_action() {
    let dir = temp_dir("finished");
    let (report, state) = run_job(
        &dir,
        "# Job\n## A\n- actions:\n  - bash a\n  - bash b\n\
         ## B\n- begin_if: prev task fail\n- actions:\n  - bash c\n\
         ## C\n- begin_if: task(A) succeed\n- actions:\n  - bash d\n",
    );

    assert!(report.succeeded());
    assert_eq!(state["status"], "succeeded");
    assert_eq!(
        statuses(&state),
        pairs(&[("A", "succeeded"), ("B", "skipped"), ("C", "succeeded")])
    );
    assert_eq!(state["tasks"][0]["attempts"], 1);
    assert_eq!(state["tasks"][0]["actions"][1]["status"], "succeeded");
    assert_eq!(state["tasks"][1]["actions"][0]["status"], "not_run");
    assert_eq!(state["tasks"][1]["started_at"], Value::Null);
    assert!(state["tasks"][0]["elapsed_s"].as_i64().unwrap() > 0);
    assert!(state["ended_at"].is_string());
    assert_eq!(state["next"], serde_json::json!([]));
    remove_dir(&dir);
}

#[test]
fn a_failed_action_has_its_error_and_the_next_actions_do_not_run() {
    let dir = temp_dir("failed");
    let (report, state) = run_job(
        &dir,
        "# Job\n## A\n- actions:\n  - bash fail\n  - bash b\n- if_fail: retry=1\n\
         ## B\n- actions:\n  - bash c\n",
    );

    assert!(!report.succeeded());
    assert_eq!(state["status"], "failed");
    assert_eq!(
        statuses(&state),
        pairs(&[("A", "failed"), ("B", "skipped")])
    );
    let task = &state["tasks"][0];
    assert_eq!(task["attempts"], 2);
    assert_eq!(task["actions"][0]["status"], "failed");
    assert_eq!(task["actions"][0]["error"], "it failed");
    assert_eq!(task["actions"][1]["status"], "not_run");
    remove_dir(&dir);
}

#[test]
fn a_die_hook_ends_the_job_as_died() {
    let dir = temp_dir("died");
    let (report, state) = run_job(
        &dir,
        "# Job\n## A\n- actions:\n  - bash fail\n- if_fail: die\n## B\n- actions:\n  - bash b\n",
    );

    assert_eq!(report.outcome, JobOutcome::Died);
    assert_eq!(state["status"], "died");
    assert_eq!(
        statuses(&state),
        pairs(&[("A", "failed"), ("B", "not_run")])
    );
    remove_dir(&dir);
}

#[test]
fn a_restart_counts_and_starts_the_tasks_again() {
    let dir = temp_dir("restart");
    let job = "# Job\n## A\n- actions:\n  - bash a\n- if_succeed: restart\n";
    let job = parse_job(job).unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    let run_dir = progress.dir().unwrap().to_path_buf();
    let mut out = Vec::new();
    Executor::new(&job, Runner, &mut out)
        .max_restarts(2)
        .progress(progress)
        .run()
        .unwrap();
    let state: Value =
        serde_json::from_str(&fs::read_to_string(run_dir.join(STATE_FILE)).unwrap()).unwrap();

    assert_eq!(state["restarts"], 2);
    assert_eq!(state["status"], "failed");
    let events = fs::read_to_string(run_dir.join(EVENTS_FILE)).unwrap();
    assert_eq!(events.matches("\"pass_started\"").count(), 3);
    remove_dir(&dir);
}

#[test]
fn parallel_actions_each_get_their_result() {
    let dir = temp_dir("parallel");
    let (_, state) = run_job(
        &dir,
        "# Job\n## A\n- actions-parallel:\n  - bash a\n  - bash fail\n  - bash c\n",
    );

    let actions = &state["tasks"][0]["actions"];
    assert_eq!(actions[0]["status"], "succeeded");
    assert_eq!(actions[1]["status"], "failed");
    assert_eq!(actions[1]["error"], "it failed");
    assert_eq!(actions[2]["status"], "succeeded");
    remove_dir(&dir);
}

#[test]
fn skip_if_reports_the_task_as_succeeded_or_failed() {
    let dir = temp_dir("skip-if");
    let present = dir.join("present.txt");
    fs::write(&present, "content").unwrap();
    // A directory exists, but it cannot be read as a file.
    let unreadable = dir.join("unreadable");
    fs::create_dir(&unreadable).unwrap();
    let job = format!(
        "# Job\n## A\n- skip_if: exist({})\n- actions:\n  - bash a\n\
         ## B\n- skip_if: exist({})\n- begin_if: prev task succeed or fail\n- actions:\n  - bash b\n",
        present.display(),
        unreadable.display()
    );
    let state_dir = dir.join("runs");
    let (_, state) = run_job(&state_dir, &job);

    assert_eq!(
        statuses(&state),
        pairs(&[("A", "succeeded"), ("B", "failed")])
    );
    assert_eq!(state["tasks"][0]["actions"][0]["status"], "not_run");
    remove_dir(&dir);
}

#[test]
fn the_events_file_has_one_line_for_each_change() {
    let dir = temp_dir("events");
    let job = parse_job("# Job\n## A\n- actions:\n  - bash fail\n").unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    let run_dir = progress.dir().unwrap().to_path_buf();
    let mut out = Vec::new();
    Executor::new(&job, Runner, &mut out)
        .progress(progress)
        .run()
        .unwrap();
    let events = fs::read_to_string(run_dir.join(EVENTS_FILE)).unwrap();
    let events: Vec<Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let names: Vec<&str> = events
        .iter()
        .map(|event| event["event"].as_str().unwrap())
        .collect();

    assert_eq!(
        names,
        [
            "job_started",
            "pass_started",
            "task_started",
            "action_started",
            "action_ended",
            "task_ended",
            "job_ended"
        ]
    );
    // The clock ticks for the run ID, the first state and the first event.
    assert_eq!(events[0]["time"], "2026-11-30T09:15:04+01:00");
    assert_eq!(events[4]["error"], "it failed");
    assert_eq!(events[5]["status"], "failed");
    remove_dir(&dir);
}

#[test]
fn a_signal_fails_the_running_items_and_ends_the_job_as_stopped() {
    let dir = temp_dir("stopped");
    let job =
        parse_job("# Job\n## A\n- actions:\n  - bash a\n## B\n- actions:\n  - bash b\n").unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    progress.pass_started(0);
    progress.task_started(0, 1);
    progress.action_started(0, 0);
    progress.stopped(15);
    // A report after the end of the job changes nothing.
    progress.action_ended(0, 0, Ok(()));
    let state: Value = serde_json::from_str(
        &fs::read_to_string(progress.dir().unwrap().join(STATE_FILE)).unwrap(),
    )
    .unwrap();

    assert_eq!(state["status"], "stopped");
    assert_eq!(
        statuses(&state),
        pairs(&[("A", "failed"), ("B", "not_run")])
    );
    assert_eq!(
        state["tasks"][0]["actions"][0]["error"],
        "stopped by signal 15"
    );
    remove_dir(&dir);
}

#[test]
fn a_disabled_progress_reports_nothing() {
    let progress = Progress::disabled();
    progress.pass_started(0);
    progress.task_started(0, 1);
    progress.action_started(0, 0);
    progress.action_ended(0, 0, Err("x"));
    progress.task_ended(0, TaskStatus::Failed, 1);
    progress.set_next(vec!["A".to_string()]);
    progress.stopped(2);
    assert_eq!(format!("{progress:?}"), "Progress { dir: None }");
}

#[test]
fn a_run_goes_on_if_its_directory_is_gone() {
    let dir = temp_dir("gone");
    let job = parse_job("# Job\n## A\n- actions:\n  - bash a\n").unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    remove_dir(&dir);
    let mut out = Vec::new();
    let report = Executor::new(&job, Runner, &mut out)
        .progress(progress)
        .run()
        .unwrap();
    assert!(report.succeeded());
}

#[test]
fn start_fails_if_the_state_directory_cannot_be_made() {
    let dir = temp_dir("blocked");
    let file = dir.join("file");
    fs::write(&file, "").unwrap();
    let job = parse_job("# Job\n## A\n- actions:\n  - bash a\n").unwrap();
    assert!(Progress::start_with(&file, &job, "job.md", 20, 7, ticking_clock()).is_err());
    remove_dir(&dir);
}

fn report(id: &str, status: TaskStatus) -> TaskReport {
    TaskReport {
        id: id.to_string(),
        status,
        attempts: 0,
    }
}

#[test]
fn next_tasks_lists_the_tasks_that_can_still_run() {
    let job = parse_job(
        "# Job\n## A\n- actions:\n  - bash a\n\
         ## B\n- actions:\n  - bash b\n\
         ## C\n- begin_if: task(A) fail\n- actions:\n  - bash c\n\
         ## D\n- begin_if: prev task succeed\n- actions:\n  - bash d\n",
    )
    .unwrap();
    let mut reports: Vec<TaskReport> = ["A", "B", "C", "D"]
        .iter()
        .map(|id| report(id, TaskStatus::NotRun))
        .collect();

    // A runs: each task that depends on it can still run.
    assert_eq!(next_tasks(&job, &reports, Some(0)), ["B", "C", "D"]);

    // A succeeded: C cannot run, so D, after C, cannot run either.
    reports[0].status = TaskStatus::Succeeded;
    assert_eq!(next_tasks(&job, &reports, None), ["B"]);

    // A failed: C can run.
    reports[0].status = TaskStatus::Failed;
    assert_eq!(next_tasks(&job, &reports, Some(1)), ["C", "D"]);
}

#[test]
fn read_state_marks_a_run_of_a_dead_process_as_stale() {
    let dir = temp_dir("stale");
    let job = parse_job("# Job\n## A\n- actions:\n  - bash a\n").unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    let id = progress.run_id().unwrap();
    let now = time("2026-11-30T10:15:02+01:00");

    let stale = progress::read_state(&dir, &id, now, |_| false).unwrap();
    assert_eq!(stale["status"], "stale");
    assert_eq!(progress::exit_code(&stale), 1);

    progress.pass_started(0);
    progress.task_started(0, 1);
    progress.action_started(0, 0);
    let alive = progress::read_state(&dir, &id, now, |pid| pid == 7).unwrap();
    assert_eq!(alive["status"], "running");
    assert_eq!(alive["elapsed_s"], 3600);
    assert!(alive["tasks"][0]["elapsed_s"].as_i64().unwrap() > 3590);
    assert!(
        alive["tasks"][0]["actions"][0]["elapsed_s"]
            .as_i64()
            .unwrap()
            > 3590
    );
    assert_eq!(progress::exit_code(&alive), 0);

    assert!(progress::read_state(&dir, "missing", now, |_| true).is_err());
    fs::write(dir.join(&id).join(STATE_FILE), "not json").unwrap();
    assert!(
        progress::read_state(&dir, &id, now, |_| true)
            .unwrap_err()
            .contains("cannot parse")
    );
    remove_dir(&dir);
}

#[test]
fn exit_code_and_list_line_read_the_state() {
    let state = serde_json::json!({
        "run_id": "20261130-091502-7",
        "status": "failed",
        "elapsed_s": 12,
        "job": "Job",
    });
    assert_eq!(progress::exit_code(&state), 1);
    assert_eq!(
        progress::list_line(&state),
        "20261130-091502-7  failed  12s  Job"
    );
    assert_eq!(progress::list_line(&serde_json::json!({})), "?  ?  -  ");
    assert_eq!(
        progress::exit_code(&serde_json::json!({"status": "succeeded"})),
        0
    );
}

#[test]
fn prune_keeps_the_newest_runs_and_the_running_ones() {
    let dir = temp_dir("prune");
    let job = parse_job("# Job\n## A\n- actions:\n  - bash a\n").unwrap();
    let mut ids = Vec::new();
    for (pid, clock) in [
        (1, "2026-11-30T09:00:00+01:00"),
        (2, "2026-11-30T09:01:00+01:00"),
        (3, "2026-11-30T09:02:00+01:00"),
        (4, "2026-11-30T09:03:00+01:00"),
    ] {
        let progress =
            Progress::start_with(&dir, &job, "job.md", 20, pid, fixed_clock(clock)).unwrap();
        // Runs 2, 3 and 4 end. Run 1 stays running.
        if pid != 1 {
            progress.finish(&JobReport {
                outcome: JobOutcome::Completed,
                restarts: 0,
                tasks: Vec::new(),
            });
        }
        ids.push(progress.run_id().unwrap());
    }

    // Run 1 still runs, so it stays, and it counts in the 2 runs to keep.
    progress::prune(&dir, 2, &ids[3], |pid| pid == 1);
    assert_eq!(progress::list_runs(&dir), [ids[0].as_str(), &ids[3]]);

    progress::prune(&dir, 1, &ids[3], |_| false);
    assert_eq!(progress::list_runs(&dir), [ids[3].as_str()]);

    assert!(progress::list_runs(&dir.join("missing")).is_empty());
    remove_dir(&dir);
}

#[test]
fn process_alive_finds_this_process() {
    assert!(progress::process_alive(std::process::id()));
    #[cfg(unix)]
    assert!(!progress::process_alive(u32::MAX));
}

/// Reads the state of the run of `progress`.
fn read(progress: &Progress) -> Value {
    let path = progress.dir().unwrap().join(STATE_FILE);
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// Starts a run of a job with one task and one action, and starts the
/// action.
fn one_action(dir: &std::path::Path) -> (Progress, ActionProgress) {
    let job = parse_job("# Job\n## A\n- actions:\n  - mock\n").unwrap();
    let progress = Progress::start_with(dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    progress.pass_started(0);
    progress.task_started(0, 1);
    let action = progress.action(0, 0);
    action.start();
    (progress, action)
}

#[test]
fn the_writer_thread_writes_an_agent_update() {
    let dir = temp_dir("writer");
    let (progress, action) = one_action(&dir);
    assert!(action.is_enabled());
    action.agent(|agent| {
        agent.agent = "coder".to_string();
        agent.step = Some(3);
    });
    let start = std::time::Instant::now();
    let agent = loop {
        let agent = read(&progress)["tasks"][0]["actions"][0]["agent"].clone();
        if agent.is_object() {
            break agent;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(agent["agent"], "coder");
    assert_eq!(agent["step"], 3);
    assert_eq!(agent["max_steps"], Value::Null);
    assert_eq!(agent["tokens"], 0);
    remove_dir(&dir);
}

#[test]
fn flush_and_agent_events_write_at_once() {
    let dir = temp_dir("flush");
    let (progress, action) = one_action(&dir);
    action.agent(|agent| agent.tokens = 42);
    progress.flush();
    assert_eq!(
        read(&progress)["tasks"][0]["actions"][0]["agent"]["tokens"],
        42
    );

    action.agent_event(
        "check_failed",
        serde_json::json!({"error": "exit 1"}),
        |agent| agent.set_last_check("\n  exit status: 1\nmore"),
    );
    let agent = &read(&progress)["tasks"][0]["actions"][0]["agent"];
    assert_eq!(agent["last_check"], "exit status: 1 / more");
    let events = fs::read_to_string(progress.dir().unwrap().join(EVENTS_FILE)).unwrap();
    let last: Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(last["event"], "check_failed");
    assert_eq!(last["task"], "A");
    assert_eq!(last["action"], 0);
    assert_eq!(last["error"], "exit 1");
    remove_dir(&dir);
}

#[test]
fn a_new_attempt_clears_the_agent_and_a_late_end_changes_nothing() {
    let dir = temp_dir("attempt");
    let (progress, action) = one_action(&dir);
    action.agent(|agent| agent.step = Some(1));
    action.end(Err("first"));
    // The action does not run, so a second end changes nothing.
    action.end(Ok(()));
    progress.flush();
    let state = read(&progress);
    assert_eq!(state["tasks"][0]["actions"][0]["status"], "failed");
    assert_eq!(state["tasks"][0]["actions"][0]["error"], "first");

    progress.task_started(0, 2);
    let state = read(&progress);
    assert!(state["tasks"][0]["actions"][0].get("agent").is_none());

    progress.stopped(15);
    // After the end of the job, an agent report changes nothing.
    action.agent(|agent| agent.step = Some(9));
    progress.flush();
    assert!(
        read(&progress)["tasks"][0]["actions"][0]
            .get("agent")
            .is_none()
    );
    remove_dir(&dir);
}

#[test]
fn a_disabled_action_progress_reports_nothing() {
    let action = ActionProgress::disabled();
    assert!(!action.is_enabled());
    action.start();
    action.agent(|agent| agent.step = Some(1));
    action.agent_event("x", Value::Null, |agent| agent.step = Some(2));
    action.end(Ok(()));
    Progress::disabled().flush();
}

#[test]
fn set_last_check_cuts_a_long_line() {
    let mut agent = AgentState::default();
    agent.set_last_check(&"a".repeat(MAX_CHECK_CHARS + 5));
    let check = agent.last_check.unwrap();
    assert_eq!(check.len(), MAX_CHECK_CHARS + 3);
    assert!(check.ends_with("..."));
    agent.last_check = None;
    agent.set_last_check("");
    assert_eq!(agent.last_check.as_deref(), Some(""));
}

/// Runner that reports an agent step for each action.
struct Reporting;

impl ActionRunner for Reporting {
    fn run(&mut self, _: &Actor, input: &str) -> Result<String, String> {
        Ok(input.to_string())
    }

    fn run_reported(
        &mut self,
        _: &Actor,
        input: &str,
        progress: &ActionProgress,
    ) -> Result<String, String> {
        progress.agent(|agent| {
            agent.agent = "coder".to_string();
            agent.step = Some(4);
        });
        Ok(input.to_string())
    }
}

#[test]
fn the_executor_gives_each_action_its_progress() {
    let dir = temp_dir("reported");
    let job = parse_job("# Job\n## A\n- actions:\n  - mock\n").unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    let mut out = Vec::new();
    Executor::new(&job, Reporting, &mut out)
        .progress(progress.clone())
        .run()
        .unwrap();
    let action = &read(&progress)["tasks"][0]["actions"][0];
    assert_eq!(action["status"], "succeeded");
    assert_eq!(action["agent"]["step"], 4);
    remove_dir(&dir);
}

#[test]
fn actor_runner_reports_each_parallel_action() {
    let dir = temp_dir("actor-parallel");
    let job =
        parse_job("# Job\n## A\n- actions-parallel:max=1\n  - mock\n  - mock fail\n  - mock\n")
            .unwrap();
    let progress = Progress::start_with(&dir, &job, "job.md", 20, 7, ticking_clock()).unwrap();
    let mut out = Vec::new();
    let report = Executor::new(&job, ActorRunner::default(), &mut out)
        .progress(progress.clone())
        .run()
        .unwrap();
    assert!(!report.succeeded());
    let actions = &read(&progress)["tasks"][0]["actions"];
    assert_eq!(actions[0]["status"], "succeeded");
    assert_eq!(actions[1]["status"], "failed");
    assert_eq!(actions[1]["error"], "mock failure");
    assert_eq!(actions[2]["status"], "succeeded");
    let events = fs::read_to_string(progress.dir().unwrap().join(EVENTS_FILE)).unwrap();
    // One start and one end for each action, from the thread of the runner.
    assert_eq!(events.matches("\"action_started\"").count(), 3);
    assert_eq!(events.matches("\"action_ended\"").count(), 3);
    remove_dir(&dir);
}

#[test]
fn actor_runner_runs_parallel_actions_without_progress() {
    let actions = vec![Actor::MockPlaceholder, Actor::MockFail];
    let results = ActorRunner::default().run_parallel(&actions, "in", None);
    assert_eq!(results[0], Ok("in".to_string()));
    assert!(results[1].is_err());
}

/// Runs one action and two parallel actions with `runner`, without
/// progress.
fn run_plain(
    mut runner: impl ActionRunner,
) -> (Result<String, String>, Vec<Result<String, String>>) {
    let one = runner.run(&Actor::MockPlaceholder, "in");
    let parallel = runner.run_parallel(&[Actor::MockPlaceholder, Actor::MockFail], "in", Some(1));
    (one, parallel)
}

#[test]
fn a_runner_runs_actions_without_progress_also_through_a_reference() {
    let mut runner = ActorRunner::default();
    for (one, parallel) in [run_plain(&mut runner), run_plain(ActorRunner::default())] {
        assert_eq!(one, Ok("in".to_string()));
        assert_eq!(parallel[0], Ok("in".to_string()));
        assert_eq!(parallel[1], Err("mock failure".to_string()));
    }
}
