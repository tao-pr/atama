//! Tests for `sandbox=workdir`: the paths of the file tools, the commands of
//! `bash` and of the success checks, and what the model sees.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use atama::agent_loop_openai_compat::Tool;
use atama::protect::Protect;
use atama::sandbox::Sandbox;
use atama::tools::{ListFiles, ReadFile, WriteFile};

/// A directory with the working directory `work` and the file
/// `outside/secret.txt`. Returns the real path of the directory.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atama-sandbox-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("work/sub")).unwrap();
    fs::create_dir_all(dir.join("outside")).unwrap();
    fs::write(dir.join("outside/secret.txt"), "secret").unwrap();
    fs::write(dir.join("work/a.txt"), "hello").unwrap();
    dir.canonicalize().unwrap()
}

fn sandbox(dir: &Path) -> Arc<Sandbox> {
    Arc::new(Sandbox::new(&dir.join("work")).unwrap())
}

fn path(dir: &Path, rest: &str) -> String {
    format!("{}/{rest}", dir.display())
}

fn outside(path: &str) -> String {
    format!("`{path}` is outside the working directory. Use a path inside it")
}

#[cfg(unix)]
#[test]
fn the_file_tools_stay_in_the_working_directory() {
    let dir = temp_dir("files");
    let work = dir.join("work");
    let link = |target: &str, name: &str| {
        std::os::unix::fs::symlink(dir.join(target), work.join(name)).unwrap()
    };
    link("outside", "dir-link");
    link("outside/secret.txt", "file-link");
    // A write through this link makes a file outside.
    link("outside/new.txt", "dangling");
    std::os::unix::fs::symlink("../outside/new2.txt", work.join("relative")).unwrap();
    link("work/a.txt", "good-link");
    let (mut read, mut write, mut list) = (
        ReadFile::default(),
        WriteFile::default(),
        ListFiles::default(),
    );
    let tools: [&mut dyn Tool; 3] = [&mut read, &mut write, &mut list];
    for tool in tools {
        tool.set_sandbox(Some(sandbox(&dir)));
    }

    for bad in [
        path(&dir, "outside/secret.txt"),
        path(&dir, "work/../outside/secret.txt"),
        path(&dir, "work/file-link"),
        path(&dir, "work/dir-link/secret.txt"),
        path(&dir, "work/dir-link/new.txt"),
        path(&dir, "work/dangling"),
        path(&dir, "work/relative"),
        path(&dir, "work-2/a.txt"),
        "/etc/hosts".to_string(),
        // The tests run in the directory of the crate.
        "Cargo.toml".to_string(),
    ] {
        let err = read.call(&json!({"path": bad})).unwrap_err();
        assert_eq!(err, outside(&bad));
        let err = write
            .call(&json!({"path": bad, "content": "x"}))
            .unwrap_err();
        assert_eq!(err, outside(&bad));
    }
    for bad in [
        path(&dir, "outside"),
        path(&dir, "work/dir-link"),
        "/".into(),
    ] {
        let err = list.call(&json!({"dir": bad})).unwrap_err();
        assert_eq!(err, outside(&bad));
    }
    assert!(!dir.join("outside/new.txt").exists());
    assert!(!dir.join("outside/new2.txt").exists());
    assert!(!dir.join("work-2").exists());

    for good in ["work/a.txt", "work/sub/../a.txt", "work/good-link"] {
        let text = read.call(&json!({"path": path(&dir, good)})).unwrap();
        assert_eq!(text, "hello", "{good}");
    }
    let new = path(&dir, "work/new/b.txt");
    write.call(&json!({"path": new, "content": "x"})).unwrap();
    assert_eq!(fs::read_to_string(&new).unwrap(), "x");
    let files = list.call(&json!({"dir": path(&dir, "work/new")})).unwrap();
    assert_eq!(files.trim(), new);
}

#[cfg(unix)]
#[test]
fn a_link_with_no_end_is_an_error() {
    let dir = temp_dir("loop");
    std::os::unix::fs::symlink("b", dir.join("work/a")).unwrap();
    std::os::unix::fs::symlink("a", dir.join("work/b")).unwrap();
    let path = path(&dir, "work/a");
    assert_eq!(
        sandbox(&dir).check_write(&path),
        Err(format!(
            "cannot resolve `{path}`, because it has too many symbolic links"
        ))
    );
}

#[test]
fn write_file_does_not_write_the_state_of_atama() {
    let dir = temp_dir("state");
    fs::create_dir_all(dir.join("work/.atama/runs")).unwrap();
    fs::write(dir.join("work/.atama/runs/state.json"), "{}").unwrap();
    let mut write = WriteFile::default();
    write.set_sandbox(Some(sandbox(&dir)));
    write.set_protect(Some(Arc::new(
        Protect::new(&["brief.md".to_string()], &dir.join("work")).unwrap(),
    )));
    let state = path(&dir, "work/.atama/runs/state.json");
    assert_eq!(
        write.call(&json!({"path": state, "content": "x"})),
        Err(format!(
            "`{state}` is in `.atama/`, the state of Atama, so the agent cannot write it"
        ))
    );
    assert_eq!(sandbox(&dir).check_read(&state), Ok(()));
    // `protect=` works together with the sandbox.
    let brief = path(&dir, "work/brief.md");
    let err = write
        .call(&json!({"path": brief, "content": "x"}))
        .unwrap_err();
    assert!(err.contains("is protected by `protect=brief.md`"), "{err}");
}

#[test]
fn needs_a_working_directory_that_is_not_the_root() {
    assert_eq!(
        Sandbox::new(Path::new("/")).unwrap_err(),
        "`sandbox=workdir` cannot use `/` as the working directory"
    );
    let err = Sandbox::new(Path::new("/atama-missing")).unwrap_err();
    assert!(
        err.starts_with("cannot read the working directory: "),
        "{err}"
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_command_needs_macos() {
    let dir = temp_dir("system");
    let expected = "`sandbox=workdir` needs `sandbox-exec` for the `bash` tool and for a success \
                    check, which only macOS has";
    assert_eq!(Sandbox::check_system(), Err(expected.to_string()));
    assert_eq!(sandbox(&dir).run("true", None, None).unwrap_err(), expected);
}

#[cfg(target_os = "macos")]
mod commands {
    use super::*;

    use std::collections::VecDeque;
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    use atama::actor::AgentType;
    use atama::agent_loop_openai_compat::checks::CommandCheck;
    use atama::agent_loop_openai_compat::{ChatClient, Message, Reply, ToolCall};
    use atama::long_loop::{LongLoop, RoundResult, file_fingerprint, fingerprint};
    use atama::sandbox::{CHECK_HINT, COMMAND_HINT};
    use atama::tools::Bash;
    use atama::{AgentToolLoop, loop_block};

    /// The `bash` tool in the sandbox of `dir/work`.
    fn bash(dir: &Path, protect: &[&str]) -> Bash {
        let mut tool = Bash::default();
        tool.set_sandbox(Some(sandbox(dir)));
        if !protect.is_empty() {
            let patterns: Vec<String> = protect.iter().map(|p| p.to_string()).collect();
            let protect = Protect::new(&patterns, &dir.join("work")).unwrap();
            tool.set_protect(Some(Arc::new(protect)));
        }
        tool
    }

    #[test]
    fn bash_uses_only_the_working_directory() {
        let dir = temp_dir("bash");
        fs::create_dir_all(dir.join("work/.atama")).unwrap();
        fs::write(dir.join("work/.atama/state.json"), "{}").unwrap();
        fs::write(dir.join("work/brief.md"), "brief").unwrap();
        let mut tool = bash(&dir, &["brief.md"]);
        let mut run = |command: &str| tool.call(&json!({"command": command}));
        for bad in [
            "cat ../outside/secret.txt",
            "ls ../outside",
            "echo x > ../outside/new.txt",
            "rm ../outside/secret.txt",
            "ln ../outside/secret.txt hard && cat hard",
            "ln -s ../outside/secret.txt soft; cat soft",
            "ls ~/../..",
            "echo x > .atama/state.json",
            "rm -rf .atama",
            "mv .atama moved",
            "echo x > brief.md",
            "sudo -n true",
            "osascript -e 'do shell script \"true\"'",
        ] {
            let err = run(bad).expect_err(bad);
            assert!(err.ends_with(&format!("\n{COMMAND_HINT}")), "{bad}: {err}");
        }
        assert_eq!(
            fs::read_to_string(dir.join("outside/secret.txt")).unwrap(),
            "secret"
        );
        assert!(!dir.join("outside/new.txt").exists());
        assert_eq!(
            fs::read_to_string(dir.join("work/.atama/state.json")).unwrap(),
            "{}"
        );
        assert_eq!(run("cat a.txt brief.md").unwrap(), "hellobrief");
        run("mkdir d && echo y > d/new.txt && mktemp > /dev/null").unwrap();
        assert!(dir.join("work/d/new.txt").exists());
        assert!(tool.description().contains("runs in a sandbox"));
        assert!(!Bash::default().description().contains("sandbox"));
    }

    #[test]
    fn bash_sees_no_variables_of_atama() {
        let dir = temp_dir("env");
        // Cargo sets this variable for each test.
        assert!(std::env::var("CARGO_PKG_NAME").is_ok());
        let env = bash(&dir, &[]).call(&json!({"command": "env"})).unwrap();
        let mut names: Vec<&str> = env
            .lines()
            .filter_map(|line| line.split_once('=').map(|(name, _)| name))
            // Bash sets these itself.
            .filter(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(name))
            .filter(|name| !name.starts_with("__CF"))
            .collect();
        names.sort();
        assert_eq!(names, ["HOME", "LANG", "PATH", "TMPDIR"], "{env}");
        let home = path(&dir, "work/.sandbox");
        assert!(env.contains(&format!("HOME={home}\n")), "{env}");
        assert!(env.contains(&format!("TMPDIR={home}/tmp\n")), "{env}");
    }

    #[test]
    fn bash_has_no_network_also_to_this_machine() {
        let dir = temp_dir("network");
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
        assert!(bash(&dir, &[]).call(&json!({"command": connect})).is_err());
        assert!(server.accept().is_err());
        // The same command works without the sandbox.
        Bash::default().call(&json!({"command": connect})).unwrap();
    }

    #[test]
    fn a_link_in_place_of_the_home_directory_is_an_error() {
        let dir = temp_dir("home");
        std::os::unix::fs::symlink(dir.join("outside"), dir.join("work/.sandbox")).unwrap();
        let err = bash(&dir, &[])
            .call(&json!({"command": "true"}))
            .unwrap_err();
        assert_eq!(err, outside(&path(&dir, "work/.sandbox/tmp")));
        assert!(!dir.join("outside/tmp").exists());
    }

    #[test]
    fn a_command_stops_at_the_deadline() {
        let dir = temp_dir("deadline");
        let mut tool = bash(&dir, &[]);
        tool.set_deadline_time(Some(Instant::now() + Duration::from_millis(300)));
        let err = tool.call(&json!({"command": "sleep 10"})).unwrap_err();
        assert!(err.contains("the time limit of the run is used"), "{err}");
        assert!(!err.contains("sandbox"), "{err}");
    }

    #[test]
    fn the_success_check_runs_in_the_sandbox() {
        let dir = temp_dir("check");
        let check = |command: &str| {
            CommandCheck::new(command.to_string())
                .with_sandbox(Some(sandbox(&dir)))
                .run()
        };
        assert_eq!(check("test -s ./a.txt"), Ok(()));
        let err = check("cat ../outside/secret.txt").unwrap_err();
        assert!(err.contains("Operation not permitted"), "{err}");
        assert!(err.ends_with(&format!("\n{CHECK_HINT}")), "{err}");
    }

    #[test]
    fn the_success_check_of_a_loop_block_runs_in_the_sandbox() {
        let dir = temp_dir("loop-check");
        let run = |sandboxed: bool| {
            let secret = path(&dir, "outside/secret.txt");
            let check = format!("success_check: cat {secret}");
            let block = loop_block::parse_block("l", &["max_rounds: 1", "max_time: 1m", &check]);
            let mut long_loop = LongLoop::new(block.unwrap(), "task").lock_path(None);
            if sandboxed {
                long_loop = long_loop.sandbox(sandbox(&dir));
            }
            long_loop.run("", None, &mut |_, _, _| {
                RoundResult::from_result(Ok("done".to_string()))
            })
        };
        assert_eq!(run(false), Ok("done".to_string()));
        let err = run(true).unwrap_err();
        assert!(err.contains("Operation not permitted"), "{err}");
    }

    #[test]
    fn a_loop_in_the_sandbox_does_not_run_git() {
        let dir = temp_dir("git");
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.join("work"))
                .args(args)
                .status();
            assert!(status.unwrap().success());
        };
        git(&["init", "-q"]);
        let marker = path(&dir, "outside/ran");
        git(&[
            "config",
            "core.fsmonitor",
            &format!("touch {marker}; false"),
        ]);
        let work = dir.join("work");
        let before = file_fingerprint(&work);
        assert!(!Path::new(&marker).exists());
        fs::create_dir_all(work.join(".sandbox/tmp")).unwrap();
        fs::write(work.join(".sandbox/tmp/x"), "x").unwrap();
        assert_eq!(file_fingerprint(&work), before);
        fs::write(work.join("b.txt"), "x").unwrap();
        assert_ne!(file_fingerprint(&work), before);
        // With git, the program of the configuration runs.
        fingerprint(&work);
        assert!(Path::new(&marker).exists());
    }

    /// A model that sends the replies in order, and keeps what it gets.
    struct Model {
        replies: VecDeque<Reply>,
        /// The messages and the names of the tools of each request.
        requests: Vec<(Vec<Message>, Vec<String>)>,
    }

    impl ChatClient for Model {
        fn chat(&mut self, messages: &[Message], tools: &[Box<dyn Tool>]) -> Result<Reply, String> {
            let names = tools.iter().map(|tool| tool.name().to_string()).collect();
            self.requests.push((messages.to_vec(), names));
            Ok(self.replies.pop_front().expect("a reply for each request"))
        }
    }

    #[test]
    fn the_model_learns_why_a_command_failed_and_can_use_bash_again() {
        let dir = temp_dir("model");
        let call = |id: &str, command: &str| Reply {
            tool_calls: vec![ToolCall {
                id: id.to_string(),
                name: "bash".to_string(),
                arguments: json!({"command": command}).to_string(),
            }],
            ..Reply::default()
        };
        let mut model = Model {
            replies: VecDeque::from([
                call("c1", "cat ../outside/secret.txt"),
                call("c2", "cat a.txt"),
                Reply {
                    content: Some("done".to_string()),
                    ..Reply::default()
                },
            ]),
            requests: Vec::new(),
        };
        let output = AgentToolLoop::new(AgentType::Autonomous)
            .sandbox(Some(Sandbox::new(&dir.join("work")).unwrap()))
            .run_with(&mut model, "task", "");
        assert_eq!(output, Ok("done".to_string()));

        let Message::System(system) = &model.requests[0].0[0] else {
            panic!("the first message is the system prompt");
        };
        assert!(
            system.contains("Sandbox. Your tools can use only files"),
            "{system}"
        );
        let result = |request: usize| match model.requests[request].0.last() {
            Some(Message::Tool { content, .. }) => content.clone(),
            other => panic!("{other:?}"),
        };
        assert!(result(1).contains("Operation not permitted"));
        assert!(result(1).ends_with(COMMAND_HINT));
        assert_eq!(model.requests[1].1[0], "bash");
        assert_eq!(result(2), "hello");
    }
}
