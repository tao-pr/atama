//! Tests for the end of a model request at the time limit of its run, with
//! a server that does not answer in time.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use atama::AgentToolLoop;
use atama::actor::AgentType;
use atama::agent_loop_openai_compat::openai::OpenAiClient;
use atama::agent_loop_openai_compat::{ChatClient, Message};
use atama::long_loop::RoundLimits;
use atama::progress::ActionProgress;

/// What the server does with one request.
enum Answer {
    /// A final reply with this text.
    Text(&'static str),
    /// Only the headers and the start of the body.
    Half,
    /// Nothing.
    Silence,
}

/// Reads one request, and returns its body.
fn read_request(stream: &TcpStream) -> String {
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
    String::from_utf8(body).unwrap()
}

/// Starts a server with one answer for each request. After a request that
/// gets no full answer, the receiver gets the time when the client closed
/// the connection.
fn serve(answers: Vec<Answer>) -> (String, Receiver<Instant>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (closed, receiver) = channel();
    thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&stream);
            let text = match answer {
                Answer::Text(text) => {
                    let body = json!({"choices": [{"message": {"content": text}}]}).to_string();
                    let length = body.len();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n\
                         {body}"
                    )
                }
                Answer::Half => {
                    "HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{\"choices\"".to_string()
                }
                Answer::Silence => String::new(),
            };
            stream.write_all(text.as_bytes()).unwrap();
            if !matches!(answer, Answer::Text(_)) {
                stream
                    .set_read_timeout(Some(Duration::from_secs(20)))
                    .unwrap();
                // 0 bytes or a reset is the end of the connection.
                if !matches!(stream.read(&mut [0; 1]), Err(err) if err.kind() == std::io::ErrorKind::WouldBlock)
                {
                    let _ = closed.send(Instant::now());
                }
            }
        }
    });
    (url, receiver)
}

fn agent(action: &ActionProgress) -> AgentToolLoop<'static> {
    AgentToolLoop::new(AgentType::Autonomous)
        .max_time(Some(Duration::from_secs(1)))
        .progress(action.clone())
}

fn near_one_second(start: Instant) {
    let time = start.elapsed();
    assert!(time >= Duration::from_secs(1), "{time:?}");
    assert!(time < Duration::from_secs(5), "{time:?}");
}

#[test]
fn a_request_without_an_answer_ends_the_run_with_time_up() {
    for answer in [Answer::Silence, Answer::Half] {
        let (url, closed) = serve(vec![answer]);
        let action = ActionProgress::disabled();
        let start = Instant::now();
        let output = agent(&action).run_with(&mut OpenAiClient::new(&url, "m", None), "task", "");
        assert_eq!(output, Ok(String::new()));
        assert!(action.is_time_up());
        near_one_second(start);
        // The server sees the closed connection, so it can stop the model.
        closed.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}

#[test]
fn time_up_keeps_the_last_reply() {
    let (url, _closed) = serve(vec![Answer::Text("draft"), Answer::Silence]);
    let action = ActionProgress::disabled();
    let output = agent(&action)
        .max_iterations(3)
        .success_check(Some("false".into()))
        .run_with(&mut OpenAiClient::new(&url, "m", None), "task", "");
    assert_eq!(output, Ok("draft".to_string()));
    assert!(action.is_time_up());
}

#[test]
fn a_judge_without_an_answer_ends_the_run_with_time_up() {
    let (url, _closed) = serve(vec![Answer::Text("done")]);
    let (judge_url, closed) = serve(vec![Answer::Silence]);
    let action = ActionProgress::disabled();
    let start = Instant::now();
    // The last iteration too is the end of the time, not a failed check.
    let output = agent(&action)
        .max_iterations(1)
        .success(Some("It is good.".into()))
        .judge_client(OpenAiClient::new(&judge_url, "j", None))
        .run_with(&mut OpenAiClient::new(&url, "m", None), "task", "");
    assert_eq!(output, Ok("done".to_string()));
    assert!(action.is_time_up());
    near_one_second(start);
    closed.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn in_a_long_loop_the_round_fails_and_the_error_names_the_model() {
    let (url, _closed) = serve(vec![Answer::Silence]);
    let action = ActionProgress::disabled();
    let error = agent(&action)
        .round_limits(RoundLimits {
            in_loop: true,
            ..RoundLimits::default()
        })
        .run_with(&mut OpenAiClient::new(&url, "m", None), "task", "")
        .unwrap_err();
    assert_eq!(
        error,
        format!(
            "`agent:autonomous` did not finish in its time limit of 1s: the model at \
             `{url}/chat/completions` did not answer in the time that was left for the run"
        )
    );
    assert!(!action.is_time_up());
}

#[test]
fn another_error_before_the_deadline_still_fails_the_run() {
    // The port is closed again.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    let action = ActionProgress::disabled();
    let error = agent(&action)
        .run_with(&mut OpenAiClient::new(&url, "m", None), "task", "")
        .unwrap_err();
    assert!(error.starts_with("request to `"), "{error}");
    assert!(!action.is_time_up());
}

#[test]
fn a_client_sends_no_request_after_its_deadline() {
    let mut client = OpenAiClient::new("http://127.0.0.1:9", "m", None);
    client.set_deadline_time(Some(Instant::now()));
    let error = client.chat(&[Message::User("hi".into())], &[]).unwrap_err();
    assert!(
        error.contains("did not answer in the time that was left"),
        "{error}"
    );
}
