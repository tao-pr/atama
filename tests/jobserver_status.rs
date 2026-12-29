//! Tests of the status file of a job (`src/jobserver/status.rs`).

use std::fs;

use atama::jobserver::JobStatus;
use chrono::DateTime;
use serde_json::json;

fn temp_file(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-status-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.join("job.status.json")
}

fn full_status() -> JobStatus {
    let time = |text: &str| Some(DateTime::parse_from_rfc3339(text).unwrap());
    JobStatus {
        id: "build-docs".into(),
        trigger_at: time("2026-12-13T02:00:00+01:00"),
        workdir: Some("/Users/me/code/docs".into()),
        started_at: time("2026-12-13T02:00:01+01:00"),
        first_started_at: time("2026-12-13T01:00:01+01:00"),
        ended_at: time("2026-12-13T02:14:03+01:00"),
        pid: Some(4242),
        exit_code: Some(1),
        starts: 2,
        attempt: 2,
        requeued_at: time("2026-12-13T02:10:00+01:00"),
        requeue_wait_s: 60,
        cancelled_at: None,
        was: Some("running".into()),
        timed_out: true,
        state_dir: Some("runs/build-docs".into()),
        run_ids: vec!["20261213-020001-4242".into()],
    }
}

#[test]
fn writes_and_reads_back_each_field() {
    let path = temp_file("roundtrip");
    let status = full_status();

    status.write(&path).unwrap();

    assert_eq!(JobStatus::read(&path).unwrap(), status);
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["schema"], 1);
    assert_eq!(json["started_at"], "2026-12-13T02:00:01+01:00");
    assert_eq!(json["cancelled_at"], serde_json::Value::Null);
}

#[test]
fn a_new_status_is_the_first_attempt() {
    let status = JobStatus::new("x");
    assert_eq!(
        (status.id.as_str(), status.attempt, status.starts),
        ("x", 1, 0)
    );
}

#[test]
fn a_missing_field_has_its_default() {
    let status = JobStatus::from_json(&json!({"id": "x", "pid": null})).unwrap();
    assert_eq!(status.attempt, 1);
    assert_eq!(status.starts, 0);
    assert!(status.pid.is_none() && status.run_ids.is_empty());
    assert_eq!(
        JobStatus::from_json(&json!({"run_ids": null}))
            .unwrap()
            .run_ids,
        Vec::<String>::new()
    );
}

#[test]
fn fails_on_a_field_of_the_wrong_type() {
    let cases = [
        (json!([]), "not a JSON object"),
        (json!({"id": 1}), "`id` is not text"),
        (
            json!({"started_at": "today"}),
            "`started_at` is not an RFC 3339 time",
        ),
        (json!({"pid": -1}), "`pid` is not a valid number"),
        (json!({"pid": "1"}), "`pid` is not a valid number"),
        (json!({"timed_out": 1}), "`timed_out` is not true or false"),
        (json!({"run_ids": [1]}), "`run_ids` is not a list of text"),
        (json!({"run_ids": "x"}), "`run_ids` is not a list of text"),
    ];
    for (value, expected) in cases {
        let error = JobStatus::from_json(&value).unwrap_err();
        assert!(error.contains(expected), "{value} gave {error}");
    }
}

#[test]
fn read_names_the_file_in_its_errors() {
    let path = temp_file("errors");
    let error = JobStatus::read(&path).unwrap_err();
    assert!(error.starts_with("cannot read"), "{error}");

    fs::write(&path, "{").unwrap();
    let error = JobStatus::read(&path).unwrap_err();
    assert!(error.contains("is not JSON"), "{error}");

    fs::write(&path, r#"{"id": 2}"#).unwrap();
    let error = JobStatus::read(&path).unwrap_err();
    assert!(
        error.contains("job.status.json: `id` is not text"),
        "{error}"
    );
}
