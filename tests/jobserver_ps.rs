//! Tests of `atama jobserver ps` (`src/jobserver/ps.rs`).

use std::fs;

use atama::jobserver::ps::{collect, current, render, render_tree, to_json};
use atama::jobserver::{Folder, JobStatus, Root};
use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};

fn temp_root(name: &str) -> Root {
    let dir =
        std::env::temp_dir().join(format!("atama-jobserver-ps-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = Root::new(dir);
    root.create_dirs().unwrap();
    root
}

fn time(text: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

fn now() -> DateTime<FixedOffset> {
    time("2026-12-13T10:14:02+01:00")
}

fn alive(_: u32) -> bool {
    true
}

/// Puts the running job `id` into `running/`, started at `started`.
fn running(root: &Root, id: &str, started: &str, pid: u32) {
    let dir = root.dir(Folder::Running);
    let title = id.replace('-', " ");
    fs::write(
        dir.join(format!("{id}.md")),
        format!("# {title}\n\n## Step\n\n- actions:\n  - mock\n"),
    )
    .unwrap();
    let mut status = JobStatus::new(id);
    status.started_at = Some(time(started));
    status.pid = Some(pid);
    status.starts = 1;
    status
        .write(&dir.join(format!("{id}.status.json")))
        .unwrap();
}

/// Writes the run `run` of the job `id` with the state `state`.
fn run(root: &Root, id: &str, run: &str, state: &Value) {
    let dir = root.runs_dir().join(id).join(run);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
}

/// A running state with one running task and the action `action`.
fn state(started: &str, action: Value) -> Value {
    json!({
        "schema": 1,
        "run_id": "r",
        "pid": 4242,
        "job": "Build docs",
        "status": "running",
        "started_at": started,
        "elapsed_s": 0,
        "tasks": [
            {"id": "Fetch", "status": "succeeded", "attempts": 1, "elapsed_s": 3, "actions": []},
            {"id": "Write the guide", "status": "running", "attempts": 1,
             "started_at": started, "actions": [action]},
        ],
        "next": [],
    })
}

#[test]
fn shows_the_task_and_the_action_of_each_running_job() {
    let root = temp_root("table");
    running(&root, "build-docs", "2026-12-13T10:00:00+01:00", 4242);
    let agent = json!({
        "index": 0,
        "action": "agent:summarizer",
        "status": "running",
        "started_at": "2026-12-13T10:01:00+01:00",
        "agent": {"agent": "summarizer", "profile": "claude-haiku", "round": 2, "max_rounds": 4, "step": 3},
    });
    run(
        &root,
        "build-docs",
        "20261213-100000-4242",
        &state("2026-12-13T10:00:00+01:00", agent),
    );
    running(&root, "fetch-news", "2026-12-13T10:10:00+01:00", 4300);

    let jobs = collect(&root, None, now(), alive).unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(
        render(&jobs, now()),
        "ID          PID   ELAPSED  TASK             ACTION\n\
         build-docs  4242  14m02s   Write the guide  agent:summarizer (claude-haiku)  round 2/4\n\
         fetch-news  4300  4m02s    -                -  (no run yet)\n"
    );

    let only = collect(&root, Some("fetch-news"), now(), alive).unwrap();
    assert_eq!(only.len(), 1);
    assert_eq!(only[0].id(), "fetch-news");
    assert!(
        collect(&root, Some("other"), now(), alive)
            .unwrap()
            .is_empty()
    );
    assert_eq!(render(&[], now()), "no job runs\n");
}

#[test]
fn the_action_text_of_each_kind_of_action() {
    let action = |value: Value| {
        current(&state("2026-12-13T10:00:00+01:00", value))
            .1
            .unwrap()
    };
    assert_eq!(
        action(json!({"action": "bash make docs\nmore", "status": "running"})),
        "bash make docs"
    );
    let long = "x".repeat(70);
    assert_eq!(
        action(json!({"action": long, "status": "running"})),
        format!("{}...", "x".repeat(60))
    );
    assert_eq!(
        action(json!({"status": "running", "agent": {"agent": "coder", "step": 3}})),
        "agent:coder  step 3"
    );
    assert_eq!(
        action(
            json!({"status": "running", "agent": {"agent": "claude-agent", "turn": 2, "max_turns": 9}})
        ),
        "agent:claude-agent  turn 2/9"
    );
    assert_eq!(
        action(json!({"status": "running", "agent": {"agent": "autonomous", "profile": "p"}})),
        "agent:autonomous (p)"
    );

    // Parallel actions show the first one and the number of the others.
    let mut parallel = state(
        "2026-12-13T10:00:00+01:00",
        json!({"action": "mock", "status": "running"}),
    );
    parallel["tasks"][1]["actions"]
        .as_array_mut()
        .unwrap()
        .extend([
            json!({"action": "b", "status": "running"}),
            json!({"action": "c", "status": "succeeded"}),
        ]);
    assert_eq!(current(&parallel).1.unwrap(), "mock  (+1 more)");

    // A running task between two actions has no action.
    let mut between = state(
        "2026-12-13T10:00:00+01:00",
        json!({"action": "mock", "status": "succeeded"}),
    );
    assert_eq!(
        current(&between),
        (Some("Write the guide".to_string()), None)
    );
    between["tasks"][1]["status"] = json!("succeeded");
    assert_eq!(current(&between), (None, None));
}

#[test]
fn a_run_of_an_earlier_job_with_the_same_id_is_not_the_run() {
    let root = temp_root("earlier");
    running(&root, "nightly", "2026-12-13T10:00:00+01:00", 4242);
    let old = state(
        "2026-12-12T10:00:00+01:00",
        json!({"action": "mock", "status": "running"}),
    );
    run(&root, "nightly", "20261212-100000-1000", &old);
    let jobs = collect(&root, None, now(), alive).unwrap();
    assert_eq!(jobs[0].state, None);

    // A run whose process is gone is stale.
    let new = state(
        "2026-12-13T10:00:01+01:00",
        json!({"action": "mock", "status": "running"}),
    );
    run(&root, "nightly", "20261213-100001-4242", &new);
    let jobs = collect(&root, None, now(), |_| false).unwrap();
    assert_eq!(jobs[0].state.as_ref().unwrap()["status"], "stale");
    let text = render(&jobs, now());
    assert!(
        text.contains("nightly  4242  14m02s   Write the guide  mock  (run stale)"),
        "{text}"
    );
}

#[test]
fn a_job_with_a_problem_shows_it() {
    let root = temp_root("problem");
    fs::write(root.dir(Folder::Running).join("broken.md"), "no title").unwrap();
    let jobs = collect(&root, None, now(), alive).unwrap();
    let text = render(&jobs, now());
    assert!(
        text.contains("broken  -    -        -     -  (invalid job: "),
        "{text}"
    );
    let tree = render_tree(&jobs, now(), false, false);
    assert!(tree.starts_with("broken  PID -  (invalid job: "), "{tree}");
    assert!(tree.ends_with("no run yet\n"), "{tree}");
}

#[test]
fn the_tree_shows_the_run_of_each_job() {
    let root = temp_root("tree");
    running(&root, "build-docs", "2026-12-13T10:00:00+01:00", 4242);
    run(
        &root,
        "build-docs",
        "20261213-100000-4242",
        &state(
            "2026-12-13T10:00:00+01:00",
            json!({"action": "bash make", "status": "running"}),
        ),
    );
    running(&root, "other", "2026-12-13T10:10:00+01:00", 4300);
    let jobs = collect(&root, None, now(), alive).unwrap();
    let tree = render_tree(&jobs, now(), false, false);
    assert!(
        tree.starts_with("build-docs  PID 4242  14m02s\nBuild docs  running"),
        "{tree}"
    );
    assert!(tree.contains("Write the guide"), "{tree}");
    assert!(tree.contains("bash make"), "{tree}");
    assert!(
        tree.ends_with("\nother  PID 4300  4m02s\nno run yet\n"),
        "{tree}"
    );
    assert_eq!(render_tree(&[], now(), false, false), "no job runs\n");
}

#[test]
fn json_has_the_job_the_task_and_the_run() {
    let root = temp_root("json");
    running(&root, "build-docs", "2026-12-13T10:00:00+01:00", 4242);
    run(
        &root,
        "build-docs",
        "20261213-100000-4242",
        &state(
            "2026-12-13T10:00:00+01:00",
            json!({"action": "bash make", "status": "running"}),
        ),
    );
    let jobs = collect(&root, None, now(), alive).unwrap();
    let json = to_json(&root, &jobs, now());
    let job = &json["running"][0];
    assert_eq!(job["id"], "build-docs");
    assert_eq!(job["pid"], 4242);
    assert_eq!(job["elapsed_s"], 842);
    assert_eq!(job["task"], "Write the guide");
    assert_eq!(job["action"], "bash make");
    assert_eq!(job["run"]["job"], "Build docs");
    assert_eq!(json["time"], "2026-12-13T10:14:02+01:00");
}
