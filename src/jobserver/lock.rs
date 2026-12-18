//! One server for each root: the lock `{root}/jobserver.lock` (section 5
//! of the plan).
//!
//! The server holds an exclusive `flock` on the file while it runs. The
//! operating system releases the lock when the process ends, also at
//! `SIGKILL`. `std::fs` opens each file with close-on-exec, so a job
//! process that the server starts does not keep the lock.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset};

use super::root::{CANCEL_LINE, Root, is_cancel};
use crate::progress::timestamp;

/// The time that `start` tries the lock again, because `cancel` can hold
/// it for a moment.
pub const LOCK_WAIT: Duration = Duration::from_secs(2);

/// The time between two tries of the lock.
const LOCK_RETRY: Duration = Duration::from_millis(200);

/// The time between two looks at the lock while `stop` waits.
const STOP_CHECK: Duration = Duration::from_millis(50);

/// The lock of a running server. Dropping it closes the file and releases
/// the lock.
#[derive(Debug)]
pub struct ServerLock {
    file: File,
}

impl ServerLock {
    /// Takes the lock of `root`, trying again for up to `wait`. Then it
    /// writes the PID of this process and `now` into the file.
    pub fn acquire(
        root: &Root,
        now: DateTime<FixedOffset>,
        wait: Duration,
    ) -> Result<Self, String> {
        Self::take(root, now, wait, "")
    }

    /// Takes the lock of `root` for `atama jobserver cancel`, which does
    /// the work of the server while no server runs (section 8.7 of the
    /// plan). It tries again for up to [`LOCK_WAIT`]. The file gets the
    /// third line [`CANCEL_LINE`], so `holder`, `list` and `ps` see no
    /// server.
    pub fn acquire_for_cancel(root: &Root, now: DateTime<FixedOffset>) -> Result<Self, String> {
        Self::take(root, now, LOCK_WAIT, &format!("{CANCEL_LINE}\n"))
    }

    /// Takes the lock, and writes the PID, `now` and `extra`.
    fn take(
        root: &Root,
        now: DateTime<FixedOffset>,
        wait: Duration,
        extra: &str,
    ) -> Result<Self, String> {
        let path = root.lock_file();
        let error = |e: io::Error| format!("cannot lock {}: {e}", path.display());
        // No `truncate`: the file holds the PID of a server that can still
        // hold the lock.
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(error)?;
        let start = Instant::now();
        while !try_lock(&file, libc::LOCK_EX).map_err(error)? {
            if start.elapsed() >= wait {
                let (pid, cancel) = read_lock(&mut file)
                    .map_or(("?".to_string(), false), |(pid, cancel)| {
                        (pid.to_string(), cancel)
                    });
                let holder = match cancel {
                    true => "atama jobserver cancel",
                    false => "another job server",
                };
                return Err(format!(
                    "{holder} runs with PID {pid} for {}",
                    root.path().display()
                ));
            }
            thread::sleep(LOCK_RETRY.min(wait));
        }
        file.set_len(0).map_err(error)?;
        file.rewind().map_err(error)?;
        let text = format!("{}\n{}\n{extra}", std::process::id(), timestamp(now));
        file.write_all(text.as_bytes()).map_err(error)?;
        file.flush().map_err(error)?;
        Ok(ServerLock { file })
    }

    /// The descriptor of the lock file, for tests of close-on-exec.
    pub fn raw_fd(&self) -> i32 {
        self.file.as_raw_fd()
    }
}

/// The PID of the server that holds the lock of `root`, or `None` if no
/// server holds it. Unlike the PID check of `list`, a dead server or a new
/// process with the same PID does not count, so `stop` never signals
/// another process. A `cancel` that holds the lock is not a server.
pub fn holder(root: &Root) -> Option<u32> {
    let mut file = File::open(root.lock_file()).ok()?;
    match try_lock(&file, libc::LOCK_SH) {
        // This process got the lock, so no server holds it. Closing the
        // file releases it.
        Ok(true) | Err(_) => None,
        Ok(false) => match read_lock(&mut file)? {
            (_, true) => None,
            (pid, false) => Some(pid),
        },
    }
}

/// Stops the server that holds the lock of `root`: it calls `signal` with
/// the PID of the server, and waits until the server releases the lock,
/// for at most `wait`. Returns the PID of the server. `main` gives
/// [`terminate`], and tests give a fake.
pub fn stop(
    root: &Root,
    wait: Duration,
    signal: impl FnOnce(u32) -> io::Result<()>,
) -> Result<u32, String> {
    let pid =
        holder(root).ok_or_else(|| format!("no job server runs for {}", root.path().display()))?;
    signal(pid).map_err(|e| format!("cannot stop the job server with PID {pid}: {e}"))?;
    let start = Instant::now();
    while holder(root).is_some() {
        if start.elapsed() >= wait {
            return Err(format!(
                "the job server with PID {pid} did not stop in {wait:?}"
            ));
        }
        thread::sleep(STOP_CHECK.min(wait));
    }
    Ok(pid)
}

/// Sends `SIGTERM` to the process `pid`.
pub fn terminate(pid: u32) -> io::Result<()> {
    let pid = i32::try_from(pid).map_err(io::Error::other)?;
    // SAFETY: `kill` only sends a signal.
    match unsafe { libc::kill(pid, libc::SIGTERM) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Tries to take a `flock` of `operation` without waiting. `false` means
/// that another process holds the lock.
fn try_lock(file: &File, operation: i32) -> io::Result<bool> {
    // SAFETY: `flock` only reads the descriptor, which `file` keeps open.
    if unsafe { libc::flock(file.as_raw_fd(), operation | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() == Some(libc::EWOULDBLOCK) {
        true => Ok(false),
        false => Err(error),
    }
}

/// The PID on the first line of the lock file, and whether its third
/// line is [`CANCEL_LINE`].
fn read_lock(file: &mut File) -> Option<(u32, bool)> {
    let mut text = String::new();
    file.rewind().ok()?;
    file.read_to_string(&mut text).ok()?;
    let pid = text.lines().next()?.trim().parse().ok()?;
    Some((pid, is_cancel(&text)))
}
