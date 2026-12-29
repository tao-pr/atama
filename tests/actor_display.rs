//! Tests for writing an actor back as an action statement, the `Display`
//! impl in `src/actor/display.rs`.

use atama::Passer;
use atama::actor::{Actor, AgentType, Auth};
use atama::download::DownloadOptions;

#[test]
fn writes_actions_back_as_statements() {
    let statements = [
        "bash npm run build",
        "api_call GET https://x.test",
        "api_call POST https://x.test payload={} input_file=in.json",
        "download https://x.test/a.zip mime=application/zip output_dir=out",
        "download",
        "download https://x.test/a?b=c",
        "download output_dir=out overwrite=true public_only=true allow_mime=application/pdf,text/csv max_mb=25 timeout=1m sandbox=workdir",
        "foreach max_items=20 on_error=continue download output_dir=out",
        "foreach max_items=3 bash wc -c",
        "read_file ./notes.txt sandbox=workdir",
        "read_file sandbox=workdir",
        "write_file \"my out.txt\" sandbox=workdir",
        "mock",
        "mock fail",
        "agent:summarizer",
        "websearch topic=rust",
        "foreach bash wc -c",
        "foreach agent:summarizer model=p max_output=\"3 sentences\"",
        "websearch topic=\"rust  release notes\" max_results=3 fetch_content=true base_url=http://x.test",
        "agent:coder task=fix.md",
        "agent:autonomous model=p success_check=\"cargo test\" guardrails=\"Do not push.\"",
        "agent:summarizer expertise=law max_output=\"3 sentences\"",
        r#"agent:coder task="say \"hi\" \\ a\\b" "" "a b" a=b\c"#,
        "tavily_search",
        "tavily_search topic=news rust release notes",
        "read_file",
        "read_file ./notes.txt",
        "read_file \"my notes.txt\"",
        "foreach read_file",
        "write_file ./out.txt",
        "list_files",
        "list_files dir=./docs",
        "list_files pattern=*.md",
        "list_files dir=\"my docs\" pattern=\"* notes.md\"",
        "foreach list_files pattern=[a-c]*",
        "bash-sandbox python3 ./solution.py",
        "write_file \"my out.txt\"",
        "agent:claude-agent",
        "agent:claude-agent model=claude task=\"Find papers.\"",
        "foreach agent:claude-agent model=claude",
    ];
    for statement in statements {
        let actor: Actor = statement.parse().expect(statement);
        assert_eq!(actor.to_string(), statement);
    }
}

#[test]
fn hides_auth_secrets_when_written_back() {
    let actor: Actor = "api_call GET https://x.test auth=bearer:secret"
        .parse()
        .unwrap();
    assert_eq!(
        actor.to_string(),
        "api_call GET https://x.test auth=bearer:***"
    );

    let others = [
        (
            Auth::Jwt {
                token: Passer::Data("secret".into()),
            },
            "jwt",
        ),
        (
            Auth::OAuth2 {
                token_url: "https://x.test/token".into(),
                client_id: Passer::Data("id".into()),
                client_secret: Passer::Data("secret".into()),
                scopes: Vec::new(),
            },
            "oauth2",
        ),
        (
            Auth::ApiKey {
                header: "X-API-Key".into(),
                key: Passer::Data("secret".into()),
            },
            "api_key",
        ),
    ];
    for (auth, kind) in others {
        let actor = Actor::DownloadFromUrl {
            url: Some("https://x.test/a.txt".into()),
            auth: Some(auth),
            mime: None,
            output_dir: None,
            options: DownloadOptions::default(),
        };
        assert_eq!(
            actor.to_string(),
            format!("download https://x.test/a.txt auth={kind}:***")
        );
    }
}

#[test]
fn writes_agent_tool_with_its_type_and_params() {
    let cases = [
        (AgentType::Coder, "coder"),
        (AgentType::Summarizer, "summarizer"),
    ];
    for (agent, name) in cases {
        assert_eq!(agent.to_string(), name);
        let actor = Actor::AgentTool {
            agent,
            params: vec!["a".into(), "b".into()],
            profile: None,
            output_schema: None,
            budget_block: None,
            judge_profile: None,
        };
        assert_eq!(actor.to_string(), format!("agent:{name} a b"));
    }
}
