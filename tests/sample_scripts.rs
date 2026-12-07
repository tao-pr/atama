//! Tests for the helper scripts of the sample jobs, in `jobs/scripts/`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

const SPLIT_SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/jobs/scripts/split_json_array.sh"
);

const WRITE_BY_KEY_SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/jobs/scripts/write_json_by_key.sh"
);

const JOIN_GGUF_SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/jobs/scripts/join_gguf_models.sh"
);

const CHECK_GGUF_MD_SCRIPT: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/jobs/scripts/check_gguf_md.sh");

/// Whether `jq` is installed. The scripts need it.
fn has_jq() -> bool {
    Command::new("jq")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Runs the split script with `dir` as its argument and `input` on stdin.
fn split(dir: &Path, input: &str) -> Output {
    run(SPLIT_SCRIPT, &[dir.as_os_str()], input)
}

/// Runs the write-by-key script with `dir` and `key` as its arguments and
/// `input` on stdin.
fn write_by_key(dir: &Path, key: &str, input: &str) -> Output {
    run(
        WRITE_BY_KEY_SCRIPT,
        &[dir.as_os_str(), std::ffi::OsStr::new(key)],
        input,
    )
}

/// Runs the write-by-key script with `dir`, `key` and `prefix` as its
/// arguments and `input` on stdin.
fn write_by_key_with_prefix(dir: &Path, key: &str, prefix: &str, input: &str) -> Output {
    run(
        WRITE_BY_KEY_SCRIPT,
        &[
            dir.as_os_str(),
            std::ffi::OsStr::new(key),
            std::ffi::OsStr::new(prefix),
        ],
        input,
    )
}

/// Runs `script` with `args` and `input` on stdin.
fn run(script: &str, args: &[&std::ffi::OsStr], input: &str) -> Output {
    let mut child = Command::new(script)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("cannot start the script");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atama-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn split_writes_each_element_to_its_own_file_and_prints_the_paths() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = temp_dir("split");
    let out = dir.join("results");
    let input = r#"[{"title": "A", "url": "https://a.test"}, {"title": "B"}, 3]"#;

    let output = split(&out, input);
    assert!(output.status.success(), "{output:?}");
    // The output is the path of each file, one per line, in order.
    let paths: Vec<PathBuf> = (1..=3)
        .map(|n| out.join(format!("result-{n}.json")))
        .collect();
    let expected: String = paths
        .iter()
        .map(|path| format!("{}\n", path.display()))
        .collect();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    let mut files: Vec<String> = fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["result-1.json", "result-2.json", "result-3.json"]);
    assert_eq!(
        read_json(&out.join("result-1.json")),
        json!({"title": "A", "url": "https://a.test"})
    );
    assert_eq!(read_json(&out.join("result-2.json")), json!({"title": "B"}));
    assert_eq!(read_json(&out.join("result-3.json")), json!(3));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn split_writes_no_file_for_an_empty_array() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = temp_dir("split-empty");
    let output = split(&dir, "[]");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn split_fails_if_the_input_is_not_an_array() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = temp_dir("split-object");
    for input in [r#"{"results": []}"#, "not json"] {
        let output = split(&dir, input);
        assert!(!output.status.success(), "{input}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().lines().last(),
            Some("split_json_array.sh: the input is not a JSON array"),
            "{input}"
        );
    }
    assert!(!dir.exists());
}

#[test]
fn write_by_key_writes_each_object_to_the_file_that_its_key_names() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = temp_dir("by-key");
    let out = dir.join("cities");
    // One object on one line, then one pretty object, then a blank line.
    let input = "{\"city\": \"berlin\", \"minTemp\": 3}\n{\n  \"city\": \"new_york-2\",\n  \"minTemp\": -1.5\n}\n\n";
    let output = write_by_key(&out, "city", input);
    assert!(output.status.success(), "{output:?}");
    let berlin = out.join("berlin.json");
    let new_york = out.join("new_york-2.json");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}\n{}\n", berlin.display(), new_york.display())
    );
    assert_eq!(read_json(&berlin), json!({"city": "berlin", "minTemp": 3}));
    assert_eq!(
        read_json(&new_york),
        json!({"city": "new_york-2", "minTemp": -1.5})
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_by_key_puts_the_prefix_before_each_file_name() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = temp_dir("by-key-prefix");
    let input = "{\"provider\":\"openai\",\"models\":[]}\n";
    let output = write_by_key_with_prefix(&dir, "provider", "models-", input);
    assert!(output.status.success(), "{output:?}");
    let file = dir.join("models-openai.json");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}\n", file.display())
    );
    assert_eq!(
        read_json(&file),
        json!({"provider": "openai", "models": []})
    );

    let output = write_by_key_with_prefix(&dir, "provider", "../x-", input);
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "write_json_by_key.sh: `../x-` is not a file name prefix\n"
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_by_key_writes_no_file_for_an_empty_input() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = temp_dir("by-key-empty");
    let output = write_by_key(&dir, "city", "");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn write_by_key_fails_if_the_key_is_not_a_file_name() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = temp_dir("by-key-bad");
    for input in [
        r#"{"city": "../berlin"}"#,
        r#"{"city": "new york"}"#,
        r#"{"city": 3}"#,
        r#"{"town": "berlin"}"#,
        "[1]",
    ] {
        let output = write_by_key(&dir, "city", input);
        assert!(!output.status.success(), "{input}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().lines().last(),
            Some(
                format!(
                    "write_json_by_key.sh: `city` is not a file name in {}",
                    compact(input)
                )
                .as_str()
            ),
            "{input}"
        );
    }
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    let output = write_by_key(&dir, "city", "not json");
    assert!(!output.status.success(), "{output:?}");
    fs::remove_dir_all(dir).unwrap();
}

/// The JSON text on one line, as `jq -c` writes it.
fn compact(text: &str) -> String {
    serde_json::to_string(&serde_json::from_str::<Value>(text).unwrap()).unwrap()
}

/// Writes the `gguf.jsonl` and `models-*.json` files of the GGUF tests to
/// a new directory: `a` has two GGUF models, `b` has none, and `c` has one
/// but no entry in `models-x.json`.
fn gguf_dir(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("gguf.jsonl"),
        concat!(
            r#"{"provider":"x","model":"a","gguf_models":[{"ollama_name":"hf.co/u/a-GGUF:Q4_K_M","url":"https://h.test/a"},{"ollama_name":"a:1b","url":"https://o.test/a"}]}"#,
            "\n",
            r#"{"provider":"x","model":"b","gguf_models":[]}"#,
            "\n",
            r#"{"provider":"y","model":"c","gguf_models":[{"ollama_name":"c:2b","url":"https://o.test/c"}]}"#,
            "\n",
        ),
    )
    .unwrap();
    fs::write(
        dir.join("models-x.json"),
        json!({"provider": "x", "models": [
            {"name": "b", "params": 1, "release_date": "2026-01-01",
             "short_description": "B.", "url": "https://m.test/b"},
            {"name": "a", "params": 7, "release_date": "2026-02-02",
             "short_description": "A.", "url": "https://m.test/a", "capabilities": []}
        ]})
        .to_string(),
    )
    .unwrap();
    dir
}

#[test]
fn join_gguf_keeps_the_models_with_gguf_and_adds_their_details() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = gguf_dir("join-gguf");

    let output = run(JOIN_GGUF_SCRIPT, &[dir.as_os_str()], "");
    assert!(output.status.success(), "{output:?}");
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        lines,
        [
            json!({"provider": "x", "name": "a", "params": 7, "release_date": "2026-02-02",
                   "short_description": "A.", "url": "https://m.test/a",
                   "gguf_models": [
                       {"ollama_name": "hf.co/u/a-GGUF:Q4_K_M", "url": "https://h.test/a"},
                       {"ollama_name": "a:1b", "url": "https://o.test/a"}]}),
            json!({"provider": "y", "name": "c", "params": null, "release_date": null,
                   "short_description": null, "url": null,
                   "gguf_models": [{"ollama_name": "c:2b", "url": "https://o.test/c"}]}),
        ]
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn join_gguf_works_without_models_files() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = gguf_dir("join-gguf-no-models");
    fs::remove_file(dir.join("models-x.json")).unwrap();

    let output = run(JOIN_GGUF_SCRIPT, &[dir.as_os_str()], "");
    assert!(output.status.success(), "{output:?}");
    let names: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["name"].clone())
        .collect();
    assert_eq!(names, [json!("a"), json!("c")]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_gguf_md_passes_only_if_each_name_is_in_the_file() {
    if !has_jq() {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = gguf_dir("check-gguf-md");
    let joined = run(JOIN_GGUF_SCRIPT, &[dir.as_os_str()], "");
    let jsonl = dir.join("gguf_models.jsonl");
    fs::write(&jsonl, joined.stdout).unwrap();
    let md = dir.join("gguf.md");
    let check = || {
        let output = run(
            CHECK_GGUF_MD_SCRIPT,
            &[jsonl.as_os_str(), md.as_os_str()],
            "",
        );
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
        )
    };

    assert_eq!(
        check(),
        (Some(1), format!("{} is missing or empty\n", md.display()))
    );

    fs::write(&md, "## a\n`hf.co/u/a-GGUF:Q4_K_M`\n## c\n").unwrap();
    assert_eq!(
        check(),
        (
            Some(1),
            format!("missing in {0}: a:1b\nmissing in {0}: c:2b\n", md.display())
        )
    );

    fs::write(&md, "## a\n`hf.co/u/a-GGUF:Q4_K_M`, `a:1b`\n## c\n`c:2b`\n").unwrap();
    assert_eq!(check(), (Some(0), String::new()));
    fs::remove_dir_all(dir).unwrap();
}

const SLOW_STEP_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/jobs/scripts/slow_step.sh");

const FAIL_ONCE_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/jobs/scripts/fail_once.sh");

/// Runs the slow step script with `args`, `input` on stdin, and
/// `SLOW_STEP_SECONDS` set to `seconds`, or not set.
fn slow_step(args: &[&str], input: &str, seconds: Option<&str>) -> Output {
    let mut command = Command::new(SLOW_STEP_SCRIPT);
    command
        .args(args)
        .env_remove("SLOW_STEP_SECONDS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(seconds) = seconds {
        command.env("SLOW_STEP_SECONDS", seconds);
    }
    let mut child = command.spawn().expect("cannot start the script");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn slow_step_prints_a_start_and_a_done_line() {
    let output = slow_step(&["0", "download"], "", None);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "download: started\ndownload: done after 0s\n"
    );
}

#[test]
fn slow_step_reads_the_label_from_stdin() {
    let output = slow_step(&["0", "-"], "alpha\nbeta\n", None);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "alpha: started\nalpha: done after 0s\n"
    );
}

#[test]
fn slow_step_seconds_replaces_the_wait() {
    let start = std::time::Instant::now();
    let output = slow_step(&["30", "test"], "", Some("0"));
    assert!(output.status.success(), "{output:?}");
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    assert!(String::from_utf8_lossy(&output.stdout).ends_with("done after 0s\n"));
}

#[test]
fn slow_step_fails_on_bad_arguments() {
    let output = slow_step(&["soon", "test"], "", None);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("must be a whole number"));
    let output = slow_step(&[], "", None);
    assert!(!output.status.success());
}

#[test]
fn fail_once_fails_at_the_first_run_only() {
    let dir = temp_dir("fail-once");
    let marker = dir.join("sub/upload.marker");
    let first = run(FAIL_ONCE_SCRIPT, &[marker.as_os_str()], "");
    assert_eq!(first.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&first.stderr).contains("failed on purpose"));
    assert!(marker.exists());
    let second = run(FAIL_ONCE_SCRIPT, &[marker.as_os_str()], "");
    assert!(second.status.success(), "{second:?}");
    fs::remove_dir_all(dir).unwrap();
}

const CHECK_TOOLKIT_SCRIPT: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/jobs/scripts/check_toolkit.py");

const COMPARE_LOOPS_SCRIPT: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/jobs/scripts/compare_loops.sh");

/// A module that passes every case of `check_toolkit.py`.
const TOOLKIT_REFERENCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/toolkit_reference.py"
);

/// Whether `python3` is installed. The checker of the loops sample needs it.
fn has_python3() -> bool {
    Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn check_toolkit(module: &Path) -> Output {
    run(CHECK_TOOLKIT_SCRIPT, &[module.as_os_str()], "")
}

/// The reference module, with `slugify` that keeps its hyphens at the ends
/// and `wrap` that returns its text: 8 of the 30 cases fail.
fn broken_toolkit(dir: &Path) -> PathBuf {
    let text = fs::read_to_string(TOOLKIT_REFERENCE)
        .unwrap()
        .replace(".strip(\"-\")", "")
        + "def wrap(t, w): return t\n";
    let path = dir.join("broken.py");
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn check_toolkit_passes_the_reference_module() {
    if !has_python3() {
        return;
    }
    let output = check_toolkit(Path::new(TOOLKIT_REFERENCE));
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "passed 30 of 30\n");
}

#[test]
fn check_toolkit_prints_the_first_failures() {
    if !has_python3() {
        return;
    }
    let dir = temp_dir("check-toolkit");
    fs::create_dir_all(&dir).unwrap();
    let output = check_toolkit(&broken_toolkit(&dir));
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "passed 22 of 30");
    assert_eq!(
        lines[1],
        "FAIL slugify('Hello, World!') returned 'hello-world-', expected 'hello-world'"
    );
    assert_eq!(lines.len(), 5, "{stdout}");
    assert_eq!(lines[4], "... and 5 more");

    // Two runs print the same text, so that the long loop sees a stall.
    assert_eq!(check_toolkit(&broken_toolkit(&dir)).stdout, output.stdout);

    let missing = check_toolkit(&dir.join("missing.py"));
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stdout).contains("does not exist"));

    fs::write(dir.join("bad.py"), "def (\n").unwrap();
    let bad = check_toolkit(&dir.join("bad.py"));
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stdout).contains("does not load: SyntaxError"));

    fs::write(dir.join("empty.py"), "").unwrap();
    let empty = String::from_utf8_lossy(&check_toolkit(&dir.join("empty.py")).stdout).to_string();
    assert!(empty.contains("passed 0 of 30"), "{empty}");
    assert!(empty.contains("FAIL to_roman is not defined"), "{empty}");

    let usage = run(CHECK_TOOLKIT_SCRIPT, &[], "");
    assert_eq!(usage.status.code(), Some(2));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compare_loops_prints_both_scores_and_the_diff() {
    if !has_python3() {
        return;
    }
    let dir = temp_dir("compare-loops");
    fs::create_dir_all(&dir).unwrap();
    let broken = broken_toolkit(&dir);
    let reference = Path::new(TOOLKIT_REFERENCE);
    let checker = Path::new(CHECK_TOOLKIT_SCRIPT);
    let output = run(
        COMPARE_LOOPS_SCRIPT,
        &[
            checker.as_os_str(),
            broken.as_os_str(),
            reference.as_os_str(),
        ],
        "",
    );
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for part in [
        "== normal loop:",
        "passed 22 of 30",
        "== long loop:",
        "passed 30 of 30",
        "== diff -u",
        "-def wrap(t, w): return t",
    ] {
        assert!(stdout.contains(part), "{part}: {stdout}");
    }

    let same = run(
        COMPARE_LOOPS_SCRIPT,
        &[
            checker.as_os_str(),
            reference.as_os_str(),
            reference.as_os_str(),
        ],
        "",
    );
    assert!(String::from_utf8_lossy(&same.stdout).contains("The two files are the same."));

    // A missing module is a result, not an error.
    let missing = dir.join("missing.py");
    let output = run(
        COMPARE_LOOPS_SCRIPT,
        &[
            checker.as_os_str(),
            missing.as_os_str(),
            reference.as_os_str(),
        ],
        "",
    );
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("no file"), "{stdout}");
    assert!(stdout.contains("there is no diff"), "{stdout}");

    let usage = run(COMPARE_LOOPS_SCRIPT, &[], "");
    assert_eq!(usage.status.code(), Some(2));
    fs::remove_dir_all(dir).unwrap();
}

const CHECK_SPHERES_SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/jobs/scripts/check_spheres_html.py"
);

/// An HTML file that passes every check of `check_spheres_html.py`.
const SPHERES_REFERENCE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/spheres_reference.html"
);

fn check_spheres(file: &Path) -> Output {
    run(CHECK_SPHERES_SCRIPT, &[file.as_os_str()], "")
}

/// The reference file with an external script, an image and no
/// `Math.random`: 5 of the 20 checks fail.
fn broken_spheres(dir: &Path) -> PathBuf {
    let text = fs::read_to_string(SPHERES_REFERENCE)
        .unwrap()
        .replace(
            "<body>",
            "<body><script src=\"https://cdn.example/three.js\"></script><img src=\"a.png\">",
        )
        .replace("Math.random", "Math.rand");
    let path = dir.join("broken.html");
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn check_spheres_passes_the_reference_file() {
    if !has_python3() {
        return;
    }
    let output = check_spheres(Path::new(SPHERES_REFERENCE));
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "passed 20 of 20\n");
}

#[test]
fn check_spheres_prints_the_first_failures() {
    if !has_python3() {
        return;
    }
    let dir = temp_dir("check-spheres");
    fs::create_dir_all(&dir).unwrap();
    let output = check_spheres(&broken_spheres(&dir));
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "passed 15 of 20");
    assert_eq!(lines[1], "FAIL a <script> loads an external file with src=");
    assert_eq!(lines.len(), 5, "{stdout}");
    assert_eq!(lines[4], "... and 2 more");

    // Two runs print the same text, so that the long loop sees a stall.
    assert_eq!(check_spheres(&broken_spheres(&dir)).stdout, output.stdout);

    // An inline SVG namespace is a URL, but it loads nothing.
    let svg = fs::read_to_string(SPHERES_REFERENCE).unwrap().replace(
        "<canvas id=\"scene\"></canvas>",
        "<canvas id=\"scene\"></canvas><svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
    );
    fs::write(dir.join("svg.html"), svg).unwrap();
    let output = check_spheres(&dir.join("svg.html"));
    assert!(output.status.success(), "{output:?}");

    let missing = check_spheres(&dir.join("missing.html"));
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stdout).contains("does not exist"));

    fs::write(dir.join("empty.html"), "").unwrap();
    let empty = String::from_utf8_lossy(&check_spheres(&dir.join("empty.html")).stdout).to_string();
    assert!(
        empty.contains("FAIL the file is not an HTML document"),
        "{empty}"
    );

    let usage = run(CHECK_SPHERES_SCRIPT, &[], "");
    assert_eq!(usage.status.code(), Some(2));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_spheres_finds_a_syntax_error_with_node() {
    let has_node = Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if !has_python3() || !has_node {
        return;
    }
    let dir = temp_dir("check-spheres-syntax");
    fs::create_dir_all(&dir).unwrap();
    let text = fs::read_to_string(SPHERES_REFERENCE)
        .unwrap()
        .replace("const AXIS_LENGTH = 200;", "const AXIS_LENGTH = ;");
    fs::write(dir.join("syntax.html"), text).unwrap();
    let output = check_spheres(&dir.join("syntax.html"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("passed 19 of 20\n"), "{stdout}");
    assert!(
        stdout.contains("FAIL inline script 1 has invalid syntax: SyntaxError"),
        "{stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}
