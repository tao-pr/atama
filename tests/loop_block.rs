//! Tests of the ```` ```loop:<name> ```` blocks (`src/loop_block.rs`).

use std::time::Duration;

use atama::loop_block::{
    DEFAULT_MAX_ROUNDS, DEFAULT_MAX_STALLS, HandoffMode, LoopBlock, LoopBlocks, OnStall,
    block_name, check_name, parse_block, take,
};

fn parse(text: &str) -> Result<LoopBlock, (usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    parse_block("night", &lines)
}

#[test]
fn reads_every_key() {
    let block = parse(
        "max_rounds: 40\n\
         max_time: 8h\n\
         success_check: cargo test --quiet\n\
         success:\n\
         \x20 - All tests pass.\n\
         \x20 - The README describes each new option.\n\
         judge_model: local-judge\n\
         max_stalls: 2\n\
         on_stall: continue\n\
         total_token_budget: 5_000_000\n\
         max_cost_usd: 12.50\n\
         pause: 10s\n\
         handoff: reply\n",
    )
    .unwrap();
    assert_eq!(
        block,
        LoopBlock {
            name: "night".into(),
            max_rounds: 40,
            max_time: Duration::from_secs(8 * 3600),
            success_check: Some("cargo test --quiet".into()),
            success: Some("- All tests pass.\n- The README describes each new option.".into()),
            judge_model: Some("local-judge".into()),
            max_stalls: 2,
            on_stall: OnStall::Continue,
            total_token_budget: Some(5_000_000),
            max_cost_cents: Some(1250),
            pause: Duration::from_secs(10),
            handoff: HandoffMode::Reply,
        }
    );
    assert!(block.has_checks());
}

#[test]
fn has_defaults_for_all_keys_but_max_time() {
    let block = parse("max_time: 20m\nsuccess: The tests pass.\n").unwrap();
    assert_eq!(block.max_rounds, DEFAULT_MAX_ROUNDS);
    assert_eq!(block.max_stalls, DEFAULT_MAX_STALLS);
    assert_eq!(block.on_stall, OnStall::Stop);
    assert_eq!(block.pause, Duration::ZERO);
    assert_eq!(block.handoff, HandoffMode::Summary);
    assert_eq!(block.success.as_deref(), Some("The tests pass."));
    assert_eq!(block, {
        let mut expected = LoopBlock::new("night", Duration::from_secs(1200));
        expected.success = Some("The tests pass.".into());
        expected
    });
    assert!(!LoopBlock::new("x", Duration::from_secs(1)).has_checks());
    assert_eq!(
        parse("max_time: 1h\npause: 0s\n").unwrap().pause,
        Duration::ZERO
    );
    assert_eq!(HandoffMode::Summary.to_string(), "summary");
    assert_eq!(HandoffMode::Reply.to_string(), "reply");
}

#[test]
fn needs_max_time() {
    let (index, message) = parse("max_rounds: 3\n\n").unwrap_err();
    assert_eq!(index, 2);
    assert!(message.contains("needs `max_time:`"), "{message}");
}

#[test]
fn rejects_invalid_lines() {
    for (text, line, part) in [
        (
            "max_time: 1h\nfoo: 1\n",
            1,
            "unknown key `foo` in loop block `night`",
        ),
        (
            "max_time: 1h\nmax_time: 2h\n",
            1,
            "key `max_time` is set twice",
        ),
        ("max_time: 1h\nmax_rounds\n", 1, "expected `<key>: <value>`"),
        (
            "max_time: 1h\n- an item\n",
            1,
            "needs `success:` with no value",
        ),
        (
            "max_time: 1h\nsuccess_check:\n",
            1,
            "key `success_check` has no value",
        ),
        (
            "max_time: forever\n",
            0,
            "`max_time: forever` is not a duration",
        ),
        (
            "max_time: 1h\nmax_rounds: 0\n",
            1,
            "`max_rounds: 0` is not a positive",
        ),
        (
            "max_time: 1h\nmax_stalls: x\n",
            1,
            "`max_stalls: x` is not a positive",
        ),
        (
            "max_time: 1h\non_stall: wait\n",
            1,
            "not `stop` or `continue`",
        ),
        (
            "max_time: 1h\nhandoff: all\n",
            1,
            "not `summary` or `reply`",
        ),
        (
            "max_time: 1h\npause: soon\n",
            1,
            "`pause: soon` is not a duration",
        ),
        ("max_time: 1h\ntotal_token_budget: lots\n", 1, "lots"),
        ("max_time: 1h\nmax_cost_usd: free\n", 1, "free"),
    ] {
        let (index, message) = parse(text).unwrap_err();
        assert_eq!(index, line, "{text}: {message}");
        assert!(message.contains(part), "{text}: {message}");
    }
}

#[test]
fn reads_the_name_of_the_fence() {
    assert_eq!(block_name("```loop:overnight"), Some("overnight"));
    assert_eq!(block_name("  ```loop: night "), Some("night"));
    assert_eq!(block_name("```budget:night"), None);
    assert!(check_name("over-night_2").is_ok());
    let error = check_name("over night").unwrap_err();
    assert!(error.contains("is not a loop block name"), "{error}");
}

#[test]
fn takes_the_block_of_loop_from_the_params() {
    let mut blocks = LoopBlocks::new();
    blocks.insert(
        "night".into(),
        LoopBlock::new("night", Duration::from_secs(60)),
    );

    let mut params = vec!["model=m".to_string(), "loop=night".into(), "task=x".into()];
    let block = take(&mut params, &blocks).unwrap().unwrap();
    assert_eq!(block.name, "night");
    assert_eq!(params, ["model=m", "task=x"]);

    let mut params = vec!["model=m".to_string()];
    assert_eq!(take(&mut params, &blocks).unwrap(), None);

    let mut params = vec!["loop=day".to_string()];
    let error = take(&mut params, &blocks).unwrap_err();
    assert_eq!(error, "loop block `day` is not defined in the job");

    let mut params = vec!["loop=night".to_string(), "loop=night".into()];
    assert_eq!(
        take(&mut params, &blocks).unwrap_err(),
        "`loop=` is set twice"
    );
}
