//! `atama jobserver list`: all jobs of the root in one place (section 8.2
//! of the plan). `ps` ([`super::ps`]) uses its table too.
//!
//! [`collect`] reads the root into a [`Listing`]. [`render`] writes it as
//! text, and [`Listing::to_json`] as JSON. Both only read files.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset, Local};
use serde_json::{Value, json};

use super::config::ServerConfig;
use super::root::{Folder, JobFiles, Kind, Root, job_id, name_matches};
use super::schedule::Schedule;
use super::status::JobStatus;
use crate::parser::parse_job;
use crate::progress::timestamp;

/// The default of `--limit`: the most jobs of each ended folder.
pub const DEFAULT_LIMIT: usize = 10;

/// The state of the server, from its lock file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Server {
    /// No lock file, or the process of its PID is gone.
    NotRunning,
    /// The process of the PID of the lock file exists.
    Running {
        pid: u32,
        since: Option<DateTime<FixedOffset>>,
    },
}

/// One job of the listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub folder: Folder,
    /// The base name of the files of the job.
    pub base: String,
    /// The title of the job, if its job file parses.
    pub title: Option<String>,
    /// The status file, if it exists and reads.
    pub status: Option<JobStatus>,
    /// The trigger time of a pending job: `requeued_at` of a requeued job,
    /// else `at:` of its schedule file.
    pub trigger: Option<DateTime<FixedOffset>>,
    /// Why the server cannot start a pending job, or why the files of a
    /// job do not read: an invalid job, a wrong name, no schedule file, an
    /// invalid schedule or status file.
    pub problem: Option<String>,
    /// The modification time of the job file. It stands for the end time
    /// of an ended job without a status file.
    pub modified: Option<DateTime<FixedOffset>>,
    /// The schedule file of a pending job, if it reads.
    pub schedule: Option<Schedule>,
}

impl Entry {
    /// The time when the job ended: `ended_at` of its status file, else
    /// the modification time of its job file.
    pub fn ended(&self) -> Option<DateTime<FixedOffset>> {
        self.status
            .as_ref()
            .and_then(|status| status.ended_at)
            .or(self.modified)
    }

    /// The whole seconds from the start of the job to its end, or to
    /// `now` for a job that did not end.
    pub fn elapsed(&self, now: DateTime<FixedOffset>) -> Option<i64> {
        let status = self.status.as_ref()?;
        let started = status.started_at?;
        let ended = match self.folder.is_ended() {
            true => status.ended_at?,
            false => now,
        };
        Some((ended - started).num_seconds().max(0))
    }

    /// The JSON object of the job. A field that the job does not have is
    /// `null`.
    pub fn to_json(&self, root: &Root, now: DateTime<FixedOffset>) -> Value {
        let status = self.status.as_ref();
        let time = |time: Option<DateTime<FixedOffset>>| time.map(timestamp);
        let file = root.dir(self.folder).join(Kind::Job.file_name(&self.base));
        json!({
            "id": self.id,
            "folder": self.folder.name(),
            "file": file.display().to_string(),
            "title": self.title,
            "problem": self.problem,
            "status_file": status.is_some(),
            "trigger_at": time(self.trigger.or(status.and_then(|s| s.trigger_at))),
            "started_at": time(status.and_then(|s| s.started_at)),
            "first_started_at": time(status.and_then(|s| s.first_started_at)),
            "ended_at": time(status.and_then(|s| s.ended_at)),
            "elapsed_s": self.elapsed(now),
            "starts": status.map(|s| s.starts),
            "attempt": status.map(|s| s.attempt),
            "pid": status.and_then(|s| s.pid),
            "exit_code": status.and_then(|s| s.exit_code),
            "requeued_at": time(status.and_then(|s| s.requeued_at)),
            "cancelled_at": time(status.and_then(|s| s.cancelled_at)),
            "was": status.and_then(|s| s.was.clone()),
            "timed_out": status.map(|s| s.timed_out),
        })
    }
}

/// All jobs of a root, by folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub root: PathBuf,
    pub server: Server,
    /// The settings of `jobserver.conf`, or the error that it gives.
    pub settings: Result<ServerConfig, String>,
    pub running: Vec<Entry>,
    /// The pending jobs that can start, in the order of their trigger
    /// times, and then the pending jobs with a problem, by ID.
    pub pending: Vec<Entry>,
    /// The jobs of each ended folder, the newest first.
    pub done: Vec<Entry>,
    pub failed: Vec<Entry>,
    pub cancelled: Vec<Entry>,
    /// The files of a job without a job file anywhere.
    pub orphans: Vec<PathBuf>,
}

impl Listing {
    /// The jobs of `folder`.
    pub fn group(&self, folder: Folder) -> &[Entry] {
        match folder {
            Folder::Pending => &self.pending,
            Folder::Running => &self.running,
            Folder::Done => &self.done,
            Folder::Failed => &self.failed,
            Folder::Cancelled => &self.cancelled,
        }
    }

    /// The JSON document of the listing. `limit` limits each ended folder
    /// to its newest jobs. With `schedule_only`, it has only the pending
    /// jobs.
    pub fn to_json(&self, now: DateTime<FixedOffset>, limit: usize, schedule_only: bool) -> Value {
        let root = Root::new(&self.root);
        let jobs = |folder: Folder| -> Value {
            let entries = self.group(folder);
            let entries = match folder.is_ended() {
                true => &entries[..entries.len().min(limit)],
                false => entries,
            };
            entries
                .iter()
                .map(|entry| entry.to_json(&root, now))
                .collect()
        };
        if schedule_only {
            return json!({ "root": self.root.display().to_string(), "pending": jobs(Folder::Pending) });
        }
        let server = match &self.server {
            Server::NotRunning => json!({ "running": false, "pid": null, "since": null }),
            Server::Running { pid, since } => {
                json!({ "running": true, "pid": pid, "since": since.map(timestamp) })
            }
        };
        let orphans: Vec<String> = self
            .orphans
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        json!({
            "root": self.root.display().to_string(),
            "server": server,
            "settings": match &self.settings {
                Ok(config) => config.to_json(),
                Err(error) => json!({ "error": error }),
            },
            "running": jobs(Folder::Running),
            "pending": jobs(Folder::Pending),
            "done": jobs(Folder::Done),
            "failed": jobs(Folder::Failed),
            "cancelled": jobs(Folder::Cancelled),
            "orphans": orphans,
        })
    }
}

/// The state of the server from the lock file of `root`: its first line
/// is the PID, and its second line the start time. A third line `cancel`
/// is the lock of `cancel`, not of a server. `alive` asks whether a
/// process exists, as `progress::process_alive` does.
pub fn server_state(root: &Root, alive: impl Fn(u32) -> bool) -> Server {
    let Ok(text) = fs::read_to_string(root.lock_file()) else {
        return Server::NotRunning;
    };
    // `cancel` holds the lock for a moment while no server runs.
    if super::root::is_cancel(&text) {
        return Server::NotRunning;
    }
    let mut lines = text.lines();
    let Some(pid) = lines
        .next()
        .and_then(|line| line.trim().parse::<u32>().ok())
    else {
        return Server::NotRunning;
    };
    if !alive(pid) {
        return Server::NotRunning;
    }
    let since = lines
        .next()
        .and_then(|line| DateTime::parse_from_rfc3339(line.trim()).ok());
    Server::Running { pid, since }
}

/// Reads all jobs of `root`. `alive` asks whether a process exists.
pub fn collect(root: &Root, alive: impl Fn(u32) -> bool) -> std::io::Result<Listing> {
    let mut scans = Vec::new();
    for folder in Folder::ALL {
        scans.push(root.scan(folder)?);
    }
    // The base names with a job file in `pending/` or `running/`. A file of
    // the other of the two folders follows its job file (section 3.7).
    let active: BTreeSet<&str> = scans[..2]
        .iter()
        .flatten()
        .filter(|files| files.has(Kind::Job))
        .map(|files| files.base.as_str())
        .collect();

    let mut listing = Listing {
        root: root.path().to_path_buf(),
        server: server_state(root, alive),
        settings: ServerConfig::read(root),
        running: Vec::new(),
        pending: Vec::new(),
        done: Vec::new(),
        failed: Vec::new(),
        cancelled: Vec::new(),
        orphans: Vec::new(),
    };
    for files in scans.iter().flatten() {
        if !files.has(Kind::Job) {
            let follows = !files.folder.is_ended() && active.contains(files.base.as_str());
            if !follows {
                listing
                    .orphans
                    .extend(files.kinds.iter().map(|kind| files.path(root, *kind)));
            }
            continue;
        }
        let entry = read_entry(root, files);
        match files.folder {
            Folder::Pending => listing.pending.push(entry),
            Folder::Running => listing.running.push(entry),
            Folder::Done => listing.done.push(entry),
            Folder::Failed => listing.failed.push(entry),
            Folder::Cancelled => listing.cancelled.push(entry),
        }
    }
    listing.pending.sort_by(|a, b| {
        let key = |entry: &Entry| (entry.problem.is_some(), entry.trigger, entry.id.clone());
        key(a).cmp(&key(b))
    });
    // The running jobs in the order of their starts, and the jobs without a
    // start time last.
    listing.running.sort_by_key(|entry| {
        let started = entry.status.as_ref().and_then(|s| s.started_at);
        (started.is_none(), started, entry.id.clone())
    });
    for group in [
        &mut listing.done,
        &mut listing.failed,
        &mut listing.cancelled,
    ] {
        group.sort_by(|a, b| (b.ended(), &b.base).cmp(&(a.ended(), &a.base)));
    }
    Ok(listing)
}

/// The modification time of `path`, in local time.
fn modified(path: &Path) -> Option<DateTime<FixedOffset>> {
    let time = fs::metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<Local>::from(time).fixed_offset())
}

/// Reads the files of one job into an [`Entry`].
pub(crate) fn read_entry(root: &Root, files: &JobFiles) -> Entry {
    let job_path = files.path(root, Kind::Job);
    let mut problems = Vec::new();
    let title = match fs::read_to_string(&job_path)
        .map_err(|error| error.to_string())
        .and_then(|text| parse_job(&text).map_err(|error| error.to_string()))
    {
        Ok(job) => Some(job.name),
        Err(error) => {
            problems.push(format!("invalid job: {error}"));
            None
        }
    };
    let status = match files.has(Kind::Status) {
        true => match JobStatus::read(&files.path(root, Kind::Status)) {
            Ok(status) => Some(status),
            Err(error) => {
                problems.push(format!("invalid status file: {error}"));
                None
            }
        },
        false => None,
    };
    let mut trigger = None;
    let mut schedule_read = None;
    if files.folder == Folder::Pending {
        if let Some(title) = &title {
            let expected = job_id(title);
            if !name_matches(&files.base, &expected) {
                problems.push(format!("the name must be {expected}.md, for its title"));
            }
        }
        let requeued = status.as_ref().and_then(|status| status.requeued_at);
        match files.has(Kind::Schedule) {
            false => problems.push("incomplete: no schedule file".to_string()),
            true => {
                let path = files.path(root, Kind::Schedule);
                let schedule = fs::read_to_string(&path)
                    .map_err(|error| error.to_string())
                    .and_then(|text| Schedule::parse(&text));
                match schedule {
                    Ok(schedule) => {
                        let file_time =
                            modified(&path).unwrap_or_else(|| Local::now().fixed_offset());
                        trigger = Some(requeued.unwrap_or(schedule.at.time(file_time)));
                        schedule_read = Some(schedule);
                    }
                    Err(error) => problems.push(format!("invalid schedule: {error}")),
                }
            }
        }
    }
    Entry {
        id: files.id(),
        folder: files.folder,
        base: files.base.clone(),
        title,
        status,
        trigger,
        problem: (!problems.is_empty()).then(|| problems.join("; ")),
        modified: modified(&job_path),
        schedule: schedule_read,
    }
}

/// A span of whole seconds, as in `45s`, `14m02s`, `23h46m` or `2d05h`.
pub fn format_span(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (days, hours) = (seconds / 86_400, seconds / 3_600 % 24);
    let (minutes, rest) = (seconds / 60 % 60, seconds % 60);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{minutes}m{rest:02}s"),
        3_600..86_400 => format!("{}h{minutes:02}m", seconds / 3_600),
        _ => format!("{days}d{hours:02}h"),
    }
}

/// A time in local time, to the minute, as in `2026-12-14 02:00`.
pub(crate) fn short_time(time: Option<DateTime<FixedOffset>>) -> String {
    time.map_or("-".to_string(), |time| {
        time.with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
}

/// A number, or `-`.
pub(crate) fn or_dash<T: ToString>(value: Option<T>) -> String {
    value.map_or("-".to_string(), |value| value.to_string())
}

/// The rows of a group as aligned columns, with `label` before the header.
/// An empty label puts nothing before the columns. The last column is not
/// padded. Each row can have a note after it.
pub(crate) fn table(
    label: &str,
    header: &[&str],
    rows: Vec<(Vec<String>, Option<String>)>,
) -> String {
    let lead = match label.is_empty() {
        true => String::new(),
        false => format!("{label}  "),
    };
    let indent = " ".repeat(lead.len());
    if rows.is_empty() {
        return format!("{lead}(none)\n");
    }
    let mut widths: Vec<usize> = header.iter().map(|title| title.len()).collect();
    for (cells, _) in &rows {
        for (width, cell) in widths.iter_mut().zip(cells) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: &[String]| -> String {
        let last = cells.len() - 1;
        cells
            .iter()
            .enumerate()
            .map(|(index, cell)| match index == last {
                true => cell.clone(),
                false => format!("{cell:<width$}", width = widths[index]),
            })
            .collect::<Vec<_>>()
            .join("  ")
    };
    let header: Vec<String> = header.iter().map(|title| title.to_string()).collect();
    let mut text = format!("{lead}{}\n", line(&header));
    for (cells, note) in rows {
        let row = line(&cells);
        match note {
            Some(note) => text.push_str(&format!("{indent}{row}  ({note})\n")),
            None => text.push_str(&format!("{indent}{row}\n")),
        }
    }
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// The note of a job: its problem, or `no status file`.
fn note(entry: &Entry, status_expected: bool) -> Option<String> {
    match (&entry.problem, &entry.status) {
        (Some(problem), _) => Some(problem.clone()),
        (None, None) if status_expected => Some("no status file".to_string()),
        _ => None,
    }
}

/// The text of the pending group: the schedule.
fn pending_table(listing: &Listing, now: DateTime<FixedOffset>) -> String {
    let rows = listing
        .pending
        .iter()
        .map(|entry| {
            let due = entry.trigger.map(|trigger| match trigger <= now {
                true => "due".to_string(),
                false => format_span((trigger - now).num_seconds()),
            });
            let requeued = entry
                .status
                .as_ref()
                .is_some_and(|status| status.requeued_at.is_some());
            let cells = vec![
                entry.id.clone(),
                short_time(entry.trigger),
                or_dash(due),
                if requeued { "requeued" } else { "" }.to_string(),
            ];
            (cells, note(entry, false))
        })
        .collect();
    table("PENDING", &["ID", "TRIGGER AT", "IN", ""], rows)
}

/// The text of the listing. `limit` limits each ended folder to its
/// newest jobs. With `schedule_only`, it has only the pending group.
pub fn render(
    listing: &Listing,
    now: DateTime<FixedOffset>,
    limit: usize,
    schedule_only: bool,
) -> String {
    if schedule_only {
        return pending_table(listing, now);
    }
    let server = match &listing.server {
        Server::NotRunning => "not running".to_string(),
        Server::Running { pid, since } => match since {
            Some(since) => format!("running  PID {pid}  since {}", short_time(Some(*since))),
            None => format!("running  PID {pid}"),
        },
    };
    let settings = match &listing.settings {
        Ok(config) => config.summary(),
        Err(error) => format!("error: {error}"),
    };
    let mut text = format!(
        "job server  {server}  root {}\nsettings    {settings}\n\n",
        listing.root.display()
    );

    let rows = listing
        .running
        .iter()
        .map(|entry| {
            let status = entry.status.as_ref();
            let cells = vec![
                entry.id.clone(),
                short_time(status.and_then(|s| s.started_at)),
                or_dash(entry.elapsed(now).map(format_span)),
                or_dash(status.map(|s| s.starts)),
                or_dash(status.map(|s| format!("{}/2", s.attempt))),
                or_dash(status.and_then(|s| s.pid)),
            ];
            (cells, note(entry, true))
        })
        .collect();
    text.push_str(&table(
        "RUNNING",
        &["ID", "STARTED", "ELAPSED", "STARTS", "ATTEMPT", "PID"],
        rows,
    ));
    text.push('\n');
    text.push_str(&pending_table(listing, now));

    let took = |entry: &Entry| or_dash(entry.elapsed(now).map(format_span));
    let newest = |entries: &[Entry]| entries.iter().take(limit).cloned().collect::<Vec<_>>();
    let rows = newest(&listing.done)
        .iter()
        .map(|entry| {
            let cells = vec![entry.id.clone(), short_time(entry.ended()), took(entry)];
            (cells, note(entry, true))
        })
        .collect();
    text.push('\n');
    text.push_str(&table("DONE", &["ID", "ENDED", "TOOK"], rows));

    let rows = newest(&listing.failed)
        .iter()
        .map(|entry| {
            let status = entry.status.as_ref();
            let exit = status.and_then(|status| status.exit_code);
            let exit = match status.is_some_and(|status| status.timed_out) {
                true => format!("{}, timed out", or_dash(exit)),
                false => or_dash(exit),
            };
            let cells = vec![
                entry.id.clone(),
                short_time(entry.ended()),
                took(entry),
                exit,
            ];
            (cells, note(entry, true))
        })
        .collect();
    text.push('\n');
    text.push_str(&table("FAILED", &["ID", "ENDED", "TOOK", "EXIT"], rows));

    let rows = newest(&listing.cancelled)
        .iter()
        .map(|entry| {
            let status = entry.status.as_ref();
            let cancelled = status.and_then(|s| s.cancelled_at).or(entry.ended());
            let cells = vec![
                entry.id.clone(),
                short_time(cancelled),
                or_dash(status.and_then(|s| s.was.clone())),
                took(entry),
            ];
            (cells, note(entry, true))
        })
        .collect();
    text.push('\n');
    text.push_str(&table(
        "CANCELLED",
        &["ID", "CANCELLED", "WAS", "TOOK"],
        rows,
    ));

    if !listing.orphans.is_empty() {
        text.push_str("\nfiles without a job file, which the server does not touch:\n");
        for path in &listing.orphans {
            text.push_str(&format!("  {}\n", path.display()));
        }
    }
    text
}
