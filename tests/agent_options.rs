//! Tests for the options of `agent:<type>` actions, in
//! `src/agent_loop_openai_compat/agent_options.rs`.

use atama::actor::{Actor, AgentType};
use std::time::Duration;

use atama::agent_loop_openai_compat::agent_options::{
    AgentConfig, ApprovalOptions, AutonomousOptions, DEFAULT_AUTONOMOUS_MAX_STEPS,
    DEFAULT_AUTONOMY, DEFAULT_EXPERTISE, DEFAULT_MAX_ITERATIONS, DEFAULT_MAX_STEPS,
    DEFAULT_MAX_TIME, DEFAULT_MAX_VIOLATIONS, DEFAULT_SUMMARIZER_PROMPT, MaxOutput,
    SummarizerOptions, ToolGuard, format_duration, parse_duration,
};
use atama::profile::ModelProfile;
use atama::tools::{Autonomy, OnAsk};

fn params(params: &[&str]) -> Vec<String> {
    params.iter().map(|param| param.to_string()).collect()
}

fn no_env(_: &str) -> Option<String> {
    None
}

/// The model profile `m`, for a server that needs no API key.
fn profile() -> ModelProfile {
    ModelProfile {
        name: "m".into(),
        model: "model-1".into(),
        base_url: "http://x.test/v1".into(),
        api_key_env: None,
        token_budget: None,
        thinking: None,
        effort: None,
        context_window: None,
    }
}

#[test]
fn reads_options_and_task_from_params_and_the_model_from_the_profile() {
    let config = AgentConfig::from_params(
        AgentType::Coder,
        &params(&["model=m", "task=find the news", "max_steps=3"]),
        Some(&profile()),
        &no_env,
    )
    .unwrap();
    assert_eq!(config.profile, "m");
    assert_eq!(config.model, "model-1");
    assert_eq!(config.base_url, "http://x.test/v1");
    assert_eq!(config.max_steps, 3);
    assert_eq!(config.task, "find the news");
    assert_eq!(config.api_key, None);

    let config = AgentConfig::from_params(
        AgentType::Coder,
        &params(&["model=m"]),
        Some(&profile()),
        &no_env,
    )
    .unwrap();
    assert_eq!(config.max_steps, DEFAULT_MAX_STEPS);
    assert_eq!(config.task, "");
}

#[test]
fn the_token_budget_of_the_action_replaces_the_budget_of_the_profile() {
    let budget = |words: &[&str], profile_budget: Option<u64>| {
        let profile = ModelProfile {
            token_budget: profile_budget,
            ..profile()
        };
        AgentConfig::from_params(AgentType::Coder, &params(words), Some(&profile), &no_env)
            .unwrap()
            .token_budget
    };
    assert_eq!(budget(&["model=m"], None), None);
    assert_eq!(budget(&["model=m"], Some(9000)), Some(9000));
    assert_eq!(budget(&["model=m", "token_budget=500"], None), Some(500));
    assert_eq!(
        budget(&["model=m", "token_budget=100_000"], None),
        Some(100_000)
    );
    assert_eq!(
        budget(&["model=m", "token_budget=1_000_000"], None),
        Some(1_000_000)
    );
    assert_eq!(
        budget(&["model=m", "token_budget=500"], Some(9000)),
        Some(500)
    );
}

#[test]
fn reads_thinking_as_true_or_false_and_leaves_it_unset_by_default() {
    let thinking = |words: &[&str]| {
        AgentConfig::from_params(
            AgentType::Summarizer,
            &params(words),
            Some(&profile()),
            &no_env,
        )
        .map(|config| config.thinking)
    };
    assert_eq!(thinking(&["model=m"]), Ok(None));
    assert_eq!(thinking(&["model=m", "thinking=false"]), Ok(Some(false)));
    assert_eq!(thinking(&["model=m", "thinking=true"]), Ok(Some(true)));
    assert_eq!(
        thinking(&["model=m", "thinking=no"]),
        Err("`thinking=no` is not `true` or `false`".to_string())
    );
}

#[test]
fn reads_output_schema_for_every_agent_type() {
    for agent in [AgentType::Coder, AgentType::Summarizer] {
        let output_schema = |words: &[&str]| {
            AgentConfig::from_params(agent, &params(words), Some(&profile()), &no_env)
                .map(|config| config.output_schema)
        };
        assert_eq!(output_schema(&["model=m"]), Ok(None));
        assert_eq!(
            output_schema(&["model=m", "output_schema=article"]),
            Ok(Some("article".to_string()))
        );
        assert_eq!(
            output_schema(&["model=m", "output_schema=a/b.json"]),
            Ok(Some("a/b.json".to_string()))
        );
        assert_eq!(
            output_schema(&["model=m", "output_schema=a", "output_schema=b"]),
            Err("option `output_schema` is set twice".to_string())
        );
    }
}

#[test]
fn reads_the_api_key_from_the_variable_that_the_profile_names() {
    let profile = ModelProfile {
        api_key_env: Some("MY_KEY".into()),
        ..profile()
    };
    let env = |name: &str| (name == "MY_KEY").then(|| "secret".to_string());
    let config = AgentConfig::from_params(
        AgentType::Coder,
        &params(&["model=m"]),
        Some(&profile),
        &env,
    )
    .unwrap();
    assert_eq!(config.api_key.as_deref(), Some("secret"));

    let message = "model profile `m` needs the API key in `MY_KEY`, but `MY_KEY` is not set";
    for env in [no_env, |_: &str| Some(String::new())] {
        assert_eq!(
            AgentConfig::from_params(
                AgentType::Coder,
                &params(&["model=m"]),
                Some(&profile),
                &env
            )
            .err(),
            Some(message.to_string())
        );
    }
}

#[test]
fn rejects_invalid_configuration() {
    let cases = [
        (
            vec!["task=t"],
            "`agent:coder` needs `model=<profile>`, the name of a model profile in the \
             ```config block at the start of the job",
        ),
        (
            vec!["model=other"],
            "model profile `other` is not defined in the job",
        ),
        (
            vec!["model=m", "find", "it"],
            "unexpected `find`, put the task in `task=\"...\"`",
        ),
        (
            vec!["model=m", "base_url=http://x.test"],
            "unknown option `base_url`, expected `model=`, `max_steps=`, `token_budget=`, `max_context=`, `context_threshold=`, `on_context_full=`, `max_compactions=`, `task=`, `thinking=`, `output_schema=`, \
             `expertise=`, `max_output=`, `max_iterations=`, `max_time=`, `success_check=`, \
             `guardrails=`, `success=`, `toolGuard=`, `max_violations=`, `protect=`, `sandbox=`, `budget=`, `judge_model=`, `autonomy=`, `on_ask=`",
        ),
        (vec!["model=m", "task="], "option `task` has no value"),
        (vec!["model="], "option `model` has no value"),
        (vec!["model=m", "model=m"], "option `model` is set twice"),
        (
            vec!["model=m", "max_steps=0"],
            "`max_steps=0` is not a positive number",
        ),
        (
            vec!["model=m", "max_steps=x"],
            "`max_steps=x` is not a positive number",
        ),
        (
            vec!["model=m", "token_budget=0"],
            "`token_budget=0` is not a positive number",
        ),
        (
            vec!["model=m", "token_budget=-5"],
            "`token_budget=-5` is not a positive number",
        ),
        (
            vec!["model=m", "token_budget=_100"],
            "`token_budget=_100` is not a positive number",
        ),
        (
            vec!["model=m", "token_budget=100_"],
            "`token_budget=100_` is not a positive number",
        ),
        (
            vec!["model=m", "token_budget=1__000"],
            "`token_budget=1__000` is not a positive number",
        ),
        (
            vec!["model=m", "token_budget=_"],
            "`token_budget=_` is not a positive number",
        ),
        (
            vec!["model=m", "token_budget=0_000"],
            "`token_budget=0_000` is not a positive number",
        ),
    ];
    for (input, message) in cases {
        let err =
            AgentConfig::from_params(AgentType::Coder, &params(&input), Some(&profile()), &no_env)
                .err()
                .expect("configuration should be invalid");
        assert_eq!(err, message, "{input:?}");
    }
    // An action parsed on its own has no profile.
    assert_eq!(
        AgentConfig::from_params(AgentType::Coder, &params(&["model=m"]), None, &no_env).err(),
        Some("model profile `m` is not defined in the job".to_string())
    );
}

#[test]
fn reads_quoted_option_values_with_spaces() {
    // The parser removes the quotes, so test the whole path.
    let actor: Actor = r#"agent:coder model="m" task="List \"the\"  changes""#
        .parse()
        .unwrap();
    let Actor::AgentTool {
        agent,
        params: words,
        ..
    } = actor
    else {
        panic!("expected an agent action");
    };
    let config = AgentConfig::from_params(agent, &words, Some(&profile()), &no_env).unwrap();
    // Spaces inside the quotes do not change.
    assert_eq!(config.task, r#"List "the"  changes"#);
}

#[test]
fn summary_shows_whether_the_api_key_is_set_but_not_the_key() {
    let mut config = AgentConfig {
        profile: "p".into(),
        base_url: "http://x.test/v1".into(),
        model: "m".into(),
        api_key: Some("secret-key".into()),
        max_steps: 3,
        token_budget: None,
        max_context: None,
        context: Default::default(),
        summarizer: None,
        task: "task".into(),
        thinking: None,
        output_schema: None,
        autonomous: None,
        approval: ApprovalOptions::default(),
    };
    assert_eq!(
        config.summary(),
        "profile: p\nmodel: m\nbase_url: http://x.test/v1\nmax_steps: 3\napi key: set"
    );
    config.token_budget = Some(800);
    assert!(
        config
            .summary()
            .ends_with("\napi key: set\ntoken_budget: 800")
    );
    config.token_budget = None;
    config.thinking = Some(false);
    assert!(
        config
            .summary()
            .ends_with("\napi key: set\nthinking: false")
    );
    config.output_schema = Some("article".into());
    assert!(
        config
            .summary()
            .ends_with("\napi key: set\nthinking: false\noutput_schema: article")
    );
    config.output_schema = None;
    config.thinking = None;
    config.api_key = None;
    assert!(config.summary().ends_with("\napi key: not set"));

    config.summarizer = Some(SummarizerOptions {
        expertise: "law".into(),
        max_output: None,
    });
    assert!(
        config
            .summary()
            .ends_with("\napi key: not set\nexpertise: law\nmax_output: not set"),
        "{}",
        config.summary()
    );
    config.summarizer = Some(SummarizerOptions {
        expertise: "law".into(),
        max_output: Some(MaxOutput::Percent(60)),
    });
    assert!(config.summary().ends_with("\nmax_output: 60%"));
}

#[test]
fn reads_expertise_and_max_output_for_summarizer() {
    let actor: Actor =
        r#"agent:summarizer model=m expertise="molecular biology" max_output="3 sentences""#
            .parse()
            .unwrap();
    let Actor::AgentTool {
        agent,
        params: words,
        ..
    } = actor
    else {
        panic!("expected an agent action");
    };
    assert_eq!(agent, AgentType::Summarizer);
    let config = AgentConfig::from_params(agent, &words, Some(&profile()), &no_env).unwrap();
    assert_eq!(
        config.summarizer,
        Some(SummarizerOptions {
            expertise: "molecular biology".into(),
            max_output: Some(MaxOutput::Sentences(3)),
        })
    );

    let config = AgentConfig::from_params(
        AgentType::Summarizer,
        &params(&["model=m"]),
        Some(&profile()),
        &no_env,
    )
    .unwrap();
    assert_eq!(
        config.summarizer,
        Some(SummarizerOptions {
            expertise: DEFAULT_EXPERTISE.into(),
            max_output: None,
        })
    );

    let config = AgentConfig::from_params(
        AgentType::Coder,
        &params(&["model=m"]),
        Some(&profile()),
        &no_env,
    )
    .unwrap();
    assert_eq!(config.summarizer, None);
}

#[test]
fn reads_and_writes_max_output_sizes() {
    let cases = [
        ("60%", MaxOutput::Percent(60), "60%"),
        ("100%", MaxOutput::Percent(100), "100%"),
        ("3 sentences", MaxOutput::Sentences(3), "3 sentences"),
        ("1 sentence", MaxOutput::Sentences(1), "1 sentence"),
        ("100 words", MaxOutput::Words(100), "100 words"),
        ("1 word", MaxOutput::Words(1), "1 word"),
        ("2 paragraphs", MaxOutput::Paragraphs(2), "2 paragraphs"),
        ("1 paragraph", MaxOutput::Paragraphs(1), "1 paragraph"),
    ];
    for (text, size, written) in cases {
        assert_eq!(text.parse::<MaxOutput>(), Ok(size), "{text}");
        assert_eq!(size.to_string(), written);
    }
}

#[test]
fn rejects_invalid_summarizer_options() {
    let size_error = |value: &str| {
        format!(
            "`max_output={value}` is not a size, expected a percent from 1 to 100 as in \
             `60%`, or a number of sentences, words or paragraphs as in `3 sentences`"
        )
    };
    let mut cases: Vec<(AgentType, Vec<String>, String)> =
        ["0%", "101%", "x%", "3", "0 words", "x words", "3 pages"]
            .into_iter()
            .map(|value| {
                (
                    AgentType::Summarizer,
                    vec![format!("max_output={value}")],
                    size_error(value),
                )
            })
            .collect();
    cases.extend([
        (
            AgentType::Summarizer,
            vec!["expertise=a".into(), "expertise=b".into()],
            "option `expertise` is set twice".into(),
        ),
        (
            AgentType::Summarizer,
            vec!["topic=rust".into()],
            "unknown option `topic`, expected `model=`, `max_steps=`, `token_budget=`, `max_context=`, `context_threshold=`, `on_context_full=`, `max_compactions=`, `task=`, `thinking=`, `output_schema=`, \
             `expertise=`, `max_output=`, `max_iterations=`, `max_time=`, `success_check=`, \
             `guardrails=`, `success=`, `toolGuard=`, `max_violations=`, `protect=`, `sandbox=`, `budget=`, `judge_model=`, `autonomy=`, `on_ask=`"
                .into(),
        ),
        (
            AgentType::Coder,
            vec!["expertise=law".into()],
            "option `expertise` works only with `agent:summarizer`".into(),
        ),
        (
            AgentType::Coder,
            vec!["max_output=60%".into()],
            "option `max_output` works only with `agent:summarizer`".into(),
        ),
    ]);
    for (agent, mut words, message) in cases {
        words.insert(0, "model=m".into());
        let err = AgentConfig::from_params(agent, &words, Some(&profile()), &no_env)
            .err()
            .expect("configuration should be invalid");
        assert_eq!(err, message, "{agent} {words:?}");
    }
}

#[test]
fn summarizer_task_has_the_expertise_and_the_length_limit() {
    let options = |max_output| SummarizerOptions {
        expertise: "law".into(),
        max_output,
    };
    let input = "one two three four five six seven eight nine ten";
    let cases = [
        (
            None,
            "",
            format!(
                "{DEFAULT_SUMMARIZER_PROMPT}\n\nExpertise: law\nLength of the summary: \
                 as short as it can be without losing key information"
            ),
        ),
        (
            Some(MaxOutput::Sentences(3)),
            "List the risks.",
            "List the risks.\n\nExpertise: law\nLength of the summary: at most 3 sentences"
                .to_string(),
        ),
        (
            Some(MaxOutput::Percent(60)),
            "",
            format!(
                "{DEFAULT_SUMMARIZER_PROMPT}\n\nExpertise: law\nLength of the summary: \
                 at most 60% of the input, about 6 words of 10"
            ),
        ),
        // The number of words is rounded up.
        (
            Some(MaxOutput::Percent(15)),
            "",
            format!(
                "{DEFAULT_SUMMARIZER_PROMPT}\n\nExpertise: law\nLength of the summary: \
                 at most 15% of the input, about 2 words of 10"
            ),
        ),
    ];
    for (max_output, prompt, task) in cases {
        assert_eq!(options(max_output).task(prompt, input), Ok(task));
    }
    assert_eq!(
        options(None).task("", " \n"),
        Err("`agent:summarizer` needs an input to summarize".to_string())
    );
}

// autonomous

fn autonomous(words: &[&str]) -> Result<AgentConfig, String> {
    AgentConfig::from_params(
        AgentType::Autonomous,
        &params(words),
        Some(&profile()),
        &no_env,
    )
}

#[test]
fn autonomous_reads_its_options_with_defaults() {
    let config = autonomous(&["model=m", "success_check=cargo test"]).unwrap();
    assert_eq!(config.max_steps, DEFAULT_AUTONOMOUS_MAX_STEPS);
    assert_eq!(
        config.autonomous,
        Some(AutonomousOptions {
            max_iterations: DEFAULT_MAX_ITERATIONS,
            max_time: DEFAULT_MAX_TIME,
            success_check: Some("cargo test".into()),
            success: None,
            guardrails: None,
            guard: ToolGuard::Prompt,
            max_violations: DEFAULT_MAX_VIOLATIONS,
            protect: Vec::new(),
            sandbox: false,
            budget_name: None,
            judge_model: None,
        })
    );
    assert!(config.summarizer.is_none());

    let config = autonomous(&[
        "model=m",
        "success_check=true",
        "max_iterations=2",
        "max_time=90s",
        "max_steps=7",
        "guardrails=Do not push.",
        "success=All tests pass.",
        "toolGuard=judge",
        "max_violations=2",
        "protect=src/**,Cargo.toml",
        "sandbox=workdir",
    ])
    .unwrap();
    assert_eq!(config.max_steps, 7);
    assert_eq!(
        config.autonomous,
        Some(AutonomousOptions {
            max_iterations: 2,
            max_time: Duration::from_secs(90),
            success_check: Some("true".into()),
            success: Some("All tests pass.".into()),
            guardrails: Some("Do not push.".into()),
            guard: ToolGuard::Judge,
            max_violations: 2,
            protect: vec!["src/**".into(), "Cargo.toml".into()],
            sandbox: true,
            budget_name: None,
            judge_model: None,
        })
    );
    assert_eq!(
        config.summary(),
        "profile: m\nmodel: model-1\nbase_url: http://x.test/v1\nmax_steps: 7\napi key: not set\n\
         max_iterations: 2\nmax_time: 90s\nsuccess_check: true\nsuccess: All tests pass.\n\
         guardrails: Do not push.\ntoolGuard: judge\nmax_violations: 2\n\
         protect: src/**, Cargo.toml\nsandbox: workdir\njudge_model: not set"
    );
    let config = autonomous(&["model=m", "success=done", "toolGuard=prompt"]).unwrap();
    assert!(
        config.summary().ends_with(
            "\nmax_time: 30m\nsuccess_check: not set\nsuccess: done\nguardrails: not set\n\
             toolGuard: prompt\nmax_violations: 3\nprotect: not set\nsandbox: not set\n\
             judge_model: not set"
        ),
        "{}",
        config.summary()
    );
}

#[test]
fn autonomous_rejects_invalid_options() {
    let cases = [
        (
            vec!["model=m"],
            "`agent:autonomous` needs `success=<criteria>`, success criteria that a model \
             judges, or `success_check=<command>`, a bash command that exits with status 0 \
             when the task is done",
        ),
        (
            vec!["model=m", "success=x", "toolGuard=strict"],
            "`toolGuard=strict` is not `prompt` or `judge`",
        ),
        (
            vec!["model=m", "success=x", "toolGuard=judge"],
            "`toolGuard=judge` needs `guardrails=<text>`",
        ),
        (
            vec!["model=m", "success=x", "max_violations=0"],
            "`max_violations=0` is not a positive number",
        ),
        (
            vec!["model=m", "success_check=true", "max_iterations=0"],
            "`max_iterations=0` is not a positive number",
        ),
        (
            vec!["model=m", "success_check=true", "max_time=10"],
            "`max_time=10` is not a duration, expected a positive number and a unit as in \
             `90s`, `20m` or `1h`",
        ),
        (
            vec!["model=m", "success_check=true", "expertise=law"],
            "option `expertise` works only with `agent:summarizer`",
        ),
        (
            vec!["model=m", "success_check=true", "protect=src/a**"],
            "the `protect` pattern `src/a**` has a `**` that is not a whole part of the path, \
             as in `src/**/a.rs`",
        ),
    ];
    for (words, expected) in cases {
        assert_eq!(
            autonomous(&words).err().as_deref(),
            Some(expected),
            "{words:?}"
        );
    }
}

#[test]
fn other_agents_reject_the_options_of_autonomous() {
    for agent in [AgentType::Coder, AgentType::Summarizer] {
        for option in [
            "max_iterations=2",
            "max_time=1m",
            "success_check=true",
            "success=x",
            "guardrails=x",
            "toolGuard=judge",
            "max_violations=1",
            "protect=src",
            "sandbox=workdir",
        ] {
            let key = option.split_once('=').unwrap().0;
            let err = AgentConfig::from_params(
                agent,
                &params(&["model=m", option]),
                Some(&profile()),
                &no_env,
            )
            .err();
            let expected = if agent == AgentType::Coder && key == "guardrails" {
                // A `coder` agent takes `guardrails=` for `on_ask=judge`.
                "option `guardrails` of `agent:coder` needs `on_ask=judge`, with \
                 `autonomy=ask_if_risky` or `autonomy=always_ask`"
                    .to_string()
            } else {
                format!("option `{key}` works only with `agent:autonomous`")
            };
            assert_eq!(err, Some(expected), "{agent} {option}");
        }
    }
}

#[test]
fn parses_and_formats_durations() {
    let cases = [("90s", 90), ("20m", 1200), ("1h", 3600), ("2h", 7200)];
    for (text, seconds) in cases {
        assert_eq!(
            parse_duration(text),
            Ok(Duration::from_secs(seconds)),
            "{text}"
        );
    }
    for text in ["", "s", "0m", "-1m", "1.5h", "10", "10d", "1é"] {
        assert!(parse_duration(text).is_err(), "{text}");
    }
    let cases = [
        (90, "90s"),
        (1200, "20m"),
        (3600, "1h"),
        (3660, "61m"),
        (0, "0s"),
    ];
    for (seconds, text) in cases {
        assert_eq!(format_duration(Duration::from_secs(seconds)), text);
    }
}

#[test]
fn every_agent_reads_max_context() {
    for agent in [
        AgentType::Coder,
        AgentType::Summarizer,
        AgentType::Autonomous,
    ] {
        let read = |words: &[&str]| {
            let mut words = words.to_vec();
            if agent == AgentType::Autonomous {
                words.push("success=x");
            }
            AgentConfig::from_params(agent, &params(&words), Some(&profile()), &no_env)
        };
        assert_eq!(read(&["model=m"]).unwrap().max_context, None);
        let config = read(&["model=m", "max_context=8000"]).unwrap();
        assert_eq!(config.max_context, Some(8000));
        assert!(config.summary().contains("\nmax_context: 8000"), "{agent}");
        assert_eq!(
            read(&["model=m", "max_context=0"]).err(),
            Some("`max_context=0` is not a positive number".to_string())
        );
    }
}

#[test]
fn autonomous_reads_judge_model() {
    let config = autonomous(&["model=m", "success=x", "judge_model=small"]).unwrap();
    let options = config.autonomous.as_ref().unwrap();
    assert_eq!(options.judge_model.as_deref(), Some("small"));
    assert!(
        config.summary().ends_with("\njudge_model: small"),
        "{}",
        config.summary()
    );
    let config = autonomous(&[
        "model=m",
        "success_check=true",
        "guardrails=g",
        "toolGuard=judge",
        "judge_model=small",
    ])
    .unwrap();
    assert!(config.autonomous.unwrap().judge_model.is_some());
}

#[test]
fn takes_thinking_from_the_profile_unless_the_action_sets_it() {
    let profile = ModelProfile {
        thinking: Some(false),
        ..profile()
    };
    let thinking = |words: &[&str]| {
        AgentConfig::from_params(AgentType::Coder, &params(words), Some(&profile), &no_env)
            .unwrap()
            .thinking
    };
    assert_eq!(thinking(&["model=m"]), Some(false));
    assert_eq!(thinking(&["model=m", "thinking=true"]), Some(true));
}

// `autonomy=` and `on_ask=`

fn config(agent: AgentType, options: &[&str]) -> Result<AgentConfig, String> {
    let mut all = vec!["model=m"];
    all.extend_from_slice(options);
    AgentConfig::from_params(agent, &params(&all), Some(&profile()), &no_env)
}

#[test]
fn without_autonomy_each_call_runs() {
    for agent in [
        AgentType::Coder,
        AgentType::Autonomous,
        AgentType::Summarizer,
    ] {
        let options: &[&str] = if agent == AgentType::Autonomous {
            &["success_check=true"]
        } else {
            &[]
        };
        let approval = config(agent, options).unwrap().approval;
        assert_eq!(approval, ApprovalOptions::default(), "{agent}");
        assert_eq!(approval.autonomy, Autonomy::NoAsk);
        assert_eq!(approval.autonomy, DEFAULT_AUTONOMY);
        assert_eq!(approval.on_ask, OnAsk::Prompt);
        assert!(!approval.uses_judge());
    }
}

#[test]
fn coder_and_autonomous_read_autonomy_and_on_ask() {
    let approval = config(AgentType::Coder, &["autonomy=ask_if_risky", "on_ask=deny"])
        .unwrap()
        .approval;
    assert_eq!(approval.autonomy, Autonomy::AskIfRisky);
    assert_eq!(approval.on_ask, OnAsk::Deny);
    let approval = config(
        AgentType::Autonomous,
        &["success_check=true", "autonomy=always_ask"],
    )
    .unwrap()
    .approval;
    assert_eq!(approval.autonomy, Autonomy::AlwaysAsk);
    assert_eq!(approval.on_ask, OnAsk::Prompt);
}

#[test]
fn a_coder_takes_guardrails_and_judge_model_for_on_ask_judge() {
    let config = config(
        AgentType::Coder,
        &[
            "autonomy=ask_if_risky",
            "on_ask=judge",
            "guardrails=Do not push.",
            "judge_model=small",
        ],
    )
    .unwrap();
    assert!(config.approval.uses_judge());
    assert_eq!(config.approval.guardrails.as_deref(), Some("Do not push."));
    assert_eq!(config.approval.judge_model.as_deref(), Some("small"));
    assert!(config.autonomous.is_none());
    assert!(
        config.summary().ends_with(
            "\nautonomy: ask_if_risky\non_ask: judge\nguardrails: Do not push.\njudge_model: small"
        ),
        "{}",
        config.summary()
    );
}

#[test]
fn an_autonomous_agent_shares_its_guardrails_and_judge_with_on_ask_judge() {
    let config = config(
        AgentType::Autonomous,
        &[
            "success_check=true",
            "autonomy=always_ask",
            "on_ask=judge",
            "guardrails=Do not push.",
            "judge_model=small",
        ],
    )
    .unwrap();
    assert_eq!(config.approval.guardrails.as_deref(), Some("Do not push."));
    assert_eq!(config.approval.judge_model.as_deref(), Some("small"));
    let options = config.autonomous.as_ref().unwrap();
    assert_eq!(options.judge_model.as_deref(), Some("small"));
    assert_eq!(options.guard, ToolGuard::Prompt);
    // The autonomous options show the guardrails once.
    assert_eq!(config.summary().matches("guardrails:").count(), 1);
}

#[test]
fn rejects_invalid_autonomy_and_on_ask() {
    let cases: [(AgentType, &[&str], &str); 10] = [
        (
            AgentType::Coder,
            &["autonomy=sometimes"],
            "`autonomy=sometimes` is not `no_ask`, `ask_if_risky` or `always_ask`",
        ),
        (
            AgentType::Coder,
            &["autonomy=always_ask", "on_ask=maybe"],
            "`on_ask=maybe` is not `prompt`, `deny` or `judge`",
        ),
        (
            AgentType::Summarizer,
            &["autonomy=always_ask"],
            "option `autonomy` works only with `agent:coder` and `agent:autonomous`, because \
             `agent:summarizer` has no tools",
        ),
        (
            AgentType::Summarizer,
            &["on_ask=deny"],
            "option `on_ask` works only with `agent:coder` and `agent:autonomous`, because \
             `agent:summarizer` has no tools",
        ),
        (
            AgentType::Coder,
            &["on_ask=deny"],
            "`on_ask=` does nothing with `autonomy=no_ask`, the default of `agent:coder`, \
             because no call waits for approval. Set `autonomy=ask_if_risky` or \
             `autonomy=always_ask`",
        ),
        (
            AgentType::Coder,
            &["autonomy=always_ask", "on_ask=deny"],
            "`autonomy=always_ask` and `on_ask=deny` cannot be together, because Atama then \
             denies each tool call",
        ),
        (
            AgentType::Coder,
            &["autonomy=always_ask", "on_ask=judge"],
            "`on_ask=judge` needs `guardrails=<text>`",
        ),
        (
            AgentType::Autonomous,
            &["success_check=true", "autonomy=always_ask", "on_ask=judge"],
            "`on_ask=judge` needs `guardrails=<text>`",
        ),
        (
            AgentType::Coder,
            &["autonomy=always_ask", "guardrails=x"],
            "option `guardrails` of `agent:coder` needs `on_ask=judge`, with \
             `autonomy=ask_if_risky` or `autonomy=always_ask`",
        ),
        (
            AgentType::Autonomous,
            &[
                "success_check=true",
                "guardrails=x",
                "toolGuard=judge",
                "autonomy=ask_if_risky",
            ],
            "`toolGuard=judge` and `autonomy=ask_if_risky` cannot be together, because both \
             examine each tool call. Use `toolGuard=judge` alone, or `autonomy=` with \
             `on_ask=judge`",
        ),
    ];
    for (agent, options, message) in cases {
        assert_eq!(
            config(agent, options).err().as_deref(),
            Some(message),
            "{agent} {options:?}"
        );
    }
}

#[test]
fn judge_model_of_an_autonomous_agent_works_with_on_ask_judge_alone() {
    let config = config(
        AgentType::Autonomous,
        &[
            "success_check=true",
            "autonomy=ask_if_risky",
            "on_ask=judge",
            "guardrails=x",
            "judge_model=small",
        ],
    );
    assert!(config.is_ok(), "{:?}", config.err());
}

fn with_window(window: u64) -> ModelProfile {
    ModelProfile {
        context_window: Some(window),
        ..profile()
    }
}

#[test]
fn reads_the_context_policy() {
    use atama::agent_loop_openai_compat::context::OnContextFull;

    let config = AgentConfig::from_params(
        AgentType::Coder,
        &params(&[
            "model=m",
            "context_threshold=75%",
            "on_context_full=handoff",
            "max_compactions=2",
            "max_context=30000",
        ]),
        Some(&with_window(32_000)),
        &no_env,
    )
    .unwrap();
    assert_eq!(config.context.window, Some(32_000));
    assert_eq!(config.context.threshold, 75);
    assert_eq!(config.context.on_full, OnContextFull::Handoff);
    assert_eq!(config.context.max_compactions, 2);
    assert_eq!(config.context.limit(), Some(24_000));
    let summary = config.summary();
    assert!(
        summary.contains(
            "context_window: 32000\ncontext_threshold: 75%\ncontext limit: 24000\n\
             on_context_full: handoff\nmax_compactions: 2"
        ),
        "{summary}"
    );

    let config = AgentConfig::from_params(
        AgentType::Summarizer,
        &params(&["model=m"]),
        Some(&profile()),
        &no_env,
    )
    .unwrap();
    assert_eq!(config.context.limit(), None);
    assert!(!config.summary().contains("context_window"));
}

#[test]
fn the_context_options_need_a_limit() {
    let error = |options: &[&str], profile: ModelProfile| {
        let mut all = vec!["model=m"];
        all.extend_from_slice(options);
        AgentConfig::from_params(
            AgentType::Autonomous,
            &params(&all),
            Some(&profile),
            &no_env,
        )
        .err()
        .unwrap()
    };
    let with = |extra: &'static str| ["success_check=true", extra];
    assert_eq!(
        error(&with("context_threshold=80%"), profile()),
        "`context_threshold=` needs `context_window=<n>` in model profile `m`"
    );
    assert_eq!(
        error(&with("on_context_full=stop"), profile()),
        "`on_context_full=` needs a context limit: `max_context=<n>`, or \
         `context_window=<n>` in model profile `m`"
    );
    assert_eq!(
        error(&with("max_compactions=2"), profile()),
        "`max_compactions=` needs a context limit: `max_context=<n>`, or \
         `context_window=<n>` in model profile `m`"
    );
    assert_eq!(
        error(&with("context_threshold=0"), with_window(100)),
        "`context_threshold=0` is not a percent from 1 to 100, as in `80%`"
    );
    assert_eq!(
        error(&with("on_context_full=drop"), with_window(100)),
        "`on_context_full=drop` is not `compact`, `handoff` or `stop`"
    );
    assert_eq!(
        error(&with("max_compactions=0"), with_window(100)),
        "`max_compactions=0` is not a positive number"
    );
}
