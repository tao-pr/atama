//! `atama jobserver summary`: the totals of all runs of one job.
//!
//! [`collect`] finds the job as `logs` does, the running or pending job
//! first, then the newest ended one. It summarizes each run of the job
//! with [`crate::run_summary`], and adds them up. It only reads files, so
//! it also works for a running job, and for a run that a `SIGKILL` ended
//! before it wrote its `summary.json`.

use std::fs;
use std::io;

use chrono::{DateTime, Duration, FixedOffset};
use serde_json::{Value, json};

use super::logs;
use super::root::{Folder, Kind, Root};
use super::status::JobStatus;
use super::view::{format_span, or_dash, table};
use crate::progress::{self, EVENTS_FILE, timestamp};
use crate::run_summary::{RunSummary, SUMMARY_SCHEMA, Totals, cpu, summarize};
use crate::status_tree::format_count;

/// The JSON summary of the job `id`, or `None` if no job has the ID.
/// `alive` asks whether a process exists, as `progress::process_alive`
/// does. A status file that does not read is an error.
pub fn collect(
    root: &Root,
    id: &str,
    now: DateTime<FixedOffset>,
    alive: impl Fn(u32) -> bool + Copy,
) -> io::Result<Option<Value>> {
    let Some(job) = logs::find(root, id)?.into_iter().next() else {
        return Ok(None);
    };
    let path = root.dir(job.folder).join(Kind::Status.file_name(&job.base));
    let status = match path.exists() {
        true => JobStatus::read(&path).map_err(io::Error::other)?,
        false => JobStatus::new(id),
    };
    let base = root.runs_dir().join(id);
    let running = job.folder == Folder::Running;
    let mut ids = status.run_ids.clone();
    if running {
        ids.extend(current_runs(&base, &status, now));
    }
    ids.sort();
    ids.dedup();

    let mut runs: Vec<RunSummary> = Vec::new();
    let mut missing = Vec::new();
    for run in ids {
        // The process of an ended job does not run, also if a new process
        // has its PID.
        let Ok(state) = progress::read_state(&base, &run, now, |pid| running && alive(pid)) else {
            missing.push(run);
            continue;
        };
        let events = fs::read_to_string(base.join(&run).join(EVENTS_FILE)).unwrap_or_default();
        runs.push(summarize(&state, &events, now));
    }

    let mut totals = Totals::default();
    let mut failures = Vec::new();
    for run in &runs {
        totals.add(&run.totals);
        for failure in &run.failures {
            let mut failure = failure.clone();
            failure["run_id"] = run.json["run_id"].clone();
            failures.push(failure);
        }
    }
    let wall: i64 = runs
        .iter()
        .filter_map(|run| run.json["wall_s"].as_i64())
        .sum();
    let time = |time: Option<DateTime<FixedOffset>>| time.map(timestamp);
    let mut json = json!({
        "schema": SUMMARY_SCHEMA,
        "id": id,
        "state": job.folder.name(),
        "trigger_at": time(status.trigger_at),
        "started_at": time(status.started_at),
        "ended_at": time(status.ended_at),
        "exit_code": status.exit_code,
        "starts": status.starts,
        "attempt": status.attempt,
        "wall_s": wall,
        "cpu": cpu(runs.iter().map(|run| &run.json["cpu"])),
    });
    totals.set_fields(&mut json);
    json["failures"] = json!(failures);
    json["missing_runs"] = json!(missing);
    json["runs"] = runs.into_iter().map(|run| run.json).collect();
    Ok(Some(json))
}

/// The runs of the process of a running job. The server adds them to
/// `run_ids` only at the end of the job. A run that started before the job
/// belongs to an earlier process with the same PID.
fn current_runs(
    base: &std::path::Path,
    status: &JobStatus,
    now: DateTime<FixedOffset>,
) -> Vec<String> {
    let (Some(pid), Some(since)) = (status.pid, status.started_at) else {
        return Vec::new();
    };
    progress::list_runs(base)
        .into_iter()
        .filter(|id| {
            progress::read_state(base, id, now, |_| true).is_ok_and(|state| {
                state["pid"].as_u64() == Some(u64::from(pid))
                    && state["started_at"]
                        .as_str()
                        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                        .is_some_and(|started| started >= since - Duration::seconds(1))
            })
        })
        .collect()
}

/// The summary `json` of [`collect`] as text: the totals, the tasks of
/// each run, the models, the tools and the failures.
pub fn render(json: &Value) -> String {
    let empty = Vec::new();
    let list = |value: &Value| value.as_array().unwrap_or(&empty).clone();
    let text = |value: &Value| or_dash(value.as_str());
    let count = |value: &Value| format_count(value.as_u64().unwrap_or(0));
    let span = |value: &Value| or_dash(value.as_i64().map(format_span));

    let mut line = format!(
        "{}  {}  wall {}",
        text(&json["id"]),
        text(&json["state"]),
        span(&json["wall_s"])
    );
    if let Some(seconds) = json["cpu"]["total_s"].as_f64() {
        line.push_str(&format!("  CPU {seconds:.1}s"));
    }
    line.push_str(&format!("  {} tokens", count(&json["tokens"])));
    if let Some(cost) = json["cost_usd"].as_f64() {
        line.push_str(&format!("  ${cost:.2}"));
    }
    let calls = &json["tool_calls"];
    line.push_str(&format!("  {} tool calls", count(&calls["calls"])));
    let mut parts = vec![line + "\n"];

    for run in list(&json["runs"]) {
        let rows = list(&run["tasks"])
            .iter()
            .map(|task| {
                let cells = vec![
                    text(&task["id"]),
                    text(&task["status"]),
                    list(&task["attempts"]).len().to_string(),
                    span(&task["elapsed_s"]),
                    count(&task["tokens"]),
                    count(&task["tool_calls"]["calls"]),
                ];
                (cells, None)
            })
            .collect();
        let header = ["TASK", "STATUS", "ATTEMPTS", "TIME", "TOKENS", "TOOL CALLS"];
        parts.push(format!(
            "Run {}  {}  {}\n{}",
            text(&run["run_id"]),
            text(&run["status"]),
            span(&run["wall_s"]),
            table("", &header, rows)
        ));
    }
    let models = list(&json["models"]);
    if !models.is_empty() {
        let rows = models
            .iter()
            .map(|model| {
                let cells = vec![
                    text(&model["model"]),
                    text(&model["profile"]),
                    count(&model["agent_runs"]),
                    count(&model["tokens"]),
                ];
                (cells, None)
            })
            .collect();
        parts.push(table("", &["MODEL", "PROFILE", "RUNS", "TOKENS"], rows));
    }
    let tools = calls["by_tool"].as_object().cloned().unwrap_or_default();
    if !tools.is_empty() {
        let rows = tools
            .iter()
            .map(|(name, tool)| {
                let cells = vec![
                    name.clone(),
                    count(&tool["calls"]),
                    count(&tool["failed"]),
                    count(&tool["denied"]),
                ];
                (cells, None)
            })
            .collect();
        parts.push(table("", &["TOOL", "CALLS", "FAILED", "DENIED"], rows));
    }
    let failures = list(&json["failures"]);
    if !failures.is_empty() {
        let rows = failures
            .iter()
            .map(|failure| {
                let error = failure["error"].as_str().unwrap_or("-");
                let first = error.lines().next().unwrap_or_default();
                let mut short: String = first.chars().take(MAX_ERROR_CHARS).collect();
                if short.len() < error.trim_end().len() {
                    short.push_str("...");
                }
                let cells = vec![
                    text(&failure["time"]),
                    text(&failure["kind"]),
                    text(&failure["task"]),
                    short,
                ];
                (cells, None)
            })
            .collect();
        parts.push(table("", &["FAILED AT", "KIND", "TASK", "ERROR"], rows));
    }
    let missing = list(&json["missing_runs"]);
    if !missing.is_empty() {
        let ids: Vec<String> = missing.iter().map(text).collect();
        parts.push(format!("Runs without a state: {}\n", ids.join(", ")));
    }
    parts.join("\n")
}

/// The most characters of an error in the text of [`render`].
const MAX_ERROR_CHARS: usize = 100;
