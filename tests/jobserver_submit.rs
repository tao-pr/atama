//! Tests of `atama jobserver submit` (`src/jobserver/submit.rs`).

use std::fs;
use std::path::{Path, PathBuf};

use atama::jobserver::submit::{SubmitOptions, submit};
use atama::jobserver::{At, Folder, Root, Schedule};
use chrono::{DateTime, FixedOffset};

/// An empty directory for one test, with a job file `job.md` whose title
/// is `title`.
fn setup(name: &str, title: &str) -> (PathBuf, Root, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-submit-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let job = dir.join("job.md");
    fs::write(
        &job,
        format!("# {title}\n\n## Step\n\n- actions:\n  - mock\n"),
    )
    .unwrap();
    (dir.clone(), Root::new(dir.join("root")), job)
}

fn now() -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339("2026-12-13T10:00:00+01:00").unwrap()
}

fn schedule(path: &Path) -> Schedule {
    Schedule::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn copies_the_job_and_writes_its_schedule() {
    let (dir, root, job) = setup("copies", "Nightly report");

    let submitted = submit(
        &root,
        &job,
        "2026-12-14T02:00:00+01:00",
        &dir,
        &SubmitOptions::default(),
        now(),
    )
    .unwrap();

    assert_eq!(submitted.id, "nightly-report");
    assert_eq!(
        submitted.job_path,
        root.dir(Folder::Pending).join("nightly-report.md")
    );
    assert_eq!(
        fs::read_to_string(&submitted.job_path).unwrap(),
        fs::read_to_string(&job).unwrap()
    );
    let schedule = schedule(&submitted.schedule_path);
    assert_eq!(
        schedule.at,
        At::Time(DateTime::parse_from_rfc3339("2026-12-14T02:00:00+01:00").unwrap())
    );
    assert_eq!(schedule.workdir, Some(fs::canonicalize(&dir).unwrap()));
    let text = fs::read_to_string(&submitted.schedule_path).unwrap();
    assert!(text.contains("# job file: "), "{text}");
    for folder in Folder::ALL {
        assert!(root.dir(folder).is_dir(), "{}", folder.name());
    }
}

#[test]
fn now_becomes_the_time_of_the_submit() {
    let (dir, root, job) = setup("now", "Now job");
    let submitted = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap();
    assert_eq!(schedule(&submitted.schedule_path).at, At::Time(now()));
}

#[test]
fn a_second_job_with_the_same_title_gets_a_number() {
    let (dir, root, job) = setup("twice", "Same title");
    let first = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap();
    let second = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap();
    assert_eq!(
        (first.id.as_str(), second.id.as_str()),
        ("same-title", "same-title-2")
    );
}

#[test]
fn an_invalid_job_does_not_go_into_the_queue() {
    let (dir, root, job) = setup("invalid", "Bad");
    fs::write(&job, "# Bad\n\n## Step\n\n- begin_if: nonsense\n").unwrap();

    let error = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap_err();

    assert!(error.contains("job.md"), "{error}");
    assert!(!root.dir(Folder::Pending).exists());
}

#[test]
fn fails_on_a_title_without_a_letter_or_digit() {
    let (dir, root, job) = setup("no-id", "頭 —");
    let error = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap_err();
    assert_eq!(
        error,
        "the title \"頭 —\" has no letter or digit for a job ID"
    );
}

#[test]
fn fails_on_an_invalid_time() {
    let (dir, root, job) = setup("bad-time", "Bad time");
    let error = submit(
        &root,
        &job,
        "tomorrow",
        &dir,
        &SubmitOptions::default(),
        now(),
    )
    .unwrap_err();
    assert!(error.contains("`tomorrow` is not a time"), "{error}");
    assert!(!root.dir(Folder::Pending).exists());
}

#[test]
fn fails_on_a_missing_working_directory_or_job_file() {
    let (dir, root, job) = setup("missing", "Missing");
    let error = submit(
        &root,
        &job,
        "now",
        &dir.join("nope"),
        &SubmitOptions::default(),
        now(),
    )
    .unwrap_err();
    assert!(error.contains("does not exist"), "{error}");
    let error = submit(
        &root,
        &dir.join("nope.md"),
        "now",
        &dir,
        &SubmitOptions::default(),
        now(),
    )
    .unwrap_err();
    assert!(error.starts_with("cannot read"), "{error}");
    let error = submit(&root, &job, "now", &job, &SubmitOptions::default(), now()).unwrap_err();
    assert!(
        error.contains("does not exist"),
        "a file is not a directory: {error}"
    );
}

#[test]
fn fails_if_the_root_cannot_be_made() {
    let (dir, _, job) = setup("root-file", "Root file");
    let root = Root::new(&job);
    let error = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap_err();
    assert!(error.starts_with("cannot make the directories"), "{error}");
}

#[test]
fn on_failed_job_goes_to_the_schedule_file() {
    use atama::jobserver::OnFailedJob;
    let (dir, root, job) = setup("policy", "Nightly report");
    let policy = Some(OnFailedJob::Retry);
    let options = SubmitOptions {
        on_failed_job: policy,
        ..SubmitOptions::default()
    };
    let submitted = submit(&root, &job, "now", &dir, &options, now()).unwrap();
    assert_eq!(schedule(&submitted.schedule_path).on_failed_job, policy);

    let submitted = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap();
    let text = fs::read_to_string(&submitted.schedule_path).unwrap();
    assert!(!text.contains("on_failed_job"), "{text}");
}

#[test]
fn max_time_and_max_restarts_go_to_the_schedule_file() {
    let (dir, root, job) = setup("limits", "Nightly report");
    let options = SubmitOptions {
        max_time: Some(std::time::Duration::from_secs(7200)),
        max_restarts: Some(0),
        ..SubmitOptions::default()
    };
    let submitted = submit(&root, &job, "now", &dir, &options, now()).unwrap();
    let text = fs::read_to_string(&submitted.schedule_path).unwrap();
    assert!(text.contains("\nmax_restarts: 0\nmax_time: 2h\n"), "{text}");
    let schedule = schedule(&submitted.schedule_path);
    assert_eq!(
        (schedule.max_time, schedule.max_restarts),
        (options.max_time, 0)
    );

    let submitted = submit(&root, &job, "now", &dir, &SubmitOptions::default(), now()).unwrap();
    let text = fs::read_to_string(&submitted.schedule_path).unwrap();
    assert!(!text.contains("max_"), "{text}");
}
