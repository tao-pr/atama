//! `atama jobserver submit`: puts a job into the queue (section 8.5 of the
//! plan).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, FixedOffset};

use super::config::OnFailedJob;
use super::root::{Folder, Kind, Root, job_id, write_atomic, write_new};
use super::schedule::{At, Schedule};
use crate::parser::{ParseWarning, parse_job_with_warnings};
use crate::progress::timestamp;

/// A job that `submit` put into the queue.
#[derive(Debug)]
pub struct Submitted {
    /// The job ID.
    pub id: String,
    /// The job file in `pending/`.
    pub job_path: PathBuf,
    /// The schedule file in `pending/`.
    pub schedule_path: PathBuf,
    /// The warnings of the parser for the job file.
    pub warnings: Vec<ParseWarning>,
}

/// The options of a job that `submit` writes to its schedule file. `None`
/// leaves the key out, so the job gets the default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubmitOptions {
    /// `on_failed_job:`, which overrides the value of the server for this
    /// job.
    pub on_failed_job: Option<OnFailedJob>,
    /// `max_time:`, the time limit of the job.
    pub max_time: Option<Duration>,
    /// `max_restarts:`, the most restarts after a lost process.
    pub max_restarts: Option<u32>,
}

/// Puts the job of `job_file` into the queue of `root`, with the trigger
/// time `at` and the working directory `workdir`:
///
/// 1. It parses the job file, so that an invalid job does not go into the
///    queue.
/// 2. It makes the job ID from the title of the job, with `-2`, `-3` and so
///    on if a pending or running job has the ID.
/// 3. It copies the job file to `pending/<id>.md`, and then writes
///    `pending/<id>.schedule`, each through a `.tmp` file. The job is
///    complete only with its schedule file, so the server never sees half
///    a job.
///
/// `at` is a value of `at:`. `now` becomes the time `now`, so that the
/// schedule file has the time of the submit. `options` goes to the schedule
/// file.
pub fn submit(
    root: &Root,
    job_file: &Path,
    at: &str,
    workdir: &Path,
    options: &SubmitOptions,
    now: DateTime<FixedOffset>,
) -> Result<Submitted, String> {
    let text = fs::read_to_string(job_file)
        .map_err(|error| format!("cannot read {}: {error}", job_file.display()))?;
    let (job, warnings) = parse_job_with_warnings(&text)
        .map_err(|error| format!("{}: {error}", job_file.display()))?;
    let base_id = job_id(&job.name);
    if base_id.is_empty() {
        return Err(format!(
            "the title \"{}\" has no letter or digit for a job ID",
            job.name
        ));
    }
    let at = match At::parse(at)? {
        At::Now => At::Time(now),
        at => at,
    };
    let workdir = fs::canonicalize(workdir)
        .ok()
        .filter(|path| path.is_dir())
        .ok_or_else(|| format!("the working directory {} does not exist", workdir.display()))?;
    root.create_dirs().map_err(|error| {
        format!(
            "cannot make the directories of {}: {error}",
            root.path().display()
        )
    })?;

    let pending = root.dir(Folder::Pending);
    let id = root.free_id(&base_id);
    let job_path = pending.join(Kind::Job.file_name(&id));
    // `write_new` never replaces a file, also if another submit takes the
    // same ID at the same time.
    write_new(&job_path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", job_path.display()))?;

    let mut schedule = Schedule::new(at);
    schedule.workdir = Some(workdir);
    schedule.on_failed_job = options.on_failed_job;
    schedule.max_time = options.max_time;
    schedule.max_restarts = options.max_restarts.unwrap_or(schedule.max_restarts);
    let comments = [
        format!("atama jobserver submit, {}", timestamp(now)),
        format!("job file: {}", job_file.display()),
    ];
    let schedule_path = pending.join(Kind::Schedule.file_name(&id));
    if let Err(error) = write_atomic(&schedule_path, schedule.to_text(&comments).as_bytes()) {
        let _ = fs::remove_file(&job_path);
        return Err(format!("cannot write {}: {error}", schedule_path.display()));
    }
    Ok(Submitted {
        id,
        job_path,
        schedule_path,
        warnings,
    })
}
