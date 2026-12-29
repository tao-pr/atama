//! Tests of the parts of the job parser for long loops: the
//! ```` ```loop:<name> ```` blocks, `loop=` on an agent action, and the rules
//! that stop a job before it starts.

use std::time::Duration;

use atama::actor::Actor;
use atama::printer::format_job;
use atama::{parse_job, parse_job_with_warnings};

const CONFIG: &str = "```config\n\
local: model=qwen, base_url=http://localhost:11434/v1\n\
judge: model=judge-model, base_url=http://localhost:11434/v1\n\
claude: model=claude-opus-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_KEY\n\
```\n";

/// A job with the config block, the loop block `night` with the lines
/// `block`, and one task whose actions are `actions`.
fn job(block: &str, actions: &str) -> String {
    format!("{CONFIG}```loop:night\n{block}```\n# My Job\n## Fix\n- actions:\n{actions}")
}

fn coder(options: &str) -> String {
    format!("  - agent:coder\n    - model=local\n    - loop=night\n    - task=Fix it.\n{options}")
}

fn error(text: &str) -> (usize, String) {
    let err = parse_job(text).unwrap_err();
    (err.line, err.message)
}

#[test]
fn an_action_with_loop_runs_in_rounds() {
    let text = job("max_time: 2h\nsuccess_check: cargo test\n", &coder(""));
    let job = parse_job(&text).unwrap();
    let Actor::Looped {
        inner,
        block,
        judge_profile,
    } = &job.tasks[0].actions[0]
    else {
        panic!("not a loop: {:?}", job.tasks[0].actions[0]);
    };
    assert_eq!(block.name, "night");
    assert_eq!(block.max_time, Duration::from_secs(7200));
    assert_eq!(block.success_check.as_deref(), Some("cargo test"));
    assert_eq!(*judge_profile, None);
    let Actor::AgentTool {
        params, profile, ..
    } = inner.as_ref()
    else {
        panic!("not an agent: {inner:?}");
    };
    // `loop=` is not an option of the agent.
    assert_eq!(params, &["model=local", "task=Fix it."]);
    assert_eq!(profile.as_ref().unwrap().name, "local");
    assert_eq!(inner.task(), "Fix it.");
    assert_eq!(
        job.tasks[0].actions[0].to_string(),
        "agent:coder model=local task=\"Fix it.\" loop=night"
    );
    let printed = format_job(&job, false);
    assert!(printed.contains("loop=night"), "{printed}");
}

#[test]
fn the_judge_uses_judge_model_or_the_profile_of_the_action() {
    let text = job(
        "max_time: 1h\nsuccess: The tests pass.\njudge_model: judge\n",
        &coder(""),
    );
    let Actor::Looped { judge_profile, .. } = &parse_job(&text).unwrap().tasks[0].actions[0] else {
        panic!("not a loop");
    };
    assert_eq!(judge_profile.as_ref().unwrap().name, "judge");

    let text = job("max_time: 1h\nsuccess: The tests pass.\n", &coder(""));
    let Actor::Looped { judge_profile, .. } = &parse_job(&text).unwrap().tasks[0].actions[0] else {
        panic!("not a loop");
    };
    assert_eq!(judge_profile.as_ref().unwrap().name, "local");
}

#[test]
fn the_check_can_come_from_the_action() {
    let actions = "  - agent:autonomous\n    - model=local\n    - loop=night\n    \
                   - task=Fix it.\n    - success_check=cargo test\n";
    let parsed = parse_job(&job("max_time: 1h\n", actions)).unwrap();
    assert!(matches!(parsed.tasks[0].actions[0], Actor::Looped { .. }));

    let actions = "  - agent:claude-agent\n    - model=claude\n    - loop=night\n    \
                   - task=Fix it.\n    - success_check=cargo test\n";
    let parsed = parse_job(&job("max_time: 1h\nmax_cost_usd: 5\n", actions)).unwrap();
    let Actor::Looped { inner, block, .. } = &parsed.tasks[0].actions[0] else {
        panic!("not a loop");
    };
    assert!(matches!(inner.as_ref(), Actor::ClaudeAgent { .. }));
    assert_eq!(block.max_cost_cents, Some(500));
}

#[test]
fn rejects_invalid_loops() {
    let check = "max_time: 1h\nsuccess_check: true\n";
    let claude = "  - agent:claude-agent\n    - model=claude\n    - loop=night\n";
    for (block, actions, part) in [
        (check, coder("    - loop=day\n"), "`loop=` is set twice"),
        (
            check,
            "  - agent:coder\n    - model=local\n    - loop=day\n".to_string(),
            "loop block `day` is not defined in the job",
        ),
        ("max_time: 1h\n", coder(""), "have no check"),
        (
            "max_time: 1h\nsuccess_check: true\nmax_cost_usd: 1\n",
            coder(""),
            "only `agent:claude-agent` has a cost",
        ),
        (
            "max_time: 1h\nsuccess: good\n",
            claude.to_string(),
            "needs `judge_model:` for an `agent:claude-agent` action",
        ),
        (
            "max_time: 1h\nsuccess: good\njudge_model: nobody\n",
            coder(""),
            "nobody",
        ),
        (
            check,
            "  - foreach agent:coder\n    - model=local\n    - loop=night\n".to_string(),
            "`foreach` cannot run an action with `loop=`",
        ),
        (check, coder("    - max_turns=3\n"), "max_turns"),
    ] {
        let (line, message) = error(&job(block, &actions));
        // The line of the action, after the 5 lines of the config, the
        // block and its 2 fences, and 3 lines of the job.
        assert_eq!(line, 5 + block.lines().count() + 2 + 4, "{message}");
        assert!(message.contains(part), "{message}");
    }
}

#[test]
fn rejects_invalid_loop_blocks() {
    let (line, message) = error(&job("max_rounds: 2\n", &coder("")));
    // The closing fence of the block.
    assert_eq!(line, 8);
    assert!(message.contains("needs `max_time:`"), "{message}");

    let text = format!(
        "{CONFIG}```loop:night\nmax_time: 1h\n```\n```loop:night\nmax_time: 1h\n```\n# J\n## T\n- actions:\n  - mock\n"
    );
    assert!(
        error(&text)
            .1
            .contains("loop block `night` is defined twice")
    );

    let text = "# J\n```loop:night\nmax_time: 1h\n```\n## T\n- actions:\n  - mock\n";
    assert!(
        error(text)
            .1
            .contains("must come before the `# <job name>` heading")
    );

    let text = "```loop:bad name\nmax_time: 1h\n```\n# J\n## T\n- actions:\n  - mock\n";
    assert!(error(text).1.contains("is not a loop block name"));

    let text = "```loop:night\nmax_time: 1h\n";
    assert!(
        error(text)
            .1
            .contains("the ```loop:night block has no closing ```")
    );
}

#[test]
fn warns_when_a_tool_call_waits_at_the_terminal_in_a_long_loop() {
    let options = "    - autonomy=ask_if_risky\n";
    let (_, warnings) =
        parse_job_with_warnings(&job("max_time: 2h\nsuccess_check: true\n", &coder(options)))
            .unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0]
            .message
            .contains("waits for an answer at the terminal")
    );

    // A short loop, or a call that does not wait at the terminal, is fine.
    for (block, options) in [
        ("max_time: 1h\nsuccess_check: true\n", options),
        ("max_time: 2h\nsuccess_check: true\n", ""),
    ] {
        let (_, warnings) = parse_job_with_warnings(&job(block, &coder(options))).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

#[test]
fn the_check_can_come_from_the_budget_block() {
    let text = format!(
        "{CONFIG}```budget:fix\nsuccess_check: cargo test\n```\n```loop:night\nmax_time: 1h\n```\n\
         # My Job\n## Fix\n- actions:\n  - agent:autonomous\n    - model=local\n    \
         - budget=fix\n    - loop=night\n    - task=Fix it.\n"
    );
    let job = parse_job(&text).unwrap();
    let Actor::Looped { inner, .. } = &job.tasks[0].actions[0] else {
        panic!("not a loop");
    };
    assert!(matches!(
        inner.as_ref(),
        Actor::AgentTool {
            budget_block: Some(_),
            ..
        }
    ));
}

#[test]
fn the_loops_sample_has_a_normal_loop_and_a_long_loop() {
    let (job, warnings) = parse_job_with_warnings(include_str!(
        "../jobs/sample_autonomous_loop_render_html_graphics.md"
    ))
    .expect("job should parse");
    assert!(warnings.is_empty(), "{warnings:?}");
    let names: Vec<&str> = job.tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(names, ["Prepare", "Normal loop", "Long loop", "Compare"]);

    let Actor::AgentTool { params, .. } = &job.tasks[1].actions[1] else {
        panic!("not an agent: {:?}", job.tasks[1].actions[1]);
    };
    assert!(
        params.contains(&"max_iterations=3".to_string()),
        "{params:?}"
    );
    assert!(params.iter().any(|p| p.contains("normal_spheres.html")));

    let Actor::Looped { inner, block, .. } = &job.tasks[2].actions[1] else {
        panic!("not a loop: {:?}", job.tasks[2].actions[1]);
    };
    assert_eq!(block.name, "until-done");
    assert_eq!(block.max_rounds, 30);
    assert_eq!(block.max_time, Duration::from_secs(3 * 3600));
    assert_eq!(block.on_stall, atama::loop_block::OnStall::Continue);
    assert_eq!(block.total_token_budget, Some(2_000_000));
    assert_eq!(block.pause, Duration::from_secs(5));
    assert!(
        block
            .success_check
            .as_deref()
            .unwrap()
            .ends_with("long_spheres.html")
    );
    let Actor::AgentTool { params, .. } = inner.as_ref() else {
        panic!("not an agent: {inner:?}");
    };
    assert!(
        params.contains(&"max_context=12000".to_string()),
        "{params:?}"
    );

    // Both agents read the same task file, and their tasks differ only in
    // the path of the HTML file.
    for task in [&job.tasks[1], &job.tasks[2]] {
        let Actor::ReadFile { path, .. } = &task.actions[0] else {
            panic!("not read_file: {:?}", task.actions[0]);
        };
        assert_eq!(
            path.as_deref(),
            Some("./jobs/tasks/rotating_spheres_task.md")
        );
    }
    let task = |actor: &Actor| actor.task().replace("normal_", "").replace("long_", "");
    assert_eq!(task(&job.tasks[1].actions[1]), task(inner));
}

#[test]
fn the_judge_sample_has_a_writer_and_a_larger_judge() {
    let (job, warnings) = parse_job_with_warnings(include_str!("../jobs/sample_judge_loop.md"))
        .expect("job should parse");
    assert!(warnings.is_empty(), "{warnings:?}");
    let names: Vec<&str> = job.tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(names, ["Prepare", "Write the guide"]);

    let actions = &job.tasks[1].actions;
    let Actor::ReadFile { path, .. } = &actions[0] else {
        panic!("not read_file: {:?}", actions[0]);
    };
    assert_eq!(path.as_deref(), Some("./jobs/tasks/git_undo_notes.md"));

    let Actor::Looped {
        inner,
        block,
        judge_profile,
    } = &actions[1]
    else {
        panic!("not a loop: {:?}", actions[1]);
    };
    assert_eq!(block.name, "editor");
    assert_eq!(block.max_rounds, 4);
    assert_eq!(block.max_time, Duration::from_secs(600));
    assert_eq!(block.total_token_budget, Some(150_000));
    assert_eq!(block.success_check, None);
    let criteria = block.success.as_deref().expect("the block has criteria");
    assert_eq!(criteria.lines().count(), 5, "{criteria}");
    assert!(criteria.contains("git revert"), "{criteria}");

    // The judge is a different, larger model than the writer.
    let judge = judge_profile.as_deref().expect("the loop has a judge");
    assert_eq!(judge.model, "gpt-6.2-sol");
    let Actor::AgentTool {
        profile, params, ..
    } = inner.as_ref()
    else {
        panic!("not an agent: {inner:?}");
    };
    assert_eq!(
        profile.as_ref().expect("a profile").model,
        "claude-haiku-5-5"
    );
    assert!(
        params.contains(&"max_output=250 words".to_string()),
        "{params:?}"
    );
    assert!(!params.iter().any(|p| p.starts_with("loop=")), "{params:?}");

    assert!(matches!(actions[2], Actor::WriteFile { .. }));
}
