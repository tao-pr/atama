//! `atama jobserver ps`: the running jobs, with the current task and
//! action of each (section 8.3 of the plan).
//!
//! [`collect`] reads the jobs of `running/` and the newest run of each in
//! `runs/<id>/`, the same `state.json` that `atama status` reads. [`render`]
//! writes one line for each job, and [`render_tree`] the tree of
//! `status_tree::render` for each job. Both only read files.

use std::io;

use chrono::{DateTime, Duration, FixedOffset};
use serde_json::{Value, json};

use super::root::{Folder, Kind, Root};
use super::view::{Entry, format_span, or_dash, read_entry, table};
use crate::progress::{self, timestamp};
use crate::status_tree;

/// The most characters of an action that is not an agent, in the line of
/// a job.
pub const MAX_ACTION_CHARS: usize = 60;

/// One running job, and the state of its current run.
#[derive(Debug, Clone, PartialEq)]
pub struct PsJob {
    pub entry: Entry,
    /// The state of the newest run of the job, as `progress::read_state`
    /// gives it, or `None` if the job has no run yet.
    pub state: Option<Value>,
}

impl PsJob {
    /// The ID of the job.
    pub fn id(&self) -> &str {
        &self.entry.id
    }

    /// The PID of the job process, from its status file.
    pub fn pid(&self) -> Option<u32> {
        self.entry.status.as_ref().and_then(|status| status.pid)
    }

    /// The running task of the run and its running action, as text.
    pub fn current(&self) -> (Option<String>, Option<String>) {
        match &self.state {
            Some(state) => current(state),
            None => (None, None),
        }
    }

    /// The JSON object of the job: the fields of `list --json`, the task,
    /// the action and the state of the run.
    pub fn to_json(&self, root: &Root, now: DateTime<FixedOffset>) -> Value {
        let (task, action) = self.current();
        let mut json = self.entry.to_json(root, now);
        json["task"] = json!(task);
        json["action"] = json!(action);
        json["run"] = self.state.clone().unwrap_or(Value::Null);
        json
    }
}

/// Reads the running jobs of `root`, in the order of their starts. With
/// `id`, it reads only that job. `alive` asks whether a process exists,
/// as `progress::process_alive` does.
pub fn collect(
    root: &Root,
    id: Option<&str>,
    now: DateTime<FixedOffset>,
    alive: impl Fn(u32) -> bool + Copy,
) -> io::Result<Vec<PsJob>> {
    let mut jobs: Vec<PsJob> = root
        .scan(Folder::Running)?
        .iter()
        .filter(|files| files.has(Kind::Job))
        .filter(|files| id.is_none_or(|id| files.base == id))
        .map(|files| {
            let entry = read_entry(root, files);
            let state = current_run(root, &entry, now, alive);
            PsJob { entry, state }
        })
        .collect();
    jobs.sort_by_key(|job| {
        let started = job.entry.status.as_ref().and_then(|s| s.started_at);
        (started.is_none(), started, job.entry.id.clone())
    });
    Ok(jobs)
}

/// The state of the newest run of the job `entry` in `runs/<id>/`. A run
/// that started before `started_at` of the status file belongs to an
/// earlier job with the same ID, so the job has no run yet.
pub fn current_run(
    root: &Root,
    entry: &Entry,
    now: DateTime<FixedOffset>,
    alive: impl Fn(u32) -> bool,
) -> Option<Value> {
    let dir = root.runs_dir().join(&entry.id);
    let id = progress::list_runs(&dir).pop()?;
    let state = progress::read_state(&dir, &id, now, alive).ok()?;
    let since = entry.status.as_ref().and_then(|status| status.started_at);
    let started = state["started_at"]
        .as_str()
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok());
    if let (Some(since), Some(started)) = (since, started)
        && started < since - Duration::seconds(1)
    {
        return None;
    }
    Some(state)
}

/// The running task of `state`, and the running action of that task. An
/// agent action shows its agent, its profile and its progress, as in
/// `agent:summarizer (haiku)  round 2/4`.
pub fn current(state: &Value) -> (Option<String>, Option<String>) {
    let empty = Vec::new();
    let tasks = state["tasks"].as_array().unwrap_or(&empty);
    let Some(task) = tasks.iter().find(|task| task["status"] == "running") else {
        return (None, None);
    };
    let name = task["id"].as_str().map(str::to_string);
    let actions: Vec<&Value> = task["actions"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter(|action| action["status"] == "running")
        .collect();
    let Some(first) = actions.first() else {
        return (name, None);
    };
    let mut text = action_text(first);
    if actions.len() > 1 {
        text.push_str(&format!("  (+{} more)", actions.len() - 1));
    }
    (name, Some(text))
}

/// The text of one action in the line of a job.
fn action_text(action: &Value) -> String {
    let agent = &action["agent"];
    if !agent.is_object() {
        let text = action["action"].as_str().unwrap_or("?");
        let line = text.lines().next().unwrap_or_default().trim();
        let mut cut: String = line.chars().take(MAX_ACTION_CHARS).collect();
        if line.chars().count() > MAX_ACTION_CHARS {
            cut.push_str("...");
        }
        return cut;
    }
    let name = agent["agent"].as_str().unwrap_or("?");
    let mut text = match agent["profile"].as_str() {
        Some(profile) => format!("agent:{name} ({profile})"),
        None => format!("agent:{name}"),
    };
    let progress = [
        ("round", "max_rounds"),
        ("step", "max_steps"),
        ("iteration", "max_iterations"),
        ("turn", "max_turns"),
    ]
    .into_iter()
    .find_map(|(key, limit)| {
        let used = agent[key].as_u64()?;
        Some(match agent[limit].as_u64() {
            Some(limit) => format!("{key} {used}/{limit}"),
            None => format!("{key} {used}"),
        })
    });
    if let Some(progress) = progress {
        text.push_str(&format!("  {progress}"));
    }
    text
}

/// The note of a job in its line: its problem, or why it has no task.
fn note(job: &PsJob) -> Option<String> {
    if let Some(problem) = &job.entry.problem {
        return Some(problem.clone());
    }
    let state = match &job.state {
        None => return Some("no run yet".to_string()),
        Some(state) => state,
    };
    match state["status"].as_str() {
        Some("running") => None,
        Some(status) => Some(format!("run {status}")),
        None => None,
    }
}

/// The running jobs, one line each: the ID, the PID, the elapsed time,
/// the task and the action.
pub fn render(jobs: &[PsJob], now: DateTime<FixedOffset>) -> String {
    if jobs.is_empty() {
        return "no job runs\n".to_string();
    }
    let rows = jobs
        .iter()
        .map(|job| {
            let (task, action) = job.current();
            let cells = vec![
                job.id().to_string(),
                or_dash(job.pid()),
                or_dash(job.entry.elapsed(now).map(format_span)),
                or_dash(task),
                or_dash(action),
            ];
            (cells, note(job))
        })
        .collect();
    table("", &["ID", "PID", "ELAPSED", "TASK", "ACTION"], rows)
}

/// The tree of the current run of each job, after a line with the ID, the
/// PID and the elapsed time of the job. `color` and `unicode` work as for
/// `status_tree::render`.
pub fn render_tree(
    jobs: &[PsJob],
    now: DateTime<FixedOffset>,
    color: bool,
    unicode: bool,
) -> String {
    if jobs.is_empty() {
        return "no job runs\n".to_string();
    }
    let mut parts = Vec::new();
    for job in jobs {
        let mut head = format!("{}  PID {}", job.id(), or_dash(job.pid()));
        if let Some(elapsed) = job.entry.elapsed(now) {
            head.push_str(&format!("  {}", format_span(elapsed)));
        }
        if let Some(problem) = &job.entry.problem {
            head.push_str(&format!("  ({problem})"));
        }
        let body = match &job.state {
            Some(state) => status_tree::render(state, color, unicode),
            None => "no run yet\n".to_string(),
        };
        parts.push(format!("{head}\n{body}"));
    }
    parts.join("\n")
}

/// The JSON document of `ps --json`.
pub fn to_json(root: &Root, jobs: &[PsJob], now: DateTime<FixedOffset>) -> Value {
    json!({
        "root": root.path().display().to_string(),
        "time": timestamp(now),
        "running": jobs.iter().map(|job| job.to_json(root, now)).collect::<Vec<_>>(),
    })
}
