//! Tests of the cleanup of `done/` and `cancelled/`
//! (`src/jobserver/clean.rs`).

use std::fs::{self, File};
use std::time::{Duration, SystemTime};

use atama::jobserver::clean::clean;
use atama::jobserver::{Folder, JobStatus, Root, ServerConfig};
use chrono::{DateTime, FixedOffset};

const DAY: Duration = Duration::from_secs(86_400);

fn temp_root(name: &str) -> Root {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-clean-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let root = Root::new(dir);
    root.create_dirs().unwrap();
    root
}

fn time(text: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

fn now() -> DateTime<FixedOffset> {
    time("2026-12-13T12:00:00+01:00")
}

/// Writes the files of an ended job `base` with the ID `id` that ended at
/// `ended`, with the runs `runs` in `runs/<id>/`.
fn ended_job(root: &Root, folder: Folder, base: &str, id: &str, ended: &str, runs: &[&str]) {
    let dir = root.dir(folder);
    fs::write(dir.join(format!("{base}.md")), "# Job\n").unwrap();
    fs::write(dir.join(format!("{base}.log")), "log\n").unwrap();
    fs::write(dir.join(format!("{base}.schedule")), "at: now\n").unwrap();
    let mut status = JobStatus::new(id);
    status.ended_at = Some(time(ended));
    status.run_ids = runs.iter().map(|run| run.to_string()).collect();
    status
        .write(&dir.join(format!("{base}.status.json")))
        .unwrap();
    for run in runs {
        let run_dir = root.runs_dir().join(id).join(run);
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(run_dir.join("state.json"), "{}").unwrap();
    }
}

fn names(root: &Root, folder: Folder) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.dir(folder))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Sets the modification time of `path` to `age` before now.
fn age(path: &std::path::Path, age: Duration) {
    let file = File::options()
        .write(true)
        .open(path)
        .or_else(|_| File::open(path))
        .unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
}

#[test]
fn deletes_old_jobs_of_done_and_cancelled_with_their_runs() {
    let root = temp_root("old");
    ended_job(
        &root,
        Folder::Done,
        "20261101-old",
        "old",
        "2026-11-01T10:00:00+01:00",
        &["r1", "r2"],
    );
    ended_job(
        &root,
        Folder::Done,
        "20261210-new",
        "new",
        "2026-12-10T10:00:00+01:00",
        &["r3"],
    );
    ended_job(
        &root,
        Folder::Cancelled,
        "20261201-gone",
        "gone",
        "2026-12-01T10:00:00+01:00",
        &[],
    );
    ended_job(
        &root,
        Folder::Failed,
        "20260101-bad",
        "bad",
        "2026-01-01T10:00:00+01:00",
        &["r4"],
    );
    let config = ServerConfig {
        clean_cancelled_job: Some(7 * DAY),
        ..ServerConfig::default()
    };

    let lines = clean(&root, &config, now());

    assert_eq!(names(&root, Folder::Done).len(), 4, "the new job stays");
    assert!(
        names(&root, Folder::Done)
            .iter()
            .all(|name| name.contains("-new."))
    );
    assert!(names(&root, Folder::Cancelled).is_empty());
    assert_eq!(
        names(&root, Folder::Failed).len(),
        4,
        "failed/ is never cleaned"
    );
    assert!(
        !root.runs_dir().join("old").exists(),
        "runs/old/ is empty, so it goes"
    );
    assert!(root.runs_dir().join("new/r3").exists());
    assert!(root.runs_dir().join("bad/r4").exists());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with("old: deleted done/20261101-old.md, it ended 2026-11-01"),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with("gone: deleted cancelled/20261201-gone.md"),
        "{lines:?}"
    );
}

#[test]
fn never_keeps_all_jobs() {
    let root = temp_root("never");
    ended_job(
        &root,
        Folder::Done,
        "20200101-old",
        "old",
        "2020-01-01T10:00:00+01:00",
        &["r1"],
    );
    ended_job(
        &root,
        Folder::Cancelled,
        "20200101-gone",
        "gone",
        "2020-01-01T10:00:00+01:00",
        &[],
    );
    let config = ServerConfig {
        clean_done_job: None,
        clean_cancelled_job: None,
        ..ServerConfig::default()
    };
    assert!(clean(&root, &config, now()).is_empty());
    assert_eq!(names(&root, Folder::Done).len(), 4);
    assert_eq!(names(&root, Folder::Cancelled).len(), 4);
    assert!(root.runs_dir().join("old/r1").exists());
}

#[test]
fn a_job_without_a_status_file_uses_the_time_of_its_job_file() {
    let root = temp_root("no-status");
    let done = root.dir(Folder::Done);
    fs::write(done.join("old.md"), "# Old\n").unwrap();
    fs::write(done.join("old.log"), "log\n").unwrap();
    age(&done.join("old.md"), 40 * DAY);
    fs::write(done.join("fresh.md"), "# Fresh\n").unwrap();
    // A file without a job file is not a job, so it stays.
    fs::write(done.join("orphan.log"), "log\n").unwrap();
    age(&done.join("orphan.log"), 40 * DAY);

    let now = chrono::Local::now().fixed_offset();
    let lines = clean(&root, &ServerConfig::default(), now);
    assert_eq!(names(&root, Folder::Done), ["fresh.md", "orphan.log"]);
    assert_eq!(lines.len(), 1, "{lines:?}");
}

#[test]
fn deletes_old_runs_that_no_job_names() {
    let root = temp_root("runs");
    let runs = root.runs_dir();
    for path in ["lost/r1", "lost/r2", "kept/r3", "active/r4"] {
        fs::create_dir_all(runs.join(path)).unwrap();
        fs::write(runs.join(path).join("state.json"), "{}").unwrap();
    }
    for path in ["lost/r1", "kept/r3", "active/r4"] {
        age(&runs.join(path).join("state.json"), 40 * DAY);
        age(&runs.join(path), 40 * DAY);
    }
    // r2 changed now, so it can belong to a job that just started.
    ended_job(
        &root,
        Folder::Failed,
        "20261201-kept",
        "kept",
        "2026-12-01T10:00:00+01:00",
        &[],
    );
    let mut status = JobStatus::new("kept");
    status.run_ids = vec!["r3".to_string()];
    status
        .write(&root.dir(Folder::Failed).join("20261201-kept.status.json"))
        .unwrap();
    // A running job has the ID of its run only after it ends.
    fs::write(root.dir(Folder::Running).join("active.md"), "# Active\n").unwrap();

    let now = chrono::Local::now().fixed_offset();
    let lines = clean(&root, &ServerConfig::default(), now);
    assert_eq!(lines, ["cleanup: deleted runs/lost/r1, no job names it"]);
    assert!(!runs.join("lost/r1").exists());
    assert!(runs.join("lost/r2").exists());
    assert!(runs.join("kept/r3").exists());
    assert!(runs.join("active/r4").exists());

    // With `clean_done_job: never`, no run goes.
    age(&runs.join("lost/r2").join("state.json"), 40 * DAY);
    age(&runs.join("lost/r2"), 40 * DAY);
    let config = ServerConfig {
        clean_done_job: None,
        ..ServerConfig::default()
    };
    assert!(clean(&root, &config, now).is_empty());
    assert!(runs.join("lost/r2").exists());
}

#[test]
fn a_run_id_with_a_path_deletes_nothing_outside_the_runs_of_the_job() {
    let root = temp_root("unsafe");
    let outside = root.path().join("keep-me");
    fs::create_dir_all(&outside).unwrap();
    ended_job(
        &root,
        Folder::Done,
        "20261101-old",
        "old",
        "2026-11-01T10:00:00+01:00",
        &[],
    );
    let mut status = JobStatus::new("old");
    status.ended_at = Some(time("2026-11-01T10:00:00+01:00"));
    status.run_ids = vec!["../../keep-me".to_string(), "..".to_string()];
    status
        .write(&root.dir(Folder::Done).join("20261101-old.status.json"))
        .unwrap();
    clean(&root, &ServerConfig::default(), now());
    assert!(outside.exists());
    assert!(root.runs_dir().exists());
}

#[test]
fn reports_a_folder_that_does_not_read() {
    let root = temp_root("unreadable");
    fs::remove_dir(root.dir(Folder::Done)).unwrap();
    fs::write(root.dir(Folder::Done), "not a directory").unwrap();
    let lines = clean(&root, &ServerConfig::default(), now());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("cleanup: cannot read done/: "),
        "{lines:?}"
    );
}

/// Sets the mode of the directory `path`.
#[cfg(unix)]
fn mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn reports_the_files_and_runs_that_it_cannot_delete() {
    // The root user can delete in a read-only directory.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = temp_root("denied");
    ended_job(
        &root,
        Folder::Done,
        "20261101-locked",
        "locked",
        "2026-11-01T10:00:00+01:00",
        &[],
    );
    ended_job(
        &root,
        Folder::Cancelled,
        "20261101-runs",
        "runs",
        "2026-11-01T10:00:00+01:00",
        &["r1"],
    );
    let lost = root.runs_dir().join("lost");
    fs::create_dir_all(lost.join("r9")).unwrap();
    age(&lost.join("r9"), 40 * DAY);
    // A file in runs/ is not a directory of runs.
    fs::write(root.runs_dir().join("stray"), "").unwrap();
    mode(&root.dir(Folder::Done), 0o555);
    mode(&root.runs_dir().join("runs"), 0o555);
    mode(&lost, 0o555);

    let now = chrono::Local::now().fixed_offset();
    let lines = clean(&root, &ServerConfig::default(), now);

    mode(&root.dir(Folder::Done), 0o755);
    mode(&root.runs_dir().join("runs"), 0o755);
    mode(&lost, 0o755);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].starts_with("cleanup: cannot delete "), "{lines:?}");
    assert!(lines[0].contains("20261101-locked.md"), "{lines:?}");
    assert!(
        lines[1].starts_with("runs: deleted cancelled/20261101-runs.md, it ended 2026-11-01")
            && lines[1].contains(", but cannot delete runs/runs/r1: "),
        "{lines:?}"
    );
    assert!(
        lines[2].starts_with("cleanup: cannot delete runs/lost/r9: "),
        "{lines:?}"
    );
    assert!(root.dir(Folder::Done).join("20261101-locked.md").exists());
}
