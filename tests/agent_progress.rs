//! Tests of the progress that the OpenAI compatible agent loop reports
//! (see `AgentToolLoop::progress`).

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use atama::AgentToolLoop;
use atama::actor::AgentType;
use atama::agent_loop_openai_compat::{ChatClient, Message, Reply, Tool, ToolCall};
use atama::progress::{ActionProgress, EVENTS_FILE, STATE_FILE};
use atama::{Progress, parse_job};
use chrono::DateTime;

fn text(content: &str) -> Reply {
    Reply {
        content: Some(content.into()),
        tokens: Some(10),
        ..Default::default()
    }
}

fn call(name: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            id: "c1".into(),
            name: name.into(),
            arguments: "{}".into(),
        }],
        tokens: Some(10),
        ..Default::default()
    }
}

/// A client that gives scripted replies.
struct Scripted(VecDeque<Reply>);

impl ChatClient for Scripted {
    fn chat(&mut self, _: &[Message], _: &[Box<dyn Tool>]) -> Result<Reply, String> {
        Ok(self.0.pop_front().expect("the script has a reply"))
    }
}

/// A tool `edit` that always succeeds.
struct Edit;

impl Tool for Edit {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        "edits"
    }

    fn parameters(&self) -> Value {
        serde_json::json!({"type": "object"})
    }

    fn call(&mut self, _: &Value) -> Result<String, String> {
        Ok("x".repeat(400))
    }
}

/// Removes the run directory of a test. The writer thread of the run can
/// still write the state for a moment, so a failed removal tries again.
fn remove_dir(dir: &std::path::Path) {
    for _ in 0..20 {
        if fs::remove_dir_all(dir).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A run directory for one test, with a job of one action that runs.
fn running_action(name: &str) -> (PathBuf, Progress, ActionProgress) {
    let dir = std::env::temp_dir().join(format!(
        "atama-agent-progress-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let job = parse_job("# Job\n## Fix\n- actions:\n  - mock\n").unwrap();
    let now = DateTime::parse_from_rfc3339("2026-11-30T09:00:00+01:00").unwrap();
    let progress =
        Progress::start_with(&dir, &job, "job.md", 20, 7, Arc::new(move || now)).unwrap();
    progress.pass_started(0);
    progress.task_started(0, 1);
    let action = progress.action(0, 0);
    action.start();
    (dir, progress, action)
}

fn agent_state(progress: &Progress) -> Value {
    progress.flush();
    let path = progress.dir().unwrap().join(STATE_FILE);
    let state: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    state["tasks"][0]["actions"][0]["agent"].clone()
}

fn events(progress: &Progress) -> Vec<Value> {
    let path = progress.dir().unwrap().join(EVENTS_FILE);
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A success check that fails at its first run and passes after it.
fn check_that_passes_second(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.count"));
    let _ = fs::remove_file(&path);
    let path = path.display();
    format!(
        "n=$(cat '{path}' 2>/dev/null || echo 0); echo $((n+1)) > '{path}'; \
         [ \"$n\" -ge 1 ] || {{ echo \"3 tests failed\"; exit 1; }}"
    )
}

#[test]
fn an_autonomous_run_reports_steps_iterations_tools_and_checks() {
    let (dir, progress, action) = running_action("autonomous");
    let mut client =
        Scripted(vec![call("edit"), text("done"), call("edit"), text("done again")].into());
    let output = AgentToolLoop::new(AgentType::Autonomous)
        .max_iterations(3)
        .max_steps(20)
        .max_time(Some(Duration::from_secs(600)))
        .token_budget(Some(1_000))
        .success_check(Some(check_that_passes_second("progress-autonomous")))
        .with_tools(vec![Box::new(Edit)])
        .progress(action)
        .run_with(&mut client, "fix it", "")
        .unwrap();
    assert_eq!(output, "done again");

    let agent = agent_state(&progress);
    assert_eq!(agent["agent"], "autonomous");
    assert_eq!(agent["step"], 4);
    assert_eq!(agent["max_steps"], 20);
    assert_eq!(agent["iteration"], 2);
    assert_eq!(agent["max_iterations"], 3);
    assert_eq!(agent["tokens"], 40);
    assert_eq!(agent["token_budget"], 1_000);
    assert_eq!(agent["tool_calls"], 2);
    assert_eq!(agent["last_tool"], "edit");
    assert_eq!(agent["recent_tools"], serde_json::json!(["edit", "edit"]));
    assert_eq!(agent["time_limit_s"], 600);
    assert!(agent["context_tokens"].as_u64().unwrap() > 0);
    assert_eq!(agent["last_check"], "exit status: 1 / 3 tests failed");

    let failed: Vec<Value> = events(&progress)
        .into_iter()
        .filter(|event| event["event"] == "check_failed")
        .collect();
    assert_eq!(failed.len(), 1);
    assert!(
        failed[0]["error"]
            .as_str()
            .unwrap()
            .contains("3 tests failed")
    );
    remove_dir(&dir);
}

#[test]
fn a_coder_run_reports_no_iterations() {
    let (dir, progress, action) = running_action("coder");
    let mut client = Scripted(vec![text("ok")].into());
    AgentToolLoop::new(AgentType::Coder)
        .with_tools(Vec::new())
        .progress(action)
        .run_with(&mut client, "say ok", "")
        .unwrap();
    let agent = agent_state(&progress);
    assert_eq!(agent["agent"], "coder");
    assert_eq!(agent["step"], 1);
    assert_eq!(agent["iteration"], Value::Null);
    assert_eq!(agent["max_iterations"], Value::Null);
    assert_eq!(agent["tool_calls"], 0);
    remove_dir(&dir);
}

#[test]
fn a_compaction_is_an_event_with_the_new_context() {
    let (dir, progress, action) = running_action("compaction");
    // The second request is over the limit, so the loop asks for a summary
    // first.
    let mut client = Scripted(vec![call("edit"), text("summary"), text("done")].into());
    AgentToolLoop::new(AgentType::Coder)
        .max_context(Some(50))
        .with_tools(vec![Box::new(Edit)])
        .progress(action)
        .run_with(&mut client, "fix it", "")
        .unwrap();
    let agent = agent_state(&progress);
    assert_eq!(agent["compactions"], 1);
    assert_eq!(agent["context_limit"], 50);
    let compacted: Vec<Value> = events(&progress)
        .into_iter()
        .filter(|event| event["event"] == "compacted")
        .collect();
    assert_eq!(compacted.len(), 1);
    assert!(compacted[0]["context_tokens"].as_u64().unwrap() > 0);
    remove_dir(&dir);
}

#[test]
fn a_context_stop_and_a_handoff_are_events_with_the_context() {
    use atama::agent_loop_openai_compat::context::OnContextFull;

    for (name, on_full, event) in [
        ("stop", OnContextFull::Stop, "context_full"),
        ("handoff", OnContextFull::Handoff, "handoff"),
    ] {
        let (dir, progress, action) = running_action(&format!("context-{name}"));
        let mut client = Scripted(vec![call("edit"), text("summary")].into());
        let error = AgentToolLoop::new(AgentType::Coder)
            .max_context(Some(50))
            .on_context_full(on_full)
            .with_tools(vec![Box::new(Edit)])
            .progress(action)
            .run_with(&mut client, "fix it", "")
            .unwrap_err();
        assert!(error.contains("over its limit of 50"), "{error}");
        let agent = agent_state(&progress);
        assert!(agent["context_tokens"].as_u64().unwrap() > 50);
        assert_eq!(agent["context_limit"], 50);
        let found: Vec<Value> = events(&progress)
            .into_iter()
            .filter(|line| line["event"] == event)
            .collect();
        assert_eq!(found.len(), 1, "{name}");
        assert_eq!(found[0]["limit"], 50);
        remove_dir(&dir);
    }
}

#[test]
fn the_usage_counts_failed_and_denied_calls_and_the_tokens_of_the_judge() {
    use atama::agent_loop_openai_compat::agent_options::ToolGuard;

    let verdict =
        |pass: bool| text(&serde_json::json!({"pass": pass, "reason": "because"}).to_string());
    let (dir, progress, action) = running_action("usage");
    let script = vec![
        call("edit"),
        verdict(true),
        call("missing"),
        verdict(true),
        call("edit"),
        verdict(false),
        text("done"),
        // The success judge answers after the last step.
        verdict(true),
    ];
    AgentToolLoop::new(AgentType::Autonomous)
        .success(Some("It works.".into()))
        .guardrails(Some("Be careful.".into()))
        .guard(ToolGuard::Judge)
        .with_tools(vec![Box::new(Edit)])
        .progress(action)
        .run_with(&mut Scripted(script.into()), "fix it", "")
        .unwrap();
    progress.flush();
    let path = progress.dir().unwrap().join(STATE_FILE);
    let state: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let usage = &state["tasks"][0]["actions"][0]["usage"];
    assert_eq!(usage["tokens"], 80);
    assert_eq!(usage["agent_runs"], 1);
    assert_eq!(
        usage["tools"],
        serde_json::json!({
            "edit": {"calls": 2, "failed": 0, "denied": 1},
            "missing": {"calls": 1, "failed": 1, "denied": 0},
        })
    );
    remove_dir(&dir);
}

#[test]
fn a_used_time_limit_gives_the_status_time_up() {
    let (dir, progress, action) = running_action("time-up");
    let start = std::time::Instant::now();
    // Each look at the clock is 7 seconds later.
    let looks = std::cell::Cell::new(0);
    let mut client = Scripted(vec![call("edit"), call("edit"), call("edit")].into());
    let output = AgentToolLoop::new(AgentType::Autonomous)
        .max_steps(20)
        .max_time(Some(Duration::from_secs(30)))
        .clock(move || {
            looks.set(looks.get() + 1);
            start + Duration::from_secs(7 * (looks.get() - 1))
        })
        .with_tools(vec![Box::new(Edit)])
        .progress(action.clone())
        .run_with(&mut client, "fix it", "")
        .unwrap();
    assert_eq!(output, "");
    action.end(Ok(()));
    progress.task_ended(0, atama::TaskStatus::TimeUp, 1);
    progress.finish(&atama::JobReport {
        outcome: atama::JobOutcome::Completed,
        restarts: 0,
        tasks: vec![atama::TaskReport {
            id: "Fix".into(),
            status: atama::TaskStatus::TimeUp,
            attempts: 1,
        }],
    });

    let read = |name: &str| -> Value {
        serde_json::from_str(&fs::read_to_string(progress.dir().unwrap().join(name)).unwrap())
            .unwrap()
    };
    let state = read(STATE_FILE);
    assert_eq!(state["status"], "succeeded");
    assert_eq!(state["tasks"][0]["status"], "time_up");
    assert_eq!(state["tasks"][0]["actions"][0]["status"], "time_up");
    let summary = read("summary.json");
    assert_eq!(summary["tasks"][0]["status"], "time_up");
    assert_eq!(summary["failures"], serde_json::json!([]));

    let events = events(&progress);
    let named = |name: &str| {
        events
            .iter()
            .filter(|e| e["event"] == name)
            .collect::<Vec<_>>()
    };
    assert_eq!(named("time_warning").len(), 1);
    assert!(named("time_warning")[0]["left_s"].as_u64().unwrap() <= 15);
    assert_eq!(
        named("time_up")[0]["reason"],
        "`agent:autonomous` did not finish in its time limit of 30s"
    );
    assert_eq!(
        atama::progress::Status::parse("time_up"),
        Some(atama::progress::Status::TimeUp)
    );
    remove_dir(&dir);
}

#[test]
fn the_state_keeps_the_names_of_the_last_10_tool_calls() {
    let (dir, progress, action) = running_action("recent-tools");
    for number in 1..=12 {
        action.tool_called(&format!("tool-{number}"));
    }
    let agent = agent_state(&progress);
    assert_eq!(agent["tool_calls"], 12);
    let expected: Vec<String> = (3..=12).map(|number| format!("tool-{number}")).collect();
    assert_eq!(agent["recent_tools"], serde_json::json!(expected));
    remove_dir(&dir);
}
