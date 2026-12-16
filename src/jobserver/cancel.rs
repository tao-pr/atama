//! `atama jobserver cancel <id>`: removes a pending job from the queue, or
//! stops a running job (section 8.7 of the plan). The job goes to
//! `cancelled/`, and it does not run again.
//!
//! [`cancel`] makes the file `<id>.cancel` next to the job file. If a
//! server runs, the server does the cancel at its next tick
//! (`JobServer::cancel_requested`), and `cancel` waits until the job is in
//! an ended folder. If no server runs, `cancel` takes the lock of the
//! server, and does the work itself. [`move_cancelled`] is the move that
//! both use.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local};

use super::lock::{ServerLock, holder};
use super::logs;
use super::recover::{self, Found, Processes, Signaler};
use super::root::{Folder, Kind, Root, write_atomic};
use super::server::LOG_PREFIX;
use super::status::JobStatus;

/// The longest time that `cancel` waits for the job to be in an ended
/// folder.
pub const CANCEL_WAIT: Duration = Duration::from_secs(30);

/// The time between two looks of `cancel` at the job.
pub const CANCEL_INTERVAL: Duration = Duration::from_millis(200);

/// A cancel that worked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cancelled {
    /// The job is in `cancelled/`, with this base name.
    Moved(String),
    /// With `--no-wait`: the `.cancel` file is in this folder, and the
    /// cancel is not done yet.
    Requested(Folder),
}

/// A cancel that did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelError {
    /// No job has the ID.
    NotFound(String),
    /// The job was already in an ended folder when `cancel` started.
    AlreadyEnded { id: String, folder: Folder },
    /// The job ended in `done/` or `failed/` before the cancel took
    /// effect.
    EndedElsewhere {
        id: String,
        folder: Folder,
        base: String,
    },
    /// Another error, as a timeout or a file that does not change.
    Failed(String),
}

impl CancelError {
    /// The exit status of `cancel`: 2 if no job has the ID, else 1.
    pub fn exit_code(&self) -> u8 {
        match self {
            CancelError::NotFound(_) => 2,
            _ => 1,
        }
    }
}

impl std::fmt::Display for CancelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CancelError::NotFound(id) => write!(f, "no job has the ID {id}"),
            CancelError::AlreadyEnded { id, folder } => {
                write!(f, "{id} already ended, in {}/", folder.name())
            }
            CancelError::EndedElsewhere { id, folder, base } => write!(
                f,
                "{id} ended before the cancel, in {}/{}",
                folder.name(),
                Kind::Job.file_name(base)
            ),
            CancelError::Failed(message) => f.write_str(message),
        }
    }
}

/// The parts of `cancel` that tests replace: the clock, the sleep between
/// two looks, the process table, the signals and the longest wait.
pub struct Canceller<'a> {
    pub clock: &'a dyn Fn() -> DateTime<FixedOffset>,
    pub sleep: &'a mut dyn FnMut(),
    pub processes: &'a dyn Processes,
    pub signaler: &'a dyn Signaler,
    pub wait: Duration,
}

/// Cancels the job `id` of `root` (section 8.7 of the plan).
///
/// 1. It finds the job in `running/` or `pending/`.
/// 2. It makes `<id>.cancel` next to the job file. With `no_wait`, it
///    returns here.
/// 3. If no server runs, it takes the lock, and cancels the job itself.
/// 4. Else, it waits until the server moved the job to an ended folder.
pub fn cancel(
    root: &Root,
    id: &str,
    no_wait: bool,
    mut parts: Canceller,
) -> Result<Cancelled, CancelError> {
    let folder = locate(root, id)?;
    request(root, folder, id)?;
    if no_wait {
        return Ok(Cancelled::Requested(folder));
    }
    let start = (parts.clock)();
    let deadline = start + chrono::Duration::from_std(parts.wait).unwrap_or_default();
    if holder(root).is_none() {
        match ServerLock::acquire_for_cancel(root, start) {
            Ok(lock) => {
                let result = cancel_alone(root, id, &mut parts, deadline);
                drop(lock);
                return result;
            }
            // A server started in the meantime, so it does the cancel.
            Err(_) if holder(root).is_some() => {}
            Err(error) => return Err(CancelError::Failed(error)),
        }
    }
    wait_for_server(root, id, &mut parts, deadline)
}

/// The folder of the job file of `id`: `running/` or `pending/`.
fn locate(root: &Root, id: &str) -> Result<Folder, CancelError> {
    // An ID is a plain name, never a path.
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return Err(CancelError::NotFound(id.to_string()));
    }
    // `running/` twice: the server can move the job from `pending/` to
    // `running/` between the first two looks.
    for folder in [Folder::Running, Folder::Pending, Folder::Running] {
        if root.dir(folder).join(Kind::Job.file_name(id)).is_file() {
            return Ok(folder);
        }
    }
    match ended(root, id)? {
        Some((folder, _)) => Err(CancelError::AlreadyEnded {
            id: id.to_string(),
            folder,
        }),
        None => Err(CancelError::NotFound(id.to_string())),
    }
}

/// The folder and the base name of the newest job of `id` in an ended
/// folder.
fn ended(root: &Root, id: &str) -> Result<Option<(Folder, String)>, CancelError> {
    let found = logs::find(root, id).map_err(|error| {
        CancelError::Failed(format!("cannot read {}: {error}", root.path().display()))
    })?;
    Ok(found
        .into_iter()
        .find(|located| located.folder.is_ended())
        .map(|located| (located.folder, located.base)))
}

/// Makes the empty file `<id>.cancel` in `folder`.
fn request(root: &Root, folder: Folder, id: &str) -> Result<(), CancelError> {
    let path = root.dir(folder).join(Kind::Cancel.file_name(id));
    write_atomic(&path, b"")
        .map_err(|error| CancelError::Failed(format!("cannot write {}: {error}", path.display())))
}

/// Cancels the job `id` while this process holds the lock of the server
/// (step 3 of section 8.7 of the plan).
fn cancel_alone(
    root: &Root,
    id: &str,
    parts: &mut Canceller,
    deadline: DateTime<FixedOffset>,
) -> Result<Cancelled, CancelError> {
    // The job can have moved between the first look and the lock.
    let folder = locate(root, id)?;
    request(root, folder, id)?;
    let status = read_status(root, folder, id)?;
    let failed = |error: io::Error| CancelError::Failed(format!("cannot cancel {id}: {error}"));
    if folder == Folder::Pending {
        let now = (parts.clock)();
        return move_cancelled(
            root,
            Folder::Pending,
            id,
            status,
            now,
            "pending",
            "cancelled",
        )
        .map(Cancelled::Moved)
        .map_err(failed);
    }
    let mut status = status;
    let running = root.dir(Folder::Running);
    let pid_file = fs::read_to_string(running.join(Kind::Pid.file_name(id)))
        .ok()
        .and_then(|text| text.trim().parse().ok());
    let runs = root.runs_dir().join(id);
    let run = recover::newest_run(&runs, status.started_at);
    let job_name = format!("{}/{}", Folder::Running.name(), Kind::Job.file_name(id));
    let line = match recover::examine(pid_file, run, parts.processes, &job_name) {
        Found::Adopt(pid) => {
            stop_process(id, pid, parts, deadline)?;
            status.pid = Some(pid);
            format!("the process {pid} ended after SIGTERM, cancelled")
        }
        Found::Succeeded { pid, .. } | Found::Lost { pid, .. } => {
            status.pid = pid.or(status.pid);
            format!("{}, cancelled", recover::gone(pid))
        }
    };
    if let Some(run) = recover::newest_run(&runs, status.started_at)
        && !status.run_ids.contains(&run.id)
    {
        status.run_ids.push(run.id);
    }
    let now = (parts.clock)();
    status.ended_at = Some(now);
    move_cancelled(root, Folder::Running, id, status, now, "running", &line)
        .map(Cancelled::Moved)
        .map_err(failed)
}

/// Sends `SIGTERM` to the process group `pid` of the job `id`, and waits
/// until the process ends, at most until `deadline`.
fn stop_process(
    id: &str,
    pid: u32,
    parts: &mut Canceller,
    deadline: DateTime<FixedOffset>,
) -> Result<(), CancelError> {
    if let Err(error) = parts.signaler.terminate_group(pid)
        && parts.processes.alive(pid)
    {
        return Err(CancelError::Failed(format!(
            "cannot send SIGTERM to the process group {pid} of {id}: {error}"
        )));
    }
    while parts.processes.alive(pid) {
        if (parts.clock)() >= deadline {
            return Err(CancelError::Failed(format!(
                "{id} did not stop in {}s after SIGTERM to its process group {pid}. \
                 Its .cancel file stays, so the next job server finishes the cancel",
                parts.wait.as_secs()
            )));
        }
        (parts.sleep)();
    }
    Ok(())
}

/// Waits until the server moved the job `id` out of `pending/` and
/// `running/` (steps 4 and 5 of section 8.7 of the plan).
fn wait_for_server(
    root: &Root,
    id: &str,
    parts: &mut Canceller,
    deadline: DateTime<FixedOffset>,
) -> Result<Cancelled, CancelError> {
    let job = Kind::Job.file_name(id);
    let queued = |folder: Folder| root.dir(folder).join(&job).is_file();
    loop {
        // `pending/` twice: a requeue moves the job from `running/` to
        // `pending/` between two looks.
        if !queued(Folder::Pending) && !queued(Folder::Running) && !queued(Folder::Pending) {
            return match ended(root, id)? {
                Some((Folder::Cancelled, base)) => Ok(Cancelled::Moved(base)),
                Some((folder, base)) => Err(CancelError::EndedElsewhere {
                    id: id.to_string(),
                    folder,
                    base,
                }),
                None => Err(CancelError::Failed(format!(
                    "{id} left the queue, but no ended folder has it"
                ))),
            };
        }
        if (parts.clock)() >= deadline {
            return Err(CancelError::Failed(format!(
                "the job server did not cancel {id} in {}s. Its .cancel file stays, \
                 so the server cancels it later",
                parts.wait.as_secs()
            )));
        }
        (parts.sleep)();
    }
}

/// The status file of the job `id` in `folder`, or a new status if the
/// job has none.
fn read_status(root: &Root, folder: Folder, id: &str) -> Result<JobStatus, CancelError> {
    let path = root.dir(folder).join(Kind::Status.file_name(id));
    match path.exists() {
        false => Ok(JobStatus::new(id)),
        true => JobStatus::read(&path).map_err(CancelError::Failed),
    }
}

/// Moves the job `base` from `from` to `cancelled/`, and returns its new
/// base name. The server uses it for a pending job, and `cancel` for each
/// job while no server runs.
///
/// It sets `cancelled_at` to `now` and `was` to `was`, if the status has
/// none, writes the status file, appends `line` to the log, deletes the
/// `.pid` file and moves the job with the date of `now` in its name. Then
/// it deletes the `.cancel` file, which moved with the job.
pub fn move_cancelled(
    root: &Root,
    from: Folder,
    base: &str,
    mut status: JobStatus,
    now: DateTime<FixedOffset>,
    was: &str,
    line: &str,
) -> io::Result<String> {
    let dir = root.dir(from);
    status.id = base.to_string();
    status.cancelled_at.get_or_insert(now);
    status.was.get_or_insert_with(|| was.to_string());
    status.write(&dir.join(Kind::Status.file_name(base)))?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(Kind::Log.file_name(base)))
        .and_then(|mut log| writeln!(log, "{LOG_PREFIX}{line}"))?;
    remove(&dir.join(Kind::Pid.file_name(base)))?;
    let date = now.with_timezone(&Local).date_naive();
    let new_base = root.free_ended_base(Folder::Cancelled, date, base);
    root.move_job(from, base, Folder::Cancelled, &new_base)?;
    // The job is in `cancelled/`. A `.cancel` file that stays there does
    // no harm, and the cleanup deletes it with the job.
    let _ = remove(
        &root
            .dir(Folder::Cancelled)
            .join(Kind::Cancel.file_name(&new_base)),
    );
    Ok(new_base)
}

/// Deletes the file `path`, if it is there.
pub fn remove(path: &std::path::Path) -> io::Result<()> {
    fs::remove_file(path).or_else(|error| match error.kind() {
        ErrorKind::NotFound => Ok(()),
        _ => Err(error),
    })
}
