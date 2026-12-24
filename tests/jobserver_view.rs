//! Tests of `atama jobserver list` (`src/jobserver/view.rs`).

use std::fs;

use atama::jobserver::view::{Server, collect, format_span, render, server_state};
use atama::jobserver::{Folder, JobStatus, Root};
use chrono::{DateTime, Duration, FixedOffset};

fn temp_root(name: &str) -> Root {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-view-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let root = Root::new(dir);
    root.create_dirs().unwrap();
    root
}

fn now() -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339("2026-12-13T10:00:00+01:00").unwrap()
}

fn write(root: &Root, folder: Folder, name: &str, text: &str) {
    fs::write(root.dir(folder).join(name), text).unwrap();
}

/// A valid job file with the title `title`.
fn job(title: &str) -> String {
    format!("# {title}\n\n## Step\n\n- actions:\n  - mock\n")
}

fn status(root: &Root, folder: Folder, base: &str, change: impl FnOnce(&mut JobStatus)) {
    let mut status = JobStatus::new(base);
    change(&mut status);
    status
        .write(&root.dir(folder).join(format!("{base}.status.json")))
        .unwrap();
}

fn alive(_: u32) -> bool {
    true
}

#[test]
fn pending_jobs_are_in_the_order_of_their_trigger_times() {
    let root = temp_root("order");
    write(&root, Folder::Pending, "late.md", &job("Late"));
    write(
        &root,
        Folder::Pending,
        "late.schedule",
        "at: 2026-12-14T02:00:00+01:00\n",
    );
    write(&root, Folder::Pending, "early.md", &job("Early"));
    write(
        &root,
        Folder::Pending,
        "early.schedule",
        "at: 2026-12-13T08:00:00+01:00\n",
    );
    // A requeued job waits from its `requeued_at`, not from `at:`.
    write(&root, Folder::Pending, "again.md", &job("Again"));
    write(
        &root,
        Folder::Pending,
        "again.schedule",
        "at: 2026-12-01T00:00:00+01:00\n",
    );
    status(&root, Folder::Pending, "again", |s| {
        s.attempt = 2;
        s.requeued_at = Some(now() + Duration::hours(1));
    });
    write(&root, Folder::Pending, "broken.md", &job("Broken"));

    let listing = collect(&root, alive).unwrap();

    let ids: Vec<&str> = listing.pending.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["early", "again", "late", "broken"]);
    assert_eq!(listing.pending[0].title.as_deref(), Some("Early"));
    assert_eq!(
        listing.pending[3].problem.as_deref(),
        Some("incomplete: no schedule file")
    );
}

#[test]
fn at_now_is_due_at_the_time_of_the_schedule_file() {
    let root = temp_root("now");
    write(&root, Folder::Pending, "soon.md", &job("Soon"));
    write(&root, Folder::Pending, "soon.schedule", "at: now\n");

    let listing = collect(&root, alive).unwrap();

    let trigger = listing.pending[0].trigger.unwrap();
    let age = chrono::Local::now().fixed_offset() - trigger;
    assert!(age < Duration::minutes(1), "{age}");
}

#[test]
fn shows_each_problem_of_a_pending_job() {
    let root = temp_root("problems");
    write(&root, Folder::Pending, "wrong-name.md", &job("Right name"));
    write(&root, Folder::Pending, "wrong-name.schedule", "at: now\n");
    write(&root, Folder::Pending, "bad-job.md", "no heading\n");
    write(&root, Folder::Pending, "bad-job.schedule", "at: now\n");
    write(
        &root,
        Folder::Pending,
        "bad-schedule.md",
        &job("Bad schedule"),
    );
    write(
        &root,
        Folder::Pending,
        "bad-schedule.schedule",
        "at: never\n",
    );
    write(&root, Folder::Pending, "bad-status.md", &job("Bad status"));
    write(&root, Folder::Pending, "bad-status.schedule", "at: now\n");
    write(&root, Folder::Pending, "bad-status.status.json", "[]");
    write(
        &root,
        Folder::Pending,
        "right-name-2.md",
        &job("Right name"),
    );
    write(&root, Folder::Pending, "right-name-2.schedule", "at: now\n");

    let listing = collect(&root, alive).unwrap();

    let problem = |id: &str| {
        listing
            .pending
            .iter()
            .find(|e| e.id == id)
            .unwrap()
            .problem
            .clone()
    };
    assert_eq!(
        problem("wrong-name").unwrap(),
        "the name must be right-name.md, for its title"
    );
    assert!(problem("bad-job").unwrap().starts_with("invalid job: "));
    assert!(
        problem("bad-schedule")
            .unwrap()
            .starts_with("invalid schedule: line 1: `never`")
    );
    assert!(
        problem("bad-status")
            .unwrap()
            .starts_with("invalid status file: ")
    );
    assert_eq!(problem("right-name-2"), None);
}

#[test]
fn ended_jobs_are_the_newest_first_with_their_ids() {
    let root = temp_root("ended");
    for (base, hours) in [
        ("20261210-old", 72),
        ("20261213-new", 1),
        ("20261213-new_2", 0),
    ] {
        write(&root, Folder::Done, &format!("{base}.md"), &job("Done job"));
        status(&root, Folder::Done, base, |s| {
            s.started_at = Some(now() - Duration::hours(hours) - Duration::minutes(3));
            s.ended_at = Some(now() - Duration::hours(hours));
        });
    }
    // A job file that you moved by hand has a plain name and no status file.
    write(&root, Folder::Failed, "by-hand.md", &job("By hand"));

    let listing = collect(&root, alive).unwrap();

    let bases: Vec<&str> = listing.done.iter().map(|e| e.base.as_str()).collect();
    assert_eq!(bases, ["20261213-new_2", "20261213-new", "20261210-old"]);
    assert!(
        listing
            .done
            .iter()
            .all(|e| e.id.ends_with("new") || e.id == "old")
    );
    assert_eq!(listing.done[0].elapsed(now()), Some(180));
    let by_hand = &listing.failed[0];
    assert_eq!(by_hand.id, "by-hand");
    assert!(by_hand.status.is_none());
    assert!(
        by_hand.ended().is_some(),
        "the modification time stands for the end"
    );
}

#[test]
fn files_without_a_job_file_are_orphans_unless_they_follow_one() {
    let root = temp_root("orphans");
    write(&root, Folder::Pending, "job.md", &job("Job"));
    write(&root, Folder::Pending, "job.schedule", "at: now\n");
    // The log of the job in the other folder follows its job file.
    write(&root, Folder::Running, "job.log", "log");
    write(&root, Folder::Pending, "lost.schedule", "at: now\n");
    write(&root, Folder::Done, "20261213-gone.log", "log");

    let listing = collect(&root, alive).unwrap();

    let orphans: Vec<String> = listing
        .orphans
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(orphans, ["lost.schedule", "20261213-gone.log"]);
    assert_eq!(listing.pending.len(), 1);
    assert!(listing.running.is_empty());
}

#[test]
fn server_state_reads_the_lock_file() {
    let root = temp_root("server");
    assert_eq!(
        server_state(&root, alive),
        Server::NotRunning,
        "no lock file"
    );

    fs::write(root.lock_file(), "x\n").unwrap();
    assert_eq!(server_state(&root, alive), Server::NotRunning, "no PID");

    fs::write(root.lock_file(), "9001\n2026-12-12T22:10:00+01:00\n").unwrap();
    assert_eq!(
        server_state(&root, |_| false),
        Server::NotRunning,
        "a dead PID"
    );
    assert_eq!(
        server_state(&root, |pid| pid == 9001),
        Server::Running {
            pid: 9001,
            since: Some(DateTime::parse_from_rfc3339("2026-12-12T22:10:00+01:00").unwrap())
        }
    );

    fs::write(root.lock_file(), "9001\n").unwrap();
    assert_eq!(
        server_state(&root, alive),
        Server::Running {
            pid: 9001,
            since: None
        }
    );
}

/// A root with one job in each folder.
fn full_root(name: &str) -> Root {
    let root = temp_root(name);
    fs::write(root.lock_file(), "9001\n2026-12-12T22:10:00+01:00\n").unwrap();
    write(&root, Folder::Running, "build-docs.md", &job("Build docs"));
    status(&root, Folder::Running, "build-docs", |s| {
        s.started_at = Some(now() - Duration::seconds(842));
        s.starts = 1;
        s.pid = Some(4242);
    });
    write(&root, Folder::Running, "by-hand.md", &job("By hand"));
    write(
        &root,
        Folder::Pending,
        "nightly-report.md",
        &job("Nightly report"),
    );
    write(
        &root,
        Folder::Pending,
        "nightly-report.schedule",
        "at: 2026-12-14T09:46:00+01:00\n",
    );
    write(&root, Folder::Pending, "overdue.md", &job("Overdue"));
    write(
        &root,
        Folder::Pending,
        "overdue.schedule",
        "at: 2026-12-13T09:00:00+01:00\n",
    );
    write(&root, Folder::Pending, "again.md", &job("Again"));
    write(
        &root,
        Folder::Pending,
        "again.schedule",
        "at: 2026-12-13T09:00:00+01:00\n",
    );
    status(&root, Folder::Pending, "again", |s| {
        s.requeued_at = Some(now() + Duration::days(2) + Duration::hours(5));
    });
    for (base, folder) in [
        ("20261213-fetch-news", Folder::Done),
        ("20261212-fetch-news", Folder::Done),
        ("20261212-scrape-x", Folder::Failed),
        ("20261212-old-report", Folder::Cancelled),
    ] {
        write(&root, folder, &format!("{base}.md"), &job("Ended"));
    }
    status(&root, Folder::Done, "20261213-fetch-news", |s| {
        s.started_at = Some(now() - Duration::seconds(178));
        s.ended_at = Some(now());
    });
    status(&root, Folder::Done, "20261212-fetch-news", |s| {
        s.ended_at = Some(now() - Duration::days(1));
    });
    status(&root, Folder::Failed, "20261212-scrape-x", |s| {
        s.started_at = Some(now() - Duration::seconds(10));
        s.ended_at = Some(now());
        s.exit_code = Some(1);
    });
    status(&root, Folder::Cancelled, "20261212-old-report", |s| {
        s.cancelled_at = Some(now());
        s.ended_at = Some(now());
        s.was = Some("pending".into());
    });
    write(&root, Folder::Failed, "stray.log", "log");
    root
}

#[test]
fn render_shows_each_group() {
    let root = full_root("render");
    let listing = collect(&root, alive).unwrap();

    let text = render(&listing, now(), 10, false);

    let local = |time: &str| {
        DateTime::parse_from_rfc3339(time)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    };
    assert!(
        text.starts_with(&format!(
            "job server  running  PID 9001  since {}  root {}\n",
            local("2026-12-12T22:10:00+01:00"),
            root.path().display()
        )),
        "{text}"
    );
    assert!(text.contains("RUNNING  ID          STARTED"), "{text}");
    assert!(text.contains("build-docs  "), "{text}");
    assert!(text.contains("14m02s"), "{text}");
    assert!(text.contains("1/2"), "{text}");
    assert!(text.contains("4242"), "{text}");
    assert!(text.contains("(no status file)"), "{text}");
    assert!(text.contains("PENDING  ID "), "{text}");
    assert!(text.contains("due"), "{text}");
    assert!(text.contains("23h46m"), "{text}");
    assert!(text.contains("2d05h   requeued"), "{text}");
    assert!(text.contains("2m58s"), "{text}");
    assert!(text.contains("FAILED  ID"), "{text}");
    assert!(text.contains("CANCELLED  ID"), "{text}");
    assert!(text.contains("pending"), "{text}");
    assert!(text.contains("files without a job file"), "{text}");
    assert!(text.contains("stray.log"), "{text}");
    assert!(
        text.lines().all(|line| line == line.trim_end()),
        "no line ends with a space"
    );
}

#[test]
fn render_limits_the_ended_groups_and_shows_empty_groups() {
    let root = full_root("limit");
    let listing = collect(&root, alive).unwrap();

    let text = render(&listing, now(), 1, false);
    assert_eq!(text.matches("fetch-news").count(), 1, "{text}");

    let empty = temp_root("empty");
    let text = render(&collect(&empty, alive).unwrap(), now(), 10, false);
    assert!(text.starts_with("job server  not running  root "), "{text}");
    assert!(text.contains("RUNNING  (none)\n"), "{text}");
    assert!(text.contains("CANCELLED  (none)\n"), "{text}");
}

#[test]
fn render_of_the_schedule_has_only_the_pending_jobs() {
    let root = full_root("schedule");
    let listing = collect(&root, alive).unwrap();

    let text = render(&listing, now(), 10, true);

    assert!(text.starts_with("PENDING  ID"), "{text}");
    assert!(
        !text.contains("RUNNING") && !text.contains("job server"),
        "{text}"
    );
    let ids: Vec<&str> = text
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(ids, ["overdue", "nightly-report", "again"]);
}

#[test]
fn json_has_each_group_and_null_for_missing_data() {
    let root = full_root("json");
    let listing = collect(&root, alive).unwrap();

    let json = listing.to_json(now(), 10, false);

    assert_eq!(json["server"]["running"], true);
    assert_eq!(json["server"]["pid"], 9001);
    assert_eq!(json["running"][0]["id"], "build-docs");
    assert_eq!(json["running"][0]["elapsed_s"], 842);
    let by_hand = &json["running"][1];
    assert_eq!(by_hand["status_file"], false);
    assert_eq!(by_hand["started_at"], serde_json::Value::Null);
    assert_eq!(
        json["pending"][2]["requeued_at"],
        "2026-12-15T15:00:00+01:00"
    );
    assert_eq!(json["done"].as_array().unwrap().len(), 2);
    assert_eq!(json["failed"][0]["exit_code"], 1);
    assert_eq!(json["cancelled"][0]["was"], "pending");
    assert!(json["orphans"][0].as_str().unwrap().ends_with("stray.log"));

    let json = listing.to_json(now(), 1, false);
    assert_eq!(json["done"].as_array().unwrap().len(), 1);

    let json = listing.to_json(now(), 10, true);
    assert!(json.get("running").is_none());
    assert_eq!(json["pending"].as_array().unwrap().len(), 3);

    let empty = temp_root("json-empty");
    let json = collect(&empty, alive).unwrap().to_json(now(), 10, false);
    assert_eq!(json["server"]["running"], false);
}

#[test]
fn format_span_uses_two_units() {
    assert_eq!(format_span(-5), "0s");
    assert_eq!(format_span(45), "45s");
    assert_eq!(format_span(842), "14m02s");
    assert_eq!(format_span(85_560), "23h46m");
    assert_eq!(format_span(190_800), "2d05h");
}

#[test]
fn list_shows_the_settings_of_jobserver_conf() {
    let root = temp_root("settings");
    let listing = collect(&root, alive).unwrap();
    let text = render(&listing, now(), 10, false);
    assert!(
        text.lines().nth(1)
            == Some(
                "settings    poll 1s  max_jobs_running 1  ignore_failed_job false  \
                     on_failed_job ignore  clean_done_job 30d  clean_cancelled_job 30d"
            ),
        "{text}"
    );
    assert_eq!(listing.to_json(now(), 10, false)["settings"]["poll"], "1s");

    fs::write(
        root.path().join("jobserver.conf"),
        "poll: 2m\nmax_jobs_running: 3\n",
    )
    .unwrap();
    let text = render(&collect(&root, alive).unwrap(), now(), 10, false);
    assert!(
        text.contains("settings    poll 2m  max_jobs_running 3  ignore_failed_job false  "),
        "{text}"
    );

    fs::write(root.path().join("jobserver.conf"), "poll: never\n").unwrap();
    let listing = collect(&root, alive).unwrap();
    let text = render(&listing, now(), 10, false);
    assert!(text.contains("settings    error: "), "{text}");
    let json = listing.to_json(now(), 10, false);
    assert!(
        json["settings"]["error"]
            .as_str()
            .unwrap()
            .contains("`poll: never`")
    );
}

/// A server without a start time in its lock file, and a running job with
/// a problem. Before, only CLI tests that read a lock file during its write
/// reached these lines.
#[test]
fn list_shows_a_server_without_a_start_time_and_the_problem_of_a_running_job() {
    let root = temp_root("problem");
    fs::write(root.lock_file(), "9001\n").unwrap();
    write(&root, Folder::Running, "broken.md", "no title\n");
    status(&root, Folder::Running, "broken", |s| {
        s.started_at = Some(now());
    });
    let listing = collect(&root, |pid| pid == 9001).unwrap();
    let text = render(&listing, now(), 10, false);

    assert!(text.contains("running  PID 9001  root "), "{text}");
    assert!(text.contains("-  (invalid job: line 1:"), "{text}");
}
