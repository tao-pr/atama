//! Tests of the long loop (`src/long_loop.rs`). Each round is a closure, so
//! no test calls a model. The judge is a scripted `ChatClient`.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::DateTime;
use serde_json::Value;

use atama::agent_loop_openai_compat::{ChatClient, Message, Reply, Tool};
use atama::long_loop::{
    HANDOFF_HEADER, LongLoop, LoopLock, MAX_HANDOFF_CHARS, RoundLimits, RoundOutcome, RoundResult,
    check_hash, fingerprint, round_input,
};
use atama::loop_block::{HandoffMode, LoopBlock, OnStall};
use atama::progress::{EVENTS_FILE, STATE_FILE};
use atama::{Progress, parse_job};

/// A new, empty directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atama-long-loop-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn block(max_rounds: u32) -> LoopBlock {
    let mut block = LoopBlock::new("night", Duration::from_secs(3600));
    block.max_rounds = max_rounds;
    block
}

fn done(output: &str) -> RoundResult {
    RoundResult {
        outcome: RoundOutcome::Done(output.into()),
        tokens: 0,
        cost_cents: None,
    }
}

fn failed(error: &str) -> RoundResult {
    RoundResult {
        outcome: RoundOutcome::Failed(error.into()),
        tokens: 0,
        cost_cents: None,
    }
}

/// A loop without a lock file, with a fingerprint that changes each time,
/// so that no round stalls.
fn new_loop(block: LoopBlock) -> LongLoop<'static> {
    let count = Cell::new(0);
    LongLoop::new(block, "Fix the tests.")
        .lock_path(None)
        .fingerprint(move || {
            count.set(count.get() + 1);
            count.get()
        })
}

/// Runs `long_loop` with the rounds of `script`, in order, and returns the
/// result and the input and the limits of each round.
fn run_script(
    long_loop: &mut LongLoop,
    input: &str,
    script: Vec<RoundResult>,
) -> (Result<String, String>, Vec<(String, RoundLimits)>) {
    let mut script: VecDeque<RoundResult> = script.into();
    let mut rounds = Vec::new();
    let result = long_loop.run(input, None, &mut |input, limits, _| {
        rounds.push((input.to_string(), limits));
        script.pop_front().expect("the script has a round")
    });
    (result, rounds)
}

#[test]
fn ends_when_the_success_check_passes() {
    let dir = temp_dir("check");
    let marker = dir.join("done");
    let mut block = block(5);
    block.success_check = Some(format!("test -f {}", marker.display()));
    let mut long_loop = new_loop(block);
    let mut round = 0;
    let mut inputs = Vec::new();
    let result = long_loop.run("the input", None, &mut |input, limits, _| {
        round += 1;
        inputs.push(input.to_string());
        assert!(limits.in_loop);
        assert_eq!(limits.handoff, HandoffMode::Summary);
        if round == 2 {
            fs::write(&marker, "").unwrap();
        }
        done(&format!("reply {round}"))
    });
    assert_eq!(result.unwrap(), "reply 2");
    assert_eq!(inputs[0], "the input");
    let second = &inputs[1];
    assert!(
        second.starts_with(&format!(
            "the input\n\n{HANDOFF_HEADER}\nRound 1 of 5, 0s of 1h."
        )),
        "{second}"
    );
    assert!(
        second.contains("The final reply of the round:\nreply 1"),
        "{second}"
    );
    assert!(
        second.contains(&format!(
            "The checks failed: the success check `test -f {}` failed",
            marker.display()
        )),
        "{second}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn without_a_check_of_the_block_a_round_with_an_output_passes() {
    let mut long_loop = new_loop(block(5));
    let handoff = RoundResult {
        outcome: RoundOutcome::Handoff {
            summary: "I fixed one test.".into(),
            error: "the context is full".into(),
        },
        tokens: 0,
        cost_cents: None,
    };
    let (result, rounds) = run_script(
        &mut long_loop,
        "",
        vec![failed("used 10 steps"), handoff, done("all done")],
    );
    assert_eq!(result.unwrap(), "all done");
    assert_eq!(rounds.len(), 3);
    assert_eq!(rounds[0].0, "");
    let second = &rounds[1].0;
    assert!(
        second.starts_with(&format!("{HANDOFF_HEADER}\nRound 1 of 5")),
        "{second}"
    );
    assert!(
        second.contains("The round ended without a final reply: used 10 steps"),
        "{second}"
    );
    let third = &rounds[2].0;
    assert!(
        third.contains("The summary of the round:\nI fixed one test."),
        "{third}"
    );
    assert!(
        third.contains("The checks failed: the context is full"),
        "{third}"
    );
}

#[test]
fn fails_after_max_rounds_with_the_last_check() {
    let mut long_loop = new_loop(block(2));
    let (result, rounds) = run_script(&mut long_loop, "", vec![failed("first"), failed("second")]);
    assert_eq!(
        result.unwrap_err(),
        "loop `night` used its 2 rounds. The last check: second"
    );
    assert_eq!(rounds.len(), 2);
}

#[test]
fn a_fatal_round_ends_the_loop() {
    let mut long_loop = new_loop(block(5));
    let fatal = RoundResult {
        outcome: RoundOutcome::Fatal("`model=` is missing".into()),
        tokens: 0,
        cost_cents: None,
    };
    let (result, rounds) = run_script(&mut long_loop, "", vec![fatal]);
    assert_eq!(result.unwrap_err(), "loop `night`: `model=` is missing");
    assert_eq!(rounds.len(), 1);
}

#[test]
fn stops_at_the_time_limit_and_gives_each_round_the_time_left() {
    let start = Instant::now();
    let now = Rc::new(Cell::new(start));
    let clock = now.clone();
    let mut block = block(10);
    block.max_time = Duration::from_secs(100);
    let mut long_loop = new_loop(block).clock(move || clock.get());
    let mut limits = Vec::new();
    let result = long_loop.run("", None, &mut |_, round_limits, _| {
        limits.push(round_limits.max_time.unwrap());
        now.set(now.get() + Duration::from_secs(40));
        failed("not yet")
    });
    assert_eq!(
        result.unwrap_err(),
        "loop `night` used its time of 100s. The last check: not yet"
    );
    assert_eq!(
        limits,
        [
            Duration::from_secs(100),
            Duration::from_secs(60),
            Duration::from_secs(20)
        ]
    );
}

#[test]
fn stops_at_the_total_token_budget() {
    let mut block = block(10);
    block.total_token_budget = Some(100);
    let mut long_loop = new_loop(block);
    let round = || RoundResult {
        outcome: RoundOutcome::Failed("not yet".into()),
        tokens: 60,
        cost_cents: None,
    };
    let (result, rounds) = run_script(&mut long_loop, "", vec![round(), round()]);
    assert_eq!(
        result.unwrap_err(),
        "loop `night` used 120 tokens, its budget is 100. The last check: not yet"
    );
    let budgets: Vec<Option<u64>> = rounds
        .iter()
        .map(|(_, limits)| limits.token_budget)
        .collect();
    assert_eq!(budgets, [Some(100), Some(40)]);
}

#[test]
fn stops_at_the_cost_limit() {
    let mut block = block(10);
    block.max_cost_cents = Some(150);
    let mut long_loop = new_loop(block);
    let round = || RoundResult {
        outcome: RoundOutcome::Failed("not yet".into()),
        tokens: 0,
        cost_cents: Some(100),
    };
    let (result, rounds) = run_script(&mut long_loop, "", vec![round(), round()]);
    assert_eq!(
        result.unwrap_err(),
        "loop `night` used its cost of $1.50. The last check: not yet"
    );
    let costs: Vec<Option<u64>> = rounds
        .iter()
        .map(|(_, limits)| limits.max_cost_cents)
        .collect();
    assert_eq!(costs, [Some(150), Some(50)]);
}

#[test]
fn stops_after_max_stalls_rounds_without_progress() {
    let mut block = block(10);
    block.max_stalls = 2;
    let mut long_loop = new_loop(block).fingerprint(|| 7);
    let script = (0..4)
        .map(|n| failed(&format!("3 tests failed, finished in {n}.5s")))
        .collect();
    let (result, rounds) = run_script(&mut long_loop, "", script);
    let error = result.unwrap_err();
    assert!(
        error.starts_with("loop `night` made no progress in 2 rounds in a row. The last check:"),
        "{error}"
    );
    // Round 1 has nothing to compare with, rounds 2 and 3 stall.
    assert_eq!(rounds.len(), 3);
    assert!(
        rounds[2]
            .0
            .contains("The last 1 rounds made no progress. Try a different approach.")
    );
}

#[test]
fn a_change_of_the_files_or_of_the_check_is_progress() {
    let mut block = block(4);
    block.max_stalls = 1;
    let files = Cell::new(0);
    let mut long_loop = new_loop(block).fingerprint(move || {
        files.set(files.get() + 1);
        // The files change in round 2 only.
        if files.get() == 3 { 1 } else { 0 }
    });
    let (result, rounds) = run_script(
        &mut long_loop,
        "",
        vec![failed("a"), failed("a"), failed("b"), failed("b")],
    );
    let error = result.unwrap_err();
    assert!(error.contains("made no progress in 1 rounds"), "{error}");
    assert_eq!(rounds.len(), 4);
}

#[test]
fn on_stall_continue_goes_on() {
    let mut block = block(3);
    block.max_stalls = 1;
    block.on_stall = OnStall::Continue;
    let mut long_loop = new_loop(block).fingerprint(|| 7);
    let (result, rounds) = run_script(
        &mut long_loop,
        "",
        vec![failed("x"), failed("x"), failed("x")],
    );
    assert!(result.unwrap_err().contains("used its 3 rounds"));
    assert_eq!(rounds.len(), 3);
}

#[test]
fn waits_the_pause_between_rounds() {
    let mut block = block(3);
    block.pause = Duration::from_secs(10);
    let waits = Rc::new(RefCell::new(Vec::new()));
    let recorded = waits.clone();
    let mut long_loop = new_loop(block).sleep(move |pause| recorded.borrow_mut().push(pause));
    let (result, _) = run_script(
        &mut long_loop,
        "",
        vec![failed("x"), failed("y"), failed("z")],
    );
    assert!(result.is_err());
    // No wait after the last round.
    assert_eq!(
        *waits.borrow(),
        [Duration::from_secs(10), Duration::from_secs(10)]
    );
}

/// A judge that gives scripted verdicts, and records each question.
struct Judge {
    verdicts: VecDeque<&'static str>,
    questions: Rc<RefCell<Vec<String>>>,
}

impl ChatClient for Judge {
    fn chat(&mut self, _: &[Message], _: &[Box<dyn Tool>]) -> Result<Reply, String> {
        unreachable!("the judge has no tools")
    }

    fn chat_without_tools(
        &mut self,
        messages: &[Message],
        _: Option<&atama::schema::OutputSchema>,
    ) -> Result<Reply, String> {
        if let Message::User(question) = &messages[1] {
            self.questions.borrow_mut().push(question.clone());
        }
        Ok(Reply {
            content: Some(self.verdicts.pop_front().unwrap().to_string()),
            tokens: Some(7),
            ..Default::default()
        })
    }
}

#[test]
fn the_judge_decides_with_the_criteria() {
    let mut block = block(5);
    block.success = Some("- The README is good.".into());
    block.total_token_budget = Some(1000);
    let questions = Rc::new(RefCell::new(Vec::new()));
    let judge = Judge {
        verdicts: [
            r#"{"pass": false, "reason": "The README has no example."}"#,
            r#"{"pass": true, "reason": "ok"}"#,
        ]
        .into(),
        questions: questions.clone(),
    };
    let mut long_loop = new_loop(block).judge_client(judge);
    let (result, rounds) = run_script(
        &mut long_loop,
        "",
        vec![failed("no reply"), done("draft"), done("final")],
    );
    assert_eq!(result.unwrap(), "final");
    // The judge does not run on a round without a reply.
    assert_eq!(questions.borrow().len(), 2);
    assert!(questions.borrow()[0].contains("Task:\nFix the tests."));
    assert!(questions.borrow()[0].contains("- The README is good."));
    assert!(
        rounds[1]
            .0
            .contains("the round ended without a final reply, so the judge did not run")
    );
    assert!(
        rounds[2]
            .0
            .contains("the work does not meet the success criteria: The README has no example.")
    );
    // The tokens of the judge count in the budget of the loop.
    assert_eq!(rounds[2].1.token_budget, Some(1000 - 7));
}

#[test]
fn success_needs_a_judge() {
    let mut block = block(5);
    block.success = Some("good".into());
    let mut long_loop = new_loop(block);
    let (result, rounds) = run_script(&mut long_loop, "", vec![]);
    assert!(result.unwrap_err().contains("has `success:`, but no judge"));
    assert!(rounds.is_empty());
}

#[test]
fn the_handoff_has_a_limit() {
    let rounds_count = 50;
    let mut long_loop = new_loop(block(rounds_count));
    let script = (0..rounds_count)
        .map(|n| failed(&format!("{n}{}", "x".repeat(3000))))
        .collect();
    let (result, rounds) = run_script(&mut long_loop, "", script);
    assert!(result.is_err());
    for (input, _) in &rounds {
        let handoff = input
            .strip_prefix(&format!("{HANDOFF_HEADER}\n"))
            .unwrap_or(input);
        assert!(
            handoff.chars().count() <= MAX_HANDOFF_CHARS,
            "{}",
            handoff.len()
        );
    }
    // The oldest rounds get one line each.
    let third = &rounds[2].0;
    assert!(third.contains("Round 1: 0xxx"), "{third}");
    assert!(third.contains("Round 2 of 50"), "{third}");
    // Then they are left out, and the last round keeps its whole text.
    let last = &rounds[49].0;
    assert!(last.contains("earlier rounds are left out]"), "{last}");
    assert!(last.contains("Round 49 of 50"), "{last}");
    assert!(!last.contains("Round 1: 0xxx"), "{last}");
}

#[test]
fn makes_the_input_of_a_round() {
    assert_eq!(round_input("input", ""), "input");
    assert_eq!(
        round_input("input\n", "h"),
        format!("input\n\n{HANDOFF_HEADER}\nh")
    );
    assert_eq!(round_input("", "h"), format!("{HANDOFF_HEADER}\nh"));
}

#[test]
fn the_check_hash_ignores_times() {
    assert_eq!(
        check_hash("test result: FAILED. finished in 0.12s"),
        check_hash("test result: FAILED. finished in 3.40s")
    );
    assert_eq!(
        check_hash("at 10:02:03 it failed"),
        check_hash("at 11:15:59 it failed")
    );
    assert_ne!(check_hash("2 tests failed"), check_hash("3 tests failed"));
}

#[test]
fn the_fingerprint_changes_with_the_files() {
    let dir = temp_dir("fingerprint");
    fs::write(dir.join("a.txt"), "a").unwrap();
    let first = fingerprint(&dir);
    assert_eq!(fingerprint(&dir), first);
    // The state of Atama is not work.
    fs::create_dir_all(dir.join(".atama")).unwrap();
    fs::write(dir.join(".atama/loop.lock"), "1").unwrap();
    assert_eq!(fingerprint(&dir), first);
    fs::write(dir.join("b.txt"), "b").unwrap();
    let second = fingerprint(&dir);
    assert_ne!(second, first);
    // A file in a subdirectory counts, a file in `target` does not.
    fs::create_dir_all(dir.join("src/deep")).unwrap();
    fs::write(dir.join("src/deep/c.txt"), "c").unwrap();
    let third = fingerprint(&dir);
    assert_ne!(third, second);
    fs::create_dir_all(dir.join("target")).unwrap();
    fs::write(dir.join("target/out"), "o").unwrap();
    assert_eq!(fingerprint(&dir), third);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_fingerprint_of_a_git_repository_uses_git() {
    let dir = temp_dir("fingerprint-git");
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(args)
            .output()
            .is_ok_and(|output| output.status.success())
    };
    if !git(&["init", "-q"]) {
        // No git on this machine.
        return;
    }
    fs::write(dir.join("a.txt"), "a").unwrap();
    let first = fingerprint(&dir);
    assert_eq!(fingerprint(&dir), first);
    fs::create_dir_all(dir.join(".atama")).unwrap();
    fs::write(dir.join(".atama/state"), "x").unwrap();
    assert_eq!(fingerprint(&dir), first);
    // An untracked file that changes is progress.
    fs::write(dir.join("a.txt"), "ab").unwrap();
    let second = fingerprint(&dir);
    assert_ne!(second, first);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_one_loop_holds_the_lock() {
    let dir = temp_dir("lock");
    let path = dir.join(".atama/loop.lock");
    let lock = LoopLock::acquire(&path).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        std::process::id().to_string()
    );
    let error = LoopLock::acquire(&path).unwrap_err();
    assert!(
        error.starts_with("another long loop runs in this directory"),
        "{error}"
    );

    let mut long_loop = new_loop(block(3)).lock_path(Some(path.clone()));
    let (result, rounds) = run_script(&mut long_loop, "", vec![]);
    assert!(result.unwrap_err().contains("another long loop"));
    assert!(rounds.is_empty());

    drop(lock);
    assert!(!path.exists());
    // The lock of a process that does not exist goes away.
    fs::write(&path, "4000000").unwrap();
    let lock = LoopLock::acquire(&path).unwrap();
    drop(lock);
    // The loop releases the lock when it ends.
    let mut long_loop = new_loop(block(1)).lock_path(Some(path.clone()));
    let (result, _) = run_script(&mut long_loop, "", vec![done("ok")]);
    assert_eq!(result.unwrap(), "ok");
    assert!(!path.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reports_the_rounds_and_writes_the_handoffs() {
    let dir = temp_dir("progress");
    let job = parse_job("# Job\n## Fix\n- actions:\n  - mock\n").unwrap();
    let now = DateTime::parse_from_rfc3339("2026-12-07T09:00:00+01:00").unwrap();
    let progress =
        Progress::start_with(&dir, &job, "job.md", 20, 7, Arc::new(move || now)).unwrap();
    progress.pass_started(0);
    progress.task_started(0, 1);
    let action = progress.action(0, 0);
    action.start();
    let run_dir = progress.dir().unwrap().to_path_buf();

    let mut long_loop = new_loop(block(3)).progress(action.clone());
    let mut script: VecDeque<RoundResult> = vec![failed("first"), done("ok")].into();
    let mut seen = Vec::new();
    let result = long_loop.run("", None, &mut |_, _, _| {
        let round = script.pop_front().unwrap();
        action.agent(|agent| agent.agent = "coder".into());
        seen.push(());
        round
    });
    assert_eq!(result.unwrap(), "ok");
    progress.flush();

    let state: Value =
        serde_json::from_str(&fs::read_to_string(run_dir.join(STATE_FILE)).unwrap()).unwrap();
    let agent = &state["tasks"][0]["actions"][0]["agent"];
    assert_eq!(agent["agent"], "coder");
    assert_eq!(agent["round"], 2);
    assert_eq!(agent["max_rounds"], 3);
    assert_eq!(agent["loop_time_limit_s"], 3600);
    assert_eq!(agent["last_check"], "first");
    let events = fs::read_to_string(run_dir.join(EVENTS_FILE)).unwrap();
    assert_eq!(events.matches("\"round_started\"").count(), 2);
    assert_eq!(events.matches("\"round_ended\"").count(), 1);
    assert_eq!(events.matches("\"loop_passed\"").count(), 1);
    let handoff = fs::read_to_string(run_dir.join("handoff-1-1-1.md")).unwrap();
    assert!(handoff.starts_with("Round 1 of 3"), "{handoff}");
    assert!(handoff.contains("The checks failed: first"), "{handoff}");
    drop(progress);
    drop(action);
    drop(long_loop);
    let _ = fs::remove_dir_all(dir);
}
