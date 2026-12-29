//! Tests of `atama jobserver summary` (`src/jobserver/summary.rs`).

use std::fs;

use atama::jobserver::summary::{collect, render};
use atama::jobserver::{Folder, JobStatus, Root};
use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};

fn temp_root(name: &str) -> Root {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-summary-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let root = Root::new(dir);
    root.create_dirs().unwrap();
    root
}

fn time(text: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

fn now() -> DateTime<FixedOffset> {
    time("2026-12-28T10:00:00+01:00")
}

fn put_job(root: &Root, folder: Folder, base: &str, status: Option<&JobStatus>) {
    let dir = root.dir(folder);
    fs::write(
        dir.join(format!("{base}.md")),
        "# Docs\n\n## A\n\n- actions:\n  - mock\n",
    )
    .unwrap();
    if let Some(status) = status {
        status
            .write(&dir.join(format!("{base}.status.json")))
            .unwrap();
    }
}

/// Writes a run of the job `docs` that started at `started`.
fn put_run(root: &Root, run: &str, status: &str, pid: u32, started: &str, error: Option<&str>) {
    let dir = root.runs_dir().join("docs").join(run);
    fs::create_dir_all(&dir).unwrap();
    let state = json!({
        "run_id": run, "pid": pid, "job": "Docs", "file": "docs.md", "status": status,
        "started_at": started, "ended_at": null, "elapsed_s": 60, "restarts": 0,
        "cpu": {"user_s": 1.0, "system_s": 0.5},
        "tasks": [{
            "id": "A", "status": status, "attempts": 1, "started_at": started,
            "attempt_started_at": started, "ended_at": null, "elapsed_s": 60,
            "actions": [{
                "index": 0, "action": "agent:coder", "status": status, "error": error,
                "agent": {"agent": "coder", "profile": "local"},
                "usage": {
                    "model": "m", "judge_models": [], "agent_runs": 1, "tokens": 1500,
                    "cost_cents": 10,
                    "tools": {"bash": {"calls": 4, "failed": 1, "denied": 0}},
                },
            }],
        }],
    });
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
}

#[test]
fn adds_up_the_runs_of_an_ended_job() {
    let root = temp_root("ended");
    let mut status = JobStatus::new("docs");
    status.attempt = 2;
    status.exit_code = Some(0);
    status.run_ids = ["r1", "r2", "gone"].map(str::to_string).to_vec();
    put_job(&root, Folder::Done, "20261228-docs", Some(&status));
    let long = format!("{}\nmore", "x".repeat(120));
    put_run(
        &root,
        "r1",
        "failed",
        1,
        "2026-12-28T09:00:00+01:00",
        Some(&long),
    );
    put_run(
        &root,
        "r2",
        "succeeded",
        2,
        "2026-12-28T09:10:00+01:00",
        None,
    );
    // A run of another job with the same ID does not count.
    put_run(
        &root,
        "r3",
        "succeeded",
        3,
        "2026-12-28T09:20:00+01:00",
        None,
    );

    let json = collect(&root, "docs", now(), |_| true).unwrap().unwrap();
    assert_eq!(json["state"], "done");
    assert_eq!(json["attempt"], 2);
    assert_eq!(json["exit_code"], 0);
    assert_eq!(json["wall_s"], 120);
    assert_eq!(json["cpu"]["total_s"], 3.0);
    assert_eq!(json["tokens"], 3000);
    assert_eq!(json["cost_usd"], 0.2);
    assert_eq!(json["models"][0]["agent_runs"], 2);
    assert_eq!(json["tool_calls"]["by_tool"]["bash"]["calls"], 8);
    assert_eq!(json["missing_runs"], json!(["gone"]));
    assert_eq!(json["runs"].as_array().unwrap().len(), 2);
    assert_eq!(json["failures"].as_array().unwrap().len(), 1);
    assert_eq!(json["failures"][0]["run_id"], "r1");
    assert_eq!(json["failures"][0]["error"], long);

    let text = render(&json);
    assert!(
        text.starts_with("docs  done  wall 2m00s  CPU 3.0s  3.0k tokens  $0.20  8 tool calls\n"),
        "{text}"
    );
    for part in [
        "Run r1  failed  1m00s\n",
        "A     succeeded  1         1m00s  1.5k    4\n",
        "m      local    2     3.0k\n",
        "bash  8      2       0\n",
        &format!("{}...\n", "x".repeat(100)),
        "Runs without a state: gone\n",
    ] {
        assert!(text.contains(part), "{part:?} is not in:\n{text}");
    }
    fs::remove_dir_all(root.path()).unwrap();
}

#[test]
fn a_running_job_counts_the_runs_of_its_process() {
    let root = temp_root("running");
    let mut status = JobStatus::new("docs");
    status.pid = Some(42);
    status.started_at = Some(time("2026-12-28T09:59:00+01:00"));
    // The first attempt, before a retry.
    status.run_ids = vec!["r1".to_string()];
    put_job(&root, Folder::Running, "docs", Some(&status));
    put_run(&root, "r1", "failed", 41, "2026-12-28T09:00:00+01:00", None);
    put_run(
        &root,
        "r2",
        "running",
        42,
        "2026-12-28T09:59:00+01:00",
        None,
    );
    // An older process with the same PID, and a job that the job started.
    put_run(&root, "r0", "failed", 42, "2026-12-27T09:00:00+01:00", None);
    put_run(
        &root,
        "r4",
        "running",
        43,
        "2026-12-28T09:59:10+01:00",
        None,
    );

    let ids = |json: &Value| -> Vec<(String, String)> {
        json["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|run| {
                let text = |key: &str| run[key].as_str().unwrap().to_string();
                (text("run_id"), text("status"))
            })
            .collect()
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    let json = collect(&root, "docs", now(), |_| true).unwrap().unwrap();
    assert_eq!(ids(&json), [pair("r1", "failed"), pair("r2", "running")]);
    let json = collect(&root, "docs", now(), |_| false).unwrap().unwrap();
    assert_eq!(ids(&json), [pair("r1", "failed"), pair("r2", "stale")]);
    fs::remove_dir_all(root.path()).unwrap();
}

#[test]
fn a_pending_job_has_no_runs_and_an_unknown_job_no_summary() {
    let root = temp_root("pending");
    put_job(&root, Folder::Pending, "docs", None);
    let json: Value = collect(&root, "docs", now(), |_| true).unwrap().unwrap();
    assert_eq!(json["state"], "pending");
    assert_eq!(json["runs"], json!([]));
    assert_eq!(json["cpu"], Value::Null);
    assert_eq!(
        render(&json),
        "docs  pending  wall 0s  0 tokens  0 tool calls\n"
    );
    assert!(collect(&root, "nope", now(), |_| true).unwrap().is_none());

    // A running job without a PID has no run yet.
    put_job(
        &root,
        Folder::Running,
        "docs",
        Some(&JobStatus::new("docs")),
    );
    let json = collect(&root, "docs", now(), |_| true).unwrap().unwrap();
    assert_eq!(json["runs"], json!([]));

    let path = root.dir(Folder::Running).join("docs.status.json");
    fs::write(path, "not JSON").unwrap();
    let error = collect(&root, "docs", now(), |_| true).unwrap_err();
    assert!(error.to_string().contains("is not JSON"), "{error}");
    fs::remove_dir_all(root.path()).unwrap();
}

/// Adds the names of the fields in `value`, without the names of the tools.
fn field_names(value: &Value, names: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                names.insert(name.clone());
                if name != "by_tool" {
                    field_names(value, names);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| field_names(item, names)),
        _ => {}
    }
}

#[test]
fn the_documents_name_each_field() {
    let root = temp_root("documents");
    let mut status = JobStatus::new("docs");
    status.run_ids = vec!["r1".to_string()];
    put_job(&root, Folder::Failed, "20261228-docs", Some(&status));
    put_run(&root, "r1", "failed", 1, "2026-12-28T09:00:00+01:00", None);
    let json = collect(&root, "docs", now(), |_| true).unwrap().unwrap();
    let mut names = std::collections::BTreeSet::new();
    field_names(&json, &mut names);
    assert!(names.contains("by_tool") && names.contains("kind"));

    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for file in [
        "JOBSERVER.md",
        "skills/atama-jobserver/references/summary-json.md",
    ] {
        let text = fs::read_to_string(project.join(file)).unwrap();
        for name in &names {
            assert!(
                text.contains(&format!("`{name}`")),
                "`{name}` is not in {file}"
            );
        }
    }
    fs::remove_dir_all(root.path()).unwrap();
}
