//! Tests for the job config markdown parser.

use serde_json::json;

use atama::Passer;
use atama::actor::{Actor, AgentType, ApiVerb, Auth, ForEachOptions};
use atama::agent_loop_openai_compat::agent_options::AgentConfig;
use atama::download::DownloadOptions;
use atama::profile::ModelProfile;
use atama::schema::OutputSchema;
use atama::tavily::DEFAULT_BASE_URL;
use atama::websearch::{DEFAULT_MAX_RESULTS, WebSearchOptions};
use atama::{Event, Hook, ParseError, SkipIf, Trigger, parse_job};

const EXAMPLE_JOB: &str = include_str!("fixtures/example_job.md");

/// Writes an action as a job file has it. The options of an agent action,
/// as in `agent:coder model=p task="Fix it."`, go in a list under the
/// action, one `- <key>=<value>` bullet for each option. Another action does
/// not change. The action bullet has 2 spaces before it.
fn listed(action: &str) -> String {
    let start = if action.starts_with("foreach agent:") {
        "foreach ".len()
    } else if action.starts_with("agent:") {
        0
    } else {
        return action.to_string();
    };
    let (head, rest) = match action[start..].split_once(' ') {
        Some((name, rest)) => (&action[..start + name.len()], rest),
        None => (action, ""),
    };
    // Split the options at spaces, but not inside quotes.
    let mut options = vec![String::new()];
    let mut quoted = false;
    for c in rest.chars() {
        match c {
            ' ' if !quoted => options.push(String::new()),
            c => {
                quoted ^= c == '"';
                options.last_mut().unwrap().push(c);
            }
        }
    }
    let mut text = head.to_string();
    for option in options.iter().filter(|option| !option.is_empty()) {
        text.push_str(&format!("\n    - {option}"));
    }
    text
}

#[test]
fn parses_example_job() {
    let job = parse_job(EXAMPLE_JOB).expect("example job should parse");

    assert_eq!(job.name, "Build and release");
    assert_eq!(
        job.description,
        "Builds the project, runs the tests and publishes a release."
    );
    let ids: Vec<&str> = job.tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(ids, ["Build", "Test", "Lint", "Release", "Cleanup"]);

    let build = &job.tasks[0];
    assert_eq!(build.description, "Compile the release binary.");
    assert_eq!(build.begin_if, Trigger::PrevTask(Event::Succeed));
    assert_eq!(build.actions, [bash("cargo", &["build", "--release"])]);
    assert_eq!(build.if_fail, Some(Hook::Retry(2)));
    assert_eq!(build.if_succeed, Some(Hook::WriteFile("build.log".into())));

    let lint = &job.tasks[2];
    assert_eq!(
        lint.begin_if,
        Trigger::Task {
            id: "Test".into(),
            on: Event::Begin
        }
    );
    assert_eq!(lint.if_fail, Some(Hook::Die));

    let cleanup = &job.tasks[4];
    assert_eq!(cleanup.begin_if, Trigger::PrevTask(Event::SucceedOrFail));
    assert!(cleanup.actions.is_empty());
}

/// Builds the expected [`Actor::BashScript`] for a command and its parameters.
fn bash(cmd: &str, params: &[&str]) -> Actor {
    Actor::BashScript {
        cmd: cmd.into(),
        params: params.iter().map(|param| param.to_string()).collect(),
    }
}

fn api_call(verb: ApiVerb, url: &str, payload: Option<&str>, input_file: Option<&str>) -> Actor {
    Actor::ApiCall {
        verb,
        url: url.into(),
        input_file: input_file.map(Into::into),
        payload: payload.map(Into::into),
        auth: None,
    }
}

fn download(url: &str, mime: Option<&str>, output_dir: Option<&str>) -> Actor {
    Actor::DownloadFromUrl {
        url: Some(url.into()),
        auth: None,
        mime: mime.map(Into::into),
        output_dir: output_dir.map(Into::into),
        options: DownloadOptions::default(),
    }
}

#[test]
fn parses_actions() {
    let cases = [
        ("bash npm run build", bash("npm", &["run", "build"])),
        ("bash make", bash("make", &[])),
        (
            "  bash \t  ./deploy.sh   staging  ",
            bash("./deploy.sh", &["staging"]),
        ),
        (
            "api_call GET https://x.test",
            api_call(ApiVerb::GET, "https://x.test", None, None),
        ),
        (
            "api_call post https://x.test payload={\"a\":1}",
            api_call(ApiVerb::POST, "https://x.test", Some("{\"a\":1}"), None),
        ),
        (
            "api_call Patch https://x.test input_file=body.json",
            api_call(ApiVerb::PATCH, "https://x.test", None, Some("body.json")),
        ),
        (
            "api_call PUT https://x.test input_file=in.txt payload=text",
            api_call(ApiVerb::PUT, "https://x.test", Some("text"), Some("in.txt")),
        ),
        (
            "download https://x.test/a.zip",
            download("https://x.test/a.zip", None, None),
        ),
        (
            "download https://x.test/a.zip output_dir=out mime=application/zip",
            download("https://x.test/a.zip", Some("application/zip"), Some("out")),
        ),
        ("mock", Actor::MockPlaceholder),
        ("mock build step", Actor::MockPlaceholder),
        ("mock fail", Actor::MockFail),
        ("mock fail with a note", Actor::MockFail),
    ];
    for (input, expected) in cases {
        assert_eq!(input.parse::<Actor>(), Ok(expected), "input: {input:?}");
    }
}

#[test]
fn parses_every_api_verb() {
    let verbs = [
        ("GET", ApiVerb::GET),
        ("POST", ApiVerb::POST),
        ("PUT", ApiVerb::PUT),
        ("DELETE", ApiVerb::DELETE),
        ("PATCH", ApiVerb::PATCH),
        ("HEAD", ApiVerb::HEAD),
    ];
    for (text, verb) in verbs {
        assert_eq!(text.parse::<ApiVerb>(), Ok(verb.clone()));
        assert_eq!(text.to_lowercase().parse::<ApiVerb>(), Ok(verb));
    }
}

#[test]
fn parses_agent_tool_actions() {
    let cases = [
        ("agent:summarizer", AgentType::Summarizer, vec![]),
        (
            "agent:autonomous success_check=\"cargo test\" max_time=20m",
            AgentType::Autonomous,
            vec!["success_check=cargo test", "max_time=20m"],
        ),
        (
            "agent:coder max_steps=3 task=\"fix the  tests\"",
            AgentType::Coder,
            vec!["max_steps=3", "task=fix the  tests"],
        ),
        ("agent:coder   fix.md ", AgentType::Coder, vec!["fix.md"]),
        (
            "agent:summarizer max_output=60%",
            AgentType::Summarizer,
            vec!["max_output=60%"],
        ),
        (
            r#"agent:coder task="say \"hi\" \\ a\b" "" "a b"c"#,
            AgentType::Coder,
            vec![r#"task=say "hi" \ a\b"#, "", "a bc"],
        ),
    ];
    for (statement, agent, params) in cases {
        let actor: Actor = statement.parse().expect(statement);
        assert_eq!(
            actor,
            Actor::AgentTool {
                agent,
                params: params.into_iter().map(Into::into).collect(),
                profile: None,
                output_schema: None,
                budget_block: None,
                judge_profile: None,
            },
            "{statement}"
        );
    }
}

#[test]
fn reads_model_profiles_from_the_config_block() {
    let job = parse_job(
        "```config\n\
         local: model=qwen3.5:0.8b, base_url=http://localhost:11434/v1\n\
         \n\
         cloud: model=gpt-5,base_url=https://api.openai.com/v1 , api_key=OPENAI_API_KEY\n\
         ```\n\
         \n\
         # Job\n\
         ## A\n\
         - actions:\n  \
           - agent:coder\n    - model=local\n    - task=t\n  \
           - agent:summarizer\n    - model=cloud\n",
    )
    .expect("job should parse");
    let profiles: Vec<ModelProfile> = job.tasks[0]
        .actions
        .iter()
        .map(|actor| match actor {
            Actor::AgentTool {
                profile: Some(profile),
                ..
            } => profile.clone(),
            other => panic!("expected an agent with a profile, got {other:?}"),
        })
        .collect();
    assert_eq!(
        profiles,
        [
            ModelProfile {
                name: "local".into(),
                model: "qwen3.5:0.8b".into(),
                base_url: "http://localhost:11434/v1".into(),
                api_key_env: None,
                token_budget: None,
                thinking: None,
                effort: None,
                context_window: None,
            },
            ModelProfile {
                name: "cloud".into(),
                model: "gpt-5".into(),
                base_url: "https://api.openai.com/v1".into(),
                api_key_env: Some("OPENAI_API_KEY".into()),
                token_budget: None,
                thinking: None,
                effort: None,
                context_window: None,
            },
        ]
    );
    // The printed action keeps the profile name.
    assert_eq!(
        job.tasks[0].actions[0].to_string(),
        "agent:coder model=local task=t"
    );
}

#[test]
fn reads_the_token_budget_of_a_profile() {
    let profile: ModelProfile = "p: model=m, base_url=http://x.test, token_budget=5_000"
        .parse()
        .unwrap();
    assert_eq!(profile.token_budget, Some(5000));
    let profile: ModelProfile = "p: model=m, base_url=http://x.test".parse().unwrap();
    assert_eq!(profile.token_budget, None);
}

#[test]
fn reads_the_thinking_of_a_profile() {
    let thinking = |line: &str| line.parse::<ModelProfile>().map(|profile| profile.thinking);
    assert_eq!(thinking("p: model=m, base_url=http://x.test"), Ok(None));
    assert_eq!(
        thinking("p: model=m, base_url=http://x.test, thinking=false"),
        Ok(Some(false))
    );
    assert_eq!(
        thinking("p: model=m, base_url=http://x.test, thinking=true"),
        Ok(Some(true))
    );
    assert_eq!(
        thinking("p: model=m, base_url=http://x.test, thinking=no"),
        Err("`thinking=no` is not `true` or `false` in profile `p`".to_string())
    );
}

#[test]
fn rejects_invalid_model_profiles() {
    let job = |config: &str, action: &str| {
        format!("{config}# Job\n## A\n- actions:\n  - {}\n", listed(action))
    };
    let profile = "```config\np: model=m, base_url=http://x.test\n```\n";
    let cases = [
        (
            job("", "agent:coder model=p"),
            4,
            "unknown model profile `p`: the job has no ```config block with model profiles",
        ),
        (
            job(profile, "agent:coder model=q"),
            7,
            "unknown model profile `q`, expected `p`",
        ),
        (
            job(profile, "agent:coder task=t"),
            7,
            "`agent:coder` needs `model=<profile>`, the name of a model profile in the \
             ```config block at the start of the job",
        ),
        (
            job("```config\np model=m\n```\n", "mock"),
            2,
            "`p model=m` is not a profile, expected `<name>: model=<id>, base_url=<url>`",
        ),
        (
            job("```config\nmy p: model=m\n```\n", "mock"),
            2,
            "`my p` is not a profile name, use one word as in `local-qwen`",
        ),
        (
            job("```config\n: model=m\n```\n", "mock"),
            2,
            "`` is not a profile name, use one word as in `local-qwen`",
        ),
        (
            job("```config\np: model\n```\n", "mock"),
            2,
            "unexpected `model` in profile `p`, expected `key=value`",
        ),
        (
            job("```config\np: key=k\n```\n", "mock"),
            2,
            "unknown setting `key` in profile `p`, expected `model=`, `base_url=`, `api_key=`, \
             `token_budget=`, `thinking=`, `effort=` or `context_window=`",
        ),
        (
            job(
                "```config\np: model=m, base_url=u, token_budget=0\n```\n",
                "mock",
            ),
            2,
            "`token_budget=0` is not a positive number in profile `p`",
        ),
        (
            job("```config\np: model=\n```\n", "mock"),
            2,
            "setting `model` in profile `p` has no value",
        ),
        (
            job("```config\np: model=a, model=b\n```\n", "mock"),
            2,
            "setting `model` in profile `p` is set twice",
        ),
        (
            job("```config\np: base_url=http://x.test\n```\n", "mock"),
            2,
            "profile `p` needs `model=`",
        ),
        (
            job("```config\np: model=m\n```\n", "mock"),
            2,
            "profile `p` needs `base_url=`",
        ),
        (
            job(
                "```config\np: model=m, base_url=u\n\np: model=n, base_url=u\n```\n",
                "mock",
            ),
            4,
            "profile `p` is defined twice",
        ),
        (
            job(&format!("{profile}```config\n```\n"), "mock"),
            4,
            "more than one ```config block",
        ),
        (
            job("```config\np: model=m, base_url=u\n", "mock"),
            1,
            "the ```config block has no closing ```",
        ),
        (
            "# Job\n```config\n```\n## A\n- actions: mock\n".to_string(),
            2,
            "the ```config block must come before the `# <job name>` heading",
        ),
    ];
    for (text, line, message) in cases {
        assert_eq!(
            parse_job(&text),
            Err(ParseError {
                line,
                message: message.to_string()
            }),
            "{text}"
        );
    }
}

#[test]
fn parses_foreach_actions() {
    let actor: Actor = "foreach  bash wc -c".parse().unwrap();
    assert_eq!(
        actor,
        Actor::ForEach(
            Box::new(Actor::BashScript {
                cmd: "wc".into(),
                params: vec!["-c".into()],
            }),
            ForEachOptions::default()
        )
    );
    let actor: Actor = "foreach websearch topic=\"rust  news\"".parse().unwrap();
    assert!(
        matches!(&actor, Actor::ForEach(inner, _) if matches!(**inner, Actor::WebSearch(_))),
        "{actor:?}"
    );

    let cases = [
        (
            "foreach",
            "`foreach` needs an action, as in `foreach bash wc -c`",
        ),
        (
            "foreach   ",
            "`foreach` needs an action, as in `foreach bash wc -c`",
        ),
        (
            "foreach foreach bash ls",
            "`foreach` cannot run another `foreach`",
        ),
        (
            "foreach bash",
            "`bash` needs a command, as in `bash npm ci`",
        ),
    ];
    for (statement, message) in cases {
        assert_eq!(
            statement.parse::<Actor>(),
            Err(message.to_string()),
            "{statement}"
        );
    }
}

#[test]
fn gives_the_agent_of_a_foreach_action_its_profile() {
    let job = parse_job(
        "```config\np: model=m, base_url=http://x.test\n```\n\
         # Job\n## A\n- actions:\n  - foreach agent:summarizer\n    - model=p\n",
    )
    .expect("job should parse");
    let Actor::ForEach(inner, _) = &job.tasks[0].actions[0] else {
        panic!("expected a foreach action");
    };
    assert!(
        matches!(&**inner, Actor::AgentTool { profile: Some(profile), .. } if profile.name == "p"),
        "{inner:?}"
    );

    let err =
        parse_job("# Job\n## A\n- actions:\n  - foreach agent:coder\n    - model=q\n").unwrap_err();
    assert_eq!(err.line, 4);
    assert!(
        err.message.starts_with("unknown model profile `q`"),
        "{err}"
    );
}

#[test]
fn auto_model_research_job_writes_the_models_of_each_provider_to_a_file() {
    let job = parse_job(include_str!("../jobs/auto_model_research.md")).expect("job should parse");
    let names: Vec<&str> = job.tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(
        names,
        [
            "Prepare",
            "Providers",
            "Generate Web Search Queries",
            "Running websearch",
            "Extract Model Data into models-*.json",
            "Search Small GGUF Models for Ollama",
            "List All GGUF Models"
        ]
    );
    for (task, schema) in [(2, "search_query"), (4, "models")] {
        let action = &job.tasks[task].actions[usize::from(task == 4)];
        let Actor::ForEach(inner, _) = action else {
            panic!("expected foreach, got {action:?}");
        };
        let Actor::AgentTool {
            agent,
            profile,
            output_schema,
            ..
        } = inner.as_ref()
        else {
            panic!("expected an agent, got {inner:?}");
        };
        assert_eq!(*agent, AgentType::Summarizer);
        assert_eq!(
            profile.as_ref().map(|p| p.name.as_str()),
            Some("local-spark2")
        );
        assert!(
            output_schema.as_ref().is_some_and(|s| s.name == schema),
            "{output_schema:?}"
        );
    }
    let actions = |task: usize| -> Vec<String> {
        job.tasks[task]
            .actions
            .iter()
            .map(|actor| actor.to_string())
            .collect()
    };
    let search = actions(3);
    assert_eq!(
        search[1],
        "foreach tavily_search max_results=5 include_answer=basic"
    );
    assert_eq!(search[3], "write_file ./output/model_research/search.jsonl");
    let extract = actions(4);
    assert_eq!(
        extract[extract.len() - 2],
        "bash ./jobs/scripts/write_json_by_key.sh ./output/model_research provider models-"
    );
    assert_eq!(
        extract.last().unwrap(),
        "write_file ./output/model_research/model_files.txt"
    );
    // The GGUF task empties gguf.jsonl first, and appends to it last.
    let gguf = actions(5);
    assert_eq!(
        gguf.first().unwrap(),
        "bash truncate -s 0 ./output/model_research/gguf.jsonl"
    );
    assert_eq!(
        gguf[1],
        "list_files dir=./output/model_research pattern=models-*.json"
    );
    assert_eq!(
        gguf[8],
        "foreach tavily_search max_results=5 include_answer=basic"
    );
    assert_eq!(
        gguf.last().unwrap(),
        "bash tee -a ./output/model_research/gguf.jsonl"
    );
    let schemas: Vec<String> = [5, 11]
        .iter()
        .map(|&index| match &job.tasks[5].actions[index] {
            Actor::ForEach(inner, _) => match inner.as_ref() {
                Actor::AgentTool {
                    profile,
                    output_schema,
                    ..
                } => {
                    assert_eq!(
                        profile.as_ref().map(|p| p.name.as_str()),
                        Some("openai-luna")
                    );
                    output_schema.as_ref().unwrap().name.clone()
                }
                other => panic!("expected an agent, got {other:?}"),
            },
            other => panic!("expected foreach, got {other:?}"),
        })
        .collect();
    assert_eq!(schemas, ["search_query", "gguf"]);
    // The last task runs an autonomous agent.
    assert!(
        job.tasks[6].actions.iter().any(|action| matches!(
            action,
            Actor::AgentTool {
                agent: AgentType::Autonomous,
                ..
            }
        )),
        "{:?}",
        job.tasks[6].actions
    );
}

#[test]
fn parses_websearch_actions() {
    let cases = [
        (
            "websearch topic=rust",
            WebSearchOptions {
                topic: "rust".into(),
                max_results: DEFAULT_MAX_RESULTS,
                fetch_content: false,
                max_images: 0,
                base_url: DEFAULT_BASE_URL.into(),
            },
        ),
        (
            "websearch  base_url=http://x.test fetch_content=true max_results=20 topic=\"rust  release\"",
            WebSearchOptions {
                topic: "rust  release".into(),
                max_results: 20,
                fetch_content: true,
                max_images: 0,
                base_url: "http://x.test".into(),
            },
        ),
        (
            "websearch topic=rust fetch_content=false",
            WebSearchOptions {
                topic: "rust".into(),
                max_results: DEFAULT_MAX_RESULTS,
                fetch_content: false,
                max_images: 0,
                base_url: DEFAULT_BASE_URL.into(),
            },
        ),
    ];
    for (statement, options) in cases {
        let actor: Actor = statement.parse().expect(statement);
        assert_eq!(actor, Actor::WebSearch(options), "{statement}");
    }
}

#[test]
fn rejects_invalid_websearch_actions() {
    let cases = [
        (
            "websearch",
            "`websearch` needs a topic, as in `topic=\"latest Rust release\"`",
        ),
        (
            "websearch rust",
            "unexpected `rust`, expected `topic=` or `max_results=` or `fetch_content=` or `base_url=`",
        ),
        (
            "websearch topic=a model=m",
            "unknown option `model`, expected `topic=` or `max_results=` or `fetch_content=` or `base_url=`",
        ),
        ("websearch topic=a topic=b", "duplicate option `topic`"),
        ("websearch topic=", "option `topic` has no value"),
        (
            "websearch topic=a max_results=0",
            "`max_results=0` is not a number from 1 to 20",
        ),
        (
            "websearch topic=a max_results=21",
            "`max_results=21` is not a number from 1 to 20",
        ),
        (
            "websearch topic=a max_results=x",
            "`max_results=x` is not a number from 1 to 20",
        ),
        (
            "websearch topic=a fetch_content=yes",
            "`fetch_content=yes` is not `true` or `false`",
        ),
        (
            "websearch topic=\"rust",
            "a quote in `topic=\"rust` has no closing quote",
        ),
        (
            "agent:websearch topic=rust",
            "`agent:websearch` is now the `websearch` action, because it asks no model",
        ),
    ];
    for (statement, message) in cases {
        assert_eq!(
            statement.parse::<Actor>(),
            Err(message.to_string()),
            "{statement}"
        );
    }
}

#[test]
fn parses_tavily_search_actions() {
    let cases = [
        ("tavily_search", vec![]),
        (
            "tavily_search max_results=3 rust release notes",
            vec!["max_results=3", "rust", "release", "notes"],
        ),
    ];
    for (statement, params) in cases {
        let actor: Actor = statement.parse().expect(statement);
        assert_eq!(
            actor,
            Actor::TavilySearch {
                params: params.into_iter().map(Into::into).collect(),
            },
            "{statement}"
        );
    }
}

#[test]
fn rejects_invalid_actions() {
    let cases = [
        ("", "action is empty"),
        ("   ", "action is empty"),
        ("npm ci", "unknown action `npm`"),
        ("Bash ls", "unknown action `Bash`"),
        ("bash", "`bash` needs a command"),
        ("agent search", "unknown action `agent`"),
        ("agent:", "unknown agent type ``"),
        ("agent:browser", "unknown agent type `browser`"),
        ("agent:WebSearch", "unknown agent type `WebSearch`"),
        (
            "agent:coder task=\"fix it",
            "a quote in `task=\"fix it` has no closing quote",
        ),
        (
            "agent:coder task=\"fix it\\",
            "a quote in `task=\"fix it\\` has no closing quote",
        ),
        ("api_call", "`api_call` needs a verb and a URL"),
        ("api_call GET", "`api_call` needs a verb and a URL"),
        ("api_call FETCH https://x.test", "unknown API verb `FETCH`"),
        ("api_call GET https://x.test extra", "unexpected `extra`"),
        (
            "api_call GET https://x.test mime=a/b",
            "unknown option `mime`",
        ),
        (
            "api_call GET https://x.test payload=",
            "option `payload` has no value",
        ),
        (
            "api_call GET https://x.test payload=a payload=b",
            "duplicate option `payload`",
        ),
        ("download payload=a", "unknown option `payload`"),
        ("download auth=bearer:t", "needs a URL in the job file"),
        ("download sandbox=workdir", "needs `output_dir=`"),
        (
            "download output_dir=out sandbox=home",
            "`sandbox=home` is not `workdir`",
        ),
        ("download max_mb=0", "`max_mb=0` is not a positive number"),
        ("download timeout=5", "`timeout=5` is not a duration"),
        (
            "download overwrite=yes",
            "`overwrite=yes` is not `true` or `false`",
        ),
        (
            "download allow_mime=application/octet-stream",
            "does not know the type `application/octet-stream`",
        ),
        (
            "foreach max_items=0 mock",
            "`max_items=0` is not a positive number",
        ),
        (
            "foreach on_error=skip mock",
            "`on_error=skip` is not `stop` or `continue`",
        ),
        ("foreach max_items=1 max_items=2 mock", "is set twice"),
        ("foreach max_items=1", "`foreach` needs an action"),
        (
            "read_file a.txt sandbox=no",
            "`sandbox=no` is not `workdir`",
        ),
        ("write_file sandbox=workdir", "`write_file` needs a path"),
        (
            "api_call GET https://x.test auth=bearer:",
            "unsupported auth",
        ),
        ("api_call GET https://x.test auth=token", "unsupported auth"),
        ("download https://x.test auth=basic:a:b", "unsupported auth"),
        (
            "download https://x.test payload=a",
            "unknown option `payload`",
        ),
    ];
    for (input, message) in cases {
        let err = input.parse::<Actor>().expect_err(input);
        assert!(err.contains(message), "input: {input:?}, error: {err}");
    }
}

#[test]
fn parses_inline_action() {
    let job = parse_job("# Job\n## A\n- actions: mock fail\n").expect("job should parse");

    assert_eq!(job.tasks[0].actions, [Actor::MockFail]);
}

#[test]
fn reports_line_of_invalid_action() {
    assert_error(
        "# Job\n## A\n- actions: npm ci\n",
        3,
        "unknown action `npm`",
    );
    assert_error(
        "# Job\n## A\n- actions:\n  - mock\n  - bash\n",
        5,
        "`bash` needs a command",
    );
}

#[test]
fn parses_trigger_conditions() {
    let cases = [
        ("prev task succeed", Trigger::PrevTask(Event::Succeed)),
        ("prev task fail", Trigger::PrevTask(Event::Fail)),
        (
            "prev task succeed or fail",
            Trigger::PrevTask(Event::SucceedOrFail),
        ),
        (
            "task(Build) succeed or fail",
            Trigger::Task {
                id: "Build".into(),
                on: Event::SucceedOrFail,
            },
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(input.parse::<Trigger>(), Ok(expected), "input: {input}");
    }

    assert!("prev task begin".parse::<Trigger>().is_err());
    assert!("task() succeed".parse::<Trigger>().is_err());
    assert!("whenever".parse::<Trigger>().is_err());
}

#[test]
fn parses_hooks() {
    let cases = [
        ("retry=3", Hook::Retry(3)),
        ("die", Hook::Die),
        ("restart", Hook::Restart),
        (
            "call_api(https://x.test)",
            Hook::CallApi("https://x.test".into()),
        ),
        ("write_file(out.txt)", Hook::WriteFile("out.txt".into())),
        (
            "write_error_file(err.txt)",
            Hook::WriteErrorFile("err.txt".into()),
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(input.parse::<Hook>(), Ok(expected), "input: {input}");
    }

    assert!("retry=many".parse::<Hook>().is_err());
    assert!("write_file(out.txt".parse::<Hook>().is_err());
    assert!("explode".parse::<Hook>().is_err());
}

#[test]
fn ignores_headings_inside_code_blocks() {
    let input = "# Job\n\n## Task\n\n```sh\n# not a heading\n## not a task\n```\n";
    let job = parse_job(input).expect("job should parse");

    assert_eq!(job.tasks.len(), 1);
    assert!(job.tasks[0].description.contains("## not a task"));
}

/// Asserts that parsing fails on `line` with a message containing `message`.
fn assert_error(input: &str, line: usize, message: &str) {
    let err = parse_job(input).expect_err("input should not parse");
    assert_eq!(err.line, line, "error was: {err}");
    assert!(err.message.contains(message), "error was: {err}");
}

#[test]
fn rejects_invalid_jobs() {
    assert_error("", 1, "missing `# <job name>`");
    assert_error("some text\n# Job\n", 1, "expected the `# <job name>`");
    assert_error("# Job\n# Other\n", 2, "more than one");
    assert_error("# Job\n", 1, "no `## <task>`");
    assert_error("# Job\n## A\n## A\n", 3, "duplicate task id `A`");
    assert_error("# Job\n## A\n- begin_if: prev task fail\n", 3, "first task");
    assert_error(
        "# Job\n## A\n## B\n- begin_if: task(C) fail\n",
        4,
        "unknown task id `C`",
    );
    assert_error(
        "# Job\n## A\n## B\n- begin_if: task(B) fail\n",
        4,
        "depends on itself",
    );
    assert_error(
        "# Job\n## A\n- if_fail: retry=1\n- if_fail: die\n",
        4,
        "duplicate `if_fail`",
    );
    assert_error("# Job\n## A\n- if_succeed:\n", 3, "has no value");
    assert_error("## A\n# Job\n", 1, "before the `# <job name>`");
    assert_error("# Job\n## \n", 2, "task heading is empty");
    assert_error("#  \n## A\n", 1, "job name heading is empty");
    assert_error(
        "# Job\n## A\n- actions: mock\n- actions: mock\n",
        4,
        "duplicate `actions`",
    );
    assert_error(
        "# Job\n## A\n## B\n- begin_if: prev task fail\n- begin_if: prev task succeed\n",
        5,
        "duplicate `begin_if`",
    );
    assert_error(
        "# Job\n## A\n## B\n- begin_if: task(A) explode\n",
        4,
        "unknown event `explode`",
    );
    assert_error(
        "# Job\n## A\n- if_fail: notify(me)\n",
        3,
        "unknown hook `notify`",
    );
}

#[test]
fn skips_blank_lines_before_the_job_name() {
    let job = parse_job("\n  \n# Job\n## A\n").expect("job should parse");

    assert_eq!(job.name, "Job");
}

#[test]
fn shows_parse_error_with_its_line() {
    let err = parse_job("# Job\n## A\n- actions: npm ci\n").unwrap_err();

    assert_eq!(
        err.to_string(),
        "line 3: unknown action `npm`, expected `bash`, `bash-sandbox`, `api_call`, `download`, \
         `tavily_search`, `websearch`, `read_file`, `list_files`, `write_file`, `foreach`, `mock` or \
         `agent:<type>`"
    );
}

fn bearer(token: &str) -> Option<Auth> {
    Some(Auth::Bearer {
        token: Passer::Data(token.into()),
    })
}

#[test]
fn parses_bearer_auth_option() {
    let actor: Actor = "api_call PUT https://x.test auth=bearer:my-token"
        .parse()
        .unwrap();
    assert_eq!(
        actor,
        Actor::ApiCall {
            verb: ApiVerb::PUT,
            url: "https://x.test".into(),
            input_file: None,
            payload: None,
            auth: bearer("my-token"),
        }
    );

    let actor: Actor = "download https://x.test/a.txt auth=bearer:a:b"
        .parse()
        .unwrap();
    assert_eq!(
        actor,
        Actor::DownloadFromUrl {
            url: Some("https://x.test/a.txt".into()),
            auth: bearer("a:b"),
            mime: None,
            output_dir: None,
            options: DownloadOptions::default(),
        }
    );
}

#[test]
fn sample_api_calls_job_uses_every_action_type() {
    let job = parse_job(include_str!("../jobs/sample_api_calls.md")).expect("job should parse");
    let actions: Vec<&Actor> = job.tasks.iter().flat_map(|task| &task.actions).collect();

    let uses = |matches: fn(&Actor) -> bool| actions.iter().any(|actor| matches(actor));
    assert!(uses(|actor| matches!(actor, Actor::BashScript { .. })));
    assert!(uses(|actor| matches!(
        actor,
        Actor::ApiCall { auth: None, .. }
    )));
    assert!(uses(|actor| matches!(
        actor,
        Actor::ApiCall { auth: Some(_), .. }
    )));
    assert!(uses(|actor| matches!(actor, Actor::DownloadFromUrl { .. })));
    assert!(uses(|actor| matches!(actor, Actor::MockPlaceholder)));
    assert!(uses(|actor| matches!(actor, Actor::MockFail)));
}

#[test]
fn sample_agents_job_searches_and_then_summarizes() {
    let job = parse_job(include_str!("../jobs/sample_agents.md")).expect("job should parse");
    let actions: Vec<&Actor> = job.tasks.iter().flat_map(|task| &task.actions).collect();

    let searches: Vec<&WebSearchOptions> = actions
        .iter()
        .filter_map(|actor| match actor {
            Actor::WebSearch(options) => Some(options),
            _ => None,
        })
        .collect();
    let [research] = searches.as_slice() else {
        panic!("expected one websearch action, got {searches:?}");
    };
    // The job gets only the search results, not the page of each result.
    assert!(!research.fetch_content);
    assert!(
        research.topic.contains("agent loop patterns"),
        "{}",
        research.topic
    );

    // The summarizer runs once for each search result, in a `foreach`.
    let agents: Vec<(AgentType, &Vec<String>, &Option<ModelProfile>)> = actions
        .iter()
        .filter_map(|actor| match actor {
            Actor::ForEach(inner, _) => match inner.as_ref() {
                Actor::AgentTool {
                    agent,
                    params,
                    profile,
                    ..
                } => Some((*agent, params, profile)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let [(AgentType::Summarizer, summarizer, profile)] = agents.as_slice() else {
        panic!("expected one summarizer agent in a foreach, got {agents:?}");
    };
    // The summarizer uses the local Ollama profile, which needs no API key.
    assert_eq!(
        profile.as_ref(),
        Some(&ModelProfile {
            name: "local-spark2".into(),
            model: "hf.co/XHToken/Spark-X2.6-1.7B-GGUF:Q4_K_M".into(),
            base_url: "http://localhost:11434/v1".into(),
            api_key_env: None,
            token_budget: None,
            thinking: None,
            effort: None,
            context_window: None,
        })
    );
    let no_env = |_: &str| None;
    let config =
        AgentConfig::from_params(AgentType::Summarizer, summarizer, profile.as_ref(), &no_env)
            .expect("valid options");
    assert_eq!(config.model, "hf.co/XHToken/Spark-X2.6-1.7B-GGUF:Q4_K_M");
    assert_eq!(config.api_key, None);
    // Thinking makes the small local model slow on a CPU.
    assert_eq!(config.thinking, Some(false));
    assert!(
        !summarizer
            .iter()
            .any(|param| param.split('=').next().unwrap().contains("key")),
        "the job file must not have an API key: {summarizer:?}"
    );
    // The task tells the model what to do. Its wording can change.
    assert!(!config.task.is_empty());
}

#[test]
fn sample_coder_job_sets_a_token_budget_on_the_profile_and_the_action() {
    let job = parse_job(include_str!("../jobs/sample_coder.md")).expect("job should parse");
    let no_env = |_: &str| None;
    let budgets: Vec<(String, Option<u64>)> = job
        .tasks
        .iter()
        .flat_map(|task| &task.actions)
        .filter_map(|actor| match actor {
            Actor::AgentTool {
                agent: AgentType::Coder,
                params,
                profile,
                ..
            } => {
                let config =
                    AgentConfig::from_params(AgentType::Coder, params, profile.as_ref(), &no_env)
                        .expect("valid options");
                Some((config.profile, config.token_budget))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        budgets,
        [
            // The action sets its own budget.
            ("local-spark2".to_string(), Some(40000)),
            // The action uses the budget of its profile.
            ("local-qwen2".to_string(), Some(60000)),
        ]
    );
}

#[test]
fn sample_agents_job_saves_the_research_and_its_summary() {
    let job = parse_job(include_str!("../jobs/sample_agents.md")).expect("job should parse");
    let ids: Vec<&str> = job.tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "Prepare",
            "Research",
            "Extract results",
            "Save raw research",
            "Summarize research",
            "Save summary",
            "Print summary",
        ]
    );
    let actions: Vec<String> = job
        .tasks
        .iter()
        .flat_map(|task| &task.actions)
        .map(|actor| actor.to_string())
        .collect();
    for action in [
        "bash rm -rf ./output/agents",
        "bash jq .results",
        "bash ./jobs/scripts/split_json_array.sh ./output/agents/research-raw",
        "bash xargs jq -c .",
        "write_file ./output/agents/research-summary.md",
        "read_file ./output/agents/research-summary.md",
    ] {
        assert!(actions.iter().any(|written| written == action), "{action}");
    }
}

#[test]
fn treats_deeper_headings_as_description() {
    let job = parse_job("# Job\n## A\n### Notes\nsome text\n").expect("job should parse");

    assert_eq!(job.tasks.len(), 1);
    assert_eq!(job.tasks[0].description, "### Notes\nsome text");
}

// Output schemas

/// A job with `blocks` before its heading and one action.
fn schema_job(blocks: &str, action: &str) -> String {
    format!(
        "```config\np: model=m, base_url=http://x.test\n```\n{blocks}# Job\n## A\n- actions:\n  - {}\n",
        listed(action)
    )
}

const ARTICLE_BLOCK: &str =
    "```json:article\n{\n  \"type\": \"object\",\n  \"required\": [\"title\"]\n}\n```\n";

/// The output schema of the first action of the first task.
fn first_output_schema(job: &atama::Job) -> Option<OutputSchema> {
    match &job.tasks[0].actions[0] {
        Actor::AgentTool { output_schema, .. } => output_schema.clone(),
        Actor::ForEach(inner, _) => match inner.as_ref() {
            Actor::AgentTool { output_schema, .. } => output_schema.clone(),
            other => panic!("expected an agent, got {other:?}"),
        },
        other => panic!("expected an agent, got {other:?}"),
    }
}

#[test]
fn reads_schema_blocks_and_gives_the_named_schema_to_the_agent() {
    let blocks = format!("{ARTICLE_BLOCK}\n```json:other\n{{}}\n```\n");
    let job = parse_job(&schema_job(
        &blocks,
        "agent:summarizer model=p output_schema=article",
    ))
    .expect("job should parse");
    assert_eq!(
        first_output_schema(&job),
        Some(OutputSchema {
            name: "article".into(),
            schema: json!({"type": "object", "required": ["title"]}),
        })
    );
    // The printed action keeps the schema name.
    assert_eq!(
        job.tasks[0].actions[0].to_string(),
        "agent:summarizer model=p output_schema=article"
    );

    // An agent inside `foreach` gets its schema too.
    let job = parse_job(&schema_job(
        &blocks,
        "foreach agent:coder model=p output_schema=other",
    ))
    .unwrap();
    assert_eq!(first_output_schema(&job).unwrap().name, "other");
}

#[test]
fn a_schema_path_is_not_resolved_by_the_parser() {
    for value in ["schemas/article.json", "article.json", "./article"] {
        let job = parse_job(&schema_job(
            "",
            &format!("agent:coder model=p output_schema={value}"),
        ))
        .expect("a path needs no schema block");
        assert_eq!(first_output_schema(&job), None, "{value}");
    }
    let job = parse_job(&schema_job(ARTICLE_BLOCK, "agent:coder model=p")).unwrap();
    assert_eq!(first_output_schema(&job), None);
}

#[test]
fn rejects_unknown_schema_names() {
    let cases = [
        (
            schema_job("", "agent:coder model=p output_schema=article"),
            7,
            "unknown output schema `article`: the job has no ```json:<name> schema block. \
             For a file, use a path, as in `output_schema=./article.json`",
        ),
        (
            schema_job(ARTICLE_BLOCK, "agent:coder model=p output_schema=story"),
            13,
            "unknown output schema `story`, expected `article` or the path of a file",
        ),
    ];
    for (text, line, message) in cases {
        assert_eq!(
            parse_job(&text),
            Err(ParseError {
                line,
                message: message.to_string()
            }),
            "{text}"
        );
    }
}

#[test]
fn rejects_invalid_schema_blocks() {
    let cases = [
        (
            schema_job("```json:\n{}\n```\n", "mock"),
            4,
            "the ```json:<name> block has no name, as in ```json:article",
        ),
        (
            schema_job("```json:my schema\n{}\n```\n", "mock"),
            4,
            "`my schema` is not a schema name, use 1 to 64 letters, digits, `_` or `-`",
        ),
        (
            schema_job("```json:a.json\n{}\n```\n", "mock"),
            4,
            "`a.json` is not a schema name, use 1 to 64 letters, digits, `_` or `-`",
        ),
        (
            schema_job("```json:a\n{}\n```\n```json:a\n{}\n```\n", "mock"),
            7,
            "schema `a` is defined twice",
        ),
        (
            schema_job("```json:a\n{\n  \"type\": \"object\",\n}\n```\n", "mock"),
            7,
            "schema `a` is not valid JSON: trailing comma (column 1)",
        ),
        (
            schema_job("```json:a\n\n```\n", "mock"),
            5,
            "schema `a` is not valid JSON: EOF while parsing a value (column 0)",
        ),
        (
            schema_job("```json:a\n[1, 2]\n```\n", "mock"),
            5,
            "schema `a` is not a JSON object, as in `{\"type\": \"object\"}`",
        ),
        (
            schema_job("```json:a\n{}\n", "mock"),
            4,
            "the ```json:a block has no closing ```",
        ),
        (
            "# Job\n```json:a\n{}\n```\n## A\n- actions: mock\n".to_string(),
            2,
            "the ```json:<name> schema block must come before the `# <job name>` heading",
        ),
    ];
    for (text, line, message) in cases {
        assert_eq!(
            parse_job(&text),
            Err(ParseError {
                line,
                message: message.to_string()
            }),
            "{text}"
        );
    }
}

#[test]
fn rejects_schema_blocks_that_are_not_valid_json_schemas() {
    let text = schema_job(
        "```json:a\n{\"type\": \"object\", \"properties\": {\"n\": {\"type\": \"numbr\"}}}\n```\n",
        "mock",
    );
    let err = parse_job(&text).unwrap_err();
    assert_eq!(err.line, 5);
    assert!(
        err.message
            .starts_with("schema `a` is not a valid JSON schema at `/properties/n/type`: "),
        "{}",
        err.message
    );
}

#[test]
fn a_json_name_fence_that_closes_a_code_block_is_description_text() {
    let text = "# Job\n## A\n```\n```json:a\n- actions: mock\n";
    let job = parse_job(text).expect("job should parse");
    assert_eq!(job.tasks[0].description, "```\n```json:a");
    assert_eq!(job.tasks[0].actions, [Actor::MockPlaceholder]);
}

#[test]
fn sample_structured_output_job_extracts_one_json_object_for_each_city() {
    let job = parse_job(include_str!(
        "../jobs/sample_agent_with_structured_output.md"
    ))
    .expect("job should parse");
    let ids: Vec<&str> = job.tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "Prepare",
            "Cities",
            "Queries",
            "Search",
            "Shorten results",
            "Extract temperatures",
            "Save cities",
            "Print cities",
        ]
    );
    let task = |id: &str| job.tasks.iter().find(|task| task.id == id).unwrap();

    // One search for each city: the query is the input of `tavily_search`.
    assert_eq!(
        task("Search").actions[0].to_string(),
        "foreach tavily_search max_results=1 include_answer=basic"
    );

    // The summarizer runs once for each city, with the schema block.
    let Actor::ForEach(inner, _) = &task("Extract temperatures").actions[0] else {
        panic!("expected a foreach action");
    };
    let Actor::AgentTool {
        agent: AgentType::Summarizer,
        params,
        profile: Some(profile),
        output_schema: Some(schema),
        budget_block: None,
        judge_profile: None,
    } = inner.as_ref()
    else {
        panic!("expected a summarizer with a profile and a schema, got {inner:?}");
    };
    assert_eq!(profile.name, "local-spark2");
    assert_eq!(profile.model, "hf.co/XHToken/Spark-X2.6-1.7B-GGUF:Q4_K_M");
    assert_eq!(profile.api_key_env, None);
    assert!(params.contains(&"output_schema=city_temperature".to_string()));
    assert_eq!(schema.name, "city_temperature");
    assert_eq!(
        schema.schema["required"],
        json!(["city", "minTemp", "maxTemp"])
    );
    // The city names are the file names of the output.
    assert_eq!(
        schema.schema["properties"]["city"]["enum"],
        json!(["berlin", "munich", "madrid", "moscow", "tokyo"])
    );
    // A reply that matches the schema passes, and one without a number fails.
    assert!(
        schema
            .check_reply(r#"{"city": "tokyo", "minTemp": 12, "maxTemp": 18.5}"#)
            .is_ok()
    );
    assert!(
        schema
            .check_reply(r#"{"city": "paris", "minTemp": 12, "maxTemp": 18}"#)
            .is_err()
    );
    assert!(
        schema
            .check_reply(r#"{"city": "tokyo", "minTemp": "12"}"#)
            .is_err()
    );

    assert_eq!(
        task("Save cities").actions[0].to_string(),
        "bash ./jobs/scripts/write_json_by_key.sh ./output/structured city"
    );
}

#[test]
fn parses_list_files_actions() {
    let cases = [
        ("list_files", None, "*"),
        ("list_files  dir=./docs ", Some("./docs"), "*"),
        ("list_files pattern=*.md dir=./docs", Some("./docs"), "*.md"),
        (
            "list_files dir=\"my docs\" pattern=\"* notes.md\"",
            Some("my docs"),
            "* notes.md",
        ),
    ];
    for (statement, dir, pattern) in cases {
        assert_eq!(
            statement.parse::<Actor>(),
            Ok(Actor::ListFiles {
                dir: dir.map(str::to_string),
                pattern: pattern.into(),
            }),
            "{statement}"
        );
    }
    let errors = [
        (
            "list_files ./docs",
            "unexpected `./docs`, expected `dir=` or `pattern=`",
        ),
        (
            "list_files depth=2",
            "unknown option `depth`, expected `dir=` or `pattern=`",
        ),
        ("list_files dir=a dir=b", "duplicate option `dir`"),
        ("list_files pattern=", "option `pattern` has no value"),
        (
            "list_files pattern=src/*.rs",
            "the `list_files` pattern `src/*.rs` has a `/`, but `list_files` does not \
             go into subdirectories",
        ),
        (
            "list_files pattern=[ab",
            "the `list_files` pattern `[ab` has a `[` without a closing `]`",
        ),
    ];
    for (statement, error) in errors {
        assert_eq!(
            statement.parse::<Actor>(),
            Err(error.to_string()),
            "{statement}"
        );
    }
}

#[test]
fn parses_read_file_actions() {
    let cases = [
        ("read_file", None),
        ("read_file  ./notes.txt ", Some("./notes.txt")),
        ("read_file \"my notes.txt\"", Some("my notes.txt")),
    ];
    for (statement, path) in cases {
        let actor: Actor = statement.parse().expect(statement);
        assert_eq!(
            actor,
            Actor::ReadFile {
                path: path.map(Into::into),
                sandbox: false,
            },
            "{statement}"
        );
    }
    let actor: Actor = "foreach read_file".parse().unwrap();
    assert_eq!(
        actor,
        Actor::ForEach(
            Box::new(Actor::ReadFile {
                path: None,
                sandbox: false
            }),
            ForEachOptions::default()
        )
    );
    for statement in ["read_file a.txt b.txt", "read_file my notes.txt"] {
        assert_eq!(
            statement.parse::<Actor>(),
            Err(
                "`read_file` takes one path, as in `read_file ./notes.txt`. \
                 Put a path with spaces in quotes"
                    .to_string()
            ),
            "{statement}"
        );
    }
    assert_eq!(
        "read_file \"a.txt".parse::<Actor>(),
        Err("a quote in `\"a.txt` has no closing quote".to_string())
    );
}

#[test]
fn parses_write_file_actions() {
    for (statement, path) in [
        ("write_file ./out.txt", "./out.txt"),
        ("write_file  \"my out.txt\" ", "my out.txt"),
    ] {
        assert_eq!(
            statement.parse::<Actor>(),
            Ok(Actor::WriteFile {
                path: path.into(),
                sandbox: false
            }),
            "{statement}"
        );
    }
    assert_eq!(
        "write_file".parse::<Actor>(),
        Err("`write_file` needs a path, as in `write_file ./output/result.txt`".to_string())
    );
    for statement in ["write_file a.txt b.txt", "write_file my out.txt"] {
        assert_eq!(
            statement.parse::<Actor>(),
            Err(
                "`write_file` takes one path, as in `write_file ./output/result.txt`. \
                 Put a path with spaces in quotes"
                    .to_string()
            ),
            "{statement}"
        );
    }
}

#[test]
fn sample_coder_job_writes_code_in_parallel_and_explains_it() {
    let job = parse_job(include_str!("../jobs/sample_coder.md")).expect("job should parse");
    let ids: Vec<&str> = job.tasks.iter().map(|task| task.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "Prepare",
            "Read task",
            "Write code",
            "Run code",
            "Explain spark2 code",
            "Explain qwen2 code",
        ]
    );
    let task = |id: &str| job.tasks.iter().find(|task| task.id == id).unwrap();
    assert_eq!(
        task("Read task").actions,
        [Actor::ReadFile {
            path: Some("./jobs/tasks/coding_task.md".into()),
            sandbox: false,
        }]
    );
    // The task file is in the repository.
    assert!(include_str!("../jobs/tasks/coding_task.md").starts_with("# Coding task"));

    let models = ["spark2", "qwen2"];

    // Two coders, one per model, run at the same time, and each writes its
    // own file. Read task comes just before, so both get the coding task.
    let write = task("Write code");
    assert!(write.parallel);
    // One local model at a time, so that they do not share the CPU.
    assert_eq!(write.max_parallel, Some(1));
    assert_eq!(write.begin_if, Trigger::PrevTask(Event::Succeed));
    assert_eq!(write.actions.len(), models.len());
    for (action, model) in write.actions.iter().zip(models) {
        let Actor::AgentTool {
            agent: AgentType::Coder,
            params,
            profile: Some(profile),
            ..
        } = action
        else {
            panic!("expected a coder with a profile, got {action:?}");
        };
        assert_eq!(profile.name, format!("local-{model}"));
        assert_eq!(profile.api_key_env, None);
        let task = params
            .iter()
            .find_map(|param| param.strip_prefix("task="))
            .unwrap();
        assert!(task.contains("at most 10 lines"), "{task}");
        assert!(
            task.contains(&format!("./output/coder/solution-{model}.py")),
            "{task}"
        );
    }

    // The code of each model runs in the sandbox.
    let run = task("Run code");
    assert!(run.parallel);
    assert_eq!(run.max_parallel, None);
    let expected: Vec<Actor> = models
        .iter()
        .map(|model| Actor::BashSandbox {
            cmd: "python3".into(),
            params: vec![format!("./output/coder/solution-{model}.py")],
        })
        .collect();
    assert_eq!(run.actions, expected);

    // Each program gets its own explanation, after Run code succeeds.
    for model in models {
        let explain = task(&format!("Explain {model} code"));
        assert!(!explain.parallel);
        let [read, summarize, save] = explain.actions.as_slice() else {
            panic!("expected three actions, got {:?}", explain.actions);
        };
        assert_eq!(
            *read,
            Actor::ReadFile {
                path: Some(format!("./output/coder/solution-{model}.py")),
                sandbox: false,
            }
        );
        let Actor::AgentTool {
            agent: AgentType::Summarizer,
            params,
            ..
        } = summarize
        else {
            panic!("expected a summarizer, got {summarize:?}");
        };
        assert!(params.contains(&"max_output=5 sentences".to_string()));
        assert_eq!(
            *save,
            Actor::WriteFile {
                path: format!("./output/coder/explanation-{model}.txt"),
                sandbox: false,
            }
        );
    }
    assert_eq!(
        task("Explain qwen2 code").begin_if,
        Trigger::Task {
            id: "Run code".into(),
            on: Event::Succeed
        }
    );
}
#[test]
fn parses_bash_sandbox_actions() {
    assert_eq!(
        "bash-sandbox  python3 ./a.py -v".parse::<Actor>(),
        Ok(Actor::BashSandbox {
            cmd: "python3".into(),
            params: vec!["./a.py".into(), "-v".into()],
        })
    );
    assert_eq!(
        "bash-sandbox".parse::<Actor>(),
        Err("`bash-sandbox` needs a command, as in `bash-sandbox npm ci`".to_string())
    );
    assert_eq!(
        "bash".parse::<Actor>(),
        Err("`bash` needs a command, as in `bash npm ci`".to_string())
    );
}

#[test]
fn parses_actions_parallel() {
    let job = parse_job(
        "# Job\n## A\n- actions-parallel:\n  - bash a\n  - bash b\n## B\n- actions: bash c\n## C\n- actions-parallel: mock\n",
    )
    .expect("job should parse");
    assert!(job.tasks[0].parallel);
    assert_eq!(job.tasks[0].actions.len(), 2);
    assert!(!job.tasks[1].parallel);
    assert!(job.tasks[2].parallel);
    assert_eq!(job.tasks[2].actions, [Actor::MockPlaceholder]);

    let cases = [
        (
            "# Job\n## A\n- actions: mock\n- actions-parallel: mock\n",
            4,
            "a task has `actions` or `actions-parallel`, not both",
        ),
        (
            "# Job\n## A\n- actions-parallel: mock\n- actions: mock\n",
            4,
            "a task has `actions` or `actions-parallel`, not both",
        ),
        (
            "# Job\n## A\n- actions-parallel: mock\n- actions-parallel: mock\n",
            4,
            "duplicate `actions-parallel` field",
        ),
        (
            "# Job\n## A\n- actions:\n- actions: mock\n",
            4,
            "duplicate `actions` field",
        ),
    ];
    for (text, line, message) in cases {
        assert_eq!(
            parse_job(text),
            Err(ParseError {
                line,
                message: message.to_string()
            }),
            "{text}"
        );
    }
}

#[test]
fn parses_the_max_of_actions_parallel() {
    let job = parse_job(
        "# Job\n## A\n- actions-parallel:max=2\n  - bash a\n  - bash b\n\
         ## B\n- actions-parallel: max=1  mock\n\
         ## C\n- actions-parallel:\n  - mock\n",
    )
    .expect("job should parse");
    assert_eq!(job.tasks[0].max_parallel, Some(2));
    assert_eq!(job.tasks[0].actions.len(), 2);
    assert_eq!(job.tasks[1].max_parallel, Some(1));
    assert_eq!(job.tasks[1].actions, [Actor::MockPlaceholder]);
    assert_eq!(job.tasks[2].max_parallel, None);

    let cases = [
        (
            "- actions-parallel:max=0",
            "`max=0` is not a positive number",
        ),
        (
            "- actions-parallel:max=two",
            "`max=two` is not a positive number",
        ),
        ("- actions-parallel:max=", "`max=` is not a positive number"),
        (
            "- actions:max=1",
            "`max=` works only with `actions-parallel`, as in `- actions-parallel:max=2`",
        ),
    ];
    for (field, message) in cases {
        let text = format!("# Job\n## A\n{field}\n  - mock\n");
        assert_eq!(
            parse_job(&text),
            Err(ParseError {
                line: 3,
                message: message.to_string()
            }),
            "{text}"
        );
    }
}

// Budget blocks

const BUDGET_BLOCK: &str = "```budget:fix\nsuccess_check: cargo test\nmax_time: 5m\nmax_iterations: 3\ntools:\n  - bash max_calls=3\n```\n";

/// The budget block of the first action of the first task.
fn first_budget_block(job: &atama::Job) -> Option<atama::budget_block::BudgetBlock> {
    match &job.tasks[0].actions[0] {
        Actor::AgentTool { budget_block, .. } => budget_block.clone(),
        other => panic!("expected an agent, got {other:?}"),
    }
}

#[test]
fn reads_budget_blocks_and_gives_the_named_block_to_the_agent() {
    let job = parse_job(&schema_job(
        BUDGET_BLOCK,
        "agent:autonomous model=p budget=fix task=\"Fix it.\"",
    ))
    .expect("job should parse");
    let block = first_budget_block(&job).expect("the agent has the block");
    assert_eq!(block.name, "fix");
    assert_eq!(
        block.params,
        [
            "success_check=cargo test",
            "max_time=5m",
            "max_iterations=3"
        ]
    );
    // The printed action keeps the name of the block.
    assert_eq!(
        job.tasks[0].actions[0].to_string(),
        "agent:autonomous model=p budget=fix task=\"Fix it.\""
    );
    let job = parse_job(&schema_job(
        BUDGET_BLOCK,
        "agent:autonomous model=p success=x",
    ))
    .expect("job should parse");
    assert_eq!(first_budget_block(&job), None);
}

#[test]
fn rejects_invalid_budget_blocks_and_agent_options() {
    let cases = [
        (
            "# Job\n```budget:fix\nsuccess: x\n```\n## A\n- actions:\n  - mock\n".to_string(),
            2,
            "the ```budget:<name> block must come before the `# <job name>` heading",
        ),
        (
            "```budget:a b\nsuccess: x\n```\n# Job\n## A\n- actions:\n  - mock\n".to_string(),
            1,
            "`a b` is not a budget block name, use 1 to 64 letters, digits, `_` or `-`, as in \
             ```budget:fix-tests",
        ),
        (
            format!("{BUDGET_BLOCK}{BUDGET_BLOCK}# Job\n## A\n- actions:\n  - mock\n"),
            8,
            "budget block `fix` is defined twice",
        ),
        (
            "```budget:fix\nsuccess: x\n".to_string(),
            1,
            "the ```budget:fix block has no closing ```",
        ),
        (
            "```budget:fix\nsuccess: x\nwrong\n```\n# Job\n## A\n- actions:\n  - mock\n"
                .to_string(),
            3,
            "expected `<key>: <value>`, found `wrong`",
        ),
        (
            "```budget:fix\nmax_time: 5m\ntask: Fix it.\n```\n# Job\n## A\n- actions:\n  - mock\n"
                .to_string(),
            3,
            "`task` cannot be in budget block `fix`, set `task=` in the options of the action",
        ),
        (
            schema_job(BUDGET_BLOCK, "agent:autonomous model=p budget=other"),
            14,
            "budget block `other` is not defined in the job",
        ),
        (
            schema_job("", "agent:autonomous model=p"),
            7,
            "`agent:autonomous` needs `success=<criteria>`, success criteria that a model \
             judges, or `success_check=<command>`, a bash command that exits with status 0 \
             when the task is done",
        ),
        (
            schema_job(
                BUDGET_BLOCK,
                "agent:autonomous model=p budget=fix max_time=soon",
            ),
            14,
            "`max_time=soon` is not a duration, expected a positive number and a unit as in \
             `90s`, `20m` or `1h`",
        ),
        (
            schema_job(BUDGET_BLOCK, "agent:coder model=p budget=fix"),
            14,
            "option `budget` works only with `agent:autonomous`",
        ),
        (
            schema_job("", "foreach agent:coder model=p max_step=3"),
            7,
            "unknown option `max_step`, expected `model=`, `max_steps=`, `token_budget=`, \
             `max_context=`, `context_threshold=`, `on_context_full=`, `max_compactions=`, `task=`, `thinking=`, `output_schema=`, `expertise=`, `max_output=`, \
             `max_iterations=`, `max_time=`, `success_check=`, `guardrails=`, `success=`, \
             `toolGuard=`, `max_violations=`, `protect=`, `sandbox=`, `budget=`, `judge_model=`, \
             `autonomy=`, `on_ask=`",
        ),
    ];
    for (text, line, message) in cases {
        assert_eq!(
            parse_job(&text),
            Err(ParseError {
                line,
                message: message.to_string()
            }),
            "{text}"
        );
    }
}

// Judge model

/// A job with two model profiles, `p` and `small`, `blocks`, and one action.
fn judge_job(blocks: &str, action: &str) -> String {
    format!(
        "```config\np: model=m, base_url=http://x.test\nsmall: model=s, base_url=http://y.test\n```\n\
         {blocks}# Job\n## A\n- actions:\n  - {}\n",
        listed(action)
    )
}

/// The judge profile of the first action of the first task.
fn first_judge_profile(job: &atama::Job) -> Option<ModelProfile> {
    match &job.tasks[0].actions[0] {
        Actor::AgentTool { judge_profile, .. } => judge_profile.as_deref().cloned(),
        other => panic!("expected an agent, got {other:?}"),
    }
}

#[test]
fn gives_the_profile_that_judge_model_names_to_the_agent() {
    let small = ModelProfile {
        name: "small".into(),
        model: "s".into(),
        base_url: "http://y.test".into(),
        api_key_env: None,
        token_budget: None,
        thinking: None,
        effort: None,
        context_window: None,
    };
    let job = parse_job(&judge_job(
        "",
        "agent:autonomous model=p success=x judge_model=small",
    ))
    .expect("job should parse");
    assert_eq!(first_judge_profile(&job), Some(small.clone()));

    // `judge_model` can come from the budget block.
    let job = parse_job(&judge_job(
        "```budget:fix\nsuccess: x\njudge_model: small\n```\n",
        "agent:autonomous model=p budget=fix",
    ))
    .expect("job should parse");
    assert_eq!(first_judge_profile(&job), Some(small));

    let job = parse_job(&judge_job("", "agent:autonomous model=p success=x")).unwrap();
    assert_eq!(first_judge_profile(&job), None);
}

#[test]
fn rejects_an_invalid_judge_model() {
    let cases = [
        (
            judge_job("", "agent:autonomous model=p success=x judge_model=big"),
            "unknown model profile `big`, expected `p`, `small`",
        ),
        (
            judge_job(
                "",
                "agent:autonomous model=p success_check=true judge_model=small",
            ),
            "`judge_model=` needs a judge: `success=<criteria>`, `toolGuard=judge` or \
             `on_ask=judge`",
        ),
        (
            judge_job("", "agent:coder model=p judge_model=small"),
            "option `judge_model` of `agent:coder` needs `on_ask=judge`, with \
             `autonomy=ask_if_risky` or `autonomy=always_ask`",
        ),
        (
            judge_job("", "agent:summarizer model=p judge_model=small"),
            "option `judge_model` works only with `agent:autonomous`",
        ),
    ];
    for (text, message) in cases {
        assert_eq!(
            parse_job(&text),
            Err(ParseError {
                line: 8,
                message: message.to_string()
            }),
            "{text}"
        );
    }
}

#[test]
fn sample_autonomous_job_checks_the_agent_with_the_script_of_the_coder() {
    let job = parse_job(include_str!("../jobs/sample_autonomous.md")).expect("job should parse");
    assert!(matches!(job.tasks[1].actions[0], Actor::WebSearch { .. }));
    let Actor::AgentTool { agent, params, .. } = &job.tasks[2].actions[0] else {
        panic!("expected the coder, got {:?}", job.tasks[2].actions[0]);
    };
    assert_eq!(*agent, AgentType::Coder);
    assert!(
        params.iter().any(|p| p.contains("check_report.py")),
        "{params:?}"
    );
    let Actor::AgentTool {
        agent,
        params,
        budget_block,
        ..
    } = &job.tasks[3].actions[0]
    else {
        panic!("expected the agent, got {:?}", job.tasks[3].actions[0]);
    };
    assert_eq!(*agent, AgentType::Autonomous);
    let block = budget_block
        .as_ref()
        .expect("the agent has its budget block");
    assert_eq!(
        block.params,
        ["max_iterations=4", "max_time=10m", "token_budget=100_000"]
    );
    for param in [
        "success_check=python3 ./output/autonomous/check_report.py \
         ./output/autonomous/report.json",
        "protect=./output/autonomous/check_report.py",
        "guardrails=Write files only in ./output/autonomous/.",
    ] {
        assert!(params.contains(&param.to_string()), "{params:?}");
    }
    assert!(
        params.iter().any(|p| p.starts_with("task=Write ")),
        "{params:?}"
    );
}

// Options of an agent action as a list

#[test]
fn reads_the_options_of_an_agent_action_from_a_list() {
    let job = parse_job(
        "```config\np: model=m, base_url=http://x.test\n```\n\
         # Job\n## A\n- actions:\n  \
           - agent:summarizer\n    \
             - model=p\n\n    \
             - max_output=\"40%\"\n    \
             - expertise=\"say \\\"hi\\\"\"\n    \
             - task=Read the input.\n      \
               Write a summary.\n  \
           - foreach agent:coder\n\t- model=p\n  \
           - bash ls\n\
         - if_fail: die\n",
    )
    .expect("job should parse");
    let actions = &job.tasks[0].actions;
    assert_eq!(actions.len(), 3, "{actions:?}");
    let Actor::AgentTool { params, .. } = &actions[0] else {
        panic!("expected an agent, got {:?}", actions[0]);
    };
    assert_eq!(
        params,
        &[
            "model=p",
            "max_output=40%",
            "expertise=say \"hi\"",
            "task=Read the input. Write a summary.",
        ]
    );
    let Actor::ForEach(inner, _) = &actions[1] else {
        panic!("expected a foreach action, got {:?}", actions[1]);
    };
    assert!(
        matches!(inner.as_ref(), Actor::AgentTool { params, .. } if params == &["model=p"]),
        "{inner:?}"
    );
    assert_eq!(actions[2].to_string(), "bash ls");
    assert_eq!(job.tasks[0].if_fail, Some(Hook::Die));
}

#[test]
fn an_agent_action_at_the_end_of_the_job_gets_its_options() {
    let job = parse_job(
        "```config\np: model=m, base_url=http://x.test\n```\n\
         # Job\n## A\n- actions:\n  - agent:coder\n    - model=p\n## B\n\
         - actions:\n  - agent:coder\n    - model=p\n    - task=t",
    )
    .expect("job should parse");
    assert_eq!(job.tasks[0].actions[0].to_string(), "agent:coder model=p");
    assert_eq!(
        job.tasks[1].actions[0].to_string(),
        "agent:coder model=p task=t"
    );
}

#[test]
fn rejects_options_that_are_not_in_a_list() {
    let config = "```config\np: model=m, base_url=http://x.test\n```\n";
    let cases = [
        (
            format!("{config}# Job\n## A\n- actions:\n  - agent:coder model=p\n"),
            7,
            "put the options of `agent:coder` in a list under the action, one \
             `- <key>=<value>` bullet on each line, as in `- model=<profile>`",
        ),
        (
            format!("{config}# Job\n## A\n- actions: foreach agent:summarizer model=p\n"),
            6,
            "put the options of `agent:summarizer` in a list under the action, one \
             `- <key>=<value>` bullet on each line, as in `- model=<profile>`",
        ),
        (
            format!("{config}# Job\n## A\n- actions:\n  - bash ls\n    - mock\n"),
            8,
            "`mock` is indented under an action that takes no list of options, only \
             `agent:<type>` takes one. To add an action, indent its bullet as much as the \
             other actions",
        ),
        (
            format!(
                "{config}# Job\n## A\n- actions:\n  - agent:coder\n    - model=p\n    - task=\"a\\\"\n"
            ),
            9,
            "a quote in `\"a\\\"` has no closing quote",
        ),
        (
            format!(
                "{config}# Job\n## A\n- actions:\n  - agent:coder\n    - model=p\n    - task=\"a\" \"b\"\n"
            ),
            9,
            "the value of `task` has text after its closing quote, in `task=\"a\" \"b\"`",
        ),
        (
            format!(
                "{config}# Job\n## A\n- actions:\n  - agent:coder\n    - model=p\n    - verbose\n"
            ),
            7,
            "unexpected `verbose`, put the task in `task=\"...\"`",
        ),
    ];
    for (text, line, message) in cases {
        assert_eq!(
            parse_job(&text),
            Err(ParseError {
                line,
                message: message.into()
            }),
            "{text}"
        );
    }
}

#[test]
fn parses_the_skip_if_field() {
    let job = parse_job(
        "# Job\n## A\n- skip_if: exist( ./out/a.txt )\n- actions: mock\n## B\n- actions: mock\n",
    )
    .expect("job should parse");

    assert_eq!(
        job.tasks[0].skip_if,
        Some(SkipIf::Exist("./out/a.txt".into()))
    );
    assert_eq!(job.tasks[0].actions, [Actor::MockPlaceholder]);
    assert!(job.tasks[0].description.is_empty());
    assert_eq!(job.tasks[1].skip_if, None);
}

#[test]
fn parses_the_exists_nonempty_condition() {
    let job = parse_job("# Job\n## A\n- skip_if: exists-nonempty(a.txt)\n- actions: mock\n")
        .expect("job should parse");

    assert_eq!(
        job.tasks[0].skip_if,
        Some(SkipIf::ExistsNonEmpty("a.txt".into()))
    );
}

#[test]
fn rejects_invalid_skip_if_fields() {
    let cases = [
        ("- skip_if:\n", "`skip_if` has no value"),
        (
            "- skip_if: exist(a)\n- skip_if: exist(b)\n",
            "duplicate `skip_if` field",
        ),
        ("- skip_if: exist()\n", "`exist()` needs a file name"),
        (
            "- skip_if: exists-nonempty( )\n",
            "`exists-nonempty()` needs a file name",
        ),
        (
            "- skip_if: exist(a\n",
            "missing `)` in `skip_if` condition `exist(a`",
        ),
        (
            "- skip_if: missing(a)\n",
            "unknown `skip_if` condition `missing`, expected `exist(<file>)` or \
             `exists-nonempty(<file>)`",
        ),
        ("- skip_if: a.txt\n", "unknown `skip_if` condition `a.txt`"),
    ];
    for (fields, message) in cases {
        let error = parse_job(&format!("# Job\n## A\n{fields}")).expect_err(fields);
        assert!(
            error.to_string().contains(message),
            "{fields:?} gave {error}, expected {message:?}"
        );
    }
}

#[test]
fn reads_the_context_window_of_a_profile() {
    let window = |line: &str| {
        line.parse::<ModelProfile>()
            .map(|profile| profile.context_window)
    };
    assert_eq!(window("p: model=m, base_url=http://x.test"), Ok(None));
    assert_eq!(
        window("p: model=m, base_url=http://x.test, context_window=32_768"),
        Ok(Some(32_768))
    );
    assert_eq!(
        window("p: model=m, base_url=http://x.test, context_window=0"),
        Err("`context_window=0` is not a positive number in profile `p`".to_string())
    );
}

#[test]
fn a_budget_block_sets_the_context_policy() {
    let job = "```config\nlocal: model=m, base_url=http://x.test, context_window=8000\n```\n\
               ```budget:long\non_context_full: stop\ncontext_threshold: 70%\n\
               max_compactions: 2\n```\n# Job\n## A\n- actions:\n  - agent:autonomous\n    \
               - model=local\n    - budget=long\n    - success_check=true\n";
    assert!(parse_job(job).is_ok(), "{:?}", parse_job(job));
    let bad = job.replace("on_context_full: stop", "on_context_full: drop");
    let error = parse_job(&bad).unwrap_err();
    assert!(error.message.contains("`on_context_full=drop`"), "{error}");
}
