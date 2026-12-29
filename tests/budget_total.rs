//! Runs a whole job with `max_total_calls=` and a mock server: parallel
//! actions, the rounds of a loop, and two tasks share one count.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;

use serde_json::{Value, json};

/// Starts a model that calls `read_file` as long as the request offers it.
/// Returns its URL, and the count of the results of `read_file` that are not
/// an error.
fn greedy_model() -> (String, Arc<AtomicU32>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let reads = Arc::new(AtomicU32::new(0));
    let count = reads.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let count = count.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                let last = body["messages"].as_array().unwrap().last().unwrap();
                if last["role"] == "tool" && last["content"] == "hello" {
                    count.fetch_add(1, Ordering::SeqCst);
                }
                let offered = body["tools"].as_array().is_some_and(|tools| {
                    tools.iter().any(|t| t["function"]["name"] == "read_file")
                });
                let message = if offered {
                    json!({"content": null, "tool_calls": [{
                        "id": "c1",
                        "type": "function",
                        "function": {"name": "read_file", "arguments": "{\"path\": \"a.txt\"}"},
                    }]})
                } else {
                    json!({"content": "done"})
                };
                let reply = json!({"choices": [{"message": message}]}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            });
        }
    });
    (url, reads)
}

#[test]
fn parallel_actions_rounds_and_tasks_share_max_total_calls() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("budget-total");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.txt"), "hello").unwrap();
    // Three parallel actions can use 2 calls each, and the first two rounds
    // of the loop 2 calls each. Only 1 of the 11 calls is left for round 3,
    // and none for the last task. The check of the loop passes in round 3.
    let job = |url: &str| {
        let agent = "agent:autonomous\n    - model=m\n    - budget=b\n    - task=Read.\n    \
                     - success_check=true\n";
        format!(
            "```config\nm: model=m, base_url={url}\n```\n\n\
             ```budget:b\ntools:\n  - read_file max_calls=2 max_total_calls=11\n```\n\n\
             ```loop:l\nmax_rounds: 5\nmax_time: 1m\non_stall: continue\n\
             success_check: echo x >> rounds; test $(wc -l < rounds) -ge 3\n```\n\n\
             # Job\n\n## Together\n\n- actions-parallel:\n  - {agent}  - {agent}  - {agent}\n\
             ## Loop\n\n- actions:\n  - {agent}    - loop=l\n\n\
             ## Last\n\n- actions:\n  - {agent}"
        )
    };
    for _ in 0..2 {
        let _ = fs::remove_file(dir.join("rounds"));
        let (url, reads) = greedy_model();
        fs::write(dir.join("job.md"), job(&url)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_atama"))
            .args(["run", "job.md"])
            .current_dir(&dir)
            .env("ATAMA_STATE_DIR", dir.join("state"))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned()
            + &String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        assert_eq!(fs::read_to_string(dir.join("rounds")).unwrap(), "x\nx\nx\n");
        // A new run of the job starts at 0 again.
        assert_eq!(reads.load(Ordering::SeqCst), 11, "{text}");
    }
}
