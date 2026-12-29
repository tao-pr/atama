//! Tests of the schedule file of a job (`src/jobserver/schedule.rs`).

use std::path::PathBuf;

use atama::jobserver::{At, OnFailedJob, Schedule};
use chrono::{DateTime, Local, NaiveDate, TimeZone};

fn time(text: &str) -> DateTime<chrono::FixedOffset> {
    DateTime::parse_from_rfc3339(text).unwrap()
}

#[test]
fn reads_each_key() {
    let schedule = Schedule::parse(
        "# a comment\n\
         at: 2026-12-14T02:00:00+01:00\n\
         \n\
         workdir: /Users/me/code\n\
         max_restarts: 5\n\
         on_failed_job: requeue\n\
         args: --debug --keep-runs 5 \"two words\"\n",
    )
    .unwrap();

    assert_eq!(schedule.at, At::Time(time("2026-12-14T02:00:00+01:00")));
    assert_eq!(schedule.workdir, Some(PathBuf::from("/Users/me/code")));
    assert_eq!(schedule.max_restarts, 5);
    assert_eq!(schedule.on_failed_job, Some(OnFailedJob::Requeue));
    assert_eq!(schedule.args, ["--debug", "--keep-runs", "5", "two words"]);
}

#[test]
fn only_at_is_required() {
    let schedule = Schedule::parse("at: now").unwrap();
    assert_eq!(schedule, Schedule::new(At::Now));
    assert_eq!(schedule.max_restarts, 3);
    assert_eq!(schedule.on_failed_job, None, "the server decides");
    assert!(schedule.workdir.is_none() && schedule.args.is_empty());
}

#[test]
fn reads_a_local_time_in_each_format() {
    let expected = Local
        .from_local_datetime(
            &NaiveDate::from_ymd_opt(2026, 12, 14)
                .unwrap()
                .and_hms_opt(2, 0, 0)
                .unwrap(),
        )
        .earliest()
        .unwrap()
        .fixed_offset();
    for value in [
        "2026-12-14 02:00",
        "2026-12-14 02:00:00",
        "2026-12-14T02:00",
        "2026-12-14T02:00:00",
    ] {
        assert_eq!(At::parse(value).unwrap(), At::Time(expected), "{value}");
    }
}

#[test]
fn now_has_the_time_of_the_file() {
    let modified = time("2026-12-13T10:00:00+01:00");
    assert_eq!(At::Now.time(modified), modified);
    let at = time("2026-12-14T02:00:00+01:00");
    assert_eq!(At::Time(at).time(modified), at);
}

#[test]
fn fails_on_an_invalid_line() {
    let cases = [
        ("", "`at` is missing"),
        ("workdir: /x", "`at` is missing"),
        ("at now", "line 1: expected `<key>: <value>`"),
        ("at: tomorrow", "line 1: `tomorrow` is not a time"),
        ("at: now\nat: now", "line 2: `at` is set twice"),
        (
            "at: now\nworkdir: relative/dir",
            "line 2: `workdir: relative/dir` is not an absolute path",
        ),
        (
            "at: now\nworkdir: /a\nworkdir: /b",
            "line 3: `workdir` is set twice",
        ),
        (
            "at: now\nmax_restarts: -1",
            "line 2: `max_restarts: -1` is not a whole number",
        ),
        (
            "at: now\nmax_restarts: 1\nmax_restarts: 2",
            "line 3: `max_restarts` is set twice",
        ),
        (
            "at: now\nmax_time: 2 days",
            "line 2: `max_time: 2 days` is not a duration, expected a positive number and a unit",
        ),
        (
            "at: now\nmax_time: 99999999999999999999h",
            "line 2: `max_time: 99999999999999999999h` is not a duration",
        ),
        (
            "at: now\nmax_time: 9999999999999999999h",
            "line 2: `max_time: 9999999999999999999h` is not a duration",
        ),
        (
            "at: now\nmax_time: 1h\nmax_time: 2h",
            "line 3: `max_time` is set twice",
        ),
        (
            "at: now\non_failed_job: again",
            "line 2: `on_failed_job: again` is not `ignore`, `retry` or `requeue`",
        ),
        (
            "at: now\non_failed_job: retry\non_failed_job: ignore",
            "line 3: `on_failed_job` is set twice",
        ),
        ("at: now\nargs: \"open", "line 2: a quote"),
        ("at: now\nargs: a\nargs: b", "line 3: `args` is set twice"),
        ("at: now\nevery: 1d", "line 2: unknown key `every`"),
    ];
    for (text, expected) in cases {
        let error = Schedule::parse(text).unwrap_err();
        assert!(error.starts_with(expected), "{text:?} gave {error:?}");
    }
}

#[test]
fn to_text_reads_back() {
    let mut schedule = Schedule::new(At::Time(time("2026-12-14T02:00:00+01:00")));
    schedule.workdir = Some(PathBuf::from("/Users/me/my code"));
    schedule.max_restarts = 1;
    schedule.max_time = Some(std::time::Duration::from_secs(5400));
    schedule.on_failed_job = Some(OnFailedJob::Ignore);
    schedule.args = vec![
        "--debug".into(),
        "two words".into(),
        "a\"q\\b".into(),
        String::new(),
    ];

    let text = schedule.to_text(&["written by a test".to_string()]);

    assert!(
        text.starts_with("# written by a test\nat: 2026-12-14T02:00:00+01:00\n"),
        "{text}"
    );
    assert_eq!(Schedule::parse(&text).unwrap(), schedule);
}

#[test]
fn to_text_leaves_out_the_defaults() {
    assert_eq!(Schedule::new(At::Now).to_text(&[]), "at: now\n");
}
