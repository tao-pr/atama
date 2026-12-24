//! The cleanup of `done/` and `cancelled/` (section 3.6 of the plan).
//!
//! [`clean`] deletes each job of `done/` that ended longer ago than
//! `clean_done_job`, and each job of `cancelled/` that ended longer ago
//! than `clean_cancelled_job`, with the run directories that its status
//! file names. It also deletes each run directory that no status file
//! names, if it is older than `clean_done_job`. It never deletes a file in
//! `pending/`, `running/` or `failed/`.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, FixedOffset, Local};

use super::config::ServerConfig;
use super::root::{Folder, JobFiles, Kind, Root};
use super::status::JobStatus;

/// The time between two cleanups of the server.
pub const CLEAN_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Deletes the old jobs of `done/` and `cancelled/` of `root` at `now`,
/// and the old run directories that no job names. It returns one line for
/// each deleted job and directory, and for each error, for the log of the
/// server. An error stops nothing: the next cleanup tries again.
pub fn clean(root: &Root, config: &ServerConfig, now: DateTime<FixedOffset>) -> Vec<String> {
    let mut lines = Vec::new();
    for (folder, age) in [
        (Folder::Done, config.clean_done_job),
        (Folder::Cancelled, config.clean_cancelled_job),
    ] {
        let Some(age) = age else {
            continue;
        };
        let jobs = match root.scan(folder) {
            Ok(jobs) => jobs,
            Err(error) => {
                lines.push(format!("cleanup: cannot read {}/: {error}", folder.name()));
                continue;
            }
        };
        for files in jobs.iter().filter(|files| files.has(Kind::Job)) {
            if let Some(line) = clean_job(root, files, age, now) {
                lines.push(line);
            }
        }
    }
    if let Some(age) = config.clean_done_job {
        lines.extend(clean_runs(root, age, now));
    }
    lines
}

/// Deletes the job `files` if it ended before `now - age`.
fn clean_job(
    root: &Root,
    files: &JobFiles,
    age: Duration,
    now: DateTime<FixedOffset>,
) -> Option<String> {
    let status = files
        .has(Kind::Status)
        .then(|| JobStatus::read(&files.path(root, Kind::Status)).ok())
        .flatten();
    let ended = status
        .as_ref()
        .and_then(|status| status.ended_at)
        .or_else(|| modified(&files.path(root, Kind::Job)))?;
    if !older(ended, age, now) {
        return None;
    }
    let folder = files.folder.name();
    // The job file first, so that a stop leaves no job without it.
    let mut kinds = vec![Kind::Job];
    kinds.extend(
        Kind::MOVE_ORDER
            .into_iter()
            .filter(|kind| *kind != Kind::Job),
    );
    for kind in kinds.into_iter().filter(|kind| files.has(*kind)) {
        let path = files.path(root, kind);
        if let Err(error) = remove_file(&path) {
            return Some(format!(
                "cleanup: cannot delete {}: {error}",
                path.display()
            ));
        }
    }
    let id = files.id();
    let mut line = format!(
        "{}: deleted {folder}/{}, it ended {}",
        id,
        Kind::Job.file_name(&files.base),
        ended.with_timezone(&Local).format("%Y-%m-%d %H:%M")
    );
    let runs = root.runs_dir().join(&id);
    let run_ids = status.map(|status| status.run_ids).unwrap_or_default();
    let mut errors = Vec::new();
    for run in run_ids.iter().filter(|run| safe_name(run)) {
        if let Err(error) = remove_dir(&runs.join(run)) {
            errors.push(format!("cannot delete runs/{id}/{run}: {error}"));
        }
    }
    // Only an empty directory goes.
    let _ = fs::remove_dir(&runs);
    if !errors.is_empty() {
        line.push_str(&format!(", but {}", errors.join(", ")));
    }
    Some(line)
}

/// Deletes each run directory in `runs/<id>/` that no status file names,
/// if it did not change for `age`. It skips the runs of each job in
/// `pending/` and `running/`, because a running job has the ID of its run
/// only after it ends.
fn clean_runs(root: &Root, age: Duration, now: DateTime<FixedOffset>) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.runs_dir()) else {
        return Vec::new();
    };
    let mut named: BTreeSet<(String, String)> = BTreeSet::new();
    let mut active: BTreeSet<String> = BTreeSet::new();
    for folder in Folder::ALL {
        let Ok(jobs) = root.scan(folder) else {
            // A folder that does not read can name any run, so nothing goes.
            return Vec::new();
        };
        for files in jobs {
            if !folder.is_ended() {
                active.insert(files.id());
            }
            if !files.has(Kind::Status) {
                continue;
            }
            let Ok(status) = JobStatus::read(&files.path(root, Kind::Status)) else {
                return Vec::new();
            };
            for run in status.run_ids {
                named.insert((files.id(), run));
            }
        }
    }
    let mut lines = Vec::new();
    let mut ids: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| !active.contains(id) && !id.starts_with('.'))
        .collect();
    ids.sort();
    for id in ids {
        let dir = root.runs_dir().join(&id);
        let Ok(runs) = fs::read_dir(&dir) else {
            continue;
        };
        let mut runs: Vec<_> = runs
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        runs.sort();
        for run in runs {
            let path = dir.join(&run);
            let changed = newest_change(&path);
            if named.contains(&(id.clone(), run.clone()))
                || !changed.is_some_and(|time| older(time, age, now))
            {
                continue;
            }
            match remove_dir(&path) {
                Ok(()) => lines.push(format!("cleanup: deleted runs/{id}/{run}, no job names it")),
                Err(error) => {
                    lines.push(format!("cleanup: cannot delete runs/{id}/{run}: {error}"))
                }
            }
        }
        let _ = fs::remove_dir(&dir);
    }
    lines
}

/// Whether `time` is older than `age` at `now`.
fn older(time: DateTime<FixedOffset>, age: Duration, now: DateTime<FixedOffset>) -> bool {
    let age = chrono::Duration::from_std(age).unwrap_or(chrono::Duration::MAX);
    now.signed_duration_since(time) > age
}

/// Whether `name` is one plain name, so that a status file cannot make
/// the cleanup delete a directory outside `runs/<id>/`.
fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\'])
}

/// The modification time of `path`, in local time.
fn modified(path: &Path) -> Option<DateTime<FixedOffset>> {
    let time = fs::metadata(path).ok()?.modified().ok()?;
    Some(local(time))
}

/// The newest modification time of the directory `path` and of the files
/// in it. A run writes its `state.json` while it runs.
fn newest_change(path: &Path) -> Option<DateTime<FixedOffset>> {
    let mut newest = fs::metadata(path).ok()?.modified().ok()?;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.filter_map(Result::ok) {
            if let Ok(time) = entry.metadata().and_then(|meta| meta.modified()) {
                newest = newest.max(time);
            }
        }
    }
    Some(local(newest))
}

fn local(time: SystemTime) -> DateTime<FixedOffset> {
    DateTime::<Local>::from(time).fixed_offset()
}

/// Deletes the file `path`. A file that is gone already is no error.
fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Deletes the directory `path` and all in it. A directory that is gone
/// already is no error.
fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
