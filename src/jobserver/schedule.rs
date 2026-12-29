//! The schedule file of a job, `<id>.schedule` (section 4 of the plan).
//!
//! Each line is `<key>: <value>`. A line that starts with `#` is a comment,
//! and an empty line is skipped.

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, TimeZone};

use super::config::OnFailedJob;
use crate::agent_loop_openai_compat::agent_options::{format_duration, parse_duration};
use crate::progress::timestamp;

/// The default of `max_restarts`.
pub const DEFAULT_MAX_RESTARTS: u32 = 3;

/// The formats of a local time in `at:`, without an offset.
const LOCAL_FORMATS: [&str; 4] = [
    "%Y-%m-%d %H:%M",
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%dT%H:%M",
    "%Y-%m-%dT%H:%M:%S",
];

/// The trigger time of `at:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    /// A time with an offset.
    Time(DateTime<FixedOffset>),
    /// `now`: the job is due when the schedule file is there. Its trigger
    /// time is the modification time of the file.
    Now,
}

impl At {
    /// Reads a value of `at:`: an RFC 3339 time with an offset, a local
    /// time as `2026-12-14 02:00`, or `now`.
    pub fn parse(value: &str) -> Result<At, String> {
        let value = value.trim();
        if value == "now" {
            return Ok(At::Now);
        }
        if let Ok(time) = DateTime::parse_from_rfc3339(value) {
            return Ok(At::Time(time));
        }
        let naive = LOCAL_FORMATS
            .iter()
            .find_map(|format| NaiveDateTime::parse_from_str(value, format).ok())
            .ok_or_else(|| {
                format!(
                    "`{value}` is not a time, expected `now`, a local time as \
                     `2026-12-14 02:00`, or a time with an offset as \
                     `2026-12-14T02:00:00+01:00`"
                )
            })?;
        Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|time| At::Time(time.fixed_offset()))
            .ok_or_else(|| format!("`{value}` does not exist in the local time zone"))
    }

    /// The trigger time. `modified` is the modification time of the
    /// schedule file, the trigger time of [`At::Now`].
    pub fn time(&self, modified: DateTime<FixedOffset>) -> DateTime<FixedOffset> {
        match self {
            At::Time(time) => *time,
            At::Now => modified,
        }
    }
}

/// The schedule of one job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    /// `at:`, the trigger time.
    pub at: At,
    /// `workdir:`, the working directory of the job process. `None` uses
    /// the working directory of the server.
    pub workdir: Option<PathBuf>,
    /// `max_restarts:`, the most restarts after a lost job process.
    pub max_restarts: u32,
    /// `max_time:`, the time limit of the job from its first start, with
    /// each restart and its second attempt. `None` sets no limit.
    pub max_time: Option<Duration>,
    /// `on_failed_job:`, what the server does when this job fails for the
    /// first time. It overrides `on_failed_job` of the server, also with
    /// `ignore`. `None` uses the value of the server.
    pub on_failed_job: Option<OnFailedJob>,
    /// `args:`, more arguments for `atama run`.
    pub args: Vec<String>,
}

impl Schedule {
    /// A schedule with the trigger time `at` and the defaults.
    pub fn new(at: At) -> Self {
        Schedule {
            at,
            workdir: None,
            max_restarts: DEFAULT_MAX_RESTARTS,
            max_time: None,
            on_failed_job: None,
            args: Vec::new(),
        }
    }

    /// Reads the text of a schedule file. An error names the line, as in
    /// `line 2: ...`.
    pub fn parse(text: &str) -> Result<Schedule, String> {
        let mut at = None;
        let mut workdir = None;
        let mut max_restarts = None;
        let mut max_time = None;
        let mut on_failed_job = None;
        let mut args = None;
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let error = |message: String| format!("line {}: {message}", index + 1);
            let Some((key, value)) = line.split_once(':') else {
                return Err(error(format!("expected `<key>: <value>`, found `{line}`")));
            };
            let (key, value) = (key.trim(), value.trim());
            let twice = || error(format!("`{key}` is set twice"));
            match key {
                "at" => {
                    let value = At::parse(value).map_err(&error)?;
                    if at.replace(value).is_some() {
                        return Err(twice());
                    }
                }
                "workdir" => {
                    let path = PathBuf::from(value);
                    if !path.is_absolute() {
                        return Err(error(format!("`workdir: {value}` is not an absolute path")));
                    }
                    if workdir.replace(path).is_some() {
                        return Err(twice());
                    }
                }
                "max_restarts" => {
                    let value = value.parse::<u32>().map_err(|_| {
                        error(format!("`max_restarts: {value}` is not a whole number"))
                    })?;
                    if max_restarts.replace(value).is_some() {
                        return Err(twice());
                    }
                }
                "max_time" => {
                    let value = parse_duration(value).map_err(|_| {
                        error(format!(
                            "`max_time: {value}` is not a duration, expected a positive number \
                             and a unit as in `90s`, `20m` or `1h`"
                        ))
                    })?;
                    if max_time.replace(value).is_some() {
                        return Err(twice());
                    }
                }
                "on_failed_job" => {
                    let value = OnFailedJob::parse(value).map_err(&error)?;
                    if on_failed_job.replace(value).is_some() {
                        return Err(twice());
                    }
                }
                "args" => {
                    let value = crate::parser::split_quoted(value).map_err(&error)?;
                    if args.replace(value).is_some() {
                        return Err(twice());
                    }
                }
                _ => {
                    return Err(error(format!(
                        "unknown key `{key}`, expected `at`, `workdir`, \
                         `max_restarts`, `max_time`, `on_failed_job` or `args`"
                    )));
                }
            }
        }
        Ok(Schedule {
            at: at.ok_or("`at` is missing")?,
            workdir,
            max_restarts: max_restarts.unwrap_or(DEFAULT_MAX_RESTARTS),
            max_time,
            on_failed_job,
            args: args.unwrap_or_default(),
        })
    }

    /// The text of the schedule file, with `comments` first, one `# ` line
    /// each. [`Schedule::parse`] reads it back.
    pub fn to_text(&self, comments: &[String]) -> String {
        let mut text = String::new();
        for comment in comments {
            text.push_str(&format!("# {comment}\n"));
        }
        match &self.at {
            At::Time(time) => text.push_str(&format!("at: {}\n", timestamp(*time))),
            At::Now => text.push_str("at: now\n"),
        }
        if let Some(workdir) = &self.workdir {
            text.push_str(&format!("workdir: {}\n", workdir.display()));
        }
        if self.max_restarts != DEFAULT_MAX_RESTARTS {
            text.push_str(&format!("max_restarts: {}\n", self.max_restarts));
        }
        if let Some(max_time) = self.max_time {
            text.push_str(&format!("max_time: {}\n", format_duration(max_time)));
        }
        if let Some(policy) = self.on_failed_job {
            text.push_str(&format!("on_failed_job: {}\n", policy.as_str()));
        }
        if !self.args.is_empty() {
            let args: Vec<String> = self.args.iter().map(|arg| quote(arg)).collect();
            text.push_str(&format!("args: {}\n", args.join(" ")));
        }
        text
    }
}

/// `arg` in double quotes if it is empty or has a space, a quote or a
/// backslash, so that `split_quoted` reads it back.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains(|c: char| c.is_whitespace() || c == '"' || c == '\\') {
        return arg.to_string();
    }
    format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
}
