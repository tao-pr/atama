//! The tree view of `atama status --tree`.
//!
//! [`render`] writes the JSON state of a run (see [`crate::progress`]) as a
//! tree: the job, then each task, then the actions of a task that runs,
//! failed or used its time, with the progress of their agents. The colors
//! follow the status: green for succeeded, yellow for running and time up, red for failed, and gray for
//! pending, skipped and not run. Without Unicode, the tree uses ASCII
//! characters only.

use serde_json::Value;

use crate::printer::paint;

const GREEN: &str = "32";
const YELLOW: &str = "33";
const RED: &str = "31";
const GRAY: &str = "90";
const BOLD: &str = "1";

/// The most characters of an action in the tree.
pub const MAX_ACTION_CHARS: usize = 80;

/// The part of the context limit, or of the context window without a
/// limit, at which the tree shows the context in yellow.
pub const CONTEXT_WARNING: f64 = 0.8;

/// The characters of the tree.
struct Glyphs {
    branch: &'static str,
    last: &'static str,
    pipe: &'static str,
    space: &'static str,
}

const UNICODE: Glyphs = Glyphs {
    branch: "├── ",
    last: "└── ",
    pipe: "│   ",
    space: "    ",
};

const ASCII: Glyphs = Glyphs {
    branch: "|-- ",
    last: "`-- ",
    pipe: "|   ",
    space: "    ",
};

/// Whether the terminal can show Unicode, from the first of `LC_ALL`,
/// `LC_CTYPE` and `LANG` that `env` has and that is not empty. The value
/// must name UTF-8.
pub fn unicode_allowed(env: impl Fn(&str) -> Option<String>) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| env(name).filter(|value| !value.is_empty()))
        .is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("utf-8") || value.contains("utf8")
        })
}

/// A duration in seconds, as in `41s`, `2m05s` or `1h12m`.
pub fn format_seconds(seconds: i64) -> String {
    let seconds = seconds.max(0);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m{:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h{:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// A count of tokens, as in `950`, `1.2k`, `812k` or `5.0M`.
pub fn format_count(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..10_000 => format!("{:.1}k", count as f64 / 1_000.0),
        10_000..1_000_000 => format!("{}k", (count as f64 / 1_000.0).round() as u64),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

/// The symbol of a status, and its color.
fn symbol(status: &str, unicode: bool) -> (&'static str, &'static str) {
    let (unicode_symbol, ascii_symbol, code) = match status {
        "succeeded" => ("✓", "+", GREEN),
        "time_up" => ("◷", "~", YELLOW),
        "failed" | "died" | "stopped" | "stale" => ("✗", "x", RED),
        "running" => ("▶", ">", YELLOW),
        "pending" => ("○", "o", GRAY),
        "skipped" => ("-", "-", GRAY),
        _ => ("·", ".", GRAY),
    };
    (
        if unicode {
            unicode_symbol
        } else {
            ascii_symbol
        },
        code,
    )
}

/// The first line of `text` that is not blank, cut after `max`
/// characters.
fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .trim();
    let mut cut: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        cut.push_str("...");
    }
    cut
}

fn elapsed(item: &Value) -> Option<String> {
    item["elapsed_s"].as_i64().map(format_seconds)
}

/// The time limit of the agent of an action, in seconds. In a long loop,
/// it is the limit of the whole loop, because the time of the action is the
/// time of the loop.
fn time_limit(action: &Value) -> Option<i64> {
    let agent = &action["agent"];
    agent["loop_time_limit_s"]
        .as_i64()
        .or_else(|| agent["time_limit_s"].as_i64())
}

/// Whether the action is a `foreach`. Its time limit is for each item, but
/// its elapsed time is that of all items.
fn is_foreach(action: &Value) -> bool {
    action["action"]
        .as_str()
        .is_some_and(|text| text.starts_with("foreach "))
}

/// The elapsed time of `item`, and the time limit of `action` if it has
/// one, as in `2m05s / 30m00s`.
fn elapsed_of_limit(item: &Value, action: &Value) -> Option<String> {
    let used = elapsed(item);
    match time_limit(action).filter(|_| !is_foreach(action)) {
        Some(limit) => Some(format!(
            "{} / {}",
            used.as_deref().unwrap_or("-"),
            format_seconds(limit)
        )),
        None => used,
    }
}

/// A number with its English ending, as in `1st`, `2nd`, `11th` or `23rd`.
pub fn ordinal(number: u64) -> String {
    let ending = match (number % 10, number % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{number}{ending}")
}

/// Writes the state `state` as a tree. `color` turns on ANSI colors, and
/// `unicode` the Unicode characters.
pub fn render(state: &Value, color: bool, unicode: bool) -> String {
    let glyphs = if unicode { &UNICODE } else { &ASCII };
    let status = state["status"].as_str().unwrap_or("?");
    let (_, code) = symbol(status, unicode);
    let mut header = vec![
        paint(color, BOLD, state["job"].as_str().unwrap_or("?")),
        paint(color, code, status),
    ];
    header.extend(elapsed(state));
    header.push(format!("(run {})", state["run_id"].as_str().unwrap_or("?")));
    if let Some(restarts) = state["restarts"].as_u64().filter(|n| *n > 0) {
        header.push(format!("restarts {restarts}"));
    }
    let mut lines = vec![header.join("  ")];

    let next: Vec<&str> = state["next"]
        .as_array()
        .map(|next| next.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let empty = Vec::new();
    let tasks = state["tasks"].as_array().unwrap_or(&empty);
    for (index, task) in tasks.iter().enumerate() {
        let is_last = index + 1 == tasks.len();
        let (joint, indent) = match is_last {
            true => (glyphs.last, glyphs.space),
            false => (glyphs.branch, glyphs.pipe),
        };
        let status = task["status"].as_str().unwrap_or("?");
        lines.push(format!("{joint}{}", task_line(task, &next, color, unicode)));
        if !matches!(status, "running" | "failed" | "time_up") {
            continue;
        }
        let actions = task["actions"].as_array().unwrap_or(&empty);
        for (number, action) in actions.iter().enumerate() {
            let is_last = number + 1 == actions.len();
            let (joint, below) = match is_last {
                true => (glyphs.last, glyphs.space),
                false => (glyphs.branch, glyphs.pipe),
            };
            let prefix = format!("{indent}{joint}");
            lines.push(format!("{prefix}{}", action_line(action, color, unicode)));
            let detail = format!("{indent}{below}  ");
            for line in action_details(action, color) {
                lines.push(format!("{detail}{line}"));
            }
        }
    }
    lines.join("\n") + "\n"
}

fn task_line(task: &Value, next: &[&str], color: bool, unicode: bool) -> String {
    let id = task["id"].as_str().unwrap_or("?");
    let status = task["status"].as_str().unwrap_or("?");
    let (symbol, code) = symbol(status, unicode);
    let mut parts = vec![paint(color, code, &format!("{symbol} {id}"))];
    // The time of a task is that of its agent only if the task has one
    // action and one attempt.
    parts.extend(match task["actions"].as_array().map(Vec::as_slice) {
        Some([action]) if task["attempts"].as_u64().unwrap_or(1) <= 1 => {
            elapsed_of_limit(task, action)
        }
        _ => elapsed(task),
    });
    match status {
        "skipped" => parts.push(paint(color, GRAY, "skipped")),
        "time_up" => parts.push(paint(color, YELLOW, "time up")),
        "not_run" => parts.push(paint(color, GRAY, "not run")),
        "pending" if next.contains(&id) => parts.push(paint(color, GRAY, "next")),
        _ => {}
    }
    if let Some(attempts) = task["attempts"].as_u64().filter(|n| *n > 1) {
        parts.push(format!("attempt {attempts}"));
    }
    parts.join("  ")
}

fn action_line(action: &Value, color: bool, unicode: bool) -> String {
    let status = action["status"].as_str().unwrap_or("?");
    let (symbol, code) = symbol(status, unicode);
    let text = match &action["agent"] {
        Value::Object(agent) => {
            let name = agent.get("agent").and_then(Value::as_str).unwrap_or("?");
            match agent.get("profile").and_then(Value::as_str) {
                Some(profile) => format!("agent:{name} ({profile})"),
                None => format!("agent:{name}"),
            }
        }
        _ => first_line(action["action"].as_str().unwrap_or("?"), MAX_ACTION_CHARS),
    };
    let mut parts = vec![paint(color, code, &format!("{symbol} {text}"))];
    parts.extend(elapsed_of_limit(action, action));
    parts.join("  ")
}

/// The lines under an action: the progress of its agent, and its error.
fn action_details(action: &Value, color: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let status = action["status"].as_str().unwrap_or("?");
    let agent = &action["agent"];
    if agent.is_object() && matches!(status, "running" | "failed" | "time_up") {
        let item_limit = time_limit(action).filter(|_| is_foreach(action));
        lines.extend(agent_lines(agent, item_limit, color));
    }
    if let Some(error) = action["error"].as_str() {
        let line = format!("error: {}", first_line(error, MAX_ACTION_CHARS));
        lines.push(paint(color, RED, &line));
    }
    lines
}

/// `<used>/<limit>`, or `<used>` without a limit.
fn of(used: Option<u64>, limit: Option<u64>, format: fn(u64) -> String) -> Option<String> {
    let used = used?;
    Some(match limit {
        Some(limit) => format!("{}/{}", format(used), format(limit)),
        None => format(used),
    })
}

/// The context of an agent, as in `context 21k/33k (64%)`. With a context
/// window, the text shows the window, and it is yellow when the context
/// reaches the limit where the agent acts. Without a window, it shows the
/// limit, and it is yellow at [`CONTEXT_WARNING`] of it.
fn context_text(agent: &Value, color: bool) -> Option<String> {
    let used = agent["context_tokens"].as_u64()?;
    let window = agent["context_window"].as_u64();
    let limit = agent["context_limit"].as_u64();
    let (of, warn) = match (window, limit) {
        (Some(window), Some(limit)) => (window, used >= limit),
        (Some(window), None) => (window, used as f64 >= window as f64 * CONTEXT_WARNING),
        (None, Some(limit)) => (limit, used as f64 >= limit as f64 * CONTEXT_WARNING),
        (None, None) => (0, false),
    };
    if of == 0 {
        return Some(format!("context {}", format_count(used)));
    }
    let text = format!(
        "context {}/{} ({:.0}%)",
        format_count(used),
        format_count(of),
        used as f64 / of as f64 * 100.0
    );
    Some(match warn {
        true => paint(color, YELLOW, &text),
        false => text,
    })
}

/// The names of the last tool calls, one on each line, with their numbers.
/// The first line is `...` if there are calls before them.
fn tool_lines(agent: &Value) -> Vec<String> {
    let names: Vec<&str> = agent["recent_tools"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let calls = agent["tool_calls"].as_u64().unwrap_or(0);
    let hidden = calls.saturating_sub(names.len() as u64);
    let mut lines = Vec::new();
    if hidden > 0 && !names.is_empty() {
        lines.push("  ...".to_string());
    }
    for (number, name) in (hidden + 1..).zip(names) {
        let name = first_line(name, MAX_ACTION_CHARS);
        lines.push(format!("  {} {name}", ordinal(number)));
    }
    lines
}

/// The lines of an agent. `item_limit` is the time limit of each item of a
/// `foreach`, in seconds.
fn agent_lines(agent: &Value, item_limit: Option<i64>, color: bool) -> Vec<String> {
    let number = |key: &str| agent[key].as_u64();
    let plain = |n: u64| n.to_string();
    let mut first = Vec::new();
    for (name, used, limit) in [
        ("round", "round", "max_rounds"),
        ("step", "step", "max_steps"),
        ("iteration", "iteration", "max_iterations"),
        ("turn", "turn", "max_turns"),
    ] {
        if let Some(text) = of(number(used), number(limit), plain) {
            first.push(format!("{name} {text}"));
        }
    }
    if let Some(stalls) = number("stalls").filter(|n| *n > 0) {
        first.push(format!("stalls {stalls}"));
    }
    if let Some(limit) = item_limit {
        first.push(format!("time limit {} per item", format_seconds(limit)));
    }
    if let Some(calls) = number("tool_calls").filter(|n| *n > 0) {
        first.push(format!("tools {calls}"));
    }

    let mut second = Vec::new();
    if let Some(text) = of(number("tokens"), number("token_budget"), format_count) {
        second.push(format!("tokens {text}"));
    }
    if let Some(text) = context_text(agent, color) {
        second.push(text);
    }
    if let Some(compactions) = number("compactions").filter(|n| *n > 0) {
        second.push(format!("compactions {compactions}"));
    }
    if let Some(tokens) = number("loop_tokens").filter(|n| *n > 0) {
        second.push(format!("loop tokens {}", format_count(tokens)));
    }

    let mut lines = Vec::new();
    if !first.is_empty() {
        lines.push(first.join("  "));
    }
    lines.extend(tool_lines(agent));
    if !second.is_empty() {
        lines.push(second.join("  "));
    }
    if let Some(check) = agent["last_check"].as_str() {
        lines.push(format!("last check: {check}"));
    }
    if let Some(session) = agent["session"].as_str() {
        lines.push(format!("session {session}"));
    }
    lines
}
