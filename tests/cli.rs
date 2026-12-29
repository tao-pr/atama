//! Integration tests for the `atama` executable.
//!
//! Cargo builds the binary before running these tests and exposes its path
//! through the `CARGO_BIN_EXE_atama` environment variable.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use atama::TIMESTAMP_FORMAT;
use chrono::NaiveDateTime;

/// Runs the `atama` binary with the given arguments and returns its output.
/// It removes `TAVILY_API_KEY`, so that no test can use the real Tavily API
/// key of the shell that runs the tests. The runs go to a state directory
/// in the temporary directory, not to `.atama/runs` of the project.
fn run_atama(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_atama"))
        .args(args)
        .env_remove("TAVILY_API_KEY")
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .output()
        .expect("failed to run atama binary")
}

/// The state directory of the tests that do not read the state. It is in
/// the temporary directory, so that no test writes to `.atama/runs` of the
/// project.
fn shared_state_dir() -> PathBuf {
    std::env::temp_dir().join(format!("atama-cli-state-{}", std::process::id()))
}

/// The line without its leading `YYYY-MM-DD HH:MM:SS ` timestamp, or `None`
/// if it does not start with one.
fn strip_timestamp(line: &str) -> Option<&str> {
    let (timestamp, rest) = line.split_at_checked(19)?;
    NaiveDateTime::parse_from_str(timestamp, TIMESTAMP_FORMAT).ok()?;
    rest.strip_prefix(' ')
}

/// The output with the timestamp removed from each line that has one.
fn strip_timestamps(output: &str) -> String {
    output
        .lines()
        .map(|line| strip_timestamp(line).unwrap_or(line))
        .flat_map(|line| [line, "\n"])
        .collect()
}

#[test]
fn fails_without_job_config_file() {
    let output = run_atama(&[]);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("<JOB_CONFIG_FILE>"), "stderr was: {stderr}");
}

#[test]
fn parses_job_config_file() {
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/example_job.md");
    // The fixture runs cargo commands, so only do a dry run.
    let output = run_atama(&["--dry-run", fixture]);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Build and release"), "stdout was: {stdout}");
}

#[test]
fn fails_on_missing_job_config_file() {
    let output = run_atama(&["does_not_exist.md"]);

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read"), "stderr was: {stderr}");
}

#[test]
fn prints_help() {
    let output = run_atama(&["--help"]);

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Usage: atama"), "stdout was: {stdout}");
}

/// Creates an empty directory for one test and writes `job` to `job.md` in
/// it. Returns the directory and the path of the job file.
fn job_in_temp_dir(name: &str, job: &str) -> (PathBuf, String) {
    let dir = std::env::temp_dir().join(format!("atama-cli-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let job = job.replace("{dir}", &dir.display().to_string());
    let path = dir.join("job.md");
    fs::write(&path, job).unwrap();
    (dir, path.display().to_string())
}

#[test]
fn runs_every_action_of_every_task() {
    let (dir, job) = job_in_temp_dir(
        "run",
        "# Job\n## Make\n- actions:\n  - bash mkdir -p {dir}/out\n  - bash touch {dir}/out/a.txt\n\
         ## Greet\n- actions: bash printf hello\n\
         ## List\n- actions: bash ls {dir}/out\n",
    );
    let output = run_atama(&[&job]);
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(output.status.success(), "stdout was: {stdout}");
    assert!(dir.join("out/a.txt").is_file());
    assert!(stdout.contains("[Greet] | hello"), "stdout was: {stdout}");
    assert!(stdout.contains("[List] | a.txt"), "stdout was: {stdout}");
    assert!(stdout.ends_with("job succeeded\n"), "stdout was: {stdout}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dry_run_runs_no_actions() {
    let (dir, job) = job_in_temp_dir("dry", "# Job\n## Make\n- actions: bash touch {dir}/a.txt\n");
    let output = run_atama(&["--dry-run", &job]);
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(output.status.success(), "stdout was: {stdout}");
    assert!(
        stdout.contains("[Make] $ bash touch"),
        "stdout was: {stdout}"
    );
    assert!(!dir.join("a.txt").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fails_when_an_action_fails() {
    let (dir, job) = job_in_temp_dir("fail", "# Job\n## Broken\n- actions: mock fail\n");
    let output = run_atama(&[&job]);
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(!output.status.success(), "stdout was: {stdout}");
    assert!(
        stdout.contains("[Broken] failed: `mock fail`: mock failure"),
        "stdout was: {stdout}"
    );
    // stdout is a pipe here, not a terminal, so it has no color codes.
    assert!(!stdout.contains('\x1b'), "stdout was: {stdout}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn writes_a_timestamp_before_each_task_line() {
    let (dir, job) = job_in_temp_dir("timestamps", "# Job\n## A\n- actions: bash echo hi\n");
    let output = run_atama(&[&job]);
    let stdout = String::from_utf8_lossy(&output.stdout);

    let task_lines: Vec<&str> = stdout.lines().filter_map(strip_timestamp).collect();
    assert_eq!(
        task_lines,
        [
            "[A] start",
            "[A] $ bash echo hi",
            "[A] | hi",
            "[A] succeeded"
        ],
        "stdout was: {stdout}"
    );
    // The job summary and the result line have no timestamp.
    assert!(stdout.starts_with("Job: Job\n"), "stdout was: {stdout}");
    assert!(
        stdout.ends_with("\njob succeeded\n"),
        "stdout was: {stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn debug_writes_agent_requests_to_stderr() {
    // Nothing listens on the port, so the agent fails after its first request.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let (dir, job) = job_in_temp_dir(
        "debug",
        &format!(
            "```config\nm: model=model-1, base_url={url}\n```\n\
             # Job\n## Ask\n- actions:\n  - agent:coder\n    - model=m\n    - task=find it\n"
        ),
    );

    let output = run_atama(&["--debug", &job]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains(&format!(
            "=== agent:coder (m) configuration ===\nprofile: m\nmodel: model-1\nbase_url: {url}\n"
        )),
        "stderr was: {stderr}"
    );
    assert!(
        stderr.contains("=== agent:coder (m) step 1: request (2 messages, 2 new, tools: bash) ==="),
        "stderr was: {stderr}"
    );
    assert!(
        stderr.contains("\"content\": \"find it\""),
        "stderr was: {stderr}"
    );

    let output = run_atama(&[&job]);
    assert!(output.stderr.is_empty(), "stderr was: {:?}", output.stderr);
    fs::remove_dir_all(dir).unwrap();
}

/// Starts a server that answers one request with `reply`. The thread
/// returns the raw request.
fn serve_once(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
    let (url, server) = serve(vec![reply]);
    let server = std::thread::spawn(move || server.join().unwrap().remove(0));
    (url, server)
}

/// Starts a server that answers one request with each reply, in order. The
/// thread returns the raw requests.
fn serve(replies: Vec<&'static str>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader, Read, Write};
        let mut requests = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut content_length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    content_length = value.trim().parse().unwrap();
                }
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; content_length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(&String::from_utf8(body).unwrap());
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            requests.push(request);
        }
        requests
    });
    (url, server)
}

#[test]
fn on_ask_prompt_denies_a_call_when_stdin_is_not_a_terminal() {
    let (url, server) = serve(vec![
        r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"bash","arguments":"{\"command\":\"echo ran\"}"}}]}}]}"#,
        r#"{"choices":[{"message":{"role":"assistant","content":"done"}}]}"#,
    ]);
    let (dir, job) = job_in_temp_dir(
        "on-ask-prompt",
        &format!(
            "```config\np: model=model-1, base_url={url}\n```\n\
             # Job\n## Ask\n- actions:\n  - agent:coder\n    - model=p\n    \
             - autonomy=always_ask\n    - task=hi\n"
        ),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .arg(&job)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("failed to run atama binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout was: {stdout}");
    let requests = server.join().unwrap();
    assert!(
        requests[1].contains(
            "error: the call of `bash` was denied, because no terminal can ask the user \
             (`on_ask=prompt`)"
        ),
        "{}",
        requests[1]
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn agent_sends_the_key_from_the_variable_that_its_profile_names() {
    let (url, server) =
        serve_once(r#"{"choices":[{"message":{"role":"assistant","content":"done"}}]}"#);
    let (dir, job) = job_in_temp_dir(
        "profile-key",
        &format!(
            "```config\np: model=model-1, base_url={url}, api_key=ATAMA_TEST_KEY\n```\n\
             # Job\n## Ask\n- actions:\n  - agent:coder\n    - model=p\n    - task=hi\n"
        ),
    );

    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .arg(&job)
        .env("ATAMA_TEST_KEY", "secret-1")
        .output()
        .expect("failed to run atama binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout was: {stdout}");
    assert!(!stdout.contains("secret-1"), "stdout was: {stdout}");
    let request = server.join().unwrap();
    assert!(request.starts_with("POST /chat/completions "), "{request}");
    assert!(
        request.contains("authorization: Bearer secret-1"),
        "{request}"
    );
    assert!(request.contains(r#""model":"model-1""#), "{request}");

    // Without the variable, the agent fails before it sends a request.
    let output = run_atama(&[&job]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(
            "model profile `p` needs the API key in `ATAMA_TEST_KEY`, but `ATAMA_TEST_KEY` is not set"
        ),
        "stdout was: {stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn tavily_search_sends_the_key_from_the_environment() {
    let (url, server) = serve_once(r#"{"results":[]}"#);
    let (dir, job) = job_in_temp_dir(
        "tavily",
        &format!("# Job\n## Search\n- actions: tavily_search base_url={url} max_results=2 rust\n"),
    );

    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .arg(&job)
        .env("TAVILY_API_KEY", "key-1")
        .output()
        .expect("failed to run atama binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "stdout was: {stdout}");
    assert!(
        stdout.contains(r#"| {"results":[]}"#),
        "stdout was: {stdout}"
    );
    assert!(!stdout.contains("key-1"), "stdout was: {stdout}");

    let request = server.join().unwrap();
    assert!(request.starts_with("POST /search "), "{request}");
    assert!(request.contains("authorization: Bearer key-1"), "{request}");
    assert!(
        request.ends_with(r#"{"query":"rust","max_results":2}"#),
        "{request}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn strips_only_valid_timestamps() {
    assert_eq!(
        strip_timestamp("2026-10-24 09:15:02 [A] start"),
        Some("[A] start")
    );
    assert_eq!(strip_timestamp("2026-13-24 09:15:02 [A] start"), None);
    assert_eq!(strip_timestamp("2026-10-24 09:15:02[A] start"), None);
    assert_eq!(strip_timestamp("[A] start"), None);
    assert_eq!(strip_timestamps("2026-10-24 09:15:02 a\nb\n"), "a\nb\n");
}

#[test]
fn fails_on_invalid_job_config_file() {
    let (dir, job) = job_in_temp_dir("invalid", "# Job\n## A\n- actions: npm ci\n");
    let output = run_atama(&[&job]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success());
    assert!(
        stderr.contains("job.md: line 3: unknown action `npm`"),
        "stderr was: {stderr}"
    );
    assert!(output.stdout.is_empty(), "nothing runs");
    fs::remove_dir_all(dir).unwrap();
}

/// Runs the `atama` binary with its stdout and stderr on a pseudo-terminal,
/// so it behaves as in a real terminal. Sets the environment variables in
/// `envs` and removes `NO_COLOR` unless `envs` sets it. Returns everything
/// that the binary printed, with `\r\n` changed to `\n`.
#[cfg(unix)]
fn run_atama_in_terminal(args: &[&str], envs: &[(&str, &str)]) -> String {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty writes two new file descriptors into `master` and
    // `slave`. The null pointers mean: no name, default settings and size.
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(result, 0, "cannot open a pseudo-terminal");
    // SAFETY: openpty succeeded, so both are open descriptors that we own.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };

    let mut command = Command::new(env!("CARGO_BIN_EXE_atama"));
    command
        .args(args)
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .env_remove("NO_COLOR")
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave.try_clone().unwrap()));
    let mut child = command.spawn().expect("failed to run atama binary");
    drop(command);

    // Keep `slave` open until all output is read. On macOS, output that is
    // not read yet is lost when the last descriptor of the terminal closes.
    let mut master = std::fs::File::from(master);
    let mut poll = libc::pollfd {
        fd: master.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut output = Vec::new();
    let mut buffer = [0; 4096];
    let error = loop {
        if Instant::now() > deadline {
            break Some("atama did not finish in time".to_string());
        }
        // SAFETY: `poll` points to one valid pollfd for this call.
        let ready = unsafe { libc::poll(&mut poll, 1, 100) };
        if ready > 0 {
            match master.read(&mut buffer) {
                Ok(count) => output.extend_from_slice(&buffer[..count]),
                Err(err) => break Some(format!("cannot read the terminal: {err}")),
            }
        } else if matches!(child.try_wait(), Ok(Some(_))) {
            // The binary exited and printed nothing for 100 ms.
            break None;
        }
    };
    // Always collect the process, so it does not stay as a zombie.
    let _ = child.kill();
    child.wait().expect("cannot wait for atama");
    if let Some(error) = error {
        panic!("{error}");
    }
    drop(slave);
    String::from_utf8(output).unwrap().replace("\r\n", "\n")
}

#[cfg(unix)]
#[test]
fn colors_failure_lines_red_in_a_terminal() {
    let (dir, job) = job_in_temp_dir(
        "terminal",
        "# Job\n## Broken\n- actions: mock fail\n## Next\n- actions: mock\n",
    );
    let output = strip_timestamps(&run_atama_in_terminal(&[&job], &[]));

    assert!(
        output.contains("\n\x1b[31m[Broken] failed: `mock fail`: mock failure\x1b[0m\n"),
        "output was: {output:?}"
    );
    assert!(
        output.contains("\n[Broken] start\n"),
        "output was: {output:?}"
    );
    assert!(
        output.contains("\n[Next] skipped (begin_if not met)\n"),
        "output was: {output:?}"
    );
    assert!(output.ends_with("\njob failed\n"), "output was: {output:?}");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn no_color_turns_off_colors_in_a_terminal() {
    let (dir, job) = job_in_temp_dir("no_color", "# Job\n## Broken\n- actions: mock fail\n");
    let output = strip_timestamps(&run_atama_in_terminal(&[&job], &[("NO_COLOR", "1")]));

    assert!(
        output.contains("\n[Broken] failed: `mock fail`: mock failure\n"),
        "output was: {output:?}"
    );
    assert!(!output.contains('\x1b'), "output was: {output:?}");
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn bash_sandbox_fails_if_the_working_directory_is_gone() {
    let (dir, job) = job_in_temp_dir("sandbox-cwd", "# Job\n## A\n- actions: bash-sandbox true\n");
    // Atama starts in `gone`, which bash deletes first.
    let gone = dir.join("gone");
    fs::create_dir_all(&gone).unwrap();
    let output = Command::new("bash")
        .arg("-c")
        .arg("cd \"$1\" && rmdir \"$1\" && exec \"$2\" \"$3\"")
        .arg("bash")
        .arg(&gone)
        .arg(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .output()
        .expect("failed to run atama binary");
    assert!(!output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("cannot read the working directory: "),
        "stdout was: {stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// The script of [`signal_during_a_job`] that starts a child process that
/// runs for 30 seconds, writes its id to `{pid}`, and waits for it.
///
/// Bash makes a background process ignore `SIGINT` only after its start. So
/// the child makes `{pid}.ready` first, and the script writes the id after
/// that. The script starts no process after it wrote the id, because a
/// process that starts during a signal to its group can miss the signal.
#[cfg(unix)]
const WAIT_FOR_CHILD: &str = "(touch '{pid}.ready'; exec sleep 30) &\n\
     while [ ! -e '{pid}.ready' ]; do sleep 0.01; done\n\
     echo $! > '{pid}'; wait\n";

/// Runs a job whose first task, `Wait`, runs `script`, and sends `signal`
/// to Atama when the script wrote the id of its child process to `{pid}`.
/// The task `Next` runs if `Wait` fails, and the task `Last` runs if `Wait`
/// succeeds. Returns the exit status of Atama, the time that Atama took to
/// stop after the signal, and the id of the child process. Fails if `Next`
/// or `Last` ran.
#[cfg(unix)]
fn signal_during_a_job(
    name: &str,
    script: &str,
    signal: i32,
) -> (std::process::ExitStatus, std::time::Duration, i32) {
    use std::time::{Duration, Instant};

    let (dir, job) = job_in_temp_dir(
        name,
        "# Signal\n\n## Wait\n\n- actions:\n  - bash bash {dir}/script.sh\n\n\
         ## Next\n\n- begin_if: task(Wait) fail\n- actions:\n  - bash touch {dir}/next\n\n\
         ## Last\n\n- begin_if: task(Wait) succeed\n- actions:\n  - bash touch {dir}/next\n",
    );
    let pid_file = dir.join("child.pid");
    let script = script.replace("{pid}", &pid_file.display().to_string());
    fs::write(dir.join("script.sh"), script).unwrap();
    let mut atama = Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("failed to run atama binary");
    let start = Instant::now();
    let child = loop {
        if let Ok(pid) = fs::read_to_string(&pid_file)
            && pid.ends_with('\n')
        {
            break pid.trim().parse::<i32>().unwrap();
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the job did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    // SAFETY: `kill` only sends a signal to the atama process of the test.
    unsafe { libc::kill(atama.id() as i32, signal) };
    let sent = Instant::now();
    let status = loop {
        if let Some(status) = atama.try_wait().unwrap() {
            break status;
        }
        assert!(
            sent.elapsed() < Duration::from_secs(10),
            "atama did not stop"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let took = sent.elapsed();
    assert!(
        !dir.join("next").exists(),
        "the next task ran after the signal"
    );
    let (state, _) = status_in(&dir, &[]);
    assert_eq!(state["status"], "stopped", "state was: {state}");
    // The state does not say that a task started after the signal.
    for task in &state["tasks"].as_array().unwrap()[1..] {
        assert!(task["started_at"].is_null(), "state was: {state}");
    }
    fs::remove_dir_all(dir).unwrap();
    (status, took, child)
}

/// Whether the process `pid` still runs, after up to 3 seconds of waiting
/// for it to stop.
#[cfg(unix)]
fn still_runs(pid: i32) -> bool {
    for _ in 0..300 {
        // SAFETY: signal 0 only asks whether the process exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    true
}

#[cfg(unix)]
#[test]
fn sigterm_stops_atama_and_the_commands_that_it_runs() {
    use std::os::unix::process::ExitStatusExt;

    let (status, took, child) = signal_during_a_job("sigterm", WAIT_FOR_CHILD, libc::SIGTERM);
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(took < atama::signals::GRACE, "{took:?}");
    assert!(!still_runs(child), "the child process {child} still runs");
}

#[cfg(unix)]
#[test]
fn sigint_stops_atama_and_kills_commands_that_ignore_it() {
    use std::os::unix::process::ExitStatusExt;

    // A background command of a script ignores SIGINT, so Atama kills it
    // after the grace time.
    let (status, took, child) = signal_during_a_job("sigint", WAIT_FOR_CHILD, libc::SIGINT);
    assert_eq!(status.signal(), Some(libc::SIGINT), "{status:?}");
    assert!(took >= atama::signals::GRACE, "{took:?}");
    assert!(!still_runs(child), "the child process {child} still runs");
}

#[cfg(unix)]
#[test]
fn no_task_starts_after_a_signal_even_if_the_command_succeeds() {
    use std::os::unix::process::ExitStatusExt;

    // The script ends with status 0 on SIGTERM. Its child ignores SIGTERM
    // and does not hold the output pipes, so the job could go on while
    // Atama waits for the child.
    // The script writes the id only after both traps are set.
    let script = "trap 'exit 0' TERM\n\
                  (trap '' TERM; touch '{pid}.ready'; \
                  exec sleep 30 </dev/null >/dev/null 2>&1) &\n\
                  while [ ! -e '{pid}.ready' ]; do sleep 0.01; done\n\
                  echo $! > '{pid}'; wait\n";
    let (status, took, child) = signal_during_a_job("sigterm-ok", script, libc::SIGTERM);
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(took >= atama::signals::GRACE, "{took:?}");
    assert!(!still_runs(child), "the child process {child} still runs");
}

#[test]
fn warns_when_an_agent_ignores_effort() {
    let (dir, job) = job_in_temp_dir(
        "effort",
        "```config\np: model=m, base_url=http://localhost:1/v1, effort=high\n```\n\
         # Job\n## Sum\n- actions:\n  - agent:summarizer\n    - model=p\n",
    );
    let output = run_atama(&["--dry-run", &job]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr was: {stderr}");
    assert_eq!(
        stderr,
        format!(
            "warning: {job}: line 7: model profile `p` sets `effort=high`, but \
             `agent:summarizer` ignores it. Only `agent:claude-agent` uses `effort=`\n"
        )
    );
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn colors_a_warning_red_in_a_terminal() {
    let (dir, job) = job_in_temp_dir(
        "effort-terminal",
        "```config\np: model=m, base_url=http://localhost:1/v1, effort=low\n```\n\
         # Job\n## Sum\n- actions:\n  - agent:coder\n    - model=p\n",
    );
    let output = run_atama_in_terminal(&["--dry-run", &job], &[]);
    assert!(
        output.contains(&format!(
            "\x1b[31mwarning: {job}: line 7: model profile `p` sets `effort=low`, but \
             `agent:coder` ignores it. Only `agent:claude-agent` uses `effort=`\x1b[0m"
        )),
        "output was: {output:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// Runs `atama` with `args` and the state directory `<dir>/runs`.
fn atama_in(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_atama"))
        .args(args)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .output()
        .expect("failed to run atama binary")
}

/// Runs `atama status` with `args` in the state directory `<dir>/runs`, and
/// returns its JSON (or `null`) and its exit code.
fn status_in(dir: &std::path::Path, args: &[&str]) -> (serde_json::Value, i32) {
    let mut all = vec!["status"];
    all.extend_from_slice(args);
    let output = atama_in(dir, &all);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let state = serde_json::from_str(&stdout).unwrap_or(serde_json::Value::Null);
    (state, output.status.code().unwrap_or(-1))
}

#[test]
fn status_without_runs_exits_with_2() {
    let (dir, _) = job_in_temp_dir("status-none", "");
    let output = atama_in(&dir, &["status"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no runs in"), "stderr was: {stderr}");
    let output = atama_in(&dir, &["status", "--list"]);
    assert_eq!(output.status.code(), Some(2));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn status_prints_the_state_of_the_last_run() {
    let (dir, job) = job_in_temp_dir(
        "status-done",
        "# Status job\n## Make\n- actions:\n  - bash printf hello\n\
         ## Never\n- begin_if: prev task fail\n- actions:\n  - bash printf no\n",
    );
    let output = atama_in(&dir, &["run", &job]);
    assert!(output.status.success());

    let (state, code) = status_in(&dir, &[]);
    assert_eq!(code, 0);
    assert_eq!(state["job"], "Status job");
    assert_eq!(state["status"], "succeeded");
    assert_eq!(state["tasks"][0]["status"], "succeeded");
    assert_eq!(
        state["tasks"][0]["actions"][0]["action"],
        "bash printf hello"
    );
    assert_eq!(state["tasks"][1]["status"], "skipped");

    let id = state["run_id"].as_str().unwrap().to_string();
    let (by_id, _) = status_in(&dir, &["--run", &id]);
    assert_eq!(by_id["run_id"], id.as_str());

    let output = atama_in(&dir, &["status", "--list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(
        stdout.starts_with(&format!("{id}  succeeded  ")) && stdout.ends_with("Status job\n"),
        "stdout was: {stdout}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn status_of_a_failed_run_exits_with_1() {
    let (dir, job) = job_in_temp_dir("status-failed", "# Job\n## Broken\n- actions: mock fail\n");
    assert!(!atama_in(&dir, &[&job]).status.success());
    let (state, code) = status_in(&dir, &[]);
    assert_eq!(code, 1);
    assert_eq!(state["status"], "failed");
    assert_eq!(state["tasks"][0]["actions"][0]["error"], "mock failure");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn status_of_an_unknown_run_exits_with_2() {
    let (dir, job) = job_in_temp_dir("status-unknown", "# Job\n## A\n- actions: mock\n");
    assert!(atama_in(&dir, &[&job]).status.success());
    let output = atama_in(&dir, &["status", "--run", "missing"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read"), "stderr was: {stderr}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn status_marks_a_run_of_a_dead_process_as_stale() {
    let (dir, _) = job_in_temp_dir("status-stale", "");
    let run = dir.join("runs/20261130-091502-1");
    fs::create_dir_all(&run).unwrap();
    // No process has the largest process ID.
    fs::write(
        run.join("state.json"),
        r#"{"run_id": "20261130-091502-1", "pid": 2147483647, "status": "running", "tasks": []}"#,
    )
    .unwrap();
    let (state, code) = status_in(&dir, &[]);
    assert_eq!(code, 1);
    assert_eq!(state["status"], "stale");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn keep_runs_removes_the_oldest_runs() {
    let (dir, job) = job_in_temp_dir("keep-runs", "# Job\n## A\n- actions: mock\n");
    for _ in 0..3 {
        assert!(atama_in(&dir, &["--keep-runs", "2", &job]).status.success());
    }
    let output = atama_in(&dir, &["status", "--list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.lines().count(), 2, "stdout was: {stdout}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dry_run_writes_no_state() {
    let (dir, job) = job_in_temp_dir("dry-state", "# Job\n## A\n- actions: mock\n");
    assert!(atama_in(&dir, &["--dry-run", &job]).status.success());
    assert!(!dir.join("runs").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn warns_and_runs_if_the_state_directory_cannot_be_made() {
    let (dir, job) = job_in_temp_dir("state-blocked", "# Job\n## A\n- actions: mock\n");
    // A file where the state directory must be.
    fs::write(dir.join("runs"), "").unwrap();
    let output = atama_in(&dir, &[&job]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr was: {stderr}");
    assert!(
        stderr.contains("warning: cannot write the progress of the job"),
        "stderr was: {stderr}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn status_tree_prints_the_tasks_as_a_tree() {
    let (dir, job) = job_in_temp_dir(
        "status-tree",
        "# Tree job\n## Make\n- actions:\n  - bash printf hi\n## Break\n- actions: mock fail\n",
    );
    assert!(!atama_in(&dir, &[&job]).status.success());
    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .args(["status", "--tree"])
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .env("LANG", "C")
        .env_remove("LC_ALL")
        .env_remove("LC_CTYPE")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stdout.starts_with("Tree job  failed  "),
        "stdout was: {stdout}"
    );
    assert!(stdout.contains("|-- + Make  "), "stdout was: {stdout}");
    assert!(stdout.contains("`-- x Break  "), "stdout was: {stdout}");
    assert!(
        stdout.contains("error: mock failure"),
        "stdout was: {stdout}"
    );
    // stdout is a pipe, so it has no colors.
    assert!(!stdout.contains('\x1b'), "stdout was: {stdout}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn status_watch_prints_until_the_run_ends() {
    let (dir, job) = job_in_temp_dir(
        "status-watch",
        "# Watch job\n## Wait\n- actions:\n  - bash sleep 1\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while !dir.join("runs").exists() {
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let output = atama_in(&dir, &["status", "--tree", "--watch", "--interval", "0.2"]);
    child.wait().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout was: {stdout}");
    // It printed the running job at least once, and the end of the job last.
    assert!(
        stdout.matches("Watch job  running").count() >= 1,
        "stdout was: {stdout}"
    );
    let last = stdout.rsplit("Watch job").next().unwrap();
    assert!(last.starts_with("  succeeded"), "stdout was: {stdout}");
    // stdout is not a terminal, so it does not clear the screen.
    assert!(!stdout.contains("\x1b[2J"), "stdout was: {stdout}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn status_list_cannot_go_with_the_tree() {
    let (dir, _) = job_in_temp_dir("status-conflict", "");
    let output = atama_in(&dir, &["status", "--list", "--tree"]);
    assert_eq!(output.status.code(), Some(2));
    let output = atama_in(&dir, &["status", "--interval", "1"]);
    assert_eq!(output.status.code(), Some(2));
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn status_watch_clears_the_screen_and_colors_in_a_terminal() {
    let (dir, job) = job_in_temp_dir("status-terminal", "# Term job\n## A\n- actions: mock\n");
    assert!(atama_in(&dir, &[&job]).status.success());
    let state = dir.join("runs").display().to_string();
    let output = run_atama_in_terminal(
        &["status", "--tree", "--watch"],
        &[("ATAMA_STATE_DIR", &state), ("LANG", "en_US.UTF-8")],
    );
    assert!(
        output.starts_with("\x1b[2J\x1b[H"),
        "output was: {output:?}"
    );
    assert!(
        output.contains("\x1b[32m✓ A\x1b[0m"),
        "output was: {output:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sample_long_running_job_retries_the_flaky_task_and_skips_the_cleanup() {
    // Run the sample in a temporary directory, with its helper scripts,
    // because it writes to `./output/long_running`.
    let (dir, job) = job_in_temp_dir(
        "long-running",
        include_str!("../jobs/sample_long_running.md"),
    );
    let scripts = dir.join("jobs/scripts");
    fs::create_dir_all(&scripts).unwrap();
    for name in ["slow_step.sh", "fail_once.sh"] {
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/jobs/scripts/");
        fs::copy(format!("{source}{name}"), scripts.join(name)).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .current_dir(&dir)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .env("SLOW_STEP_SECONDS", "0")
        .output()
        .expect("failed to run atama binary");
    let stdout = strip_timestamps(&String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "stdout was: {stdout}");
    assert!(
        stdout.contains("[Upload] retry 1 of 2\n"),
        "stdout was: {stdout}"
    );
    assert!(
        stdout.contains("[Clean up after a failure] skipped (begin_if not met)\n"),
        "stdout was: {stdout}"
    );
    for item in ["alpha", "beta", "gamma", "delta"] {
        assert!(
            stdout.contains(&format!("[Process items] | {item}: done after 0s\n")),
            "stdout was: {stdout}"
        );
    }
    assert_eq!(
        fs::read_to_string(dir.join("output/long_running/report.txt")).unwrap(),
        "report: started\nreport: done after 0s\n"
    );
    let (state, code) = status_in(&dir, &[]);
    assert_eq!(code, 0);
    assert_eq!(state["tasks"][4]["attempts"], 2);
    assert_eq!(state["tasks"][5]["status"], "skipped");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_long_loop_runs_rounds_and_reports_them() {
    let completion = |message: &str| {
        format!(r#"{{"choices":[{{"message":{message}}}],"usage":{{"total_tokens":10}}}}"#)
    };
    let replies: Vec<&'static str> = vec![
        completion(r#"{"role":"assistant","content":"I looked at it."}"#).leak(),
        completion(
            r#"{"role":"assistant","content":null,"tool_calls":[{"id":"t1","type":"function","function":{"name":"bash","arguments":"{\"command\":\"touch done.txt\"}"}}]}"#,
        )
        .leak(),
        completion(r#"{"role":"assistant","content":"Done."}"#).leak(),
        // The judge of the loop.
        r#"{"choices":[{"message":{"role":"assistant","content":"{\"pass\":true,\"reason\":\"ok\"}"}}],"usage":{"total_tokens":7}}"#,
    ];
    let (url, server) = serve(replies);
    let (dir, job) = job_in_temp_dir(
        "long-loop",
        &format!(
            "```config\nlocal: model=qwen, base_url={url}\n```\n\
             ```loop:night\nmax_time: 10m\nsuccess_check: test -f done.txt\nsuccess: The file exists.\njudge_model: local\n```\n\
             # Loop job\n## Fix\n- actions:\n  - agent:coder\n    - model=local\n    \
             - loop=night\n    - task=Make done.txt.\n"
        ),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .args(["run", &job])
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .current_dir(&dir)
        .output()
        .expect("failed to run atama binary");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("loop=night"), "stdout was: {stdout}");
    let requests = server.join().unwrap();
    assert!(
        requests[1].contains("Progress of the earlier rounds:"),
        "{}",
        requests[1]
    );
    // The loop released its lock.
    assert!(!dir.join(".atama/loop.lock").exists());

    let (state, code) = status_in(&dir, &[]);
    assert_eq!(code, 0);
    let agent = &state["tasks"][0]["actions"][0]["agent"];
    assert_eq!(agent["round"], 2, "state was: {state}");
    assert_eq!(agent["max_rounds"], 10);
    let run_dir = dir.join("runs").join(state["run_id"].as_str().unwrap());
    let summary = fs::read_to_string(run_dir.join("summary.json")).unwrap();
    let summary: serde_json::Value = serde_json::from_str(&summary).unwrap();
    let model = &summary["models"][0];
    assert_eq!(model["model"], "qwen");
    assert_eq!(model["profile"], "local");
    assert_eq!(model["agent_runs"], 2);
    // The tokens of both rounds and of the judge.
    assert_eq!(summary["tokens"], agent["loop_tokens"]);
    assert_eq!(summary["judge_models"], serde_json::json!(["qwen"]));
    assert_eq!(summary["tool_calls"]["by_tool"]["bash"]["calls"], 1);
    assert_eq!(summary["failures"].as_array().unwrap().len(), 1);
    assert_eq!(summary["failures"][0]["kind"], "round");
    let handoff = fs::read_to_string(run_dir.join("handoff-1-1-1.md")).unwrap();
    assert!(
        handoff.contains("The final reply of the round:\nI looked at it."),
        "{handoff}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// Runs `atama jobserver` with `args`, without `ATAMA_JOBSERVER_ROOT` of
/// the environment.
fn run_jobserver(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg("jobserver")
        .args(args)
        .env_remove("ATAMA_JOBSERVER_ROOT")
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .output()
        .expect("failed to run atama binary")
}

#[test]
fn jobserver_submit_puts_a_job_into_the_list() {
    let (dir, job) = job_in_temp_dir(
        "jobserver",
        "# Nightly report\n\n## Step\n\n- actions:\n  - mock\n",
    );
    let root = dir.join("root").display().to_string();

    let output = run_jobserver(&[
        "--root",
        &root,
        "submit",
        &job,
        "--at",
        "2030-01-01T02:00:00+01:00",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "nightly-report\n");
    let output = run_jobserver(&["submit", &job, "--at", "now", "--root", &root]);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "nightly-report-2\n"
    );

    let output = run_jobserver(&["--root", &root, "list"]);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.starts_with("job server  not running  root "), "{text}");
    let pending: Vec<&str> = text
        .lines()
        .skip_while(|line| !line.starts_with("PENDING"))
        .skip(1)
        .take_while(|line| !line.is_empty())
        .map(|line| line.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(pending, ["nightly-report-2", "nightly-report"], "{text}");

    let output = run_jobserver(&["--root", &root, "list", "--schedule"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.starts_with("PENDING  ID"), "{text}");

    let output = run_jobserver(&["--root", &root, "list", "--json", "--limit", "1"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["pending"][1]["id"], "nightly-report");
    assert_eq!(
        json["pending"][1]["trigger_at"],
        "2030-01-01T02:00:00+01:00"
    );
    assert_eq!(json["server"]["running"], false);
}

#[test]
fn jobserver_takes_the_root_from_the_environment() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-env",
        "# Env job\n\n## Step\n\n- actions:\n  - mock\n",
    );
    let root = dir.join("root");
    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .args(["jobserver", "submit", &job, "--at", "now"])
        .env("ATAMA_JOBSERVER_ROOT", &root)
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(root.join("pending/env-job.md").exists());
    assert!(root.join("pending/env-job.schedule").exists());
}

#[test]
fn jobserver_fails_without_a_root() {
    let output = Command::new(env!("CARGO_BIN_EXE_atama"))
        .args(["jobserver", "list"])
        .env_remove("ATAMA_JOBSERVER_ROOT")
        .env_remove("HOME")
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot find the root of the job server"),
        "{stderr}"
    );
}

#[test]
fn jobserver_fails_on_an_invalid_job_or_root() {
    let (dir, job) = job_in_temp_dir("jobserver-bad", "no heading\n");
    let root = dir.join("root").display().to_string();

    let output = run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(!dir.join("root/pending").exists());

    // A file in place of the root cannot be read.
    let output = run_jobserver(&["--root", &job, "list"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read"), "{stderr}");
}

#[test]
fn jobserver_prints_the_warnings_of_the_job() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-warn",
        // `submit` only parses the job, so the agent never runs.
        "```config\nc: model=m, base_url=http://localhost:1, effort=high\n```\n\n# Warn\n\n## Step\n\n- actions:\n  - agent:coder\n    - model=c\n",
    );
    let root = dir.join("root").display().to_string();
    let output = run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "warn\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("effort=high"), "{stderr}");
}

/// A job server in a child process, stopped and reaped at the end of the
/// test.
#[cfg(unix)]
struct ServerProcess(std::process::Child);

#[cfg(unix)]
impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `atama jobserver start` for `root` in the background.
#[cfg(unix)]
fn start_server(root: &str, args: &[&str]) -> ServerProcess {
    let child = Command::new(env!("CARGO_BIN_EXE_atama"))
        .args(["jobserver", "--root", root, "start"])
        .args(args)
        .env_remove("ATAMA_JOBSERVER_ROOT")
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    ServerProcess(child)
}

/// Waits until `check` is true, for at most 20 seconds.
#[cfg(unix)]
fn wait_until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..400 {
        if check() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("timed out: {what}");
}

/// The names of the files in `dir`.
#[cfg(unix)]
fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// A real server with `--on-failed-job <policy>` runs a job that fails
/// once, and the second attempt of the job succeeds.
#[cfg(unix)]
#[test]
fn jobserver_gives_a_failed_job_its_second_attempt() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/jobs/scripts/fail_once.sh");
    // `submit` sets the policy of the last case, and it overrides `ignore`
    // of the server.
    for (policy, of_job) in [("retry", false), ("requeue", false), ("retry", true)] {
        let (dir, _) = job_in_temp_dir(&format!("jobserver-{policy}-{of_job}"), "# unused\n");
        let marker = dir.join("marker");
        let job_path = dir.join("flaky.md");
        fs::write(
            &job_path,
            format!(
                "# Flaky job\n\n## Step\n\n- actions:\n  - bash {script} {}\n",
                marker.display()
            ),
        )
        .unwrap();
        let root_dir = dir.join("root");
        let root = root_dir.display().to_string();
        let job = job_path.display().to_string();
        let mut submit = vec!["--root", &root, "submit", &job, "--at", "now"];
        let mut server_policy = policy;
        if of_job {
            submit.extend(["--on-failed-job", policy]);
            server_policy = "ignore";
        }
        assert!(run_jobserver(&submit).status.success());
        let mut server = start_server(&root, &["--poll", "1s", "--on-failed-job", server_policy]);

        if policy == "requeue" {
            // `logs --follow` goes on across the requeue, and ends with the
            // job in done/.
            let output = run_jobserver(&["--root", &root, "logs", "flaky-job", "--follow"]);
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{text}");
            assert!(text.contains("failed on purpose"), "{text}");
            assert!(text.contains(", requeued (attempt 2 of 2)"), "{text}");
            assert!(text.contains("succeeded, because"), "{text}");
            assert!(text.contains("atama jobserver: exit 0 after"), "{text}");
        }
        wait_until("the second attempt is done", || {
            names(&root_dir.join("done"))
                .iter()
                .any(|name| name.ends_with("-flaky-job.status.json"))
        });
        run_jobserver(&["--root", &root, "stop"]);
        server.0.wait().unwrap();

        let done = root_dir.join("done");
        let base = names(&done)
            .into_iter()
            .find(|name| name.ends_with("-flaky-job.log"))
            .unwrap();
        let log = fs::read_to_string(done.join(&base)).unwrap();
        let line = match policy {
            "retry" => ", retry (attempt 2 of 2)",
            _ => ", requeued (attempt 2 of 2)",
        };
        assert!(log.contains(line), "{policy}: {log}");
        assert!(log.contains("failed on purpose"), "{policy}: {log}");
        assert!(log.contains("succeeded, because"), "{policy}: {log}");
        let status = base.replace(".log", ".status.json");
        let status: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(done.join(status)).unwrap()).unwrap();
        assert_eq!(status["attempt"], 2, "{policy}");
        assert_eq!(status["exit_code"], 0, "{policy}");
        assert_eq!(status["run_ids"].as_array().unwrap().len(), 2, "{policy}");
    }
}

/// A real server stops a job at its `--max-time`, with the process that the
/// job started.
#[cfg(unix)]
#[test]
fn jobserver_stops_a_job_at_its_time_limit() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-max-time",
        "# Long job\n\n## Step\n\n- actions:\n  - bash ./long.sh\n",
    );
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    let workdir = dir.display().to_string();
    let script = dir.join("long.sh");
    fs::write(&script, "#!/bin/bash\necho $$ > pid\nexec sleep 60\n").unwrap();
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&script, executable).unwrap();
    let mut submit = vec!["--root", &root, "submit", &job, "--at", "now"];
    submit.extend(["--workdir", &workdir, "--max-restarts", "0", "--max-time"]);

    let output = run_jobserver(&[&submit[..], &["2"]].concat());
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("expected a positive number and a unit, as in 90s, 20m or 2h"),
        "{text}"
    );

    // The script must start before the limit, also on a busy computer.
    submit.extend(["5s", "--on-failed-job", "retry"]);
    assert!(run_jobserver(&submit).status.success());
    let mut server = start_server(&root, &["--poll", "1s"]);
    let failed = root_dir.join("failed");
    wait_until("the job is in failed/", || {
        names(&failed).iter().any(|name| name.ends_with(".md"))
    });
    let pid = fs::read_to_string(dir.join("pid")).unwrap();
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .output()
        .unwrap()
        .status
        .success();
    assert!(!alive, "the process {pid} of the job still runs");

    let output = run_jobserver(&["--root", &root, "list", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let entry = &json["failed"][0];
    assert_eq!(entry["timed_out"], true, "{entry}");
    assert_eq!(entry["attempt"], 1, "{entry}");
    let output = run_jobserver(&["--root", &root, "logs", "long-job"]);
    let log = String::from_utf8_lossy(&output.stdout);
    assert!(
        log.contains("time limit of 5s, SIGTERM to the process group"),
        "{log}"
    );
    assert!(log.contains(", timed out"), "{log}");
    assert!(!log.contains("SIGKILL"), "{log}");
    run_jobserver(&["--root", &root, "stop"]);
    server.0.wait().unwrap();
}

#[cfg(unix)]
#[test]
fn jobserver_runs_the_queue_until_stop() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-run",
        "# Quick job\n\n## Step\n\n- actions:\n  - bash echo hello\n",
    );
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
    let mut server = start_server(&root, &["--poll", "1s"]);

    wait_until("the job is done", || {
        names(&root_dir.join("done"))
            .iter()
            .any(|name| name.ends_with("-quick-job.status.json"))
    });

    // A second server does not start while the first one runs.
    let output = run_jobserver(&["--root", &root, "start"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = format!("another job server runs with PID {}", server.0.id());
    assert!(stderr.contains(&expected), "{stderr}");

    let output = run_jobserver(&["--root", &root, "list"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains(&format!("running  PID {}", server.0.id())),
        "{text}"
    );
    assert!(
        text.contains("settings    poll 1s  max_jobs_running 1  ignore_failed_job false"),
        "{text}"
    );
    assert!(text.contains("DONE  ID         ENDED"), "{text}");

    let output = run_jobserver(&["--root", &root, "stop"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout,
        format!("the job server with PID {} stopped\n", server.0.id())
    );
    assert!(server.0.wait().unwrap().success());

    let log = fs::read_to_string(root_dir.join("jobserver.log")).unwrap();
    assert!(log.contains("quick-job: exit 0 after"), "{log}");
    assert!(log.ends_with("job server stopped\n"), "{log}");
    let done = root_dir.join("done");
    let job_log = names(&done)
        .into_iter()
        .find(|n| n.ends_with(".log"))
        .unwrap();
    let job_log = fs::read_to_string(done.join(job_log)).unwrap();
    assert!(job_log.contains("| hello"), "{job_log}");
}

/// `cancel` without a server moves a pending job to cancelled/, and gives
/// exit status 1 for a job that ended and 2 for an unknown ID.
#[cfg(unix)]
#[test]
fn jobserver_cancel_moves_a_pending_job_without_a_server() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-cancel-pending",
        "# Quick job\n\n## Step\n\n- actions:\n  - bash echo hello\n",
    );
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);

    let output = run_jobserver(&["--root", &root, "cancel", "quick-job"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.starts_with("quick-job: cancelled, moved to cancelled/"),
        "{stdout}"
    );
    assert!(names(&root_dir.join("pending")).is_empty());
    let cancelled = names(&root_dir.join("cancelled"));
    assert!(
        cancelled.iter().any(|n| n.ends_with("-quick-job.md")),
        "{cancelled:?}"
    );
    assert!(
        !cancelled.iter().any(|n| n.ends_with(".cancel")),
        "{cancelled:?}"
    );

    let output = run_jobserver(&["--root", &root, "list"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("CANCELLED  ID"), "{text}");
    assert!(text.contains("pending"), "{text}");

    let output = run_jobserver(&["--root", &root, "cancel", "quick-job"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("quick-job already ended, in cancelled/"),
        "{stderr}"
    );

    let output = run_jobserver(&["--root", &root, "cancel", "nothing"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no job has the ID nothing"), "{stderr}");

    let output = run_jobserver(&["--root", &root, "cancel", "nothing", "--no-wait"]);
    assert_eq!(output.status.code(), Some(2));

    // `--no-wait` only makes the `.cancel` file.
    run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
    let output = run_jobserver(&["--root", &root, "cancel", "quick-job", "--no-wait"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "quick-job: cancel requested in pending/\n");
    assert!(root_dir.join("pending/quick-job.cancel").exists());
    assert!(root_dir.join("pending/quick-job.md").exists());
}

/// `cancel` with a real server stops a running job, and waits until the
/// server moved it to cancelled/.
#[cfg(unix)]
#[test]
fn jobserver_cancel_stops_a_running_job_through_the_server() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-cancel-running",
        "# Slow job\n\n## Step\n\n- actions:\n  - bash sleep 30\n",
    );
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
    let mut server = start_server(&root, &["--poll", "1s"]);
    wait_until("the job runs", || {
        root_dir.join("running/slow-job.pid").exists()
    });

    let started = std::time::Instant::now();
    let output = run_jobserver(&["--root", &root, "cancel", "slow-job"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.starts_with("slow-job: cancelled, moved to cancelled/"),
        "{stdout}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(20));

    let cancelled = root_dir.join("cancelled");
    let base = names(&cancelled)
        .into_iter()
        .find(|name| name.ends_with("-slow-job.status.json"))
        .unwrap();
    let status: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(cancelled.join(&base)).unwrap()).unwrap();
    assert_eq!(status["was"], "running");
    assert!(status["cancelled_at"].is_string(), "{status}");
    let log = fs::read_to_string(cancelled.join(base.replace(".status.json", ".log"))).unwrap();
    assert!(
        log.contains("atama jobserver: cancel, SIGTERM to the process group"),
        "{log}"
    );
    assert!(log.contains(", cancelled\n"), "{log}");

    run_jobserver(&["--root", &root, "stop"]);
    server.0.wait().unwrap();
}

/// `SIGTERM` and `SIGINT` make a real server cancel its running job, keep
/// its pending job, and stop.
#[cfg(unix)]
#[test]
fn jobserver_cancels_the_running_jobs_at_a_signal() {
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let (dir, job) = job_in_temp_dir(
            &format!("jobserver-signal-{signal}"),
            "# Slow job\n\n## Step\n\n- actions:\n  - bash sleep 30\n",
        );
        let root_dir = dir.join("root");
        let root = root_dir.display().to_string();
        run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
        let mut server = start_server(&root, &[]);
        let pid_file = root_dir.join("running/slow-job.pid");
        wait_until("the job runs", || pid_file.exists());
        let pid: u32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        run_jobserver(&["--root", &root, "submit", &job, "--at", "2099-01-01 00:00"]);

        // SAFETY: `kill` only sends a signal, to the server of this test.
        assert_eq!(unsafe { libc::kill(server.0.id() as i32, signal) }, 0);
        assert!(server.0.wait().unwrap().success());

        assert!(!atama::progress::process_alive(pid), "signal {signal}");
        assert!(names(&root_dir.join("running")).is_empty());
        let cancelled = names(&root_dir.join("cancelled"));
        assert!(
            cancelled.iter().any(|n| n.ends_with("-slow-job.md")),
            "{cancelled:?}"
        );
        let pending = names(&root_dir.join("pending"));
        assert_eq!(pending.len(), 2, "{pending:?}");
    }
}

/// A second signal ends the wait of a stopping server. The `.cancel` file
/// of the job stays for the next server.
#[cfg(unix)]
#[test]
fn jobserver_stops_at_once_at_a_second_signal() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-second-signal",
        "# Stubborn job\n\n## Step\n\n- actions:\n  - bash ./stubborn.sh\n",
    );
    let script = dir.join("stubborn.sh");
    fs::write(
        &script,
        "#!/bin/bash\ntrap '' TERM\ntouch started\nsleep 30\n",
    )
    .unwrap();
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&script, executable).unwrap();
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    let workdir = dir.display().to_string();
    run_jobserver(&[
        "--root",
        &root,
        "submit",
        &job,
        "--at",
        "now",
        "--workdir",
        &workdir,
    ]);
    let mut server = start_server(&root, &[]);
    wait_until("the command runs", || dir.join("started").exists());
    let log = || fs::read_to_string(root_dir.join("jobserver.log")).unwrap_or_default();

    // Atama kills the command only after `GRACE`, so the job still runs at
    // the second signal.
    // SAFETY: `kill` only sends a signal, to the server of this test.
    unsafe { libc::kill(server.0.id() as i32, libc::SIGTERM) };
    wait_until("the server sent the cancel", || {
        log().contains("cancel, SIGTERM")
    });
    unsafe { libc::kill(server.0.id() as i32, libc::SIGTERM) };
    assert!(server.0.wait().unwrap().success());

    assert!(
        log().contains("these jobs still run: stubborn-job"),
        "{}",
        log()
    );
    assert!(root_dir.join("running/stubborn-job.cancel").exists());

    // The next server finishes the cancel.
    let _next = start_server(&root, &[]);
    wait_until("the job is cancelled", || {
        names(&root_dir.join("cancelled"))
            .iter()
            .any(|name| name.ends_with("-stubborn-job.md"))
    });
}

#[cfg(unix)]
#[test]
fn jobserver_a_new_server_adopts_the_job_of_a_killed_server() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-kill",
        "# Slow job\n\n## Step\n\n- actions:\n  - bash sleep 3\n",
    );
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
    let mut first = start_server(&root, &[]);
    let pid_file = root_dir.join("running/slow-job.pid");
    wait_until("the job runs", || pid_file.exists());
    let job_pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // The job does not keep the lock, so a second server starts while the
    // job runs, and adopts it.
    first.0.kill().unwrap();
    first.0.wait().unwrap();
    let _second = start_server(&root, &[]);
    let server_log = root_dir.join("jobserver.log");
    let adopted = format!("slow-job: adopted, PID {job_pid}");
    wait_until("the second server adopts the job", || {
        fs::read_to_string(&server_log).is_ok_and(|log| log.contains(&adopted))
    });
    assert!(
        atama::progress::process_alive(job_pid),
        "the job still runs"
    );

    // The server writes its log line just after the move to done/, so the
    // test waits for the line.
    wait_until("the job is done", || {
        fs::read_to_string(&server_log)
            .is_ok_and(|log| log.contains("state succeeded, moved to done/"))
    });
    assert!(
        names(&root_dir.join("done"))
            .iter()
            .any(|name| name.ends_with("-slow-job.status.json"))
    );
    let log = fs::read_to_string(&server_log).unwrap();
    let ended = format!("slow-job: the adopted process {job_pid} ended after");
    assert!(log.contains(&ended), "{log}");
    assert!(log.contains("state succeeded, moved to done/"), "{log}");
    let output = run_jobserver(&["--root", &root, "stop"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn jobserver_ignore_failed_jobs_moves_a_lost_job_to_failed() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-lost",
        "# Lost job\n\n## Step\n\n- actions:\n  - bash sleep 30\n",
    );
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    run_jobserver(&["--root", &root, "submit", &job, "--at", "now"]);
    let mut first = start_server(&root, &[]);
    let pid_file = root_dir.join("running/lost-job.pid");
    wait_until("the job runs", || pid_file.exists());
    let job_pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // The server and the job die. The job runs in its own session, so its
    // PID is its process group.
    first.0.kill().unwrap();
    first.0.wait().unwrap();
    // SAFETY: `kill` only sends a signal.
    unsafe { libc::kill(-job_pid, libc::SIGKILL) };
    wait_until("the job is gone", || {
        !atama::progress::process_alive(job_pid as u32)
    });

    let _second = start_server(&root, &["--ignore-failed-jobs"]);
    // The server writes its log line after the move to failed/, so the test
    // waits for the line.
    let log = || fs::read_to_string(root_dir.join("jobserver.log")).unwrap_or_default();
    let expected = format!("not restarted (--ignore-failed-jobs), the process {job_pid} is gone");
    wait_until("the server logs the lost job", || log().contains(&expected));
    assert!(
        names(&root_dir.join("failed"))
            .iter()
            .any(|name| name.ends_with("-lost-job.status.json"))
    );
    assert!(log().contains("ignore_failed_job true"), "{}", log());
}

#[cfg(unix)]
#[test]
fn jobserver_stop_and_start_fail_with_a_clear_error() {
    let dir =
        std::env::temp_dir().join(format!("atama-cli-jobserver-errors-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let root = dir.display().to_string();

    let output = run_jobserver(&["--root", &root, "stop"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no job server runs for"), "{stderr}");

    let output = run_jobserver(&["--root", &root, "start", "--poll", "0s"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--poll: `poll: 0s` is not a duration"),
        "{stderr}"
    );

    let output = run_jobserver(&["--root", &root, "start", "--max-jobs-running", "0"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--max-jobs-running: "), "{stderr}");

    let output = run_jobserver(&["--root", &root, "start", "--clean-done-job", "soon"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--clean-done-job: `clean_done_job: soon` is not a duration"),
        "{stderr}"
    );
    let output = run_jobserver(&["--root", &root, "start", "--clean-cancelled-job", "1"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--clean-cancelled-job: "), "{stderr}");
    let output = run_jobserver(&["--root", &root, "start", "--on-failed-job", "skip"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "--on-failed-job: `on_failed_job: skip` is not `ignore`, `retry` or `requeue`"
        ),
        "{stderr}"
    );

    fs::write(dir.join("jobserver.conf"), "every: 1d\n").unwrap();
    let output = run_jobserver(&["--root", &root, "start"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown key `every`"), "{stderr}");

    // A file in place of a folder of the root.
    fs::remove_file(dir.join("jobserver.conf")).unwrap();
    fs::write(dir.join("pending"), "not a folder").unwrap();
    let output = run_jobserver(&["--root", &root, "start"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot prepare the root"), "{stderr}");

    // A file in place of the root.
    let file = dir.join("pending").display().to_string();
    let output = run_jobserver(&["--root", &file, "start"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot make"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn jobserver_a_relative_root_works_for_a_job_in_another_workdir() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-relative",
        "# Relative root\n\n## Step\n\n- actions:\n  - bash pwd\n",
    );
    let workdir = dir.join("work");
    fs::create_dir_all(&workdir).unwrap();
    let workdir_text = workdir.display().to_string();
    let jobserver = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_atama"));
        command
            .arg("jobserver")
            .args(["--root", "root"])
            .args(args)
            .current_dir(&dir)
            .env_remove("ATAMA_JOBSERVER_ROOT")
            .env("ATAMA_STATE_DIR", shared_state_dir())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
    };
    let status = jobserver(&["submit", &job, "--at", "now", "--workdir", &workdir_text])
        .status()
        .unwrap();
    assert!(status.success());
    let _server = ServerProcess(jobserver(&["start", "--poll", "1s"]).spawn().unwrap());

    let done = dir.join("root").join("done");
    let failed = dir.join("root").join("failed");
    wait_until("the job ended", || {
        names(&done)
            .iter()
            .chain(names(&failed).iter())
            .any(|name| name.ends_with(".status.json"))
    });
    assert!(names(&failed).is_empty(), "{:?}", names(&failed));
    let name = names(&done)
        .into_iter()
        .find(|n| n.ends_with(".log"))
        .unwrap();
    let log = fs::read_to_string(done.join(name)).unwrap();
    assert!(log.contains("/work\n"), "{log}");
    // The state directory of the job is in the root, not in the workdir.
    assert!(dir.join("root").join("runs").join("relative-root").is_dir());
}

/// Starts `atama jobserver` with `args` in the background, with stdout
/// and stderr in pipes.
#[cfg(unix)]
fn spawn_jobserver(args: &[&str]) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg("jobserver")
        .args(args)
        .env_remove("ATAMA_JOBSERVER_ROOT")
        .env("ATAMA_STATE_DIR", shared_state_dir())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn jobserver_ps_and_logs_show_a_running_job() {
    let (dir, job) = job_in_temp_dir(
        "jobserver-ps",
        "# Slow job\n\n## Wait\n\n- actions:\n  - bash echo started\n  \
         - bash sh {dir}/wait.sh\n",
    );
    fs::write(
        dir.join("wait.sh"),
        format!(
            "until [ -f {}/go ]; do sleep 0.1; done\necho finished\n",
            dir.display()
        ),
    )
    .unwrap();
    let root_dir = dir.join("root");
    let root = root_dir.display().to_string();
    let jobserver = |args: &[&str]| {
        let mut all = vec!["--root", root.as_str()];
        all.extend_from_slice(args);
        let output = run_jobserver(&all);
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let workdir = dir.display().to_string();
    jobserver(&["submit", &job, "--at", "now", "--workdir", &workdir]);

    // A pending job has no log yet, and does not run.
    let (code, _, stderr) = jobserver(&["logs", "slow-job"]);
    assert_eq!(code, Some(0));
    assert!(
        stderr.contains("slow-job is in pending/, and it has no log yet"),
        "{stderr}"
    );
    let (code, _, stderr) = jobserver(&["ps", "slow-job"]);
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("slow-job does not run, it is in pending/"),
        "{stderr}"
    );
    let (code, stdout, _) = jobserver(&["ps"]);
    assert_eq!((code, stdout.as_str()), (Some(0), "no job runs\n"));

    let follower = spawn_jobserver(&["--root", &root, "logs", "slow-job", "--follow"]);
    let _server = start_server(&root, &["--poll", "1s"]);
    wait_until("the job runs its second action", || {
        jobserver(&["ps"]).1.contains("Wait  bash sh ")
    });
    let watcher = spawn_jobserver(&["--root", &root, "ps", "--watch", "--interval", "0.1"]);
    let one = spawn_jobserver(&[
        "--root",
        &root,
        "ps",
        "slow-job",
        "--watch",
        "--interval",
        "0.1",
    ]);

    let (code, stdout, _) = jobserver(&["ps"]);
    assert_eq!(code, Some(0));
    assert!(stdout.starts_with("ID        PID"), "{stdout}");
    let (code, stdout, _) = jobserver(&["ps", "slow-job", "--json"]);
    assert_eq!(code, Some(0));
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["running"][0]["id"], "slow-job");
    assert_eq!(json["running"][0]["task"], "Wait");
    let (_, stdout, _) = jobserver(&["ps", "--tree"]);
    assert!(stdout.contains("Slow job  running"), "{stdout}");

    fs::write(dir.join("go"), "").unwrap();
    let output = follower.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("| started"), "{text}");
    assert!(text.contains("| finished"), "{text}");
    assert!(text.contains("atama jobserver: exit 0 after"), "{text}");
    for child in [watcher, one] {
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("slow-job"), "{text}");
    }

    let (code, stdout, _) = jobserver(&["logs", "slow-job", "--tail", "1"]);
    assert_eq!(code, Some(0));
    assert!(
        stdout.starts_with("atama jobserver: exit 0 after"),
        "{stdout}"
    );
    let (code, stdout, _) = jobserver(&["logs", "slow-job", "--all"]);
    assert_eq!(code, Some(0));
    assert!(
        stdout.starts_with("done/") && stdout.contains("-slow-job.log  ended "),
        "{stdout}"
    );
    let (code, _, stderr) = jobserver(&["ps", "slow-job"]);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("it is in done/"), "{stderr}");
    let (code, _, _) = jobserver(&["logs", "slow-job", "--follow"]);
    assert_eq!(code, Some(0));

    let (code, stdout, _) = jobserver(&["summary", "slow-job", "--json"]);
    assert_eq!(code, Some(0));
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["state"], "done");
    assert_eq!(json["exit_code"], 0);
    let run = &json["runs"][0];
    assert_eq!(run["status"], "succeeded");
    assert!(run["cpu"]["total_s"].as_f64().unwrap() > 0.0, "{stdout}");
    assert_eq!(
        run["tasks"][0]["attempts"][0]["actions"][1]["status"],
        "succeeded"
    );
    // The run wrote the same summary at its end.
    let file = root_dir
        .join("runs/slow-job")
        .join(run["run_id"].as_str().unwrap())
        .join("summary.json");
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(written["tasks"], run["tasks"]);
    let (code, stdout, _) = jobserver(&["summary", "slow-job"]);
    assert_eq!(code, Some(0));
    assert!(stdout.starts_with("slow-job  done  wall "), "{stdout}");

    for args in [
        &["logs", "nope"][..],
        &["logs", "nope", "--all"],
        &["logs", "nope", "--follow"],
        &["ps", "nope"],
        &["summary", "nope", "--json"],
    ] {
        let (code, _, stderr) = jobserver(args);
        assert_eq!(code, Some(2), "{args:?}");
        assert!(
            stderr.contains("no job has the ID nope"),
            "{args:?}: {stderr}"
        );
    }
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn jobserver_ps_and_logs_fail_on_a_root_that_does_not_read() {
    let dir = std::env::temp_dir().join(format!(
        "atama-cli-jobserver-unreadable-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    for folder in ["pending", "running", "failed", "cancelled"] {
        fs::create_dir_all(dir.join(folder)).unwrap();
    }
    fs::write(dir.join("failed/20261213-bad.md"), "# Bad\n").unwrap();
    fs::write(dir.join("failed/20261213-bad.log"), "oops\n").unwrap();
    let root = dir.display().to_string();

    // The job of `--follow` is in failed/, so the exit status is 1.
    let output = run_jobserver(&["--root", &root, "logs", "bad", "--follow"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "oops\n");

    // A file in place of done/.
    fs::write(dir.join("done"), "not a folder").unwrap();
    for args in [
        &["ps", "x"][..],
        &["logs", "x"],
        &["logs", "x", "--all"],
        &["logs", "x", "--follow"],
        &["summary", "x"],
    ] {
        let mut all = vec!["--root", root.as_str()];
        all.extend_from_slice(args);
        let output = run_jobserver(&all);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("cannot read"), "{args:?}: {stderr}");
    }
    // A file in place of running/.
    fs::remove_dir_all(dir.join("running")).unwrap();
    fs::write(dir.join("running"), "not a folder").unwrap();
    let output = run_jobserver(&["--root", &root, "ps"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read"), "{stderr}");
    let _ = fs::remove_dir_all(dir);
}

/// Starts a mock of the Managed Agents API with the agent `agent_1` and the
/// session `sess_1`. The stream of the session stays open and sends no
/// event. The list has one line `<method> <path> <body>` for each request.
#[cfg(unix)]
fn mock_agents_api() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::{Arc, Mutex};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    return;
                }
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let mut parts = first.split_whitespace();
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let body = String::from_utf8_lossy(&body).into_owned();
                seen.lock().unwrap().push(format!("{method} {path} {body}"));
                if path.ends_with("/events/stream") {
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\
                                cache-control: no-cache\r\n\r\n";
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.flush();
                    // Keep the stream open, as a session that works.
                    std::thread::sleep(std::time::Duration::from_secs(60));
                    return;
                }
                let reply = match (method, path) {
                    ("GET", path) if path.ends_with("/agents/agent_1") => {
                        r#"{"id":"agent_1","version":1,"tools":[]}"#
                    }
                    ("POST", path) if path.ends_with("/sessions") => r#"{"id":"sess_1"}"#,
                    ("GET", path) if path.ends_with("/sessions/sess_1") => {
                        r#"{"id":"sess_1","status":"running"}"#
                    }
                    _ => "{}",
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });
    (url, requests)
}

#[cfg(unix)]
#[test]
fn sigterm_interrupts_the_session_of_a_claude_agent() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    let (url, requests) = mock_agents_api();
    let (dir, job) = job_in_temp_dir(
        "sigterm-claude",
        &format!(
            "```config\nclaude: model=claude-test, base_url={url}/v1, api_key=TEST_CLAUDE_KEY\n```\n\n\
             # Interrupt\n\n## Ask\n\n- actions:\n  - agent:claude-agent\n    - model=claude\n    \
             - agent_id=agent_1\n    - environment_id=env_1\n    - task=Wait.\n"
        ),
    );
    let mut atama = Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .current_dir(&dir)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .env("TEST_CLAUDE_KEY", "test-key")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let sent_message = || {
        requests
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("/events ") && line.contains("user.message"))
    };
    while !sent_message() {
        if let Some(status) = atama.try_wait().unwrap() {
            let output = atama.wait_with_output().unwrap();
            panic!(
                "atama ended with {status:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the session did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // SAFETY: `kill` only sends a signal to the atama process of the test.
    unsafe { libc::kill(atama.id() as i32, libc::SIGTERM) };
    let sent = Instant::now();
    let status = atama.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(
        sent.elapsed() < atama::signals::CLEANUP_GRACE,
        "{:?}",
        sent.elapsed()
    );
    let requests = requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .any(|line| line.starts_with("POST /v1/sessions/sess_1/events")
                && line.contains("user.interrupt")),
        "{requests:#?}"
    );
    let (state, _) = status_in(&dir, &[]);
    assert_eq!(state["status"], "stopped", "state was: {state}");
    let error = state["tasks"][0]["actions"][0]["error"]
        .as_str()
        .unwrap_or("");
    assert!(error.contains("stopped by a signal"), "state was: {state}");
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn a_second_signal_stops_atama_at_once() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    // The command ignores SIGTERM, so the first signal waits for the grace
    // time.
    let (dir, job) = job_in_temp_dir(
        "second-signal",
        "# Signal\n\n## Wait\n\n- actions:\n  - bash bash {dir}/script.sh\n",
    );
    let pid_file = dir.join("child.pid");
    fs::write(
        dir.join("script.sh"),
        format!(
            "trap '' TERM\nsleep 30 </dev/null >/dev/null 2>&1 &\necho $! > '{}'\nwait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    let mut atama = Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !fs::read_to_string(&pid_file).is_ok_and(|pid| pid.ends_with('\n')) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the job did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let pid = atama.id() as i32;
    // SAFETY: `kill` only sends signals to the atama process of the test.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let sent = Instant::now();
    std::thread::sleep(Duration::from_millis(200));
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let status = atama.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(
        sent.elapsed() < atama::signals::GRACE,
        "{:?}",
        sent.elapsed()
    );
    // The forced stop leaves the command, so the test stops it.
    let child: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    unsafe { libc::kill(child, libc::SIGKILL) };
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn sigterm_ends_a_long_loop_and_removes_its_lock() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    // The model asks for a command that runs until the signal, and for a
    // second command, which must not run after the signal.
    let reply = r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"t1","type":"function","function":{"name":"bash","arguments":"{\"command\":\"touch started && exec sleep 30\"}"}},{"id":"t2","type":"function","function":{"name":"bash","arguments":"{\"command\":\"touch second\"}"}}]}}],"usage":{"total_tokens":10}}"#;
    let (url, _server) = serve(vec![reply]);
    let (dir, job) = job_in_temp_dir(
        "sigterm-loop",
        &format!(
            "```config\nlocal: model=qwen, base_url={url}\n```\n\
             ```loop:night\nmax_time: 10m\nsuccess_check: test -f done.txt\n```\n\
             # Loop job\n## Fix\n- actions:\n  - agent:coder\n    - model=local\n    \
             - loop=night\n    - task=Make done.txt.\n"
        ),
    );
    let mut atama = Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .current_dir(&dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !dir.join("started").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the command did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(dir.join(".atama/loop.lock").exists());

    // SAFETY: `kill` only sends a signal to the atama process of the test.
    unsafe { libc::kill(atama.id() as i32, libc::SIGTERM) };
    let status = atama.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(
        !dir.join(".atama/loop.lock").exists(),
        "the loop left its lock"
    );
    let (state, _) = status_in(&dir, &[]);
    assert_eq!(state["status"], "stopped", "state was: {state}");
    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn sigterm_stops_an_agent_before_its_next_request() {
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    // The only reply is a command that runs until the signal. A second
    // request would get no reply. `exec` starts no new process after
    // `started`, because a process that starts during a signal to its group
    // can miss the signal.
    let reply = r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"t1","type":"function","function":{"name":"bash","arguments":"{\"command\":\"touch started && exec sleep 30\"}"}}]}}]}"#;
    let (url, server) = serve(vec![reply]);
    let (dir, job) = job_in_temp_dir(
        "sigterm-agent",
        &format!(
            "```config\nlocal: model=qwen, base_url={url}\n```\n\
             # Agent job\n## Fix\n- actions:\n  - agent:coder\n    - model=local\n    \
             - task=Wait.\n"
        ),
    );
    let mut atama = Command::new(env!("CARGO_BIN_EXE_atama"))
        .arg(&job)
        .env("ATAMA_STATE_DIR", dir.join("runs"))
        .current_dir(&dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !dir.join("started").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the command did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: `kill` only sends a signal to the atama process of the test.
    unsafe { libc::kill(atama.id() as i32, libc::SIGTERM) };
    let sent = Instant::now();
    let status = atama.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status:?}");
    assert!(
        sent.elapsed() < atama::signals::GRACE,
        "{:?}",
        sent.elapsed()
    );
    assert_eq!(server.join().unwrap().len(), 1, "a second request went out");
    let (state, _) = status_in(&dir, &[]);
    assert_eq!(state["status"], "stopped", "state was: {state}");
    let error = state["tasks"][0]["actions"][0]["error"]
        .as_str()
        .unwrap_or("");
    // The agent and the watcher thread both report the stop, and the first
    // one sets the error.
    assert!(
        error.contains("`agent:coder (local)` stopped by a signal")
            || error == format!("stopped by signal {}", libc::SIGTERM),
        "state was: {state}"
    );
    let _ = fs::remove_dir_all(dir);
}
