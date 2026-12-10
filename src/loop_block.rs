//! Loop blocks: the configuration of a long loop in a fenced block of the
//! job file.
//!
//! A ```` ```loop:<name> ```` block comes before the `# <name>` heading. An
//! agent action selects it with `loop=<name>`. Then Atama runs the action
//! again and again, in rounds, until the checks of the block pass (see
//! [`crate::long_loop`]). Each line is `<key>: <value>`. `success:` can also
//! have no value and a list of `- <item>` lines after it:
//!
//! ````markdown
//! ```loop:overnight
//! max_rounds: 40
//! max_time: 8h
//! success_check: cargo test --quiet
//! success:
//!   - All tests pass.
//!   - The README describes each new option.
//! ```
//! ````

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use crate::agent_loop_claude::options::parse_usd_cents;
use crate::agent_loop_openai_compat::agent_options::parse_duration;
use crate::profile::parse_count;
use crate::schema::{MAX_NAME_CHARS, is_name};

/// The default of `max_rounds:`.
pub const DEFAULT_MAX_ROUNDS: u32 = 10;

/// The default of `max_stalls:`.
pub const DEFAULT_MAX_STALLS: u32 = 3;

/// The keys of a loop block.
pub const KEYS: [&str; 11] = [
    "max_rounds",
    "max_time",
    "success_check",
    "success",
    "judge_model",
    "max_stalls",
    "on_stall",
    "total_token_budget",
    "max_cost_usd",
    "pause",
    "handoff",
];

/// What the loop does after `max_stalls` rounds in a row without progress,
/// from `on_stall:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnStall {
    /// Fail the loop. The default.
    #[default]
    Stop,
    /// Write a warning to the handoff, and start the next round.
    Continue,
}

/// What the handoff of a round has, from `handoff:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HandoffMode {
    /// A round that ends without a final reply asks the model for a
    /// summary of its work. The default.
    #[default]
    Summary,
    /// The handoff has the last reply or the error of the round only, and
    /// no extra request.
    Reply,
}

impl fmt::Display for HandoffMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            HandoffMode::Summary => "summary",
            HandoffMode::Reply => "reply",
        })
    }
}

/// The loop blocks of a job, by name.
pub type LoopBlocks = BTreeMap<String, LoopBlock>;

/// One ```` ```loop:<name> ```` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopBlock {
    pub name: String,
    /// The most rounds.
    pub max_rounds: u32,
    /// The most wall clock time of the whole loop. A block must set it.
    pub max_time: Duration,
    /// A bash command. Exit status 0 ends the loop with success.
    pub success_check: Option<String>,
    /// Criteria for the judge, as one text.
    pub success: Option<String>,
    /// The name of the profile of the judge.
    pub judge_model: Option<String>,
    /// The most rounds in a row without progress.
    pub max_stalls: u32,
    pub on_stall: OnStall,
    /// The most tokens of all rounds together.
    pub total_token_budget: Option<u64>,
    /// The most cost of all rounds of a `claude-agent` action, in cents.
    pub max_cost_cents: Option<u64>,
    /// The wait between two rounds.
    pub pause: Duration,
    pub handoff: HandoffMode,
}

impl LoopBlock {
    /// A block with the defaults, `max_time` and no checks. Tests use it.
    pub fn new(name: &str, max_time: Duration) -> Self {
        LoopBlock {
            name: name.to_string(),
            max_rounds: DEFAULT_MAX_ROUNDS,
            max_time,
            success_check: None,
            success: None,
            judge_model: None,
            max_stalls: DEFAULT_MAX_STALLS,
            on_stall: OnStall::Stop,
            total_token_budget: None,
            max_cost_cents: None,
            pause: Duration::ZERO,
            handoff: HandoffMode::Summary,
        }
    }

    /// Whether the block has a check of its own.
    pub fn has_checks(&self) -> bool {
        self.success_check.is_some() || self.success.is_some()
    }
}

/// The name of a loop block from its opening fence, as in `overnight` from
/// ```` ```loop:overnight ````. Returns `None` if the line is not such a
/// fence.
pub fn block_name(line: &str) -> Option<&str> {
    line.trim().strip_prefix("```loop:").map(str::trim)
}

/// Makes sure that `name`, from a ```` ```loop:<name> ```` fence, can name a
/// loop block.
pub fn check_name(name: &str) -> Result<(), String> {
    if is_name(name) {
        Ok(())
    } else {
        Err(format!(
            "`{name}` is not a loop block name, use 1 to {MAX_NAME_CHARS} letters, digits, `_` \
             or `-`, as in ```loop:overnight"
        ))
    }
}

/// Reads the lines of the block `name`.
///
/// Fails with the index of the line and a message if a key is unknown or
/// set twice, a value is invalid, an item does not follow `success:`, a key
/// has no value, or the block has no `max_time:`.
pub fn parse_block(name: &str, lines: &[&str]) -> Result<LoopBlock, (usize, String)> {
    // Each key, its index of line, its value, and the items of its list.
    let mut entries: Vec<(&str, usize, &str, Vec<&str>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(item) = line.strip_prefix("- ") {
            match entries.last_mut() {
                Some(("success", _, "", items)) => items.push(item.trim()),
                _ => {
                    return Err((
                        index,
                        format!("the item `{line}` needs `success:` with no value before it"),
                    ));
                }
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err((index, format!("expected `<key>: <value>`, found `{line}`")));
        };
        let key = key.trim();
        if !KEYS.contains(&key) {
            let keys: Vec<String> = KEYS.iter().map(|key| format!("`{key}`")).collect();
            return Err((
                index,
                format!(
                    "unknown key `{key}` in loop block `{name}`, expected {}",
                    keys.join(", ")
                ),
            ));
        }
        if entries.iter().any(|(other, ..)| *other == key) {
            return Err((index, format!("key `{key}` is set twice")));
        }
        entries.push((key, index, value.trim(), Vec::new()));
    }

    let mut block = LoopBlock::new(name, Duration::ZERO);
    let mut has_time = false;
    for (key, index, value, items) in entries {
        if value.is_empty() && items.is_empty() {
            return Err((index, format!("key `{key}` has no value")));
        }
        let at = |message: String| (index, message);
        match key {
            "max_rounds" => block.max_rounds = positive(key, value).map_err(at)?,
            "max_time" => {
                block.max_time = parse_duration(value)
                    .map_err(|_| at(format!("`max_time: {value}` is not a duration, expected a number and a unit as in `8h`")))?;
                has_time = true;
            }
            "success_check" => block.success_check = Some(value.to_string()),
            "success" if items.is_empty() => block.success = Some(value.to_string()),
            "success" => {
                let lines: Vec<String> = items.iter().map(|item| format!("- {item}")).collect();
                block.success = Some(lines.join("\n"));
            }
            "judge_model" => block.judge_model = Some(value.to_string()),
            "max_stalls" => block.max_stalls = positive(key, value).map_err(at)?,
            "on_stall" => {
                block.on_stall = match value {
                    "stop" => OnStall::Stop,
                    "continue" => OnStall::Continue,
                    _ => {
                        return Err(at(format!(
                            "`on_stall: {value}` is not `stop` or `continue`"
                        )));
                    }
                }
            }
            "total_token_budget" => {
                block.total_token_budget = Some(parse_count(key, value).map_err(at)?)
            }
            "max_cost_usd" => block.max_cost_cents = Some(parse_usd_cents(value).map_err(at)?),
            "pause" => block.pause = parse_pause(value).map_err(at)?,
            "handoff" => {
                block.handoff = match value {
                    "summary" => HandoffMode::Summary,
                    "reply" => HandoffMode::Reply,
                    _ => {
                        return Err(at(format!(
                            "`handoff: {value}` is not `summary` or `reply`"
                        )));
                    }
                }
            }
            _ => unreachable!("the keys are in KEYS"),
        }
    }
    if !has_time {
        return Err((
            lines.len(),
            format!(
                "loop block `{name}` needs `max_time:`, as in `max_time: 8h`, so that no loop \
                 runs forever"
            ),
        ));
    }
    Ok(block)
}

/// Reads `pause:`: `0s`, or a duration as in `10s`.
fn parse_pause(value: &str) -> Result<Duration, String> {
    if value == "0s" {
        return Ok(Duration::ZERO);
    }
    parse_duration(value).map_err(|_| {
        format!(
            "`pause: {value}` is not a duration, expected `0s` or a number and a unit as in `10s`"
        )
    })
}

/// Reads a whole number of 1 or more.
fn positive(key: &str, value: &str) -> Result<u32, String> {
    value
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("`{key}: {value}` is not a positive whole number"))
}

/// Removes the `loop=<name>` param from `params`, and returns the block that
/// it names. Returns `None` if the action has no `loop=`.
///
/// Fails if `blocks` has no block with that name, or `params` has `loop=`
/// twice.
pub fn take(params: &mut Vec<String>, blocks: &LoopBlocks) -> Result<Option<LoopBlock>, String> {
    let names: Vec<String> = params
        .iter()
        .filter_map(|param| param.strip_prefix("loop=").map(str::to_string))
        .collect();
    let [name] = names.as_slice() else {
        return match names.len() {
            0 => Ok(None),
            _ => Err("`loop=` is set twice".to_string()),
        };
    };
    params.retain(|param| !param.starts_with("loop="));
    blocks
        .get(name)
        .cloned()
        .map(Some)
        .ok_or_else(|| format!("loop block `{name}` is not defined in the job"))
}
