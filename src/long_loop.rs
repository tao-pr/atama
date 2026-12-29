//! The long loop: runs an agent action again and again, in rounds, until
//! the checks of its ```` ```loop:<name> ```` block pass (see
//! [`crate::loop_block`]).
//!
//! A round is one run of the action. Each round starts with a new context.
//! The input of a round is the input of the action and a handoff: a short
//! text that tells the round what the earlier rounds did and what the
//! checks said. So a loop can run for hours, and each round sees only the
//! task, the handoff and the current files.
//!
//! [`LongLoop::run`] runs the rounds. [`RoundOutcome`] is the end of one
//! round, and [`RoundLimits`] are the limits that the loop gives to it.

use std::collections::hash_map::DefaultHasher;
use std::fs::{self, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use regex::Regex;
use serde_json::json;

use crate::agent_loop_openai_compat::ChatClient;
use crate::agent_loop_openai_compat::Message;
use crate::agent_loop_openai_compat::agent_options::format_duration;
use crate::agent_loop_openai_compat::checks::{CheckResult, CommandCheck, FinalLoopCheck};
use crate::agent_loop_openai_compat::context::SUMMARY_HEADER;
use crate::agent_loop_openai_compat::judge::{Judge, SuccessJudge};
use crate::loop_block::{HandoffMode, LoopBlock, OnStall};
use crate::progress::{ActionProgress, AgentState};
use crate::sandbox::Sandbox;

/// The most characters of the handoff in the input of a round.
pub const MAX_HANDOFF_CHARS: usize = 8_000;

/// The header of the handoff in the input of a round.
pub const HANDOFF_HEADER: &str = "Progress of the earlier rounds:";

/// The path of the lock file of the long loops, in the working directory.
pub const LOCK_PATH: &str = ".atama/loop.lock";

/// The most files that the fingerprint of a directory without git reads.
pub const MAX_FINGERPRINT_FILES: usize = 10_000;

/// How one round ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoundOutcome {
    /// The agent gave its final reply, and the checks of the action passed.
    Done(String),
    /// The round ended without a final reply, but with a summary of its
    /// work: its context was full (`on_context_full=handoff`), or it used a
    /// limit and the loop asked for a summary (`handoff: summary`). `error`
    /// says why it ended.
    Handoff { summary: String, error: String },
    /// The round failed without a summary.
    Failed(String),
    /// The round failed with an error that a next round cannot fix, for
    /// example an invalid option or a missing API key. It ends the loop.
    Fatal(String),
}

/// The end of one round, and what it used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundResult {
    pub outcome: RoundOutcome,
    /// The tokens of the round, judge and summary requests included.
    pub tokens: u64,
    /// The cost of a `claude-agent` round in cents, if the server sent it.
    pub cost_cents: Option<u64>,
}

impl RoundResult {
    /// A round that used no tokens, as for an actor that is not an agent.
    pub fn from_result(result: Result<String, String>) -> Self {
        RoundResult {
            outcome: match result {
                Ok(output) => RoundOutcome::Done(output),
                Err(error) => RoundOutcome::Failed(error),
            },
            tokens: 0,
            cost_cents: None,
        }
    }

    /// The output of the round, or its error, for an action without a loop.
    pub fn into_result(self) -> Result<String, String> {
        match self.outcome {
            RoundOutcome::Done(output) => Ok(output),
            RoundOutcome::Handoff { error, .. }
            | RoundOutcome::Failed(error)
            | RoundOutcome::Fatal(error) => Err(error),
        }
    }
}

/// The limits that a long loop puts on one round. The default is an
/// action without a loop: no limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RoundLimits {
    /// Whether the round runs in a long loop. Then a full context ends the
    /// round with a handoff, unless the action sets `on_context_full=`.
    pub in_loop: bool,
    /// The time that the loop has left. The round uses the lower of this
    /// and its own `max_time=`.
    pub max_time: Option<Duration>,
    /// The tokens that the loop has left, from `total_token_budget:`.
    pub token_budget: Option<u64>,
    /// The cost in cents that the loop has left, from `max_cost_usd:`.
    pub max_cost_cents: Option<u64>,
    /// Whether a round that ends without a final reply asks for a summary.
    pub handoff: HandoffMode,
}

impl RoundLimits {
    /// The lower of `own` and the limit of the loop.
    pub fn cap<T: Ord + Copy>(own: Option<T>, of_loop: Option<T>) -> Option<T> {
        match (own, of_loop) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether a round that ends without a final reply asks the model for a
    /// summary of its work.
    pub fn wants_summary(&self) -> bool {
        self.in_loop && self.handoff == HandoffMode::Summary
    }
}

/// Runs one round of the action with its input, its limits and the debug
/// output, for [`LongLoop::run`].
pub type RoundFn<'r> = dyn FnMut(&str, RoundLimits, Option<&mut dyn Write>) -> RoundResult + 'r;

/// The handoff of one round.
#[derive(Debug, Clone)]
struct Entry {
    /// The whole text of the round.
    full: String,
    /// One line, for a handoff that is too long.
    short: String,
}

/// Runs the rounds of one action with a loop block.
///
/// The builder methods replace the parts of a loop, for tests: the judge,
/// the clock, the wait between rounds, the lock file and the fingerprint
/// of the working directory.
pub struct LongLoop<'a> {
    block: LoopBlock,
    /// The task of the action, for the judge.
    task: String,
    judge_client: Option<Box<dyn ChatClient + 'a>>,
    /// The sandbox of `success_check:`, if the agent has one.
    sandbox: Option<Arc<Sandbox>>,
    clock: Box<dyn Fn() -> Instant + 'a>,
    sleep: Box<dyn Fn(Duration) + 'a>,
    /// The lock file, or `None` for no lock.
    lock_path: Option<PathBuf>,
    /// A hash of the files of the working directory.
    fingerprint: Box<dyn Fn() -> u64 + 'a>,
    progress: ActionProgress,
}

impl<'a> LongLoop<'a> {
    /// A loop with the block `block`, for an action whose task is `task`.
    /// It uses the lock file [`LOCK_PATH`], and the fingerprint of the
    /// current directory (see [`fingerprint`]).
    pub fn new(block: LoopBlock, task: &str) -> Self {
        LongLoop {
            block,
            task: task.to_string(),
            judge_client: None,
            sandbox: None,
            clock: Box::new(Instant::now),
            sleep: Box::new(std::thread::sleep),
            lock_path: Some(PathBuf::from(LOCK_PATH)),
            fingerprint: Box::new(|| fingerprint(Path::new("."))),
            progress: ActionProgress::disabled(),
        }
    }

    /// The client of the judge of `success:`. The loop fails at the start
    /// if the block has `success:` and no judge.
    pub fn judge_client(mut self, client: impl ChatClient + 'a) -> Self {
        self.judge_client = Some(Box::new(client));
        self
    }

    /// Runs `success_check:` of the block in the sandbox of the agent,
    /// because the command can run files that the agent wrote. The stall
    /// detection then works without git (see [`file_fingerprint`]).
    pub fn sandbox(mut self, sandbox: Arc<Sandbox>) -> Self {
        self.sandbox = Some(sandbox);
        self.fingerprint = Box::new(|| file_fingerprint(Path::new(".")));
        self
    }

    pub fn clock(mut self, clock: impl Fn() -> Instant + 'a) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Replaces the wait of `pause:` between two rounds.
    pub fn sleep(mut self, sleep: impl Fn(Duration) + 'a) -> Self {
        self.sleep = Box::new(sleep);
        self
    }

    /// The lock file, or `None` for no lock.
    pub fn lock_path(mut self, path: Option<PathBuf>) -> Self {
        self.lock_path = path;
        self
    }

    /// Replaces the fingerprint of the working directory, for the stall
    /// detection.
    pub fn fingerprint(mut self, fingerprint: impl Fn() -> u64 + 'a) -> Self {
        self.fingerprint = Box::new(fingerprint);
        self
    }

    /// Reports each round, the stalls and the check failures to `progress`,
    /// and writes the handoff of each round to the run directory.
    pub fn progress(mut self, progress: ActionProgress) -> Self {
        self.progress = progress;
        self
    }

    /// Runs the rounds. `round` runs one round of the action with its input
    /// and its limits. `input` is the input of the action. Returns the
    /// output of the round whose checks passed.
    ///
    /// Without a check in the block, a round passes when it ends with
    /// [`RoundOutcome::Done`], so when the checks of the action pass.
    ///
    /// Fails after `max_rounds` rounds, at `max_time`, over
    /// `total_token_budget` or `max_cost_usd`, after `max_stalls` rounds in
    /// a row without progress with `on_stall: stop`, at a signal, at a
    /// [`RoundOutcome::Fatal`] round, or if another long loop holds the
    /// lock file.
    pub fn run(
        &mut self,
        input: &str,
        mut debug: Option<&mut dyn Write>,
        round: &mut RoundFn,
    ) -> Result<String, String> {
        let block = self.block.clone();
        let name = format!("loop `{}`", block.name);
        if block.success.is_some() && self.judge_client.is_none() {
            return Err(format!(
                "{name} has `success:`, but no judge: set `judge_model:` in the block"
            ));
        }
        // After a signal, Atama waits for the hold, so that the loop
        // removes its lock file. The lock goes first, then the hold.
        let _hold = crate::signals::hold();
        let _lock = match &self.lock_path {
            Some(path) => Some(LoopLock::acquire(path)?),
            None => None,
        };
        let start = (self.clock)();
        let deadline = start + block.max_time;
        let mut entries: Vec<Entry> = Vec::new();
        let mut tokens: u64 = 0;
        let mut cost: u64 = 0;
        let mut stalls: u32 = 0;
        let mut last_check: Option<String> = None;
        let mut last_files = (self.fingerprint)();
        let mut last_hash: Option<u64> = None;
        let failed = |why: &str, last_check: &Option<String>| {
            let check = last_check
                .as_ref()
                .map(|check| format!(". The last check: {check}"))
                .unwrap_or_default();
            format!("{name} {why}{check}")
        };

        for number in 1..=block.max_rounds {
            if crate::signals::stopping() {
                return Err(format!("{name} stopped by a signal"));
            }
            let now = (self.clock)();
            if now >= deadline {
                let why = format!("used its time of {}", format_duration(block.max_time));
                return Err(failed(&why, &last_check));
            }
            if let Some(budget) = block.total_token_budget
                && tokens >= budget
            {
                let why = format!("used {tokens} tokens, its budget is {budget}");
                return Err(failed(&why, &last_check));
            }
            if let Some(max) = block.max_cost_cents
                && cost >= max
            {
                let why = format!("used its cost of {}", usd(max));
                return Err(failed(&why, &last_check));
            }
            let elapsed = now.saturating_duration_since(start);
            let position = format!(
                "Round {number} of {}, {} of {}",
                block.max_rounds,
                format_duration(Duration::from_secs(elapsed.as_secs())),
                format_duration(block.max_time)
            );
            self.report_start(number, stalls, tokens);
            write_debug(&mut debug, &format!("=== {name}: {position} ==="));
            let round_input = round_input(input, &handoff_text(&entries, MAX_HANDOFF_CHARS));
            let limits = RoundLimits {
                in_loop: true,
                max_time: Some(deadline.saturating_duration_since(now)),
                token_budget: block.total_token_budget.map(|budget| budget - tokens),
                max_cost_cents: block.max_cost_cents.map(|max| max - cost),
                handoff: block.handoff,
            };
            let result = round(
                &round_input,
                limits,
                debug.as_mut().map(|out| &mut **out as &mut dyn Write),
            );
            tokens += result.tokens;
            cost += result.cost_cents.unwrap_or(0);
            let (output, summary, error) = match result.outcome {
                RoundOutcome::Done(output) => (Some(output), None, None),
                RoundOutcome::Handoff { summary, error } => (None, Some(summary), Some(error)),
                RoundOutcome::Failed(error) => (None, None, Some(error)),
                RoundOutcome::Fatal(error) => return Err(format!("{name}: {error}")),
            };
            // The checks run commands, and no command starts after a
            // signal.
            if crate::signals::stopping() {
                return Err(format!("{name} stopped by a signal"));
            }

            let check = self.check(
                output.as_deref(),
                summary.as_deref(),
                error.as_deref(),
                deadline,
            );
            tokens += check.tokens;
            if check.tokens > 0 {
                self.progress.usage(|usage| usage.tokens += check.tokens);
            }
            if check.failure.is_none() {
                write_debug(&mut debug, &format!("=== {name}: the checks passed ==="));
                self.progress.agent_event(
                    "loop_passed",
                    json!({"round": number, "tokens": tokens}),
                    |agent| agent.loop_tokens = Some(tokens),
                );
                return Ok(output.or(summary).unwrap_or_default());
            }
            let failure = check.failure.unwrap_or_default();
            write_debug(&mut debug, &format!("=== {name}: {failure}"));

            let files = (self.fingerprint)();
            let hash = check_hash(&failure);
            let stalled = last_hash == Some(hash) && files == last_files;
            stalls = if stalled { stalls + 1 } else { 0 };
            last_hash = Some(hash);
            last_files = files;
            last_check = Some(failure.clone());

            let mut full = format!("{position}.");
            let work = match (&output, &summary) {
                (Some(output), _) => format!("The final reply of the round:\n{output}"),
                (None, Some(summary)) => format!("The summary of the round:\n{summary}"),
                (None, None) => String::new(),
            };
            if !work.is_empty() {
                full.push_str(&format!("\n{work}"));
            }
            if let Some(error) = &error {
                full.push_str(&format!("\nThe round ended without a final reply: {error}"));
            }
            full.push_str(&format!("\nThe checks failed: {failure}"));
            if stalls > 0 {
                full.push_str(&format!(
                    "\nThe last {stalls} rounds made no progress. Try a different approach."
                ));
            }
            let short = format!("Round {number}: {}", first_line(&failure));
            self.progress.write_handoff(number, &full);
            entries.push(Entry { full, short });
            let report_stalls = stalls;
            self.progress.agent_event(
                "round_ended",
                json!({"round": number, "check": failure, "stalls": stalls, "tokens": tokens}),
                |agent| {
                    agent.set_last_check(&failure);
                    agent.stalls = report_stalls;
                    agent.loop_tokens = Some(tokens);
                },
            );

            if stalls >= block.max_stalls {
                match block.on_stall {
                    OnStall::Stop => {
                        let why = format!("made no progress in {stalls} rounds in a row");
                        return Err(failed(&why, &last_check));
                    }
                    OnStall::Continue => write_debug(
                        &mut debug,
                        &format!("=== {name}: no progress in {stalls} rounds in a row ==="),
                    ),
                }
            }
            if number < block.max_rounds && !block.pause.is_zero() {
                let left = deadline.saturating_duration_since((self.clock)());
                (self.sleep)(block.pause.min(left));
            }
        }
        let why = format!("used its {} rounds", block.max_rounds);
        Err(failed(&why, &last_check))
    }

    /// Runs the checks of the block on a round. Without a check in the
    /// block, the round passes if it has an output.
    fn check(
        &mut self,
        output: Option<&str>,
        summary: Option<&str>,
        error: Option<&str>,
        deadline: Instant,
    ) -> Checked {
        let mut checked = Checked {
            failure: None,
            tokens: 0,
        };
        if !self.block.has_checks() {
            if output.is_none() {
                checked.failure = Some(error.unwrap_or("the round failed").to_string());
            }
            return checked;
        }
        if let Some(command) = &self.block.success_check {
            let check = CommandCheck::new(command.clone())
                .with_deadline_time(Some(deadline))
                .with_sandbox(self.sandbox.clone());
            if let Err(error) = check.run() {
                checked.failure = Some(format!("the success check `{command}` failed: {error}"));
                return checked;
            }
        }
        let Some(criteria) = self.block.success.clone() else {
            return checked;
        };
        let Some(reply) = output else {
            checked.failure = Some(format!(
                "the round ended without a final reply, so the judge did not run: {}",
                error.unwrap_or_default()
            ));
            return checked;
        };
        let client = self
            .judge_client
            .as_deref_mut()
            .expect("run makes sure that a judge exists");
        client.set_deadline_time(Some(deadline));
        let mut judge = Judge::new(client);
        let messages: Vec<Message> = summary
            .map(|summary| Message::User(format!("{SUMMARY_HEADER}\n{summary}")))
            .into_iter()
            .collect();
        let result = SuccessJudge::new(&self.task, &criteria).check(reply, &mut judge, &messages);
        checked.tokens = judge.tokens.iter().flatten().sum();
        if let CheckResult::Retry { error, .. } = result {
            checked.failure = Some(format!(
                "the work does not meet the success criteria: {error}"
            ));
        }
        checked
    }

    /// Reports the start of round `number`. The state of the round before
    /// it goes away, but the loop keeps the agent, its profile and the last
    /// check failure.
    fn report_start(&self, number: u32, stalls: u32, tokens: u64) {
        let max_rounds = self.block.max_rounds;
        let time_limit = self.block.max_time.as_secs();
        self.progress
            .agent_event("round_started", json!({"round": number}), |agent| {
                *agent = AgentState {
                    agent: std::mem::take(&mut agent.agent),
                    profile: agent.profile.take(),
                    round: Some(number),
                    max_rounds: Some(max_rounds),
                    stalls,
                    loop_tokens: Some(tokens),
                    loop_time_limit_s: Some(time_limit),
                    last_check: agent.last_check.take(),
                    ..AgentState::default()
                };
            });
    }
}

/// The result of the checks of the block.
struct Checked {
    /// Why the checks failed, or `None` if they passed.
    failure: Option<String>,
    /// The tokens of the judge.
    tokens: u64,
}

fn write_debug(debug: &mut Option<&mut dyn Write>, text: &str) {
    if let Some(out) = debug.as_mut() {
        let _ = writeln!(out, "{text}");
    }
}

/// Writes cents as dollars, as in `$1.05`.
fn usd(cents: u64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    let mut cut: String = line.chars().take(200).collect();
    if line.chars().count() > 200 {
        cut.push_str("...");
    }
    cut
}

/// The input of a round: the input of the action, then the handoff under
/// [`HANDOFF_HEADER`]. Without a handoff, the input of the action.
pub fn round_input(input: &str, handoff: &str) -> String {
    if handoff.is_empty() {
        return input.to_string();
    }
    let input = input.trim_end();
    match input.is_empty() {
        true => format!("{HANDOFF_HEADER}\n{handoff}"),
        false => format!("{input}\n\n{HANDOFF_HEADER}\n{handoff}"),
    }
}

/// The handoff of the earlier rounds, at most `max` characters. If the
/// whole text of each round is too long, the oldest rounds get one line
/// each. If that is still too long, the oldest rounds go away, and the
/// handoff says how many. The last round always keeps its end.
fn handoff_text(entries: &[Entry], max: usize) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let join = |parts: &[&str]| parts.join("\n\n");
    let mut parts: Vec<&str> = entries.iter().map(|entry| entry.full.as_str()).collect();
    let last = parts.len() - 1;
    for index in 0..last {
        if join(&parts).chars().count() <= max {
            return join(&parts);
        }
        parts[index] = entries[index].short.as_str();
    }
    let mut first = 0;
    let mut text = join(&parts);
    while text.chars().count() > max && first < last {
        first += 1;
        let note = format!("[{first} earlier rounds are left out]");
        let mut kept: Vec<&str> = vec![note.as_str()];
        kept.extend_from_slice(&parts[first..]);
        text = join(&kept);
    }
    let count = text.chars().count();
    if count > max {
        text = text.chars().skip(count - max).collect();
    }
    text
}

static TIMES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b\d+(\.\d+)?\s*(ns|µs|us|ms|s|sec|secs|seconds?|m|min|mins|minutes?|h)\b|\b\d{1,2}:\d{2}(:\d{2})?(\.\d+)?\b",
    )
    .expect("the regex is valid")
});

/// The hash of the failure of the checks, without the numbers that look like
/// durations or times of day, because they change in each run of a test.
pub fn check_hash(failure: &str) -> u64 {
    let text = TIMES.replace_all(failure, "<time>");
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A hash of the state of the files in `dir`, for the stall detection.
///
/// In a git repository, it hashes `git status --porcelain`, `git diff HEAD`,
/// and the size and the modification time of each untracked file. Else, it
/// hashes the path, the size and the modification time of each file below
/// `dir`, at most [`MAX_FINGERPRINT_FILES`] files. It leaves out the
/// directories `.git`, `.atama`, `.sandbox` and `target`.
pub fn fingerprint(dir: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| output.stdout)
    };
    if let Some(status) = git(&["status", "--porcelain=v1", "-uall"]) {
        let status = String::from_utf8_lossy(&status);
        for line in status.lines() {
            let path = line.get(3..).unwrap_or_default();
            if skipped(Path::new(path)) {
                continue;
            }
            line.hash(&mut hasher);
            if line.starts_with("??") {
                metadata_hash(&dir.join(path), &mut hasher);
            }
        }
        git(&["diff", "HEAD"])
            .or_else(|| git(&["diff"]))
            .unwrap_or_default()
            .hash(&mut hasher);
        return hasher.finish();
    }
    file_fingerprint(dir)
}

/// The fingerprint of the files of `dir` without git, from the size and the
/// time of change of each file. An agent in a sandbox can write
/// `.git/config`, which can make git run a program outside the sandbox. So a
/// loop with a sandbox uses only this function.
pub fn file_fingerprint(dir: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut files = 0;
    while let Some(next) = stack.pop() {
        let Ok(entries) = fs::read_dir(&next) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        entries.sort();
        for path in entries {
            let relative = path.strip_prefix(dir).unwrap_or(&path);
            if skipped(relative) {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            files += 1;
            if files > MAX_FINGERPRINT_FILES {
                return hasher.finish();
            }
            relative.hash(&mut hasher);
            metadata_hash(&path, &mut hasher);
        }
    }
    hasher.finish()
}

/// Whether the fingerprint leaves out `path`, a path relative to the
/// directory.
fn skipped(path: &Path) -> bool {
    path.components().next().is_some_and(|first| {
        matches!(
            first.as_os_str().to_str(),
            Some(".git" | ".atama" | ".sandbox" | "target")
        )
    })
}

fn metadata_hash(path: &Path, hasher: &mut DefaultHasher) {
    if let Ok(metadata) = fs::metadata(path) {
        metadata.len().hash(hasher);
        if let Ok(modified) = metadata.modified()
            && let Ok(since) = modified.duration_since(UNIX_EPOCH)
        {
            since.as_nanos().hash(hasher);
        }
    }
}

/// The lock file of a long loop. Only one long loop can run in a working
/// directory at a time. Dropping the lock removes the file.
#[derive(Debug)]
pub struct LoopLock {
    path: PathBuf,
}

impl LoopLock {
    /// Writes the PID of this process to `path`. A lock of a process that
    /// does not exist goes away first.
    ///
    /// Fails if a process that exists holds the lock, or the file cannot be
    /// written.
    pub fn acquire(path: &Path) -> Result<LoopLock, String> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)
                .map_err(|err| format!("cannot make `{}`: {err}", parent.display()))?;
        }
        for _ in 0..2 {
            match OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut file) => {
                    write!(file, "{}", std::process::id())
                        .map_err(|err| format!("cannot write `{}`: {err}", path.display()))?;
                    return Ok(LoopLock {
                        path: path.to_path_buf(),
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let text = fs::read_to_string(path).unwrap_or_default();
                    match text.trim().parse::<u32>() {
                        Ok(pid) if crate::progress::process_alive(pid) => {
                            return Err(format!(
                                "another long loop runs in this directory: the process {pid} \
                                 holds `{}`",
                                path.display()
                            ));
                        }
                        // A lock of a dead process, or a file that is not a
                        // lock.
                        _ => {
                            let _ = fs::remove_file(path);
                        }
                    }
                }
                Err(err) => return Err(format!("cannot make `{}`: {err}", path.display())),
            }
        }
        Err(format!("cannot take the lock `{}`", path.display()))
    }
}

impl Drop for LoopLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
