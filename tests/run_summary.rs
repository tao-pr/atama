//! Tests of the summary of a run (`src/run_summary.rs`), and of the usage
//! and the attempt records that `src/progress.rs` keeps for it.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use atama::progress::{EVENTS_FILE, STATE_FILE, SUMMARY_FILE};
use atama::run_summary::{cpu, summarize};
use atama::{ActionRunner, Actor, Executor, Progress, parse_job};
use chrono::{DateTime, Duration, FixedOffset};
use serde_json::{Value, json};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atama-summary-{name}-{}", std::process::id()));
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

/// A progress of `job` in `dir`, and the function that moves its clock.
fn start(dir: &std::path::Path, job: &str) -> (Progress, impl Fn(i64)) {
    let now = Arc::new(Mutex::new(time("2026-12-28T09:00:00+01:00")));
    let clock = now.clone();
    let progress = Progress::start_with(
        dir,
        &parse_job(job).unwrap(),
        "job.md",
        20,
        7,
        Arc::new(move || *clock.lock().unwrap()),
    )
    .unwrap();
    let forward = move |seconds| *now.lock().unwrap() += Duration::seconds(seconds);
    (progress, forward)
}

fn read(progress: &Progress, file: &str) -> Value {
    let text = fs::read_to_string(progress.dir().unwrap().join(file)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Reports one agent run with two calls of `bash`, one of which failed.
fn agent_run(progress: &Progress, tokens: u64) {
    let action = progress.action(0, 0);
    action.agent_run_started(Some("model-1"));
    action.agent(|agent| agent.profile = Some("local".to_string()));
    action.tool_called("bash");
    action.tool_called("bash");
    action.tool_failed("bash");
    action.agent(|agent| agent.tokens = tokens);
}

const JOB: &str = "# Job\n## Fix\n- actions:\n  - mock\n";

#[test]
fn the_totals_cover_each_attempt_and_each_agent_run() {
    let dir = temp_dir("attempts");
    let (progress, forward) = start(&dir, JOB);
    progress.pass_started(0);
    // The first attempt has two runs of the agent, and the second run uses
    // more tokens than the first.
    progress.task_started(0, 1);
    progress.action_started(0, 0);
    agent_run(&progress, 100);
    agent_run(&progress, 150);
    forward(10);
    progress.action_ended(0, 0, Err("it broke"));
    // The second attempt.
    progress.task_started(0, 2);
    progress.action_started(0, 0);
    agent_run(&progress, 30);
    progress.action(0, 0).tool_called("read_file");
    progress.action(0, 0).tool_denied("read_file");
    progress.action(0, 0).usage(|usage| {
        usage.judge_models.insert("judge-1".to_string());
        usage.cost_cents = Some(125);
    });
    forward(5);
    progress.action_ended(0, 0, Ok(()));
    progress.task_ended(0, atama::TaskStatus::Succeeded, 2);
    // A restart of the job, and a third attempt that a signal stops.
    progress.pass_started(1);
    progress.task_started(0, 1);
    progress.action_started(0, 0);
    forward(2);
    assert!(!progress.dir().unwrap().join(SUMMARY_FILE).exists());
    progress.stopped(15);

    let summary = read(&progress, SUMMARY_FILE);
    assert_eq!(summary["status"], "stopped");
    assert_eq!(summary["wall_s"], 17);
    assert_eq!(summary["restarts"], 1);
    assert_eq!(summary["tokens"], 280);
    assert_eq!(summary["cost_usd"], 1.25);
    assert_eq!(
        summary["models"],
        json!([{"model": "model-1", "profile": "local", "agent_runs": 3, "tokens": 280}])
    );
    assert_eq!(summary["judge_models"], json!(["judge-1"]));
    assert_eq!(
        summary["tool_calls"],
        json!({
            "calls": 7, "failed": 3, "denied": 1,
            "by_tool": {
                "bash": {"calls": 6, "failed": 3, "denied": 0},
                "read_file": {"calls": 1, "failed": 0, "denied": 1},
            },
        })
    );
    #[cfg(unix)]
    assert!(summary["cpu"]["total_s"].is_number());

    let task = &summary["tasks"][0];
    assert_eq!(task["elapsed_s"], 17);
    let attempts: Vec<(Value, Value, Value, Value, Value)> = task["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["restarts"].clone(),
                a["attempt"].clone(),
                a["status"].clone(),
                a["elapsed_s"].clone(),
                a["actions"][0]["tokens"].clone(),
            )
        })
        .collect();
    assert_eq!(
        attempts,
        [
            (json!(0), json!(1), json!("failed"), json!(10), json!(250)),
            (json!(0), json!(2), json!("succeeded"), json!(5), json!(30)),
            (json!(1), json!(1), json!("failed"), json!(2), json!(0)),
        ]
    );

    let failures = summary["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 2, "{failures:?}");
    assert_eq!(
        failures[0],
        json!({
            "time": "2026-12-28T09:00:10+01:00", "task": "Fix", "restarts": 0, "attempt": 1,
            "action": 0, "kind": "action", "error": "it broke",
        })
    );
    assert_eq!(failures[1]["error"], "stopped by signal 15");
    assert_eq!(failures[1]["restarts"], 1);

    // The end of a job that already ended does not write the file again.
    fs::remove_file(progress.dir().unwrap().join(SUMMARY_FILE)).unwrap();
    progress.stopped(15);
    assert!(!progress.dir().unwrap().join(SUMMARY_FILE).exists());
    remove_dir(&dir);
}

#[test]
fn the_failed_checks_of_an_agent_are_failures() {
    let dir = temp_dir("checks");
    let (progress, forward) = start(&dir, JOB);
    progress.pass_started(0);
    progress.task_started(0, 1);
    progress.action_started(0, 0);
    let action = progress.action(0, 0);
    forward(1);
    action.agent_event(
        "check_failed",
        json!({"check": "c", "error": "2 tests"}),
        |_| {},
    );
    forward(1);
    action.agent_event(
        "round_ended",
        json!({"round": 1, "check": "no file"}),
        |_| {},
    );
    let state = read(&progress, STATE_FILE);
    let events = fs::read_to_string(progress.dir().unwrap().join(EVENTS_FILE)).unwrap();
    // The last line is not complete, as in a job that runs.
    let events = events + "{\"event\": \"check_fa";

    let now = time("2026-12-28T09:00:07+01:00");
    let summary = summarize(&state, &events, now);
    let kinds: Vec<(&Value, &Value, &Value)> = summary
        .failures
        .iter()
        .map(|f| (&f["kind"], &f["error"], &f["attempt"]))
        .collect();
    assert_eq!(
        kinds,
        [
            (&json!("check"), &json!("2 tests"), &json!(1)),
            (&json!("round"), &json!("no file"), &json!(1)),
        ]
    );
    // The attempt still runs, so its time goes on to `now`.
    assert_eq!(summary.json["tasks"][0]["attempts"][0]["elapsed_s"], 7);
    remove_dir(&dir);
}

/// A runner whose `mock` actions fail at the first call.
struct FailsOnce(bool);

impl ActionRunner for FailsOnce {
    fn run(&mut self, _: &Actor, _: &str) -> Result<String, String> {
        match std::mem::replace(&mut self.0, true) {
            true => Ok(String::new()),
            false => Err("first".to_string()),
        }
    }
}

#[test]
fn the_executor_gives_a_summary_with_the_failed_attempt() {
    let dir = temp_dir("executor");
    let job = "# Job\n## Fix\n- actions:\n  - mock\n- if_fail: retry=1\n\
               ## Read\n- skip_if: exist(/)\n- actions:\n  - mock\n\
               ## Never\n- actions:\n  - mock\n";
    let (progress, _) = start(&dir, job);
    let mut out = Vec::new();
    Executor::new(&parse_job(job).unwrap(), FailsOnce(false), &mut out)
        .progress(progress.clone())
        .run()
        .unwrap();
    let summary = read(&progress, SUMMARY_FILE);
    assert_eq!(summary["status"], "failed");
    let tasks = summary["tasks"].as_array().unwrap();
    assert_eq!(tasks[0]["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(tasks[0]["attempts"][0]["status"], "failed");
    assert_eq!(tasks[0]["attempts"][1]["status"], "succeeded");
    assert_eq!(tasks[2]["attempts"], json!([]));
    assert_eq!(summary["tokens"], 0);
    assert_eq!(summary["cost_usd"], Value::Null);
    assert_eq!(summary["models"], json!([]));
    remove_dir(&dir);
}

#[test]
fn a_state_of_an_older_atama_gives_what_it_has() {
    let state = json!({
        "run_id": "r", "job": "Job", "file": "job.md", "status": "stale",
        "started_at": "2026-12-28T09:00:00+01:00", "ended_at": null, "elapsed_s": 9,
        "restarts": 0,
        "tasks": [
            {"id": "A", "status": "running", "attempts": 1, "elapsed_s": 9, "ended_at": null,
             "started_at": "2026-12-28T09:00:00+01:00",
             "actions": [
                {"index": 0, "action": "mock", "status": "succeeded"},
                {"index": 1, "action": "agent:coder", "status": "running",
                 "agent": {"agent": "coder", "profile": "p", "tokens": 5, "loop_tokens": 40,
                           "tool_calls": 3}},
             ]},
            {"id": "B", "status": "failed", "attempts": 1, "elapsed_s": 0, "actions": [],
             "ended_at": "2026-12-28T09:00:00+01:00"},
        ],
    });
    let summary = summarize(&state, "", time("2026-12-28T10:00:00+01:00")).json;
    assert_eq!(summary["tokens"], 40);
    assert_eq!(summary["cpu"], Value::Null);
    assert_eq!(summary["tool_calls"]["by_tool"]["unknown"]["calls"], 3);
    assert_eq!(summary["models"][0]["profile"], "p");
    assert_eq!(summary["models"][0]["model"], Value::Null);
    // The time of a dead process stops at its last report.
    assert_eq!(summary["tasks"][0]["elapsed_s"], 9);
    let kinds: Vec<&Value> = summary["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| &failure["kind"])
        .collect();
    assert_eq!(kinds, ["task", "run"]);
}

#[test]
fn the_cpu_time_is_a_sum_only_if_each_run_has_it() {
    let one = json!({"user_s": 1.5, "system_s": 0.25});
    let two = json!({"user_s": 0.1, "system_s": 0.2});
    assert_eq!(
        cpu([&one, &two]),
        json!({"user_s": 1.6, "system_s": 0.45, "total_s": 2.05})
    );
    assert_eq!(cpu([&one, &Value::Null]), Value::Null);
    assert_eq!(cpu([]), Value::Null);
}
