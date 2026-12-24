//! Tests of the root of the job server: the job ID, the names, the scan
//! and the moves (`src/jobserver/root.rs`).

use std::fs;
use std::path::PathBuf;

use atama::jobserver::root::{
    ended_base, name_matches, parse_ended_base, split_name, write_atomic, write_new,
};
use atama::jobserver::{Folder, Kind, Root, job_id, root_path};
use chrono::NaiveDate;

/// An empty directory for one test.
fn temp_root(name: &str) -> Root {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-root-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    Root::new(dir)
}

fn touch(root: &Root, folder: Folder, name: &str) {
    fs::create_dir_all(root.dir(folder)).unwrap();
    fs::write(root.dir(folder).join(name), name).unwrap();
}

#[test]
fn job_id_follows_the_rules_of_the_plan() {
    assert_eq!(job_id("Fix the tests"), "fix-the-tests");
    assert_eq!(
        job_id("Write a guide with an editor"),
        "write-a-guide-with-an"
    );
    assert_eq!(
        job_id("Research & build: Rust CLI (v2.1)"),
        "research-build-rust-cli-v21"
    );
    assert_eq!(job_id("Long-running sample"), "longrunning-sample");
    assert_eq!(job_id("Café report"), "caf-report");
    assert_eq!(
        job_id("  Many   spaces\tand TABS  "),
        "many-spaces-and-tabs"
    );
}

#[test]
fn job_id_is_empty_without_an_ascii_letter_or_digit() {
    assert_eq!(job_id("頭 — !!"), "");
    assert_eq!(job_id(""), "");
}

#[test]
fn name_matches_the_id_or_the_id_with_a_number() {
    assert!(name_matches("fix-the-tests", "fix-the-tests"));
    assert!(name_matches("fix-the-tests-2", "fix-the-tests"));
    assert!(name_matches("fix-the-tests-12", "fix-the-tests"));
    assert!(!name_matches("fix-the-tests-1", "fix-the-tests"));
    assert!(!name_matches("fix-the-tests-02", "fix-the-tests"));
    assert!(!name_matches("fix-the-tests-x", "fix-the-tests"));
    assert!(!name_matches("fix-the", "fix-the-tests"));
    assert!(!name_matches("other", "fix-the-tests"));
}

#[test]
fn ended_names_have_the_date_and_an_optional_number() {
    let date = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
    assert_eq!(ended_base(date, "fetch-news"), "20261213-fetch-news");
    assert_eq!(
        parse_ended_base("20261213-fetch-news"),
        (Some(date), "fetch-news".to_string())
    );
    assert_eq!(
        parse_ended_base("20261213-fetch-news_2"),
        (Some(date), "fetch-news".to_string())
    );
    // A plain name that you moved by hand has no date.
    assert_eq!(
        parse_ended_base("fetch-news"),
        (None, "fetch-news".to_string())
    );
    assert_eq!(
        parse_ended_base("2026-report"),
        (None, "2026-report".to_string())
    );
    assert_eq!(
        parse_ended_base("20261399-x"),
        (None, "20261399-x".to_string())
    );
    assert_eq!(
        parse_ended_base("20261213-"),
        (None, "20261213-".to_string())
    );
    assert_eq!(
        parse_ended_base("20261213-a_b"),
        (Some(date), "a_b".to_string())
    );
}

#[test]
fn split_name_reads_each_kind_and_skips_other_files() {
    assert_eq!(split_name("job.md"), Some(("job", Kind::Job)));
    assert_eq!(split_name("job.schedule"), Some(("job", Kind::Schedule)));
    assert_eq!(split_name("job.status.json"), Some(("job", Kind::Status)));
    assert_eq!(split_name("job.log"), Some(("job", Kind::Log)));
    assert_eq!(split_name("job.pid"), Some(("job", Kind::Pid)));
    assert_eq!(split_name("job.cancel"), Some(("job", Kind::Cancel)));
    assert_eq!(split_name(".job.md.42.tmp"), None);
    assert_eq!(split_name("job.md.tmp"), None);
    assert_eq!(split_name("job.txt"), None);
    assert_eq!(split_name(".md"), None);
    assert_eq!(split_name("status.json"), None);
}

#[test]
fn the_job_file_moves_last() {
    assert_eq!(Kind::MOVE_ORDER.last(), Some(&Kind::Job));
}

#[test]
fn folders_have_their_names() {
    let names: Vec<&str> = Folder::ALL.iter().map(|folder| folder.name()).collect();
    assert_eq!(names, ["pending", "running", "done", "failed", "cancelled"]);
    assert!(Folder::Cancelled.is_ended());
    assert!(!Folder::Running.is_ended());
}

#[test]
fn create_dirs_makes_each_folder_and_runs() {
    let root = temp_root("create");
    root.create_dirs().unwrap();
    for folder in Folder::ALL {
        assert!(root.dir(folder).is_dir(), "{}", folder.name());
    }
    assert!(root.runs_dir().is_dir());
    assert_eq!(root.lock_file(), root.path().join("jobserver.lock"));
}

#[test]
fn scan_groups_the_files_of_each_job() {
    let root = temp_root("scan");
    assert!(
        root.scan(Folder::Pending).unwrap().is_empty(),
        "a missing folder"
    );
    touch(&root, Folder::Pending, "a.md");
    touch(&root, Folder::Pending, "a.schedule");
    touch(&root, Folder::Pending, "b.schedule");
    touch(&root, Folder::Pending, ".a.md.1.tmp");
    touch(&root, Folder::Pending, "notes.txt");
    fs::create_dir_all(root.dir(Folder::Pending).join("sub.md")).unwrap();

    let jobs = root.scan(Folder::Pending).unwrap();

    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].base, "a");
    assert!(jobs[0].has(Kind::Job) && jobs[0].has(Kind::Schedule));
    assert_eq!(jobs[1].base, "b");
    assert!(!jobs[1].has(Kind::Job));
    assert_eq!(
        jobs[0].path(&root, Kind::Job),
        root.dir(Folder::Pending).join("a.md")
    );
}

#[test]
fn the_id_of_an_ended_job_has_no_date() {
    let root = temp_root("ended-id");
    touch(&root, Folder::Done, "20261213-fetch-news_2.md");
    touch(&root, Folder::Running, "build.md");
    assert_eq!(root.scan(Folder::Done).unwrap()[0].id(), "fetch-news");
    assert_eq!(root.scan(Folder::Running).unwrap()[0].id(), "build");
}

#[test]
fn free_id_adds_a_number_for_a_pending_or_running_job() {
    let root = temp_root("free-id");
    assert_eq!(root.free_id("job"), "job");
    touch(&root, Folder::Pending, "job.md");
    assert_eq!(root.free_id("job"), "job-2");
    touch(&root, Folder::Running, "job-2.log");
    assert_eq!(root.free_id("job"), "job-3");
    // A job that ended does not take its ID.
    touch(&root, Folder::Done, "job-3.md");
    assert_eq!(root.free_id("job"), "job-3");
}

#[test]
fn free_ended_base_adds_a_number_for_a_name_that_exists() {
    let root = temp_root("free-ended");
    let date = NaiveDate::from_ymd_opt(2026, 12, 13).unwrap();
    assert_eq!(root.free_ended_base(Folder::Done, date, "x"), "20261213-x");
    touch(&root, Folder::Done, "20261213-x.log");
    assert_eq!(
        root.free_ended_base(Folder::Done, date, "x"),
        "20261213-x_2"
    );
    touch(&root, Folder::Done, "20261213-x_2.md");
    assert_eq!(
        root.free_ended_base(Folder::Done, date, "x"),
        "20261213-x_3"
    );
    assert_eq!(
        root.free_ended_base(Folder::Failed, date, "x"),
        "20261213-x"
    );
}

#[test]
fn move_job_moves_each_file_and_renames_it() {
    let root = temp_root("move");
    for name in ["x.md", "x.schedule", "x.status.json", "x.log", "x.pid"] {
        touch(&root, Folder::Running, name);
    }

    root.move_job(Folder::Running, "x", Folder::Done, "20261213-x")
        .unwrap();

    assert!(root.scan(Folder::Running).unwrap().is_empty());
    let done = root.scan(Folder::Done).unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].base, "20261213-x");
    assert_eq!(done[0].kinds.len(), 5);
    let log = fs::read_to_string(root.dir(Folder::Done).join("20261213-x.log")).unwrap();
    assert_eq!(log, "x.log");
}

#[test]
fn move_job_replaces_no_file() {
    let root = temp_root("move-exists");
    touch(&root, Folder::Running, "x.md");
    touch(&root, Folder::Running, "x.log");
    touch(&root, Folder::Done, "y.log");

    let error = root
        .move_job(Folder::Running, "x", Folder::Done, "y")
        .unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(
        root.dir(Folder::Running).join("x.md").exists(),
        "nothing moved"
    );
    assert!(
        root.dir(Folder::Running).join("x.log").exists(),
        "nothing moved"
    );
}

#[test]
fn write_atomic_replaces_and_write_new_does_not() {
    let root = temp_root("write");
    fs::create_dir_all(root.path()).unwrap();
    let path = root.path().join("file.md");

    write_new(&path, b"one").unwrap();
    let error = write_new(&path, b"two").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read_to_string(&path).unwrap(), "one");

    write_atomic(&path, b"three").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "three");
    let names: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["file.md"], "no .tmp file stays");
}

#[test]
fn write_atomic_fails_in_a_missing_directory() {
    let root = temp_root("write-missing");
    assert!(write_atomic(&root.path().join("no/file.md"), b"x").is_err());
}

#[test]
fn root_path_prefers_the_flag_then_the_variable_then_home() {
    let env = |vars: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    };
    let flag = Some(PathBuf::from("/tmp/flag"));
    let all = env(&[("ATAMA_JOBSERVER_ROOT", "/tmp/var"), ("HOME", "/home/me")]);
    assert_eq!(root_path(flag, all).unwrap(), PathBuf::from("/tmp/flag"));
    assert_eq!(root_path(None, all).unwrap(), PathBuf::from("/tmp/var"));
    let home = env(&[("ATAMA_JOBSERVER_ROOT", ""), ("HOME", "/home/me")]);
    assert_eq!(
        root_path(None, home).unwrap(),
        PathBuf::from("/home/me/.atama/jobserver")
    );
    let error = root_path(None, env(&[])).unwrap_err();
    assert!(error.contains("--root"), "{error}");
}
