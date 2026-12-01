//! Compaction of the context: if the conversation of an agent gets longer
//! than `max_context=<n>` tokens, the loop replaces it with a summary.
//!
//! Before each request, the loop estimates the tokens of the conversation
//! with [`estimate_tokens`]. If the estimate is more than the limit, the
//! loop sends [`summary_request`] to the model at once, and goes on with
//! [`compacted`]: the system prompt, the task, and one user message with
//! the summary. Without `max_context=`, the loop never summarizes.
//!
//! [`ContextPolicy`] sets the limit and what the loop does at it: compact,
//! hand off or stop (`on_context_full=`). The limit is `context_threshold=`
//! percent of `context_window=` of the model profile, or `max_context=`,
//! the lower of the two.

use std::fmt;
use std::str::FromStr;

use super::{Message, openai};

/// The default of `context_threshold=`, in percent of `context_window=`.
pub const DEFAULT_CONTEXT_THRESHOLD: u8 = 80;

/// The default of `max_compactions=`.
pub const DEFAULT_MAX_COMPACTIONS: u32 = 5;

/// What an agent does when its context is over its limit, from
/// `on_context_full=<compact|handoff|stop>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnContextFull {
    /// Replace the conversation with a summary, and go on. The default.
    #[default]
    Compact,
    /// End the run with a summary of the work, for a next round.
    Handoff,
    /// Fail the run.
    Stop,
}

impl FromStr for OnContextFull {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        match value {
            "compact" => Ok(OnContextFull::Compact),
            "handoff" => Ok(OnContextFull::Handoff),
            "stop" => Ok(OnContextFull::Stop),
            _ => Err(format!(
                "`on_context_full={value}` is not `compact`, `handoff` or `stop`"
            )),
        }
    }
}

impl fmt::Display for OnContextFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            OnContextFull::Compact => "compact",
            OnContextFull::Handoff => "handoff",
            OnContextFull::Stop => "stop",
        })
    }
}

/// Reads `context_threshold=`: a whole percent from 1 to 100, with or
/// without `%`, as in `80%` or `80`.
pub fn parse_threshold(value: &str) -> Result<u8, String> {
    value
        .strip_suffix('%')
        .unwrap_or(value)
        .parse::<u8>()
        .ok()
        .filter(|percent| (1..=100).contains(percent))
        .ok_or_else(|| {
            format!("`context_threshold={value}` is not a percent from 1 to 100, as in `80%`")
        })
}

/// When the context of an agent is full, and what the agent does then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextPolicy {
    /// `context_window=` of the model profile.
    pub window: Option<u64>,
    /// `context_threshold=`, in percent of the window.
    pub threshold: u8,
    /// `max_context=`, a limit in tokens.
    pub max_context: Option<u64>,
    pub on_full: OnContextFull,
    /// The most compactions of one run.
    pub max_compactions: u32,
}

impl Default for ContextPolicy {
    fn default() -> Self {
        ContextPolicy {
            window: None,
            threshold: DEFAULT_CONTEXT_THRESHOLD,
            max_context: None,
            on_full: OnContextFull::Compact,
            max_compactions: DEFAULT_MAX_COMPACTIONS,
        }
    }
}

impl ContextPolicy {
    /// The limit of the context in tokens: `context_threshold=` percent of
    /// `context_window=`, or `max_context=`, the lower of the two. `None`
    /// if neither is set, and then the agent never acts on its context.
    pub fn limit(&self) -> Option<u64> {
        let of_window = self
            .window
            .map(|window| window * u64::from(self.threshold) / 100);
        match (of_window, self.max_context) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// The characters of one token in [`estimate_tokens`]. Atama has no
/// tokenizer, and many models use about 4 characters of English text for
/// one token.
pub const CHARS_PER_TOKEN: usize = 4;

/// The first line of the message that holds the summary.
pub const SUMMARY_HEADER: &str = "Summary of the work so far:";

/// The system prompt of the summary request.
pub const SUMMARY_PROMPT: &str = "You compress the conversation of an agent, so that the \
     agent can go on with its task with less context. Write a summary of the work so far: \
     what the agent did and found, the files that it read or changed, the commands that it \
     ran and their results, the errors, the feedback that it got, and what is left to do. \
     Keep names, paths, numbers, commands and error messages exactly. Do not add facts. Reply \
     with the summary only.";

/// The estimated tokens of `messages`: the characters of their JSON form,
/// divided by [`CHARS_PER_TOKEN`], rounded up.
pub fn estimate_tokens(messages: &[Message]) -> u64 {
    let chars: usize = messages
        .iter()
        .map(|message| openai::message_json(message).to_string().chars().count())
        .sum();
    chars.div_ceil(CHARS_PER_TOKEN) as u64
}

/// The estimated tokens of the next request with `messages`. If the server
/// sent the prompt tokens of the last request, `last_prompt` has them and
/// the number of messages of that request. The estimate is then those
/// tokens and the estimate of the messages after them, so it also counts
/// the tools and the format of the server. Else it is
/// [`estimate_tokens`] of all messages.
pub fn estimate_next(messages: &[Message], last_prompt: Option<(u64, usize)>) -> u64 {
    match last_prompt {
        Some((tokens, sent)) if sent <= messages.len() => {
            tokens + estimate_tokens(&messages[sent..])
        }
        _ => estimate_tokens(messages),
    }
}

/// The end of a run with `on_context_full=handoff`: the summary of the work
/// for the next round, and the context that was over its limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handoff {
    pub summary: String,
    /// The estimated tokens of the context.
    pub context_tokens: u64,
    pub limit: u64,
}

/// The messages after the system prompt and the task as text, one line or
/// block for each message: `assistant: <text>`, `call <name>: <arguments>`,
/// `result: <text>` and `user: <text>`.
pub fn transcript(messages: &[Message]) -> String {
    let mut lines = Vec::new();
    for message in messages {
        match message {
            Message::System(_) => {}
            Message::User(text) => lines.push(format!("user: {text}")),
            Message::Assistant(reply) => {
                if let Some(text) = reply.content.as_deref().filter(|text| !text.is_empty()) {
                    lines.push(format!("assistant: {text}"));
                }
                for call in &reply.tool_calls {
                    lines.push(format!("call {}: {}", call.name, call.arguments));
                }
            }
            Message::Tool { content, .. } => lines.push(format!("result: {content}")),
        }
    }
    lines.join("\n")
}

/// The messages of the summary request: `task` is the user prompt of the
/// agent, and `after` the messages after it.
pub fn summary_request(task: &str, after: &[Message]) -> [Message; 2] {
    [
        Message::System(SUMMARY_PROMPT.to_string()),
        Message::User(format!(
            "Task of the agent:\n{task}\n\nConversation after the task:\n{}",
            transcript(after)
        )),
    ]
}

/// The conversation after compaction: the system prompt and the task of
/// `conversation`, and one user message with `summary`.
pub fn compacted(conversation: &[Message], summary: &str) -> Vec<Message> {
    let mut messages = conversation[..2].to_vec();
    messages.push(Message::User(format!(
        "{SUMMARY_HEADER}\n{summary}\n\nGo on with the task."
    )));
    messages
}
