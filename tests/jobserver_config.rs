//! Tests of `jobserver.conf` (`src/jobserver/config.rs`).

use std::fs;
use std::time::Duration;

use atama::jobserver::config::{format_duration, parse_duration};
use atama::jobserver::{OnFailedJob, Root, ServerConfig};

fn temp_root(name: &str) -> Root {
    let dir = std::env::temp_dir().join(format!(
        "atama-jobserver-config-{name}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    Root::new(dir)
}

#[test]
fn the_defaults_are_one_second_and_one_job() {
    let config = ServerConfig::default();
    assert_eq!(config.poll, Duration::from_secs(1));
    assert_eq!(config.max_jobs_running, 1);
    assert_eq!(ServerConfig::parse("# only a comment\n\n").unwrap(), config);
}

#[test]
fn reads_each_key() {
    let config = ServerConfig::parse("poll: 5s\nmax_jobs_running: 3\n").unwrap();
    assert_eq!(config.poll, Duration::from_secs(5));
    assert_eq!(config.max_jobs_running, 3);
    assert!(!config.ignore_failed_job);
    let config = ServerConfig::parse("ignore_failed_job: true").unwrap();
    assert!(config.ignore_failed_job);
    let config = ServerConfig::parse("ignore_failed_job: false").unwrap();
    assert!(!config.ignore_failed_job);
}

#[test]
fn fails_on_an_invalid_line() {
    let cases = [
        ("poll 1s", "line 1: expected `<key>: <value>`"),
        ("poll: 0s", "line 1: `poll: 0s` is not a duration"),
        ("poll: 1x", "line 1: `poll: 1x` is not a duration"),
        ("poll:", "line 1: `poll: ` is not a duration"),
        ("poll: 1s\npoll: 2s", "line 2: `poll` is set twice"),
        (
            "max_jobs_running: 0",
            "line 1: `max_jobs_running: 0` is not a whole number greater than 0",
        ),
        (
            "ignore_failed_job: yes",
            "line 1: `ignore_failed_job: yes` is not `true` or `false`",
        ),
        (
            "\non_failed_job: again",
            "line 2: `on_failed_job: again` is not `ignore`, `retry` or `requeue`",
        ),
        ("\nbad: 1", "line 2: unknown key `bad`"),
    ];
    for (text, expected) in cases {
        let error = ServerConfig::parse(text).unwrap_err();
        assert!(error.starts_with(expected), "{text:?} gave {error:?}");
    }
}

#[test]
fn set_replaces_one_key_as_a_flag_does() {
    let mut config = ServerConfig::parse("poll: 5s").unwrap();
    config.set("poll", "2m").unwrap();
    config.set("max_jobs_running", "4").unwrap();
    assert_eq!(config.poll, Duration::from_secs(120));
    assert_eq!(config.max_jobs_running, 4);
    assert!(config.set("max_jobs_running", "x").is_err());
}

#[test]
fn read_uses_the_defaults_without_a_file() {
    let root = temp_root("missing");
    assert_eq!(ServerConfig::read(&root).unwrap(), ServerConfig::default());
}

#[test]
fn read_names_the_file_in_its_errors() {
    let root = temp_root("invalid");
    fs::write(root.path().join("jobserver.conf"), "poll: 2s\nbad: 1\n").unwrap();
    let error = ServerConfig::read(&root).unwrap_err();
    assert!(
        error.contains("jobserver.conf: line 2: unknown key `bad`"),
        "{error}"
    );

    fs::remove_file(root.path().join("jobserver.conf")).unwrap();
    fs::create_dir(root.path().join("jobserver.conf")).unwrap();
    let error = ServerConfig::read(&root).unwrap_err();
    assert!(error.starts_with("cannot read"), "{error}");
}

#[test]
fn durations_have_four_units() {
    let cases = [("90s", 90), ("20m", 1200), ("1h", 3600), ("30d", 2_592_000)];
    for (text, seconds) in cases {
        assert_eq!(
            parse_duration("poll", text),
            Ok(Duration::from_secs(seconds))
        );
        assert_eq!(format_duration(Duration::from_secs(seconds)), text);
    }
    assert_eq!(format_duration(Duration::from_secs(86_400)), "1d");
    assert_eq!(format_duration(Duration::from_secs(61)), "61s");
    assert_eq!(format_duration(Duration::ZERO), "0s");
    for text in ["", "s", "-1m", "1.5h", "10", "1é"] {
        assert!(parse_duration("poll", text).is_err(), "{text}");
    }
}

#[test]
fn summary_and_json_show_the_settings() {
    let config = ServerConfig::parse("poll: 1m\nmax_jobs_running: 2").unwrap();
    assert_eq!(
        config.summary(),
        "poll 1m  max_jobs_running 2  ignore_failed_job false  on_failed_job ignore  \
         clean_done_job 30d  clean_cancelled_job 30d"
    );
    assert_eq!(
        config.to_json(),
        serde_json::json!({
            "poll": "1m",
            "max_jobs_running": 2,
            "ignore_failed_job": false,
            "on_failed_job": "ignore",
            "clean_done_job": "30d",
            "clean_cancelled_job": "30d",
        })
    );
}

#[test]
fn the_cleanup_keys_take_a_duration_or_never() {
    let config = ServerConfig::default();
    assert_eq!(
        config.clean_done_job,
        Some(Duration::from_secs(30 * 86_400))
    );
    assert_eq!(
        config.clean_cancelled_job,
        Some(Duration::from_secs(30 * 86_400))
    );
    let config = ServerConfig::parse("clean_done_job: 7d\nclean_cancelled_job: never\n").unwrap();
    assert_eq!(config.clean_done_job, Some(Duration::from_secs(7 * 86_400)));
    assert_eq!(config.clean_cancelled_job, None);
    assert!(
        config
            .summary()
            .ends_with("clean_done_job 7d  clean_cancelled_job never")
    );
    assert_eq!(config.to_json()["clean_cancelled_job"], "never");

    let error = ServerConfig::parse("clean_done_job: soon").unwrap_err();
    assert!(
        error.starts_with("line 1: `clean_done_job: soon` is not a duration"),
        "{error}"
    );
    assert!(error.ends_with("or `never`"), "{error}");
    let mut config = ServerConfig::default();
    config.set("clean_cancelled_job", "12h").unwrap();
    assert_eq!(
        config.clean_cancelled_job,
        Some(Duration::from_secs(12 * 3600))
    );
}

#[test]
fn on_failed_job_is_ignore_retry_or_requeue() {
    assert_eq!(ServerConfig::default().on_failed_job, OnFailedJob::Ignore);
    for (text, policy) in [
        ("ignore", OnFailedJob::Ignore),
        ("retry", OnFailedJob::Retry),
        ("requeue", OnFailedJob::Requeue),
    ] {
        let config = ServerConfig::parse(&format!("on_failed_job: {text}")).unwrap();
        assert_eq!(config.on_failed_job, policy);
        assert_eq!(policy.as_str(), text);
        assert!(
            config
                .summary()
                .contains(&format!("on_failed_job {text}  ")),
            "{}",
            config.summary()
        );
        assert_eq!(config.to_json()["on_failed_job"], text);
    }

    let mut config = ServerConfig::parse("on_failed_job: requeue").unwrap();
    config.set("on_failed_job", "retry").unwrap();
    assert_eq!(config.on_failed_job, OnFailedJob::Retry);
    let error = config.set("on_failed_job", "Retry").unwrap_err();
    assert_eq!(
        error,
        "`on_failed_job: Retry` is not `ignore`, `retry` or `requeue`"
    );
    assert_eq!(config.on_failed_job, OnFailedJob::Retry);
}
