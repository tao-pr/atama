//! The settings of the server, `{root}/jobserver.conf` (section 3.6 of the
//! plan).
//!
//! Each line is `<key>: <value>`, as in the schedule file. The keys are
//! `poll`, `max_jobs_running`, `ignore_failed_job`, `on_failed_job`,
//! `clean_done_job` and `clean_cancelled_job`.

use std::fs;
use std::io::ErrorKind;
use std::time::Duration;

use serde_json::{Value, json};

use super::root::Root;

/// The name of the file of the settings in the root.
pub const CONFIG_FILE: &str = "jobserver.conf";

/// The default of `poll`.
pub const DEFAULT_POLL: Duration = Duration::from_secs(1);

/// The default of `max_jobs_running`.
pub const DEFAULT_MAX_JOBS_RUNNING: usize = 1;

/// The default of `clean_done_job` and `clean_cancelled_job`: 30 days.
pub const DEFAULT_CLEAN_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The value of a cleanup key that keeps all jobs.
pub const NEVER: &str = "never";

/// The value of `on_failed_job`: what the server does with a job that fails
/// for the first time (section 6.5 of the plan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnFailedJob {
    /// The job goes to `failed/`. The default.
    #[default]
    Ignore,
    /// The job runs again at once, in its place in `running/`.
    Retry,
    /// The job goes back to `pending/`, behind the jobs that are due.
    Requeue,
}

impl OnFailedJob {
    /// Reads `ignore`, `retry` or `requeue`.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "ignore" => Ok(OnFailedJob::Ignore),
            "retry" => Ok(OnFailedJob::Retry),
            "requeue" => Ok(OnFailedJob::Requeue),
            _ => Err(format!(
                "`on_failed_job: {value}` is not `ignore`, `retry` or `requeue`"
            )),
        }
    }

    /// The value as [`OnFailedJob::parse`] reads it.
    pub fn as_str(self) -> &'static str {
        match self {
            OnFailedJob::Ignore => "ignore",
            OnFailedJob::Retry => "retry",
            OnFailedJob::Requeue => "requeue",
        }
    }
}

/// The settings of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// `poll`: the time between two ticks.
    pub poll: Duration,
    /// `max_jobs_running`: the most jobs that run at the same time.
    pub max_jobs_running: usize,
    /// `ignore_failed_job`: with `true`, recovery restarts no lost job,
    /// and moves it to `failed/` (section 7 of the plan).
    pub ignore_failed_job: bool,
    /// `on_failed_job`: what the server does with a job that fails for the
    /// first time (section 6.5 of the plan). `on_failed_job` of the
    /// schedule file of a job overrides it for that job.
    pub on_failed_job: OnFailedJob,
    /// `clean_done_job`: the cleanup deletes a job of `done/` that ended
    /// longer ago than this. `None` (`never`) keeps all jobs.
    pub clean_done_job: Option<Duration>,
    /// `clean_cancelled_job`: the same for `cancelled/`.
    pub clean_cancelled_job: Option<Duration>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            poll: DEFAULT_POLL,
            max_jobs_running: DEFAULT_MAX_JOBS_RUNNING,
            ignore_failed_job: false,
            on_failed_job: OnFailedJob::default(),
            clean_done_job: Some(DEFAULT_CLEAN_AGE),
            clean_cancelled_job: Some(DEFAULT_CLEAN_AGE),
        }
    }
}

impl ServerConfig {
    /// Reads the text of `jobserver.conf`. A key that the text does not set
    /// has its default. An error names the line, as in `line 2: ...`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut config = ServerConfig::default();
        let mut seen = Vec::new();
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
            if seen.contains(&key) {
                return Err(error(format!("`{key}` is set twice")));
            }
            config.set(key, value).map_err(error)?;
            seen.push(key);
        }
        Ok(config)
    }

    /// Reads `jobserver.conf` of `root`. Without the file, each key has its
    /// default.
    pub fn read(root: &Root) -> Result<Self, String> {
        let path = root.path().join(CONFIG_FILE);
        match fs::read_to_string(&path) {
            Ok(text) => ServerConfig::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(ServerConfig::default()),
            Err(error) => Err(format!("cannot read {}: {error}", path.display())),
        }
    }

    /// Sets the key `key` to `value`, as a line of the file or a flag of
    /// `start` does.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        match key {
            "poll" => self.poll = parse_duration(key, value)?,
            "max_jobs_running" => {
                self.max_jobs_running =
                    value
                        .parse()
                        .ok()
                        .filter(|count| *count > 0)
                        .ok_or_else(|| {
                            format!(
                                "`max_jobs_running: {value}` is not a whole number greater than 0"
                            )
                        })?;
            }
            "ignore_failed_job" => {
                self.ignore_failed_job = match value {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(format!(
                            "`ignore_failed_job: {value}` is not `true` or `false`"
                        ));
                    }
                };
            }
            "on_failed_job" => self.on_failed_job = OnFailedJob::parse(value)?,
            "clean_done_job" => self.clean_done_job = parse_age(key, value)?,
            "clean_cancelled_job" => self.clean_cancelled_job = parse_age(key, value)?,
            _ => {
                return Err(format!(
                    "unknown key `{key}`, expected `poll`, `max_jobs_running`, \
                     `ignore_failed_job`, `on_failed_job`, `clean_done_job` or \
                     `clean_cancelled_job`"
                ));
            }
        }
        Ok(())
    }

    /// The settings as `key value` pairs, for the line of `list`.
    pub fn summary(&self) -> String {
        format!(
            "poll {}  max_jobs_running {}  ignore_failed_job {}  on_failed_job {}  \
             clean_done_job {}  clean_cancelled_job {}",
            format_duration(self.poll),
            self.max_jobs_running,
            self.ignore_failed_job,
            self.on_failed_job.as_str(),
            format_age(self.clean_done_job),
            format_age(self.clean_cancelled_job)
        )
    }

    /// The settings as a JSON object.
    pub fn to_json(&self) -> Value {
        json!({
            "poll": format_duration(self.poll),
            "max_jobs_running": self.max_jobs_running,
            "ignore_failed_job": self.ignore_failed_job,
            "on_failed_job": self.on_failed_job.as_str(),
            "clean_done_job": format_age(self.clean_done_job),
            "clean_cancelled_job": format_age(self.clean_cancelled_job),
        })
    }
}

/// Reads a duration of the key `key`: a positive whole number and a unit,
/// `s`, `m`, `h` or `d`, as in `90s` or `30d`.
pub fn parse_duration(key: &str, value: &str) -> Result<Duration, String> {
    let invalid = || {
        format!(
            "`{key}: {value}` is not a duration, expected a positive number and a unit \
             as in `90s`, `20m`, `1h` or `30d`"
        )
    };
    let unit = value.chars().last().ok_or_else(invalid)?;
    let seconds = match unit {
        's' => 1,
        'm' => 60,
        'h' => 60 * 60,
        'd' => 24 * 60 * 60,
        _ => return Err(invalid()),
    };
    let count: u64 = value[..value.len() - 1]
        .parse()
        .ok()
        .filter(|count| *count > 0)
        .ok_or_else(invalid)?;
    Ok(Duration::from_secs(count * seconds))
}

/// Writes a duration in the largest unit that has no rest, as in `30d`,
/// `1h`, `20m` or `90s`. [`parse_duration`] reads it back.
pub fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    for (unit, size) in [("d", 86_400), ("h", 3_600), ("m", 60)] {
        if seconds > 0 && seconds.is_multiple_of(size) {
            return format!("{}{unit}", seconds / size);
        }
    }
    format!("{seconds}s")
}

/// Reads the age of a cleanup key: a duration, or `never` for `None`.
pub fn parse_age(key: &str, value: &str) -> Result<Option<Duration>, String> {
    match value {
        NEVER => Ok(None),
        _ => parse_duration(key, value)
            .map(Some)
            .map_err(|error| format!("{error}, or `{NEVER}`")),
    }
}

/// Writes the age of a cleanup key, as [`parse_age`] reads it.
pub fn format_age(age: Option<Duration>) -> String {
    age.map_or(NEVER.to_string(), format_duration)
}
