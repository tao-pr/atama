//! `atama jobserver logs`: the log of one job (section 8.4 of the plan).
//!
//! [`find`] finds the job of an ID: in `running/`, then in `pending/`,
//! then in the ended folders, the newest first. [`print`] prints its log,
//! [`list`] lists all logs of the ID, and [`follow`] prints the new lines
//! of a running log until the job is in an ended folder. A requeued job
//! goes back to `pending/` with its log, and `follow` waits for its next
//! start. They only read files.

use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;

use chrono::{DateTime, FixedOffset};

use super::root::{Folder, Kind, Root};
use super::view::{read_entry, short_time};

/// The time between two looks at a log of `--follow`.
pub const FOLLOW_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

/// One job of an ID in one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub folder: Folder,
    /// The base name of its files.
    pub base: String,
    /// The end time of a job in an ended folder: `ended_at` of its status
    /// file, else the modification time of its job file.
    pub ended: Option<DateTime<FixedOffset>>,
}

impl Located {
    /// The path of the log of the job, whether it exists or not.
    pub fn log(&self, root: &Root) -> PathBuf {
        root.dir(self.folder).join(Kind::Log.file_name(&self.base))
    }
}

/// The jobs with the ID `id`: the job in `running/`, the job in
/// `pending/`, and the jobs of the ended folders, the newest first. Only a
/// job with a job file counts.
pub fn find(root: &Root, id: &str) -> io::Result<Vec<Located>> {
    let mut found = Vec::new();
    // `running/` twice: the server can move the job from `pending/` to
    // `running/` between the first two looks.
    for (folder, again) in [
        (Folder::Running, false),
        (Folder::Pending, false),
        (Folder::Running, true),
    ] {
        let job = root.dir(folder).join(Kind::Job.file_name(id));
        if (!again || found.is_empty()) && job.is_file() {
            found.push(Located {
                folder,
                base: id.to_string(),
                ended: None,
            });
        }
    }
    let mut ended = Vec::new();
    for folder in Folder::ENDED {
        for files in root.scan(folder)? {
            if files.has(Kind::Job) && files.id() == id {
                let entry = read_entry(root, &files);
                ended.push(Located {
                    folder,
                    base: files.base,
                    ended: entry.ended(),
                });
            }
        }
    }
    ended.sort_by(|a, b| (b.ended, &b.base).cmp(&(a.ended, &a.base)));
    found.extend(ended);
    Ok(found)
}

/// The end of `data` from the start of its last `lines` lines. A newline
/// at the end does not start a line.
pub fn tail(data: &[u8], lines: usize) -> &[u8] {
    if lines == 0 {
        return &data[data.len()..];
    }
    let body = data.strip_suffix(b"\n").unwrap_or(data);
    let mut count = 0;
    for (index, byte) in body.iter().enumerate().rev() {
        if *byte == b'\n' {
            count += 1;
            if count == lines {
                return &data[index + 1..];
            }
        }
    }
    data
}

/// What [`print`] printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Printed {
    /// No job has the ID.
    NotFound,
    /// The log of the job in this folder.
    Log(Folder),
    /// The job is in this folder, but it has no log yet.
    NoLog(Folder),
}

/// Writes the log of the job `id` to `out`: the job of `running/`, else of
/// `pending/`, else the newest job of the ended folders. With `lines`,
/// only its last lines.
pub fn print(
    root: &Root,
    id: &str,
    lines: Option<usize>,
    out: &mut dyn Write,
) -> io::Result<Printed> {
    let Some(job) = find(root, id)?.into_iter().next() else {
        return Ok(Printed::NotFound);
    };
    match fs::read(job.log(root)) {
        Ok(data) => {
            out.write_all(lines.map_or(&data[..], |lines| tail(&data, lines)))?;
            Ok(Printed::Log(job.folder))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Printed::NoLog(job.folder)),
        Err(error) => Err(error),
    }
}

/// One line for each job of the ID `id`, as for `--all`: the path of its
/// log in the root, and its state or its end time.
pub fn list(root: &Root, id: &str) -> io::Result<Vec<String>> {
    Ok(find(root, id)?
        .iter()
        .map(|job| {
            let name = format!("{}/{}", job.folder.name(), Kind::Log.file_name(&job.base));
            let state = match job.folder {
                Folder::Running | Folder::Pending => job.folder.name().to_string(),
                _ => format!("ended {}", short_time(job.ended)),
            };
            match job.log(root).is_file() {
                true => format!("{name}  {state}"),
                false => format!("{name}  {state}  (no log)"),
            }
        })
        .collect())
}

/// The parts of [`follow`] that tests replace.
pub struct Follower<'a> {
    /// Waits between two looks, [`FOLLOW_INTERVAL`] in `main`.
    pub sleep: &'a mut dyn FnMut(),
    /// Whether a server runs on the root.
    pub server_running: &'a dyn Fn() -> bool,
    /// Gets the warning that no server runs, once.
    pub warn: &'a mut dyn FnMut(&str),
}

/// Prints the log of the job `id`, and then its new lines, until the job
/// is in an ended folder. A pending job has no log yet, so it waits until
/// the job runs. A job that goes back to `pending/`, as at a requeue
/// (section 6.5 of the plan), keeps its log, so `follow` keeps the open
/// file, and waits until the job runs again. With `lines`, it prints only
/// the last lines of what the log has at first. It returns the ended
/// folder of the job, or `None` if no job has the ID.
pub fn follow(
    root: &Root,
    id: &str,
    lines: Option<usize>,
    out: &mut dyn Write,
    parts: Follower<'_>,
) -> io::Result<Option<Folder>> {
    let mut warned = false;
    // Wait until the job runs and its log exists.
    let mut file = loop {
        let Some(job) = find(root, id)?.into_iter().next() else {
            return Ok(None);
        };
        match job.folder {
            Folder::Running => match File::open(job.log(root)) {
                Ok(file) => break file,
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            },
            Folder::Pending => {
                if !warned && !(parts.server_running)() {
                    (parts.warn)(&format!(
                        "{id} is pending, and no job server runs on {}, so it waits",
                        root.path().display()
                    ));
                    warned = true;
                }
            }
            folder => {
                print(root, id, lines, out)?;
                return Ok(Some(folder));
            }
        }
        (parts.sleep)();
    };
    let mut first = Vec::new();
    file.read_to_end(&mut first)?;
    out.write_all(lines.map_or(&first[..], |lines| tail(&first, lines)))?;
    out.flush()?;
    let running_job = root.dir(Folder::Running).join(Kind::Job.file_name(id));
    loop {
        (parts.sleep)();
        // Read the job file first: the server moves the log before the
        // job file, so the log has all lines when the job file is gone.
        let running = running_job.is_file();
        copy_new(&mut file, out)?;
        if running {
            continue;
        }
        let meta = file.metadata()?;
        let folder = match folder_of(root, id, &meta)? {
            // The log is still in `running/`, but you moved the job file
            // out by hand (section 3.7 of the plan): the job file decides.
            Some(Folder::Running) => find(root, id)?.first().map(|job| job.folder),
            folder => folder,
        };
        match folder {
            // A requeue: the open file is now the log in `pending/`. Wait
            // for the next start, which moves the same file back. In
            // `running/`, the job started again between the two looks.
            Some(folder @ (Folder::Pending | Folder::Running)) => {
                if folder == Folder::Pending && !warned && !(parts.server_running)() {
                    (parts.warn)(&format!(
                        "{id} is pending again, and no job server runs on {}, so it waits",
                        root.path().display()
                    ));
                    warned = true;
                }
            }
            folder => return Ok(Some(folder.unwrap_or(Folder::Failed))),
        }
    }
}

/// Writes the bytes that `file` got since the last read.
fn copy_new(file: &mut File, out: &mut dyn Write) -> io::Result<()> {
    let mut new = Vec::new();
    file.read_to_end(&mut new)?;
    if !new.is_empty() {
        out.write_all(&new)?;
        out.flush()?;
    }
    Ok(())
}

/// The folder whose log of the ID `id` is the open file of `meta`. The
/// server renames the log, so the file stays the same.
fn folder_of(root: &Root, id: &str, meta: &Metadata) -> io::Result<Option<Folder>> {
    for folder in Folder::ALL {
        for files in root.scan(folder)? {
            if files.id() != id || !files.has(Kind::Log) {
                continue;
            }
            if let Ok(other) = fs::metadata(files.path(root, Kind::Log))
                && same_file(meta, &other)
            {
                return Ok(Some(folder));
            }
        }
    }
    // Without the file, the newest job of the ID decides.
    Ok(find(root, id)?.first().map(|job| job.folder))
}

#[cfg(unix)]
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_a: &Metadata, _b: &Metadata) -> bool {
    false
}
