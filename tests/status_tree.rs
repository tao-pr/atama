//! Tests of the tree view of `atama status --tree` (`src/status_tree.rs`).

use atama::status_tree::{format_count, format_seconds, ordinal, render, unicode_allowed};
use serde_json::{Value, json};

/// A state with a done task, a running task with an agent, a failed task,
/// a skipped task and a pending task.
fn state() -> Value {
    let mut state = json!({
        "run_id": "20261130-091502-4242",
        "job": "Fix the tests",
        "status": "running",
        "elapsed_s": 4332,
        "restarts": 0,
        "tasks": [
            {
                "id": "Prepare", "status": "succeeded", "attempts": 1, "elapsed_s": 2,
                "actions": [{"index": 0, "action": "bash mkdir -p ./output", "status": "succeeded", "elapsed_s": 0}]
            },
            {
                "id": "Fix", "status": "running", "attempts": 2, "elapsed_s": 4330,
                "actions": [
                    {"index": 0, "action": "bash ./prepare.sh", "status": "succeeded", "elapsed_s": 1},
                    {
                        "index": 1, "action": "agent:coder model=local-qwen", "status": "running", "elapsed_s": 125,
                        "agent": {
                            "agent": "coder", "profile": "local-qwen",
                            "step": 12, "max_steps": 30,
                            "iteration": 2, "max_iterations": 5,
                            "turn": null, "max_turns": null,
                            "tokens": 812345, "token_budget": 5000000,
                            "context_tokens": 28000, "context_limit": 32768,
                            "compactions": 1,
                            "tool_calls": 14, "last_tool": "bash",
                            "last_check": "exit status: 101 / 3 tests failed",
                            "time_limit_s": 1800,
                            "session": null
                        }
                    }
                ]
            },
            {
                "id": "Lint", "status": "failed", "attempts": 1, "elapsed_s": 3,
                "actions": [{"index": 0, "action": "bash cargo clippy", "status": "failed", "elapsed_s": 3, "error": "exit status: 1\nmore"}]
            },
            {"id": "Notify", "status": "skipped", "attempts": 0, "elapsed_s": null, "actions": []},
            {"id": "Report", "status": "pending", "attempts": 0, "elapsed_s": null, "actions": []},
            {"id": "Later", "status": "pending", "attempts": 0, "elapsed_s": null, "actions": []}
        ],
        "next": ["Report"]
    });
    state["tasks"][1]["actions"][1]["agent"]["recent_tools"] = json!([
        "read", "grep", "read", "edit", "bash", "read", "edit", "bash", "edit", "bash"
    ]);
    state
}

#[test]
fn renders_the_job_as_a_unicode_tree() {
    let tree = render(&state(), false, true);
    let expected = "\
Fix the tests  running  1h12m  (run 20261130-091502-4242)
├── ✓ Prepare  2s
├── ▶ Fix  1h12m  attempt 2
│   ├── ✓ bash ./prepare.sh  1s
│   └── ▶ agent:coder (local-qwen)  2m05s / 30m00s
│         step 12/30  iteration 2/5  tools 14
│           ...
│           5th read
│           6th grep
│           7th read
│           8th edit
│           9th bash
│           10th read
│           11th edit
│           12th bash
│           13th edit
│           14th bash
│         tokens 812k/5.0M  context 28k/33k (85%)  compactions 1
│         last check: exit status: 101 / 3 tests failed
├── ✗ Lint  3s
│   └── ✗ bash cargo clippy  3s
│         error: exit status: 1
├── - Notify  skipped
├── ○ Report  next
└── ○ Later
";
    assert_eq!(tree, expected);
}

#[test]
fn renders_ascii_without_unicode() {
    let tree = render(&state(), false, false);
    assert!(tree.contains("|-- + Prepare  2s\n"), "{tree}");
    assert!(
        tree.contains("|   `-- > agent:coder (local-qwen)"),
        "{tree}"
    );
    assert!(tree.contains("`-- o Later\n"), "{tree}");
    assert!(tree.is_ascii(), "{tree}");
}

#[test]
fn colors_follow_the_status() {
    let tree = render(&state(), true, true);
    assert!(tree.contains("\x1b[32m✓ Prepare\x1b[0m"), "{tree}");
    assert!(tree.contains("\x1b[33m▶ Fix\x1b[0m"), "{tree}");
    assert!(tree.contains("\x1b[31m✗ Lint\x1b[0m"), "{tree}");
    assert!(
        tree.contains("\x1b[31merror: exit status: 1\x1b[0m"),
        "{tree}"
    );
    assert!(tree.contains("\x1b[90m○ Report\x1b[0m"), "{tree}");
    // The context is over 80% of the limit, so it is yellow.
    assert!(
        tree.contains("\x1b[33mcontext 28k/33k (85%)\x1b[0m"),
        "{tree}"
    );
    assert!(
        tree.starts_with("\x1b[1mFix the tests\x1b[0m  \x1b[33mrunning\x1b[0m"),
        "{tree}"
    );
}

#[test]
fn a_claude_agent_shows_its_turns_and_session() {
    let mut state = state();
    state["tasks"][1]["actions"][1]["agent"] = json!({
        "agent": "claude-agent", "profile": "claude",
        "turn": 2, "max_turns": 3,
        "tokens": 950, "token_budget": null,
        "context_tokens": null, "context_limit": null,
        "compactions": 0, "tool_calls": 0,
        "session": "sesn_1"
    });
    let tree = render(&state, false, true);
    assert!(
        tree.contains("▶ agent:claude-agent (claude)  2m05s\n"),
        "{tree}"
    );
    assert!(tree.contains("      turn 2/3\n"), "{tree}");
    assert!(tree.contains("      tokens 950\n"), "{tree}");
    assert!(tree.contains("      session sesn_1\n"), "{tree}");
}

#[test]
fn an_agent_without_a_profile_or_limits_still_shows() {
    let mut state = state();
    state["tasks"][1]["actions"][1]["agent"] = json!({
        "agent": "summarizer", "step": 1, "tokens": 0,
        "context_tokens": 120, "context_limit": null, "time_limit_s": 60
    });
    state["tasks"][1]["actions"][1]["elapsed_s"] = Value::Null;
    let tree = render(&state, false, true);
    assert!(tree.contains("▶ agent:summarizer  - / 1m00s\n"), "{tree}");
    assert!(tree.contains("      step 1\n"), "{tree}");
    assert!(tree.contains("tokens 0  context 120\n"), "{tree}");
}

#[test]
fn a_finished_job_shows_its_status_and_restarts() {
    let state = json!({
        "run_id": "r", "job": "Job", "status": "stale", "elapsed_s": 5, "restarts": 2,
        "tasks": [
            {"id": "A", "status": "not_run", "attempts": 0, "elapsed_s": null, "actions": []}
        ],
        "next": []
    });
    let tree = render(&state, false, true);
    assert_eq!(
        tree,
        "Job  stale  5s  (run r)  restarts 2\n└── · A  not run\n"
    );
    assert_eq!(render(&json!({}), false, false), "?  ?  (run ?)\n");
}

#[test]
fn long_actions_are_cut() {
    let mut state = state();
    state["tasks"][2]["actions"][0]["action"] = json!(format!("bash {}", "x".repeat(100)));
    let tree = render(&state, false, true);
    assert!(
        tree.contains(&format!("✗ bash {}...  3s", "x".repeat(75))),
        "{tree}"
    );
}

#[test]
fn unicode_follows_the_locale() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    };
    assert!(unicode_allowed(env(&[("LANG", "en_US.UTF-8")])));
    assert!(unicode_allowed(env(&[("LC_ALL", "C.utf8"), ("LANG", "C")])));
    assert!(!unicode_allowed(env(&[
        ("LC_ALL", "C"),
        ("LANG", "en_US.UTF-8")
    ])));
    assert!(unicode_allowed(env(&[
        ("LC_ALL", ""),
        ("LANG", "en_US.UTF-8")
    ])));
    assert!(!unicode_allowed(env(&[])));
}

#[test]
fn formats_durations_and_counts() {
    assert_eq!(format_seconds(-3), "0s");
    assert_eq!(format_seconds(41), "41s");
    assert_eq!(format_seconds(125), "2m05s");
    assert_eq!(format_seconds(4332), "1h12m");
    assert_eq!(format_count(950), "950");
    assert_eq!(format_count(1_234), "1.2k");
    assert_eq!(format_count(812_345), "812k");
    assert_eq!(format_count(5_000_000), "5.0M");
}

#[test]
fn the_context_shows_the_window_and_turns_yellow_at_the_limit() {
    let mut state = state();
    let agent = &mut state["tasks"][1]["actions"][1]["agent"];
    agent["context_tokens"] = json!(20_000);
    agent["context_limit"] = json!(26_214);
    agent["context_window"] = json!(32_768);
    let tree = render(&state, true, true);
    assert!(
        tree.contains("  context 20k/33k (61%)  compactions 1"),
        "{tree}"
    );

    let agent = &mut state["tasks"][1]["actions"][1]["agent"];
    agent["context_tokens"] = json!(27_000);
    let tree = render(&state, true, true);
    assert!(
        tree.contains("\x1b[33mcontext 27k/33k (82%)\x1b[0m"),
        "{tree}"
    );

    // A window without a limit turns yellow at 80% of the window.
    let agent = &mut state["tasks"][1]["actions"][1]["agent"];
    agent["context_limit"] = Value::Null;
    agent["context_tokens"] = json!(26_000);
    let tree = render(&state, true, true);
    assert!(
        tree.contains("  context 26k/33k (79%)  compactions 1"),
        "{tree}"
    );
    state["tasks"][1]["actions"][1]["agent"]["context_tokens"] = json!(26_500);
    let tree = render(&state, true, true);
    assert!(
        tree.contains("\x1b[33mcontext 27k/33k (81%)\x1b[0m"),
        "{tree}"
    );

    // A window of 0 shows the context alone.
    let agent = &mut state["tasks"][1]["actions"][1]["agent"];
    agent["context_window"] = json!(0);
    let tree = render(&state, false, true);
    assert!(tree.contains("  context 27k  compactions 1"), "{tree}");
}

#[test]
fn a_long_loop_shows_its_round_stalls_time_and_tokens() {
    let mut state = state();
    state["tasks"][1]["actions"][1]["agent"] = json!({
        "agent": "coder", "profile": "local-qwen",
        "round": 7, "max_rounds": 40, "stalls": 2,
        "step": 3, "max_steps": 30,
        "tokens": 900, "token_budget": null,
        "compactions": 0, "tool_calls": 0,
        "time_limit_s": 600, "loop_time_limit_s": 28800,
        "loop_tokens": 812345
    });
    let tree = render(&state, false, true);
    assert!(
        tree.contains("▶ agent:coder (local-qwen)  2m05s / 8h00m\n"),
        "{tree}"
    );
    assert!(
        tree.contains("      round 7/40  step 3/30  stalls 2\n"),
        "{tree}"
    );
    assert!(
        tree.contains("      tokens 900  loop tokens 812k\n"),
        "{tree}"
    );
}

#[test]
fn shows_the_agent_of_a_task_that_used_its_time() {
    let state = json!({
        "run_id": "r", "job": "J", "status": "succeeded", "elapsed_s": 1800,
        "tasks": [{
            "id": "Fix", "status": "time_up", "attempts": 1, "elapsed_s": 1800,
            "actions": [{
                "index": 0, "action": "agent:autonomous", "status": "time_up", "elapsed_s": 1800,
                "agent": {"agent": "autonomous", "profile": "local", "step": 12, "max_steps": 50}
            }]
        }]
    });
    let tree = render(&state, false, true);
    assert!(tree.contains("└── ◷ Fix  30m00s  time up\n"), "{tree}");
    assert!(
        tree.contains("◷ agent:autonomous (local)  30m00s\n"),
        "{tree}"
    );
    assert!(tree.contains("step 12/50"), "{tree}");
    assert!(render(&state, false, false).contains("~ Fix"));
    assert!(render(&state, true, true).contains("\u{1b}[33m◷ Fix"));
}

/// A job with one task, whose only action is an agent with a time limit.
fn one_agent(action: &str, status: &str, attempts: u32) -> Value {
    json!({
        "run_id": "r", "job": "J", "status": "running", "elapsed_s": 700,
        "tasks": [{
            "id": "Fix", "status": status, "attempts": attempts, "elapsed_s": 700,
            "actions": [{
                "index": 0, "action": action, "status": status, "elapsed_s": 600,
                "agent": {
                    "agent": "autonomous", "step": 3, "max_steps": 50, "time_limit_s": 7200,
                    "tool_calls": 3, "last_tool": "bash", "recent_tools": ["read", "edit", "bash"]
                }
            }]
        }]
    })
}

#[test]
fn a_task_with_one_agent_shows_its_time_limit() {
    let tree = render(&one_agent("agent:autonomous", "running", 1), false, true);
    assert_eq!(
        tree,
        "\
J  running  11m40s  (run r)
└── ▶ Fix  11m40s / 2h00m
    └── ▶ agent:autonomous  10m00s / 2h00m
          step 3/50  tools 3
            1st read
            2nd edit
            3rd bash
"
    );
    let tree = render(&one_agent("agent:autonomous", "succeeded", 1), false, true);
    assert!(tree.ends_with("└── ✓ Fix  11m40s / 2h00m\n"), "{tree}");
    // The time of the task has both attempts, but the limit is for one.
    let tree = render(&one_agent("agent:autonomous", "running", 2), false, true);
    assert!(tree.contains("▶ Fix  11m40s  attempt 2\n"), "{tree}");
    assert!(tree.contains("autonomous  10m00s / 2h00m\n"), "{tree}");
}

#[test]
fn a_foreach_shows_its_time_limit_per_item() {
    let state = one_agent("foreach agent:autonomous", "running", 1);
    let tree = render(&state, false, true);
    assert!(tree.contains("▶ Fix  11m40s\n"), "{tree}");
    assert!(tree.contains("▶ agent:autonomous  10m00s\n"), "{tree}");
    assert!(
        tree.contains("step 3/50  time limit 2h00m per item  tools 3\n"),
        "{tree}"
    );
}

#[test]
fn a_state_without_recent_tools_shows_only_the_count() {
    let mut state = one_agent("agent:autonomous", "running", 1);
    let agent = &mut state["tasks"][0]["actions"][0]["agent"];
    agent.as_object_mut().unwrap().remove("recent_tools");
    let tree = render(&state, false, true);
    assert!(tree.ends_with("step 3/50  tools 3\n"), "{tree}");
}

#[test]
fn ordinals_have_their_english_ending() {
    let all: Vec<String> = [1, 2, 3, 4, 10, 11, 12, 13, 21, 22, 23, 101, 111, 112]
        .into_iter()
        .map(ordinal)
        .collect();
    assert_eq!(
        all.join(" "),
        "1st 2nd 3rd 4th 10th 11th 12th 13th 21st 22nd 23rd 101st 111th 112th"
    );
}
