//! The root of the job server: its folders, the files of a job, the job
//! ID, the names in the ended folders, and the moves of a job.
//!
//! The folder of the job file is the state of the job (section 3.2 of the
//! plan). A job is a group of files with the same base name: the job file
//! `<base>.md` and the other files of [`Kind`].

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;

/// The most words of the title in a job ID.
pub const MAX_ID_WORDS: usize = 5;

/// The folders of the root, one for each state of a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Folder {
    Pending,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl Folder {
    /// All folders, in the order of the life of a job.
    pub const ALL: [Folder; 5] = [
        Folder::Pending,
        Folder::Running,
        Folder::Done,
        Folder::Failed,
        Folder::Cancelled,
    ];

    /// The folders of the jobs that ended.
    pub const ENDED: [Folder; 3] = [Folder::Done, Folder::Failed, Folder::Cancelled];

    /// The name of the folder in the root.
    pub fn name(self) -> &'static str {
        match self {
            Folder::Pending => "pending",
            Folder::Running => "running",
            Folder::Done => "done",
            Folder::Failed => "failed",
            Folder::Cancelled => "cancelled",
        }
    }

    /// Whether the folder holds the jobs that ended. Their names start
    /// with the end date.
    pub fn is_ended(self) -> bool {
        Folder::ENDED.contains(&self)
    }
}

/// The third line of the lock file while `atama jobserver cancel` holds
/// the lock (section 5 of the plan). The server writes two lines.
pub const CANCEL_LINE: &str = "cancel";

/// Whether `text`, the text of a lock file, is the lock of `cancel`: its
/// third line is [`CANCEL_LINE`].
pub fn is_cancel(text: &str) -> bool {
    text.lines().nth(2).map(str::trim) == Some(CANCEL_LINE)
}

/// A kind of file of a job. The order is the order of a move: the job
/// file moves last (see [`Kind::MOVE_ORDER`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Log,
    Schedule,
    Status,
    Pid,
    Cancel,
    Job,
}

impl Kind {
    /// The order of the files in a move. The job file is last, so that a
    /// stop during a move leaves the job in its old folder.
    pub const MOVE_ORDER: [Kind; 6] = [
        Kind::Log,
        Kind::Schedule,
        Kind::Status,
        Kind::Pid,
        Kind::Cancel,
        Kind::Job,
    ];

    /// The extension of the file, after the base name and a `.`.
    pub fn extension(self) -> &'static str {
        match self {
            Kind::Log => "log",
            Kind::Schedule => "schedule",
            Kind::Status => "status.json",
            Kind::Pid => "pid",
            Kind::Cancel => "cancel",
            Kind::Job => "md",
        }
    }

    /// The file name of this kind for the base name `base`.
    pub fn file_name(self, base: &str) -> String {
        format!("{base}.{}", self.extension())
    }
}

/// The base name and the kind of a file name, or `None` for a file that
/// is not a file of a job: a hidden file, a `.tmp` file, or an unknown
/// extension.
pub fn split_name(name: &str) -> Option<(&str, Kind)> {
    if name.starts_with('.') || name.ends_with(".tmp") {
        return None;
    }
    Kind::MOVE_ORDER.into_iter().find_map(|kind| {
        let base = name.strip_suffix(kind.extension())?.strip_suffix('.')?;
        (!base.is_empty()).then_some((base, kind))
    })
}

/// The files of one job in one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFiles {
    pub folder: Folder,
    /// The base name: `<id>` in `pending/` and `running/`, and
    /// `<yyyymmdd>-<id>`, `<yyyymmdd>-<id>_<n>` or `<id>` in an ended
    /// folder.
    pub base: String,
    pub kinds: BTreeSet<Kind>,
}

impl JobFiles {
    pub fn has(&self, kind: Kind) -> bool {
        self.kinds.contains(&kind)
    }

    /// The path of the file of `kind`, whether it exists or not.
    pub fn path(&self, root: &Root, kind: Kind) -> PathBuf {
        root.dir(self.folder).join(kind.file_name(&self.base))
    }

    /// The job ID: the base name without the date and the suffix of an
    /// ended folder.
    pub fn id(&self) -> String {
        match self.folder.is_ended() {
            true => parse_ended_base(&self.base).1,
            false => self.base.clone(),
        }
    }
}

/// The root directory of the job server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    path: PathBuf,
}

impl Root {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Root { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The directory of `folder`.
    pub fn dir(&self, folder: Folder) -> PathBuf {
        self.path.join(folder.name())
    }

    /// The directory of the run directories of the jobs.
    pub fn runs_dir(&self) -> PathBuf {
        self.path.join("runs")
    }

    /// The lock file of the server.
    pub fn lock_file(&self) -> PathBuf {
        self.path.join("jobserver.lock")
    }

    /// Makes the root and each of its directories that is missing.
    pub fn create_dirs(&self) -> io::Result<()> {
        for folder in Folder::ALL {
            fs::create_dir_all(self.dir(folder))?;
        }
        fs::create_dir_all(self.runs_dir())
    }

    /// The jobs in `folder`, sorted by base name. A missing folder has no
    /// jobs. A group can lack its job file: see [`JobFiles::has`].
    pub fn scan(&self, folder: Folder) -> io::Result<Vec<JobFiles>> {
        let entries = match fs::read_dir(self.dir(folder)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut groups: BTreeMap<String, BTreeSet<Kind>> = BTreeMap::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some((base, kind)) = name.to_str().and_then(split_name) else {
                continue;
            };
            groups.entry(base.to_string()).or_default().insert(kind);
        }
        Ok(groups
            .into_iter()
            .map(|(base, kinds)| JobFiles {
                folder,
                base,
                kinds,
            })
            .collect())
    }

    /// Whether `pending/` or `running/` has a file of the base name `id`.
    pub fn id_in_use(&self, id: &str) -> bool {
        [Folder::Pending, Folder::Running]
            .into_iter()
            .any(|folder| {
                Kind::MOVE_ORDER
                    .into_iter()
                    .any(|kind| self.dir(folder).join(kind.file_name(id)).exists())
            })
    }

    /// `id`, or `id` with `-2`, `-3` and so on, the first that no pending
    /// or running job uses.
    pub fn free_id(&self, id: &str) -> String {
        (1..)
            .map(|n| with_number(id, n))
            .find(|candidate| !self.id_in_use(candidate))
            .expect("a free job ID exists")
    }

    /// The base name of a job that ended on `date`, in the ended folder
    /// `folder`: `<yyyymmdd>-<id>`, or with `_2`, `_3` and so on if a file
    /// of that name exists.
    pub fn free_ended_base(&self, folder: Folder, date: NaiveDate, id: &str) -> String {
        let dated = ended_base(date, id);
        (1..)
            .map(|n| match n {
                1 => dated.clone(),
                n => format!("{dated}_{n}"),
            })
            .find(|base| {
                !Kind::MOVE_ORDER
                    .into_iter()
                    .any(|kind| self.dir(folder).join(kind.file_name(base)).exists())
            })
            .expect("a free name exists")
    }

    /// Moves the files of the job `base` from `from` to `to`, with the
    /// new base name `new_base`, in [`Kind::MOVE_ORDER`]. A file that does
    /// not exist is skipped. The move fails before it moves anything if a
    /// file of `new_base` exists in `to`, so that it never replaces a file.
    pub fn move_job(&self, from: Folder, base: &str, to: Folder, new_base: &str) -> io::Result<()> {
        for kind in Kind::MOVE_ORDER {
            let target = self.dir(to).join(kind.file_name(new_base));
            if target.exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} exists", target.display()),
                ));
            }
        }
        fs::create_dir_all(self.dir(to))?;
        for kind in Kind::MOVE_ORDER {
            let source = self.dir(from).join(kind.file_name(base));
            if source.exists() {
                fs::rename(&source, self.dir(to).join(kind.file_name(new_base)))?;
            }
        }
        Ok(())
    }
}

/// `id` for `n` 1, else `id-<n>`.
fn with_number(id: &str, n: u32) -> String {
    match n {
        1 => id.to_string(),
        n => format!("{id}-{n}"),
    }
}

/// The job ID of a job with the title `title` (section 3.5 of the plan):
/// the first [`MAX_ID_WORDS`] words that have an ASCII letter or digit,
/// with only these characters, in lowercase, joined with `-`. The ID is
/// empty if no word has a letter or a digit.
pub fn job_id(title: &str) -> String {
    title
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|c| c.to_ascii_lowercase())
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .take(MAX_ID_WORDS)
        .collect::<Vec<_>>()
        .join("-")
}

/// Whether `base` is a valid name for a pending or running job with the
/// expected ID `id`: `id` itself, or `id-<n>` with a number `n` of 2 or
/// more, as [`Root::free_id`] makes it.
pub fn name_matches(base: &str, id: &str) -> bool {
    if base == id {
        return true;
    }
    base.strip_prefix(id)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|number| {
            number
                .parse::<u32>()
                .ok()
                .filter(|_| !number.starts_with('0'))
        })
        .is_some_and(|number| number >= 2)
}

/// The base name of a job in an ended folder: `<yyyymmdd>-<id>`.
pub fn ended_base(date: NaiveDate, id: &str) -> String {
    format!("{}-{id}", date.format("%Y%m%d"))
}

/// The end date and the job ID of a base name in an ended folder.
/// `<yyyymmdd>-<id>` and `<yyyymmdd>-<id>_<n>` give the date. Another name,
/// for example a job file that you moved there yourself, is the ID, with
/// no date.
pub fn parse_ended_base(base: &str) -> (Option<NaiveDate>, String) {
    let dated = base
        .split_once('-')
        .filter(|(date, id)| date.len() == 8 && !id.is_empty())
        .and_then(|(date, id)| {
            let date = NaiveDate::parse_from_str(date, "%Y%m%d").ok()?;
            let id = match id.rsplit_once('_') {
                Some((id, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => id,
                _ => id,
            };
            Some((date, id.to_string()))
        });
    match dated {
        Some((date, id)) => (Some(date), id),
        None => (None, base.to_string()),
    }
}

/// Writes `contents` to `path` through a hidden `.tmp` file in the same
/// directory and a rename, so that a reader never sees half a file.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let tmp = tmp_path(path);
    fs::write(&tmp, contents)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Writes `contents` to `path` like [`write_atomic`], but fails with
/// [`io::ErrorKind::AlreadyExists`] if `path` exists, also if another
/// process makes it at the same time.
pub fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    let tmp = tmp_path(path);
    fs::write(&tmp, contents)?;
    let result = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    result
}

/// The hidden temporary file of `path`: `.<name>.<pid>.tmp`. [`split_name`]
/// ignores it.
fn tmp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}
