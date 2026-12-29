//! The status file of a job, `<id>.status.json`: the record of the server
//! for the job (section 3.3 of the plan).
//!
//! Only the server writes it. Phase 1 reads it for `list`. A field that is
//! missing in the file is `None`, or its default, so that a file of an
//! older or a hand-made record still reads.

use std::fs;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, FixedOffset};
use serde_json::{Map, Value, json};

use super::root::write_atomic;
use crate::progress::timestamp;

/// The version of the format of the status file.
pub const STATUS_SCHEMA: u64 = 1;

/// The record of the server for one job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobStatus {
    pub id: String,
    pub trigger_at: Option<DateTime<FixedOffset>>,
    pub workdir: Option<String>,
    /// The last start: a restart and a second attempt change it.
    pub started_at: Option<DateTime<FixedOffset>>,
    /// The first start, from which `max_time:` counts.
    pub first_started_at: Option<DateTime<FixedOffset>>,
    pub ended_at: Option<DateTime<FixedOffset>>,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    /// The first start and each restart after a lost process.
    pub starts: u32,
    /// 1 for the first attempt, and 2 after a retry or a requeue.
    pub attempt: u32,
    pub requeued_at: Option<DateTime<FixedOffset>>,
    /// The seconds that the job waited in `pending/` after a requeue. They
    /// do not count for `max_time:`.
    pub requeue_wait_s: u64,
    pub cancelled_at: Option<DateTime<FixedOffset>>,
    /// `pending` or `running`: the state of the job at the cancel.
    pub was: Option<String>,
    /// Whether the job failed because it used its `max_time:`.
    pub timed_out: bool,
    pub state_dir: Option<String>,
    pub run_ids: Vec<String>,
}

impl JobStatus {
    /// A record of a job that did not start yet.
    pub fn new(id: &str) -> Self {
        JobStatus {
            id: id.to_string(),
            attempt: 1,
            ..JobStatus::default()
        }
    }

    /// Whether the job used the time limit `max_time` at `now`. The time
    /// counts from the first start, without the wait after a requeue. A
    /// status file of an older server has no `first_started_at`, so
    /// `started_at` counts.
    pub fn used_time(&self, max_time: Option<Duration>, now: DateTime<FixedOffset>) -> bool {
        let start = self.first_started_at.or(self.started_at);
        let (Some(max_time), Some(start)) = (max_time, start) else {
            return false;
        };
        let used = u64::try_from((now - start).num_seconds()).unwrap_or(0);
        used.saturating_sub(self.requeue_wait_s) >= max_time.as_secs()
    }

    /// Whether the server put the job back into `pending/` for its second
    /// attempt, and the attempt did not start yet.
    pub fn is_requeued(&self) -> bool {
        self.requeued_at.is_some() && self.requeued_at == self.ended_at
    }

    /// The JSON document of the record.
    pub fn to_json(&self) -> Value {
        let time = |time: &Option<DateTime<FixedOffset>>| time.map(timestamp);
        json!({
            "schema": STATUS_SCHEMA,
            "id": self.id,
            "trigger_at": time(&self.trigger_at),
            "workdir": self.workdir,
            "started_at": time(&self.started_at),
            "first_started_at": time(&self.first_started_at),
            "ended_at": time(&self.ended_at),
            "pid": self.pid,
            "exit_code": self.exit_code,
            "starts": self.starts,
            "attempt": self.attempt,
            "requeued_at": time(&self.requeued_at),
            "requeue_wait_s": self.requeue_wait_s,
            "cancelled_at": time(&self.cancelled_at),
            "was": self.was,
            "timed_out": self.timed_out,
            "state_dir": self.state_dir,
            "run_ids": self.run_ids,
        })
    }

    /// Reads a record from its JSON document. A missing field or `null`
    /// is `None` or its default. A field of the wrong type fails.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let object = value
            .as_object()
            .ok_or("the status file is not a JSON object")?;
        Ok(JobStatus {
            id: string(object, "id")?.unwrap_or_default(),
            trigger_at: time(object, "trigger_at")?,
            workdir: string(object, "workdir")?,
            started_at: time(object, "started_at")?,
            first_started_at: time(object, "first_started_at")?,
            ended_at: time(object, "ended_at")?,
            pid: number(object, "pid")?,
            exit_code: number(object, "exit_code")?,
            starts: number(object, "starts")?.unwrap_or(0),
            attempt: number(object, "attempt")?.unwrap_or(1),
            requeued_at: time(object, "requeued_at")?,
            requeue_wait_s: number(object, "requeue_wait_s")?.unwrap_or(0),
            cancelled_at: time(object, "cancelled_at")?,
            was: string(object, "was")?,
            timed_out: match object.get("timed_out") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(value)) => *value,
                Some(_) => return Err("`timed_out` is not true or false".to_string()),
            },
            state_dir: string(object, "state_dir")?,
            run_ids: match object.get("run_ids") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(ids)) => ids
                    .iter()
                    .map(|id| id.as_str().map(str::to_string))
                    .collect::<Option<_>>()
                    .ok_or("`run_ids` is not a list of text")?,
                Some(_) => return Err("`run_ids` is not a list of text".to_string()),
            },
        })
    }

    /// Reads the status file at `path`.
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("{} is not JSON: {error}", path.display()))?;
        JobStatus::from_json(&value).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Writes the status file at `path`, through a `.tmp` file and a
    /// rename.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(&self.to_json()).expect("a JSON value serializes");
        write_atomic(path, format!("{text}\n").as_bytes())
    }
}

fn string(object: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("`{key}` is not text")),
    }
}

fn time(object: &Map<String, Value>, key: &str) -> Result<Option<DateTime<FixedOffset>>, String> {
    string(object, key)?
        .map(|text| {
            DateTime::parse_from_rfc3339(&text)
                .map_err(|_| format!("`{key}` is not an RFC 3339 time: `{text}`"))
        })
        .transpose()
}

fn number<T: TryFrom<i64>>(object: &Map<String, Value>, key: &str) -> Result<Option<T>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .and_then(|number| T::try_from(number).ok())
            .map(Some)
            .ok_or_else(|| format!("`{key}` is not a valid number")),
    }
}
