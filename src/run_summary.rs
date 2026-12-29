//! The summary of a job run: its totals, the time of each task and action,
//! and its failures, as one JSON document.
//!
//! [`summarize`] reads the state of a run and its events (see
//! [`crate::progress`]). The state has only the last attempt of each task,
//! and the `attempt_record` events have the earlier ones, so the totals
//! cover all attempts. Atama writes the summary to `summary.json` in the
//! run directory when the job ends ([`write`]). `atama jobserver summary`
//! adds up the runs of a job (see [`crate::jobserver::summary`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::Path;

use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};

use crate::jobserver::root::write_atomic;
use crate::progress::{ATTEMPT_EVENT, EVENTS_FILE, SUMMARY_FILE, ToolCount};

/// The version of the format of the summary.
pub const SUMMARY_SCHEMA: u64 = 1;

/// The name of the tool for the calls of a run that did not record the
/// names of its tools, because an older Atama wrote it.
pub const UNKNOWN_TOOL: &str = "unknown";

/// The totals of the actions of an attempt, a task, a run or a job.
#[derive(Debug, Clone, Default)]
pub struct Totals {
    tokens: u64,
    cost_cents: Option<u64>,
    tools: BTreeMap<String, ToolCount>,
    /// The agent runs and the tokens of each model and profile.
    models: BTreeMap<(Option<String>, Option<String>), (u64, u64)>,
    judge_models: BTreeSet<String>,
}

impl Totals {
    /// Adds what the action `action` of a state used.
    fn add_action(&mut self, action: &Value) {
        let agent = &action["agent"];
        let profile = agent["profile"].as_str().map(str::to_string);
        let usage = &action["usage"];
        if !usage.is_object() {
            if agent.is_object() {
                self.add_old_agent(agent, profile);
            }
            return;
        }
        let tokens = number(&usage["tokens"]);
        self.tokens += tokens;
        self.add_cost(usage["cost_cents"].as_u64());
        for (name, count) in usage["tools"].as_object().into_iter().flatten() {
            self.add_tool(
                name,
                &ToolCount {
                    calls: number(&count["calls"]),
                    failed: number(&count["failed"]),
                    denied: number(&count["denied"]),
                },
            );
        }
        let runs = number(&usage["agent_runs"]);
        if runs > 0 || tokens > 0 {
            let model = usage["model"].as_str().map(str::to_string);
            self.add_model((model, profile), (runs, tokens));
        }
        self.judge_models.extend(
            list(&usage["judge_models"])
                .iter()
                .filter_map(|model| model.as_str().map(str::to_string)),
        );
    }

    /// Adds an agent of a state without `usage`, from an older Atama.
    fn add_old_agent(&mut self, agent: &Value, profile: Option<String>) {
        let tokens = number(&agent["tokens"]).max(number(&agent["loop_tokens"]));
        self.tokens += tokens;
        let calls = number(&agent["tool_calls"]);
        if calls > 0 {
            let count = ToolCount {
                calls,
                ..ToolCount::default()
            };
            self.add_tool(UNKNOWN_TOOL, &count);
        }
        self.add_model((None, profile), (1, tokens));
    }

    fn add_cost(&mut self, cents: Option<u64>) {
        if let Some(cents) = cents {
            *self.cost_cents.get_or_insert(0) += cents;
        }
    }

    fn add_tool(&mut self, name: &str, count: &ToolCount) {
        let total = self.tools.entry(name.to_string()).or_default();
        total.calls += count.calls;
        total.failed += count.failed;
        total.denied += count.denied;
    }

    fn add_model(&mut self, key: (Option<String>, Option<String>), (runs, tokens): (u64, u64)) {
        let total = self.models.entry(key).or_default();
        total.0 += runs;
        total.1 += tokens;
    }

    /// Adds the totals `other`.
    pub fn add(&mut self, other: &Totals) {
        self.tokens += other.tokens;
        self.add_cost(other.cost_cents);
        for (name, count) in &other.tools {
            self.add_tool(name, count);
        }
        for (key, value) in &other.models {
            self.add_model(key.clone(), *value);
        }
        self.judge_models.extend(other.judge_models.iter().cloned());
    }

    /// Sets the fields of the totals in the JSON object `item`.
    pub fn set_fields(&self, item: &mut Value) {
        let count = |count: &ToolCount| json!({"calls": count.calls, "failed": count.failed, "denied": count.denied});
        let mut all = ToolCount::default();
        let mut by_tool = serde_json::Map::new();
        for (name, tool) in &self.tools {
            all.calls += tool.calls;
            all.failed += tool.failed;
            all.denied += tool.denied;
            by_tool.insert(name.clone(), count(tool));
        }
        let mut calls = count(&all);
        calls["by_tool"] = Value::Object(by_tool);
        let models: Vec<Value> = self
            .models
            .iter()
            .map(|((model, profile), (runs, tokens))| {
                json!({
                    "model": model,
                    "profile": profile,
                    "agent_runs": runs,
                    "tokens": tokens,
                })
            })
            .collect();
        item["tokens"] = json!(self.tokens);
        item["cost_usd"] = json!(self.cost_cents.map(|cents| cents as f64 / 100.0));
        item["models"] = json!(models);
        item["judge_models"] = json!(self.judge_models);
        item["tool_calls"] = calls;
    }
}

/// The summary of one run.
#[derive(Debug, Clone)]
pub struct RunSummary {
    pub totals: Totals,
    /// The failures, the oldest first.
    pub failures: Vec<Value>,
    /// The JSON document, with the totals and the failures.
    pub json: Value,
}

/// Summarizes the run with the state `state` and the text `events` of its
/// events file, at `now`. A line that is not JSON does not count, because
/// Atama can still write the last line of a running job.
pub fn summarize(state: &Value, events: &str, now: DateTime<FixedOffset>) -> RunSummary {
    let events: Vec<Value> = events
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let running = state["status"] == "running";
    let mut totals = Totals::default();
    let mut failures = event_failures(&events);
    let mut tasks = Vec::new();
    for task in list(&state["tasks"]) {
        // The earlier attempts, then the last one.
        let mut records: Vec<(&Value, &Value)> = events
            .iter()
            .filter(|event| event["event"] == ATTEMPT_EVENT && event["task"] == task["id"])
            .map(|event| (&event["restarts"], &event["record"]))
            .collect();
        if number(&task["attempts"]) > 0 {
            records.push((&state["restarts"], task));
        }
        let mut task_totals = Totals::default();
        let mut elapsed = 0;
        let mut attempts = Vec::new();
        for (restarts, record) in records {
            let mut used = Totals::default();
            let seconds = attempt_seconds(record, running.then_some(now));
            elapsed += seconds;
            let actions: Vec<Value> = list(&record["actions"])
                .iter()
                .map(|action| {
                    used.add_action(action);
                    action_json(action)
                })
                .collect();
            attempt_failures(&task["id"], restarts, record, &mut failures);
            attempts.push(json!({
                "restarts": restarts,
                "attempt": record["attempts"],
                "status": record["status"],
                "started_at": attempt_start(record),
                "ended_at": record["ended_at"],
                "elapsed_s": seconds,
                "actions": actions,
            }));
            task_totals.add(&used);
        }
        let mut json = json!({
            "id": task["id"],
            "status": task["status"],
            "elapsed_s": elapsed,
        });
        task_totals.set_fields(&mut json);
        json["attempts"] = json!(attempts);
        totals.add(&task_totals);
        tasks.push(json);
    }
    if state["status"] == "stale" {
        failures.push(json!({
            "time": null,
            "task": null,
            "restarts": state["restarts"],
            "attempt": null,
            "action": null,
            "kind": "run",
            "error": "the process of the run ended without a result",
        }));
    }
    // A failure without a time comes last.
    failures.sort_by_key(|failure| {
        let time = parse_time(&failure["time"]);
        (time.is_none(), time)
    });

    let mut json = json!({
        "schema": SUMMARY_SCHEMA,
        "run_id": state["run_id"],
        "job": state["job"],
        "file": state["file"],
        "status": state["status"],
        "started_at": state["started_at"],
        "ended_at": state["ended_at"],
        "wall_s": state["elapsed_s"],
        "cpu": cpu([&state["cpu"]]),
        "restarts": state["restarts"],
    });
    totals.set_fields(&mut json);
    json["failures"] = json!(failures);
    json["tasks"] = json!(tasks);
    RunSummary {
        totals,
        failures,
        json,
    }
}

/// Writes the summary of the ended run in `dir`, whose state is `state`,
/// to [`SUMMARY_FILE`].
pub fn write(dir: &Path, state: &Value) -> io::Result<()> {
    let events = fs::read_to_string(dir.join(EVENTS_FILE))?;
    let now = parse_time(&state["ended_at"]).unwrap_or_default();
    let summary = summarize(state, &events, now);
    let text = serde_json::to_string_pretty(&summary.json).map_err(io::Error::other)?;
    write_atomic(&dir.join(SUMMARY_FILE), format!("{text}\n").as_bytes())
}

/// The sum of the CPU times `times`, or `null` if one of them is missing
/// or there is none.
pub fn cpu<'a>(times: impl IntoIterator<Item = &'a Value>) -> Value {
    let mut sum: Option<(f64, f64)> = None;
    for time in times {
        let (Some(user), Some(system)) = (time["user_s"].as_f64(), time["system_s"].as_f64())
        else {
            return Value::Null;
        };
        let total = sum.get_or_insert((0.0, 0.0));
        total.0 += user;
        total.1 += system;
    }
    match sum {
        Some((user, system)) => json!({
            "user_s": round_seconds(user),
            "system_s": round_seconds(system),
            "total_s": round_seconds(user + system),
        }),
        None => Value::Null,
    }
}

/// `seconds` with at most three digits after the point.
pub(crate) fn round_seconds(seconds: f64) -> f64 {
    (seconds * 1_000.0).round() / 1_000.0
}

/// The action of an attempt, with what it used.
fn action_json(action: &Value) -> Value {
    let mut json = json!({
        "index": action["index"],
        "action": action["action"],
        "status": action["status"],
        "started_at": action["started_at"],
        "ended_at": action["ended_at"],
        "elapsed_s": action["elapsed_s"],
        "error": action["error"],
        "agent": action["agent"]["agent"],
    });
    let mut used = Totals::default();
    used.add_action(action);
    used.set_fields(&mut json);
    json
}

/// The start of an attempt. A state of an older Atama has only the start
/// of the task.
fn attempt_start(record: &Value) -> &Value {
    match &record["attempt_started_at"] {
        Value::Null => &record["started_at"],
        start => start,
    }
}

/// The seconds of an attempt. `now` is the end of an attempt that still
/// runs. The attempt of a dead process has only its last known time.
fn attempt_seconds(record: &Value, now: Option<DateTime<FixedOffset>>) -> i64 {
    let start = parse_time(attempt_start(record));
    match (start, parse_time(&record["ended_at"]).or(now)) {
        (Some(start), Some(end)) => (end - start).num_seconds().max(0),
        _ => record["elapsed_s"].as_i64().unwrap_or(0),
    }
}

/// Adds the failed actions of an attempt to `failures`. A failed attempt
/// without a failed action, as for a `skip_if` file that does not read,
/// gives one failure of the task.
fn attempt_failures(id: &Value, restarts: &Value, record: &Value, failures: &mut Vec<Value>) {
    let before = failures.len();
    for action in list(&record["actions"]) {
        if action["status"] == "failed" {
            failures.push(json!({
                "time": action["ended_at"],
                "task": id,
                "restarts": restarts,
                "attempt": record["attempts"],
                "action": action["index"],
                "kind": "action",
                "error": action["error"],
            }));
        }
    }
    if record["status"] == "failed" && failures.len() == before {
        failures.push(json!({
            "time": record["ended_at"],
            "task": id,
            "restarts": restarts,
            "attempt": record["attempts"],
            "action": null,
            "kind": "task",
            "error": null,
        }));
    }
}

/// The failed checks of the agents, from the events `check_failed` and
/// `round_ended`. The agent went on after most of them.
fn event_failures(events: &[Value]) -> Vec<Value> {
    let mut failures = Vec::new();
    let mut restarts = json!(0);
    let mut attempts: HashMap<&str, &Value> = HashMap::new();
    for event in events {
        let task = event["task"].as_str().unwrap_or_default();
        let (kind, error) = match event["event"].as_str() {
            Some("pass_started") => {
                restarts = event["restarts"].clone();
                continue;
            }
            Some("task_started") => {
                attempts.insert(task, &event["attempt"]);
                continue;
            }
            Some("check_failed") => ("check", &event["error"]),
            Some("round_ended") => ("round", &event["check"]),
            _ => continue,
        };
        failures.push(json!({
            "time": event["time"],
            "task": task,
            "restarts": restarts,
            "attempt": attempts.get(task),
            "action": event["action"],
            "kind": kind,
            "error": error,
        }));
    }
    failures
}

fn parse_time(value: &Value) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value.as_str()?).ok()
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
