//! Tests of the OpenAI compatible agent loop as one round of a long loop
//! (`AgentToolLoop::round_limits` and `AgentToolLoop::round_result`), and of
//! `Actor::act_round` and `actor::run_looped`. No test calls a real model:
//! they use a scripted `ChatClient` or a local mock server.

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use atama::AgentToolLoop;
use atama::actor::{Actor, AgentType, run_looped};
use atama::agent_loop_openai_compat::context::OnContextFull;
use atama::agent_loop_openai_compat::{ChatClient, Message, Reply, Tool, ToolCall};
use atama::long_loop::{RoundLimits, RoundOutcome, RoundResult};
use atama::loop_block::{HandoffMode, LoopBlock};
use atama::profile::ModelProfile;
use atama::progress::ActionProgress;

fn text(content: &str) -> Reply {
    Reply {
        content: Some(content.into()),
        tokens: Some(10),
        ..Default::default()
    }
}

fn call(name: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            id: "c1".into(),
            name: name.into(),
            arguments: "{}".into(),
        }],
        tokens: Some(10),
        ..Default::default()
    }
}

/// A client that gives scripted replies, and keeps the requests.
struct Scripted {
    replies: VecDeque<Reply>,
    requests: Vec<Vec<Message>>,
}

impl Scripted {
    fn new(replies: Vec<Reply>) -> Self {
        Scripted {
            replies: replies.into(),
            requests: Vec::new(),
        }
    }
}

impl ChatClient for Scripted {
    fn chat(&mut self, messages: &[Message], _: &[Box<dyn Tool>]) -> Result<Reply, String> {
        self.requests.push(messages.to_vec());
        Ok(self.replies.pop_front().expect("the script has a reply"))
    }
}

/// A tool `edit` that returns a long text.
struct Edit;

impl Tool for Edit {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        "edits"
    }

    fn parameters(&self) -> Value {
        json!({"type": "object"})
    }

    fn call(&mut self, _: &Value) -> Result<String, String> {
        Ok("x".repeat(400))
    }
}

fn in_loop(handoff: HandoffMode) -> RoundLimits {
    RoundLimits {
        in_loop: true,
        handoff,
        ..RoundLimits::default()
    }
}

#[test]
fn in_a_loop_the_last_compaction_ends_the_round_with_a_handoff() {
    let mut client = Scripted::new(vec![call("edit"), text("what I did")]);
    let mut agent = AgentToolLoop::new(AgentType::Coder)
        .max_context(Some(50))
        .max_compactions(0)
        .with_tools(vec![Box::new(Edit)])
        .round_limits(in_loop(HandoffMode::Reply));
    let result = agent.run_with(&mut client, "fix it", "");
    let round = agent.round_result(result);
    let RoundOutcome::Handoff { summary, error } = round.outcome else {
        panic!("not a handoff: {round:?}");
    };
    assert_eq!(summary, "what I did");
    assert!(error.contains("ended with a handoff"), "{error}");
    assert_eq!(round.tokens, 20);

    // Outside a loop, the run stops.
    let mut client = Scripted::new(vec![call("edit")]);
    let mut agent = AgentToolLoop::new(AgentType::Coder)
        .max_context(Some(50))
        .max_compactions(0)
        .with_tools(vec![Box::new(Edit)]);
    let result = agent.run_with(&mut client, "fix it", "");
    assert!(matches!(
        agent.round_result(result).outcome,
        RoundOutcome::Failed(_)
    ));
}

#[test]
fn a_round_that_stops_at_a_limit_asks_for_a_summary() {
    let mut client = Scripted::new(vec![call("edit"), text("I edited one file.")]);
    let mut agent = AgentToolLoop::new(AgentType::Coder)
        .max_steps(1)
        .with_tools(vec![Box::new(Edit)])
        .round_limits(in_loop(HandoffMode::Summary));
    let result = agent.run_with(&mut client, "fix it", "");
    let round = agent.round_result(result);
    let RoundOutcome::Handoff { summary, error } = round.outcome else {
        panic!("not a handoff: {round:?}");
    };
    assert_eq!(summary, "I edited one file.");
    assert!(error.contains("1 steps"), "{error}");
    assert_eq!(round.tokens, 20);
    assert_eq!(agent.used_tokens(), 20);
    // The summary request has the work of the round.
    let request = client.requests.last().unwrap();
    let Message::User(question) = &request[1] else {
        panic!("{request:?}");
    };
    assert!(question.contains("call edit"), "{question}");
}

#[test]
fn no_summary_with_handoff_reply_or_without_work() {
    let mut client = Scripted::new(vec![call("edit")]);
    let mut agent = AgentToolLoop::new(AgentType::Coder)
        .max_steps(1)
        .with_tools(vec![Box::new(Edit)])
        .round_limits(in_loop(HandoffMode::Reply));
    let result = agent.run_with(&mut client, "fix it", "");
    assert!(matches!(
        agent.round_result(result).outcome,
        RoundOutcome::Failed(_)
    ));
    assert_eq!(client.requests.len(), 1);

    // Over the token budget, a summary would use more.
    let mut client = Scripted::new(vec![call("edit")]);
    let mut agent = AgentToolLoop::new(AgentType::Coder)
        .token_budget(Some(5))
        .with_tools(vec![Box::new(Edit)])
        .round_limits(in_loop(HandoffMode::Summary));
    let result = agent.run_with(&mut client, "fix it", "");
    assert!(matches!(
        agent.round_result(result).outcome,
        RoundOutcome::Failed(_)
    ));
    assert_eq!(client.requests.len(), 1);
}

#[test]
fn a_done_round_has_its_output_and_tokens() {
    let mut client = Scripted::new(vec![text("fixed")]);
    let mut agent =
        AgentToolLoop::new(AgentType::Coder).round_limits(in_loop(HandoffMode::Summary));
    let result = agent.run_with(&mut client, "fix it", "");
    let round = agent.round_result(result);
    assert_eq!(round.outcome, RoundOutcome::Done("fixed".into()));
    assert_eq!(round.tokens, 10);
    assert_eq!(round.cost_cents, None);
}

#[test]
fn an_invalid_configuration_is_fatal() {
    let mut agent =
        AgentToolLoop::new(AgentType::Coder).round_limits(in_loop(HandoffMode::Summary));
    let result =
        agent.run_loop_with_env(&["model=local".into(), "foo=1".into()], None, "", &|_| None);
    assert!(matches!(
        agent.round_result(result).outcome,
        RoundOutcome::Fatal(_)
    ));
}

#[test]
fn a_round_of_another_actor_has_its_output_or_its_error() {
    let progress = ActionProgress::disabled();
    let round = Actor::MockPlaceholder.act_round("in", None, &progress, RoundLimits::default());
    assert_eq!(round, RoundResult::from_result(Ok("in".into())));
    let round = Actor::MockFail.act_round("in", None, &progress, RoundLimits::default());
    assert_eq!(round.outcome, RoundOutcome::Failed("mock failure".into()));
    assert_eq!(round.into_result(), Err("mock failure".into()));
    assert_eq!(Actor::MockFail.task(), "");
}

/// Starts a local server that answers one chat request with each reply, in
/// order, and sends the body of each request to the receiver.
fn serve(replies: Vec<Value>) -> (String, Receiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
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
            let _ = sender.send(serde_json::from_slice(&body).unwrap());
            let reply = reply.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
        }
    });
    (url, receiver)
}

fn completion(message: Value) -> Value {
    json!({
        "choices": [{"message": message}],
        "usage": {"total_tokens": 10, "prompt_tokens": 8},
    })
}

fn profile(url: &str) -> ModelProfile {
    ModelProfile {
        name: "local".into(),
        model: "qwen".into(),
        base_url: url.into(),
        api_key_env: Some("TEST_KEY".into()),
        token_budget: None,
        thinking: None,
        effort: None,
        context_window: None,
    }
}

#[test]
fn a_looped_coder_runs_rounds_until_the_check_passes() {
    let dir = std::env::temp_dir().join(format!("atama-agent-round-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("done");
    let (url, requests) = serve(vec![
        completion(json!({"role": "assistant", "content": "I looked at it."})),
        completion(json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [{
                "id": "t1",
                "type": "function",
                "function": {"name": "bash", "arguments": json!({"command": format!("touch {}", marker.display())}).to_string()},
            }],
        })),
        completion(json!({"role": "assistant", "content": "Done."})),
    ]);
    // The rounds read the real environment, so the profile needs no key.
    let inner = Actor::AgentTool {
        agent: AgentType::Coder,
        params: vec!["model=local".into(), "task=Make the marker.".into()],
        profile: Some(ModelProfile {
            api_key_env: None,
            ..profile(&url)
        }),
        output_schema: None,
        budget_block: None,
        judge_profile: None,
    };
    let mut block = LoopBlock::new("night", Duration::from_secs(600));
    block.success_check = Some(format!("test -f {}", marker.display()));
    block.total_token_budget = Some(1000);
    // The lock file is in `.atama/` of the working directory of the tests.
    let mut debug = Vec::new();
    let env = |_: &str| None;
    let output = run_looped(
        &inner,
        &block,
        None,
        "",
        Some(&mut debug),
        &ActionProgress::disabled(),
        &env,
    )
    .unwrap();
    assert_eq!(output, "Done.");

    let first: Value = requests.recv().unwrap();
    assert_eq!(first["messages"][1]["content"], "Make the marker.");
    let second: Value = requests.recv().unwrap();
    let prompt = second["messages"][1]["content"].as_str().unwrap();
    assert!(
        prompt.contains("Progress of the earlier rounds:\nRound 1 of 10"),
        "{prompt}"
    );
    assert!(
        prompt.contains("The final reply of the round:\nI looked at it."),
        "{prompt}"
    );
    let debug = String::from_utf8(debug).unwrap();
    assert!(debug.contains("=== loop `night`: Round 2 of 10"), "{debug}");
    assert!(
        debug.contains("=== loop `night`: the checks passed ==="),
        "{debug}"
    );
    fs::remove_dir_all(dir).unwrap();
    // The tests that take the lock file of the working directory run here,
    // one after the other, because one process can hold it only once.
    a_looped_action_runs_with_act();
    the_judge_of_a_loop_uses_its_profile_and_key();
}

fn a_looped_action_runs_with_act() {
    let mut block = LoopBlock::new("night", Duration::from_secs(600));
    block.success_check = Some("true".into());
    let looped = Actor::Looped {
        inner: Box::new(Actor::MockPlaceholder),
        block: Box::new(block),
        judge_profile: None,
    };
    assert_eq!(looped.act("the input").unwrap(), "the input");
    // The judge reads its key from the environment of the process.
    let mut block = LoopBlock::new("night", Duration::from_secs(600));
    block.success = Some("good".into());
    let judge = ModelProfile {
        api_key_env: Some("ATAMA_TEST_KEY_THAT_IS_NOT_SET".into()),
        ..profile("http://localhost:1")
    };
    let judged = Actor::Looped {
        inner: Box::new(Actor::MockPlaceholder),
        block: Box::new(block),
        judge_profile: Some(Box::new(judge)),
    };
    let error = judged.act("x").unwrap_err();
    assert!(
        error.contains("ATAMA_TEST_KEY_THAT_IS_NOT_SET` is not set"),
        "{error}"
    );
    // A loop is not a round of another loop.
    let round = looped.act_round(
        "x",
        None,
        &ActionProgress::disabled(),
        RoundLimits::default(),
    );
    assert_eq!(round.outcome, RoundOutcome::Done("x".into()));
}

fn the_judge_of_a_loop_uses_its_profile_and_key() {
    let (url, requests) = serve(vec![completion(
        json!({"role": "assistant", "content": r#"{"pass": true, "reason": "ok"}"#}),
    )]);
    let mut block = LoopBlock::new("night", Duration::from_secs(600));
    block.success = Some("The reply is good.".into());
    let judge = profile(&url);
    let env = |name: &str| (name == "TEST_KEY").then(|| "key".to_string());
    let output = run_looped(
        &Actor::MockPlaceholder,
        &block,
        Some(&judge),
        "the reply",
        None,
        &ActionProgress::disabled(),
        &env,
    )
    .unwrap();
    assert_eq!(output, "the reply");
    let request: Value = requests.recv().unwrap();
    assert_eq!(request["model"], "qwen");
    let question = request["messages"][1]["content"].as_str().unwrap();
    assert!(question.contains("The reply is good."), "{question}");
}

#[test]
fn a_looped_action_needs_the_key_of_its_judge() {
    let inner = Actor::MockPlaceholder;
    let mut block = LoopBlock::new("night", Duration::from_secs(600));
    block.success = Some("good".into());
    let judge = profile("http://localhost:1");
    let error = run_looped(
        &inner,
        &block,
        Some(&judge),
        "",
        None,
        &ActionProgress::disabled(),
        &|_| None,
    )
    .unwrap_err();
    assert!(
        error.starts_with("loop `night`: model profile `local` needs the API key"),
        "{error}"
    );
}

#[test]
fn on_context_full_of_the_action_stays_in_a_loop() {
    // The option is set, so the loop does not change it to `handoff`.
    let mut client = Scripted::new(vec![call("edit")]);
    let mut agent = AgentToolLoop::new(AgentType::Coder)
        .max_context(Some(50))
        .on_context_full(OnContextFull::Stop)
        .with_tools(vec![Box::new(Edit)])
        .round_limits(in_loop(HandoffMode::Reply));
    let result = agent.run_with(&mut client, "fix it", "");
    assert!(matches!(
        agent.round_result(result).outcome,
        RoundOutcome::Failed(_)
    ));
}
