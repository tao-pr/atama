//! The OpenAI compatible agent loop that an
//! [`Actor::AgentTool`](crate::Actor::AgentTool) action runs.
//!
//! The loop does not depend on a model. It talks to the model through a
//! [`ChatClient`], and [`openai::OpenAiClient`] works with any server that
//! has an OpenAI compatible `/chat/completions` endpoint. Each step sends the
//! conversation to the model. If the model asks for tool calls, the loop runs
//! them and sends the results back. If the model replies without tool calls,
//! that reply is the output of the loop.
//!
//! # Compatible servers
//!
//! Compatibility is a property of the server, not of the model. Any model on
//! one of these servers works with the loop if the model supports tool calls.
//! In a model profile of the job (see [`crate::profile`]), set `base_url=`
//! to the base URL, and `model=` to a model identifier of that server. These
//! URLs are examples
//! from the providers' documentation. Make sure that they are current before
//! you use them.
//!
//! | Server | Base URL | Notes |
//! | --- | --- | --- |
//! | OpenAI | `https://api.openai.com/v1` | The default base URL. |
//! | Anthropic (Claude) | `https://api.anthropic.com/v1` | Does not return thinking and has no prompt caching. Anthropic calls it a layer to test and compare models, not for production. |
//! | Google Gemini | `https://generativelanguage.googleapis.com/v1beta/openai` | |
//! | Mistral | `https://api.mistral.ai/v1` | |
//! | xAI (Grok) | `https://api.x.ai/v1` | |
//! | DeepSeek | `https://api.deepseek.com/v1` | |
//! | Groq | `https://api.groq.com/openai/v1` | Hosts open-weight models. |
//! | Together AI | `https://api.together.xyz/v1` | Hosts open-weight models. |
//! | OpenRouter | `https://openrouter.ai/api/v1` | Routes to models of many providers. |
//! | Ollama | `http://localhost:11434/v1` | Local. Needs no API key. |
//! | LM Studio | `http://localhost:1234/v1` | Local. Needs no API key. |
//! | vLLM | `http://localhost:8000/v1` | Local. The key is optional. |
//! | llama.cpp (`llama-server`) | `http://localhost:8080/v1` | Local. Start it with `--jinja` to turn on tool calls. |
//!
//! A local port is the server's default port. If you start the server on a
//! different port, change the URL.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::actor::AgentType;
use crate::budget_block::BudgetBlock;
use crate::profile::ModelProfile;
use crate::progress::ActionProgress;
use crate::protect::Protect;
use crate::sandbox::Sandbox;
use crate::schema::{self, OutputSchema};
use crate::tools::{Approver, Autonomy, DenyApprover, OnAsk, PromptApprover};

pub mod agent_options;
pub mod budget;
pub mod checks;
pub mod context;
pub mod judge;
pub mod openai;
pub mod tools;

use agent_options::{
    AgentConfig, DEFAULT_AUTONOMY, DEFAULT_MAX_STEPS, DEFAULT_MAX_VIOLATIONS, ToolGuard,
    format_duration,
};
use budget::{ContextStop, RunBudget, StopReason};
use checks::{CommandCheck, FinalLoopCheck, Rejection, SchemaCheck};
use context::{ContextPolicy, Handoff, OnContextFull};
use judge::{Judge, SuccessJudge};

use crate::long_loop::{RoundLimits, RoundOutcome, RoundResult};

/// One message of the conversation with the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Instructions for the model.
    System(String),
    /// The task.
    User(String),
    /// A reply from the model.
    Assistant(Reply),
    /// The result of a tool call.
    Tool {
        /// The `id` of the [`ToolCall`] that this result answers.
        call_id: String,
        content: String,
    },
}

/// A reply from the model: text, tool calls, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    /// The tokens of the request and the reply together, from
    /// `usage.total_tokens` of the response. `None` if the server does not
    /// send them.
    pub tokens: Option<u64>,
    /// The tokens of the request alone, from `usage.prompt_tokens`. The
    /// loop uses it to estimate the context of the next request. `None` if
    /// the server does not send them.
    pub prompt_tokens: Option<u64>,
}

/// A request from the model to run a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    /// Name of the tool.
    pub name: String,
    /// Arguments as a JSON object, in text form.
    pub arguments: String,
}

/// A tool that the model can call. The trait is in the shared tool layer,
/// [`crate::tools`], so that every agent loop can use the same tools.
pub use crate::tools::Tool;

/// A chat model that can call tools.
pub trait ChatClient {
    /// Sends the conversation and the available tools, and returns the
    /// model's next reply.
    fn chat(&mut self, messages: &[Message], tools: &[Box<dyn Tool>]) -> Result<Reply, String>;

    /// Sends a request aside from the conversation of the agent: without
    /// tools and without the output schema of the agent. If `format` is set,
    /// it asks for a reply that matches it. The judges (see
    /// [`judge::Judge`]) and the summary of the context use it. The default
    /// sends the messages with [`ChatClient::chat`].
    fn chat_without_tools(
        &mut self,
        messages: &[Message],
        _format: Option<&OutputSchema>,
    ) -> Result<Reply, String> {
        self.chat(messages, &[])
    }

    /// Sets the end of the time limit of the run. A request that still waits
    /// at this time ends with an error. The default does nothing.
    fn set_deadline_time(&mut self, _deadline_time: Option<Instant>) {}
}

/// Runs one agent of a given type until it finishes its work.
pub struct AgentToolLoop<'a> {
    agent: AgentType,
    tools: Vec<Box<dyn Tool>>,
    max_steps: u32,
    /// The most iterations of one run. 1 for `coder` and `summarizer`.
    max_iterations: u32,
    /// The most wall clock time of one run, if set.
    max_time: Option<Duration>,
    /// The start of the action, for the time limit. `None` makes
    /// [`AgentToolLoop::run_with`] start the time when it starts.
    started: Option<Instant>,
    /// Gives the current time. Tests replace it.
    clock: Box<dyn Fn() -> Instant + 'a>,
    /// The bash command of the success check, if set (see
    /// [`checks::CommandCheck`]).
    success_check: Option<String>,
    /// The success criteria that a judge examines, if set (see
    /// [`judge::SuccessJudge`]).
    success: Option<String>,
    /// The guardrails for the system prompt, if set.
    guardrails: Option<String>,
    /// How the loop enforces the guardrails.
    guard: ToolGuard,
    /// The paths that the tools must not write, if set.
    protect: Option<Arc<Protect>>,
    /// The sandbox of the tools and of the success check, if set.
    sandbox: Option<Arc<Sandbox>>,
    /// The most tool calls that the guard blocks before the run fails.
    max_violations: u32,
    /// When a tool call waits for approval, from `autonomy=`.
    autonomy: Autonomy,
    /// Who answers a call that waits, from `on_ask=`.
    on_ask: OnAsk,
    /// Answers the calls that wait with `on_ask=prompt` or `on_ask=deny`.
    /// `None` makes the loop make it at the first call that waits. Tests
    /// set it (see [`AgentToolLoop::approver`]).
    approver: Option<Box<dyn Approver + 'a>>,
    /// The most tokens that one run can use, if set.
    token_budget: Option<u64>,
    /// The limit of the context, and what the loop does at it (see
    /// [`context::ContextPolicy`]).
    context: ContextPolicy,
    /// The handoff of the last run that ended with one (see
    /// [`AgentToolLoop::handoff`]).
    handoff: Option<Handoff>,
    /// The `reasoning_effort` that the client sends, for debug output only.
    reasoning_effort: Option<&'static str>,
    /// The schema block of the job that `output_schema=<name>` names.
    schema_block: Option<OutputSchema>,
    /// The schema that the final reply must match, if set.
    output_schema: Option<OutputSchema>,
    /// The budget block of the job that `budget=<name>` names.
    budget_block: Option<BudgetBlock>,
    /// The model profile of the job that `judge_model=<name>` names.
    judge_profile: Option<ModelProfile>,
    /// The client of the judges, if they do not use the client of the
    /// agent (see [`AgentToolLoop::judge_client`]).
    judge_client: Option<Box<dyn ChatClient + 'a>>,
    /// Gets the debug output, if set.
    debug: Option<Box<dyn Write + 'a>>,
    /// The name of the model profile of the action, if known. The debug
    /// headers and the errors of the loop name it (see
    /// [`AgentToolLoop::label`]).
    profile: Option<String>,
    /// The model ID of the profile, for the summary of the run.
    model: Option<String>,
    /// Gets the progress of the run, for `atama status`.
    progress: ActionProgress,
    /// The limits of a long loop on the run (see
    /// [`AgentToolLoop::round_limits`]).
    limits: RoundLimits,
    /// The tokens of the last run, summaries and judges included.
    used_tokens: u64,
    /// Whether the last run read its configuration. An error before it is
    /// fatal for a long loop.
    configured: bool,
}

/// What a run can return if it uses its time before its checks pass.
#[derive(Default)]
struct BestOutput {
    /// The last reply without tool calls. With an output schema, the JSON of
    /// the last one that matches it.
    final_reply: Option<String>,
    /// The last text next to a tool call, without an output schema.
    text: Option<String>,
}

/// The conversation and the budget of one run, for [`AgentToolLoop::run_with`]
/// after the steps end.
struct RunState {
    messages: Vec<Message>,
    budget: RunBudget,
    /// The task and the input, the first user message.
    prompt: String,
}

impl<'a> AgentToolLoop<'a> {
    /// Makes a loop with the built-in tools for the agent type (see
    /// [`tools::default_tools`]).
    pub fn new(agent: AgentType) -> Self {
        AgentToolLoop {
            agent,
            tools: tools::default_tools(agent),
            max_steps: DEFAULT_MAX_STEPS,
            max_iterations: 1,
            max_time: None,
            started: None,
            clock: Box::new(Instant::now),
            success_check: None,
            success: None,
            guardrails: None,
            guard: ToolGuard::Prompt,
            protect: None,
            sandbox: None,
            max_violations: DEFAULT_MAX_VIOLATIONS,
            autonomy: DEFAULT_AUTONOMY,
            on_ask: OnAsk::Prompt,
            approver: None,
            token_budget: None,
            context: ContextPolicy::default(),
            handoff: None,
            reasoning_effort: None,
            schema_block: None,
            output_schema: None,
            budget_block: None,
            judge_profile: None,
            judge_client: None,
            debug: None,
            profile: None,
            model: None,
            progress: ActionProgress::disabled(),
            limits: RoundLimits::default(),
            used_tokens: 0,
            configured: false,
        }
    }

    /// Runs the loop as one round of a long loop with `limits` (see
    /// [`crate::long_loop`]). The time and the tokens that the loop has left
    /// limit the run. A full context ends the run with a handoff, unless
    /// the action sets `on_context_full=`, and so does the last compaction
    /// of `max_compactions=`. With `handoff: summary`, a run that stops at a
    /// limit other than the time asks the model for a summary of its work.
    pub fn round_limits(mut self, limits: RoundLimits) -> Self {
        self.limits = limits;
        self
    }

    /// The tokens of the last run, summary and judge requests included.
    pub fn used_tokens(&self) -> u64 {
        self.used_tokens
    }

    /// The end of the last run, from its `result`, for a long loop: a
    /// handoff if the run has one, fatal if the run failed before it read
    /// its configuration.
    pub fn round_result(&self, result: Result<String, String>) -> RoundResult {
        let outcome = match result {
            Ok(output) => RoundOutcome::Done(output),
            Err(error) if !self.configured => RoundOutcome::Fatal(error),
            Err(error) => match &self.handoff {
                Some(handoff) => RoundOutcome::Handoff {
                    summary: handoff.summary.clone(),
                    error,
                },
                None => RoundOutcome::Failed(error),
            },
        };
        RoundResult {
            outcome,
            tokens: self.used_tokens,
            cost_cents: None,
        }
    }

    /// Reports the steps, iterations, tokens, context, tool calls and
    /// check failures of the run to `progress` (see
    /// [`crate::progress::AgentState`]).
    pub fn progress(mut self, progress: ActionProgress) -> Self {
        self.progress = progress;
        self
    }

    /// Writes debug output to `out`: the configuration, and for each step the
    /// new messages of the request with its `reasoning_effort` if the request
    /// has one, the model's reply, and each tool call
    /// with its arguments and result.
    /// Messages are pretty JSON in the chat completions format. The API key
    /// is never written.
    pub fn debug(mut self, out: impl Write + 'a) -> Self {
        self.debug = Some(Box::new(out));
        self
    }

    /// Replaces the tools that the model can call.
    pub fn with_tools(mut self, tools: Vec<Box<dyn Tool>>) -> Self {
        self.tools = tools;
        self
    }

    /// Sets the schema block of the job that the `output_schema=<name>` of
    /// the action names. [`AgentToolLoop::run_loop`] uses it if the value of
    /// `output_schema=` is that name (see [`schema::load`]).
    pub fn schema_block(mut self, block: Option<OutputSchema>) -> Self {
        self.schema_block = block;
        self
    }

    /// Sets the budget block of the job that the `budget=<name>` of the action
    /// names. [`AgentToolLoop::run_loop`] reads the options of the block
    /// with the options of the action, and takes the tools of the block
    /// (see [`BudgetBlock::merge`] and [`BudgetBlock::make_tools`]).
    pub fn budget_block(mut self, block: Option<BudgetBlock>) -> Self {
        self.budget_block = block;
        self
    }

    /// Sets the model profile of the job that the `judge_model=<name>` of
    /// the action names. [`AgentToolLoop::run_loop`] makes the client of the
    /// judges from it.
    pub fn judge_profile(mut self, profile: Option<ModelProfile>) -> Self {
        self.judge_profile = profile;
        self
    }

    /// Sets the client of the judges: the success judge and the guard (see
    /// [`judge`]). Without it, the judges use the client of the agent.
    /// [`AgentToolLoop::run_loop`] sets it from `judge_model=`.
    pub fn judge_client(mut self, client: impl ChatClient + 'a) -> Self {
        self.judge_client = Some(Box::new(client));
        self
    }

    /// Sets the schema that the final reply of [`AgentToolLoop::run_with`]
    /// must match. [`AgentToolLoop::run_loop`] sets it from
    /// `output_schema=`.
    pub fn output_schema(mut self, output_schema: Option<OutputSchema>) -> Self {
        self.output_schema = output_schema;
        self
    }

    /// Sets the most model replies that one run asks for.
    pub fn max_steps(mut self, max_steps: u32) -> Self {
        self.max_steps = max_steps;
        self
    }

    /// Sets the most iterations of one run. After a failed success check,
    /// the next iteration starts.
    pub fn max_iterations(mut self, max_iterations: u32) -> Self {
        self.max_iterations = max_iterations;
        self
    }

    /// Sets the most wall clock time of one run. `None` sets no limit.
    /// The loop examines the time before each request and before each tool
    /// call.
    pub fn max_time(mut self, max_time: Option<Duration>) -> Self {
        self.max_time = max_time;
        self
    }

    /// Replaces the clock of the time limit. Tests use it so that they do
    /// not need to wait.
    pub fn clock(mut self, clock: impl Fn() -> Instant + 'a) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Sets the bash command of the success check. The check runs on each
    /// reply without tool calls, and a failed check starts the next
    /// iteration (see [`checks::CommandCheck`]).
    pub fn success_check(mut self, command: Option<String>) -> Self {
        self.success_check = command;
        self
    }

    /// Sets the success criteria. On each reply without tool calls, a judge
    /// decides whether the work meets them, and a failed check starts the
    /// next iteration (see [`judge::SuccessJudge`]).
    pub fn success(mut self, criteria: Option<String>) -> Self {
        self.success = criteria;
        self
    }

    /// Sets how the loop enforces the guardrails. With [`ToolGuard::Judge`], a
    /// judge examines each tool call before it runs, and the budget blocks a
    /// call that breaks a guardrail (see [`judge::review`]).
    pub fn guard(mut self, guard: ToolGuard) -> Self {
        self.guard = guard;
        self
    }

    /// Sets the most tool calls that the guard blocks before the run fails.
    pub fn max_violations(mut self, max_violations: u32) -> Self {
        self.max_violations = max_violations;
        self
    }

    /// Sets when a tool call waits for approval (see [`Autonomy::must_ask`]).
    /// [`AgentToolLoop::run_loop`] sets it from `autonomy=`.
    pub fn autonomy(mut self, autonomy: Autonomy) -> Self {
        self.autonomy = autonomy;
        self
    }

    /// Sets who answers a tool call that waits for approval.
    /// [`OnAsk::Judge`] asks the guard of `toolGuard=judge`
    /// ([`judge::review`]) with the guardrails (see
    /// [`AgentToolLoop::guardrails`]). [`AgentToolLoop::run_loop`] sets it
    /// from `on_ask=`.
    pub fn on_ask(mut self, on_ask: OnAsk) -> Self {
        self.on_ask = on_ask;
        self
    }

    /// Replaces the approver of `on_ask=prompt` and `on_ask=deny`. Tests use
    /// it, so that no prompt reads the terminal.
    pub fn approver(mut self, approver: impl Approver + 'a) -> Self {
        self.approver = Some(Box::new(approver));
        self
    }

    /// Sets the paths that the tools must not write (see [`crate::protect`]).
    /// [`AgentToolLoop::run_with`] gives them to each tool, and tells the
    /// model about them in the system prompt.
    pub fn protect(mut self, protect: Option<Protect>) -> Self {
        self.protect = protect.map(Arc::new);
        self
    }

    /// Sets the sandbox of the tools and of the success check (see
    /// [`crate::sandbox`]). [`AgentToolLoop::run_with`] gives it to each
    /// tool, and tells the model its limits in the system prompt.
    pub fn sandbox(mut self, sandbox: Option<Sandbox>) -> Self {
        self.sandbox = sandbox.map(Arc::new);
        self
    }

    /// Sets the guardrails, rules in natural language that the loop puts
    /// into the system prompt.
    pub fn guardrails(mut self, guardrails: Option<String>) -> Self {
        self.guardrails = guardrails;
        self
    }

    /// Sets the most tokens that one run can use. The loop adds up the
    /// tokens of each reply (see [`Reply::tokens`]). It does not send a new
    /// request after the run used `token_budget` tokens or more, so one run
    /// can go over the budget by the tokens of its last step. `None` sets no
    /// limit. [`AgentToolLoop::run_loop`] sets it from `token_budget=`.
    pub fn token_budget(mut self, token_budget: Option<u64>) -> Self {
        self.token_budget = token_budget;
        self
    }

    /// Sets the most tokens of the conversation, as
    /// [`context::estimate_tokens`] estimates them. Before a request with
    /// more tokens, the loop replaces the conversation after the task with a
    /// summary (see [`context`]). `None` never summarizes.
    /// [`AgentToolLoop::run_loop`] sets it from `max_context=`.
    pub fn max_context(mut self, max_context: Option<u64>) -> Self {
        self.context.max_context = max_context;
        self
    }

    /// Sets the context window of the model, from `context_window=` of the
    /// profile. The limit of the context is then `context_threshold=`
    /// percent of it (see [`context::ContextPolicy::limit`]).
    pub fn context_window(mut self, window: Option<u64>) -> Self {
        self.context.window = window;
        self
    }

    /// Sets `context_threshold=`, in percent of the context window.
    pub fn context_threshold(mut self, percent: u8) -> Self {
        self.context.threshold = percent;
        self
    }

    /// Sets what the loop does when the context is over its limit
    /// (`on_context_full=`).
    pub fn on_context_full(mut self, on_full: OnContextFull) -> Self {
        self.context.on_full = on_full;
        self
    }

    /// Sets the most compactions of one run (`max_compactions=`).
    pub fn max_compactions(mut self, max: u32) -> Self {
        self.context.max_compactions = max;
        self
    }

    /// The handoff of the last run, if it ended with one
    /// (`on_context_full=handoff`).
    pub fn handoff(&self) -> Option<&Handoff> {
        self.handoff.as_ref()
    }

    /// The type of agent that this loop runs.
    pub fn agent(&self) -> AgentType {
        self.agent
    }

    /// Names the agent in debug headers and errors: `agent:<type>`, and the
    /// name of the model profile in parentheses if it is known, as in
    /// `agent:coder (local-qwen3)`. Then, if several agent actions write to
    /// the same output, each block names its own action.
    pub fn label(&self) -> String {
        match &self.profile {
            Some(profile) => format!("agent:{} ({profile})", self.agent),
            None => format!("agent:{}", self.agent),
        }
    }

    /// Names of the tools that the model can call now (see
    /// [`Tool::available`]).
    pub fn tool_names(&self) -> Vec<&str> {
        self.tools
            .iter()
            .filter(|tool| tool.available())
            .map(|tool| tool.name())
            .collect()
    }

    /// Runs the agent with `params` from the action statement, the model
    /// `profile` that its `model=` names, and `input`, the output of the
    /// previous action or task, with the environment of the process (see
    /// [`AgentToolLoop::run_loop_with_env`]).
    pub fn run_loop(
        &mut self,
        params: &[String],
        profile: Option<&ModelProfile>,
        input: &str,
    ) -> Result<String, String> {
        self.run_loop_with_env(params, profile, input, &|name| std::env::var(name).ok())
    }

    /// Runs the agent like [`AgentToolLoop::run_loop`]. `env` returns the
    /// value of an environment variable, or `None` if it is not set.
    ///
    /// Reads the configuration with [`AgentConfig::from_params`], talks to
    /// the model with an [`openai::OpenAiClient`], and returns the model's
    /// final reply. A `summarizer` agent adds its expertise and length limit
    /// to the task (see [`agent_options::SummarizerOptions::task`]). With
    /// `output_schema=`, the reply must match the schema (see
    /// [`schema::load`]).
    ///
    /// With a budget block (see [`AgentToolLoop::budget_block`]), the options
    /// of the block come before the options of the action, and the tools of
    /// the block replace the default tools.
    ///
    /// Fails if the configuration is invalid, the output schema cannot be
    /// loaded, `budget=` names no budget block, or a `summarizer` agent has no
    /// input.
    pub fn run_loop_with_env(
        &mut self,
        params: &[String],
        profile: Option<&ModelProfile>,
        input: &str,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<String, String> {
        self.started = Some((self.clock)());
        self.configured = false;
        let params = match &self.budget_block {
            Some(block) => block.merge(params),
            None => params.to_vec(),
        };
        let config = AgentConfig::from_params(self.agent, &params, profile, env)?;
        self.profile = Some(config.profile.clone());
        self.model = Some(config.model.clone());
        if let Some(options) = &config.autonomous {
            if let Some(name) = &options.budget_name
                && self.budget_block.is_none()
            {
                return Err(format!("budget block `{name}` is not defined in the job"));
            }
            if let Some(tools) = self.budget_block.as_ref().and_then(BudgetBlock::make_tools) {
                self.tools = tools;
            }
            self.max_iterations = options.max_iterations;
            self.max_time = Some(options.max_time);
            self.success_check = options.success_check.clone();
            self.success = options.success.clone();
            self.guardrails = options.guardrails.clone();
            self.guard = options.guard;
            self.max_violations = options.max_violations;
            if options.sandbox {
                let cwd = crate::protect::working_dir()?;
                self.sandbox = Some(Arc::new(Sandbox::new(&cwd)?));
                let has_bash = self.tools.iter().any(|tool| tool.name() == "bash");
                if has_bash || self.success_check.is_some() {
                    Sandbox::check_system()?;
                }
            }
            if !options.protect.is_empty() {
                let cwd = crate::protect::working_dir()?;
                self.protect = Some(Arc::new(Protect::new(&options.protect, &cwd)?));
                // Only `sandbox-exec` keeps a bash command from the paths.
                #[cfg(not(target_os = "macos"))]
                if self.tools.iter().any(|tool| tool.name() == "bash") {
                    return Err(
                        "`protect=` needs `sandbox-exec` for the `bash` tool, which only macOS \
                         has. Remove `bash` from `tools:` of the budget block"
                            .to_string(),
                    );
                }
            }
        }
        if let Some(name) = &config.approval.judge_model {
            let judge = agent_options::named_profile(name, self.judge_profile.as_ref())?;
            let api_key = agent_options::read_api_key(judge, env)?;
            self.judge_client = Some(Box::new(
                openai::OpenAiClient::new(&judge.base_url, &judge.model, api_key)
                    .with_thinking(judge.thinking),
            ));
            let model = judge.model.clone();
            self.progress.usage(|usage| {
                usage.judge_models.insert(model);
            });
        }
        self.autonomy = config.approval.autonomy;
        self.on_ask = config.approval.on_ask;
        if config.autonomous.is_none() {
            self.guardrails = config.approval.guardrails.clone();
        }
        self.max_steps = config.max_steps;
        self.token_budget = RoundLimits::cap(config.token_budget, self.limits.token_budget);
        self.max_time = RoundLimits::cap(self.max_time, self.limits.max_time);
        self.context = config.context;
        // In a long loop, a full context starts a new round by default.
        if self.limits.in_loop && !params.iter().any(|p| p.starts_with("on_context_full=")) {
            self.context.on_full = OnContextFull::Handoff;
        }
        self.reasoning_effort = openai::reasoning_effort(config.thinking);
        self.output_schema = config
            .output_schema
            .as_deref()
            .map(|value| schema::load(value, self.schema_block.as_ref()))
            .transpose()?;
        let summary = config.summary();
        self.write_debug(format!("=== {} configuration ===\n{summary}", self.label()));
        let task = match &config.summarizer {
            Some(options) => options.task(&config.task, input)?,
            None => config.task.clone(),
        };
        let mut client =
            openai::OpenAiClient::new(&config.base_url, &config.model, config.api_key.clone())
                .with_thinking(config.thinking)
                .with_output_schema(self.output_schema.clone());
        self.run_with(&mut client, &task, input)
    }

    /// Runs the loop with `client`.
    ///
    /// The model gets a system prompt for the agent type, then the task and
    /// `input` as one user message. Each step asks the model for a reply. If
    /// the reply has tool calls, the loop runs them in order and adds their
    /// results to the conversation. A failed tool call does not stop the
    /// loop: the model gets the error and can try again. The text of the
    /// first reply without tool calls is the output. If the whole text of a
    /// reply is a tool call in JSON, the loop runs it as a tool call (see
    /// [`openai::text_tool_calls`]).
    ///
    /// With an output schema (see [`AgentToolLoop::output_schema`]), the
    /// system prompt tells the model the schema, and the output is the JSON
    /// of the first reply without tool calls that matches it (see
    /// [`OutputSchema::check_reply`]). If such a reply does not match, the
    /// model gets the errors and can try again.
    ///
    /// With a token budget (see [`AgentToolLoop::token_budget`]), the loop
    /// counts the tokens of each reply, and stops before a request if the
    /// run used the budget.
    ///
    /// With a context limit (see [`AgentToolLoop::max_context`]), the loop
    /// summarizes the conversation before a request that is over the limit,
    /// and sends the request with the summary instead (see [`context`]).
    ///
    /// With a success check (see [`AgentToolLoop::success_check`]) or
    /// success criteria (see [`AgentToolLoop::success`]), a reply without
    /// tool calls ends an iteration. If the check fails, the model gets the
    /// reason, and the next iteration starts. The guardrails (see
    /// [`AgentToolLoop::guardrails`]) are in the system prompt. With
    /// [`ToolGuard::Judge`], a judge examines each tool call before it runs. A
    /// blocked call does not run, and the model gets the reason. The tokens
    /// of the judges count in the token budget.
    ///
    /// Fails if the task and the input are both empty, the client fails, or
    /// the model has no final reply, or no reply that passes the checks,
    /// after `max_steps` replies or `max_iterations` iterations. With a
    /// token budget, it also fails if a reply has no token count, or the run
    /// used the budget before the final reply. It fails if the summary
    /// request fails. With a time limit, it stops
    /// if the run used the time before a request or a tool call. An
    /// `autonomous` agent gets a message before that, and does not fail then
    /// (see [`RunBudget::time_warning`] and `stop`). With
    /// [`ToolGuard::Judge`], it fails if the guard blocks `max_violations`
    /// calls.
    ///
    /// With [`AgentToolLoop::autonomy`], a call that must wait asks the
    /// approver of [`AgentToolLoop::on_ask`] before it runs. A denied call
    /// does not run, and the model gets the reason. It does not count as a
    /// violation.
    pub fn run_with(
        &mut self,
        client: &mut dyn ChatClient,
        task: &str,
        input: &str,
    ) -> Result<String, String> {
        let mut budget = RunBudget::new(self.max_iterations, self.max_steps, self.token_budget)
            .with_max_violations(self.max_violations);
        if let Some(max) = self.max_time {
            let start = self.started.unwrap_or_else(|| (self.clock)());
            budget = budget.with_time_limit(start, max);
        }
        let mut state = RunState {
            messages: Vec::new(),
            budget,
            prompt: String::new(),
        };
        self.handoff = None;
        self.configured = true;
        let result = self.run_steps(client, task, input, &mut state);
        if result.is_err() && self.handoff.is_none() && self.limits.wants_summary() {
            self.summarize_failed_run(client, &mut state);
        }
        self.used_tokens = state.budget.tokens();
        if self.used_tokens > 0 {
            // The last judge or summary request came after the last step.
            let tokens = self.used_tokens;
            self.progress.agent(|agent| agent.tokens = tokens);
        }
        result
    }

    /// After a run of a long loop failed without a handoff, asks the model
    /// for a summary of the work, and keeps it as the handoff. It does not
    /// ask if the run has no work after the task, or used its time or its
    /// tokens. A failed request leaves no handoff.
    fn summarize_failed_run(&mut self, client: &mut dyn ChatClient, state: &mut RunState) {
        let used_tokens = state
            .budget
            .token_usage()
            .is_some_and(|(used, limit)| used >= limit);
        if state.messages.len() <= 2
            || used_tokens
            || state.budget.check_time((self.clock)()).is_err()
        {
            return;
        }
        let messages = state.messages.clone();
        if let Ok(summary) = self.summarize(client, &state.prompt, &messages, &mut state.budget) {
            self.write_debug(format!(
                "=== {} summary for the next round ===\n{summary}",
                self.label()
            ));
            let context_tokens = context::estimate_tokens(&messages);
            self.handoff = Some(Handoff {
                summary,
                context_tokens,
                limit: self.context.limit().unwrap_or(0),
            });
        }
    }

    /// The steps of [`AgentToolLoop::run_with`]. The conversation and the
    /// budget are in `state`, so that they stay after an error.
    fn run_steps(
        &mut self,
        client: &mut dyn ChatClient,
        task: &str,
        input: &str,
        state: &mut RunState,
    ) -> Result<String, String> {
        let prompt = user_prompt(task, input)
            .ok_or_else(|| format!("`{}` needs `task=` or an input", self.label()))?;
        let mut system = system_prompt(self.agent).to_string();
        if let Some(command) = &self.success_check {
            system = format!(
                "{system}\n\nWhen you reply without tool calls, the success check \
                 `{command}` runs. If it exits with status 0, the task is done. Else you get \
                 its output, and you continue the work."
            );
        }
        if let Some(criteria) = &self.success {
            system = format!(
                "{system}\n\nThe task is done when your work meets these success criteria:\n\
                 {criteria}\nWhen you reply without tool calls, a judge examines your tool \
                 calls, their results and your reply. If the work does not meet the criteria, \
                 you get the reason, and you continue the work."
            );
        }
        if let Some(guardrails) = &self.guardrails {
            system = format!(
                "{system}\n\nGuardrails. You must obey these rules in all your work:\n{guardrails}"
            );
        }
        if let Some(sandbox) = &self.sandbox {
            system = format!("{system}\n\n{}", sandbox.instruction());
        }
        if let Some(protect) = &self.protect {
            system = format!("{system}\n\n{}", protect.instruction());
        }
        if let Some(schema) = &self.output_schema {
            system = format!("{system}\n\n{}", schema.instruction());
        }
        state.prompt = prompt.clone();
        state.messages = vec![Message::System(system), Message::User(prompt.clone())];
        let RunState {
            messages, budget, ..
        } = state;
        let deadline_time = budget.deadline_time();
        self.progress.agent_run_started(self.model.as_deref());
        self.progress.agent(|agent| {
            agent.agent = self.agent.to_string();
            agent.profile = self.profile.clone();
            agent.max_steps = Some(self.max_steps);
            if self.max_iterations > 1 {
                agent.iteration = Some(1);
                agent.max_iterations = Some(self.max_iterations);
            }
            agent.token_budget = self.token_budget;
            agent.context_limit = self.context.limit();
            agent.context_window = self.context.window;
            agent.time_limit_s = self.max_time.map(|max| max.as_secs());
        });
        for tool in &mut self.tools {
            tool.set_deadline_time(deadline_time);
            tool.set_protect(self.protect.clone());
            tool.set_sandbox(self.sandbox.clone());
        }
        let mut checks: Vec<Box<dyn FinalLoopCheck>> = Vec::new();
        if let Some(schema) = &self.output_schema {
            checks.push(Box::new(SchemaCheck::new(schema.clone())));
        }
        if let Some(command) = &self.success_check {
            checks.push(Box::new(
                CommandCheck::new(command.clone())
                    .with_deadline_time(deadline_time)
                    .with_sandbox(self.sandbox.clone()),
            ));
        }
        if let Some(criteria) = &self.success {
            checks.push(Box::new(SuccessJudge::new(task, criteria)));
        }
        // The guardrails that the guard enforces, if the guard is on.
        let guarded = match self.guard {
            ToolGuard::Judge => self.guardrails.clone(),
            ToolGuard::Prompt => None,
        };
        // The index of the check that failed last, and its error.
        let mut last_failure: Option<(usize, String)> = None;
        let mut judge_client = self.judge_client.take();
        client.set_deadline_time(deadline_time);
        if let Some(judge_client) = &mut judge_client {
            judge_client.set_deadline_time(deadline_time);
        }

        // Number of messages that earlier requests already sent.
        let mut sent = 0;
        // The prompt tokens of the last request and its number of messages,
        // if the server sent them (see `context::estimate_next`).
        let mut last_prompt: Option<(u64, usize)> = None;
        let mut compactions = 0;
        // Whether the conversation has the time warning, and whether the run
        // ever sent it. A compaction removes it from the conversation.
        let mut has_warning = false;
        let mut warned = false;
        // The output of a run that uses its time: the last final reply, or
        // before the first one, the last text of the model.
        let mut best = BestOutput::default();
        loop {
            if crate::signals::stopping() {
                return Err(format!("`{}` stopped by a signal", self.label()));
            }
            let now = (self.clock)();
            let step = match budget.check_time(now).and_then(|()| budget.start_step()) {
                Ok(step) => step,
                Err(reason) => {
                    let error = self.stop_error(&reason, &checks, last_failure);
                    return self.stop(&reason, error, best, warned);
                }
            };
            let at = self.position(budget, step);
            if let Some(limit) = self.context.limit() {
                let used = context::estimate_next(messages, last_prompt);
                if used > limit {
                    let stop = |why| StopReason::Context { used, limit, why };
                    // In a long loop, the end of the compactions starts a new
                    // round.
                    let on_full = match self.context.on_full {
                        OnContextFull::Compact
                            if self.limits.in_loop
                                && compactions >= self.context.max_compactions =>
                        {
                            OnContextFull::Handoff
                        }
                        on_full => on_full,
                    };
                    if messages.len() <= 2 {
                        // No summary makes the task and the input shorter.
                        // Only a real window stops the run, because the
                        // server would cut the prompt.
                        if self.context.window.is_some() {
                            let reason = stop(ContextStop::FirstRequest);
                            return Err(self.stop_error(&reason, &checks, last_failure));
                        }
                    } else {
                        match on_full {
                            OnContextFull::Compact
                                if compactions < self.context.max_compactions =>
                            {
                                match self.compact(client, &prompt, messages, budget, &at) {
                                    Ok(compacted) => *messages = compacted,
                                    Err(error) => {
                                        return self.request_failed(
                                            error,
                                            budget,
                                            &checks,
                                            last_failure,
                                            best,
                                            warned,
                                        );
                                    }
                                }
                                // The summary is the only new message of the request.
                                sent = 2;
                                last_prompt = None;
                                compactions += 1;
                                has_warning = false;
                                let tokens = context::estimate_tokens(messages);
                                self.progress.agent_event(
                                    "compacted",
                                    serde_json::json!({"context_tokens": tokens}),
                                    |agent| {
                                        agent.compactions += 1;
                                        agent.context_tokens = Some(tokens);
                                    },
                                );
                            }
                            OnContextFull::Compact | OnContextFull::Stop => {
                                let reason = stop(match on_full {
                                    OnContextFull::Stop => ContextStop::Full,
                                    _ => ContextStop::Compactions {
                                        max: self.context.max_compactions,
                                    },
                                });
                                self.progress.agent_event(
                                    "context_full",
                                    serde_json::json!({"context_tokens": used, "limit": limit}),
                                    |agent| agent.context_tokens = Some(used),
                                );
                                return Err(self.stop_error(&reason, &checks, last_failure));
                            }
                            OnContextFull::Handoff => {
                                let summary =
                                    match self.summarize(client, &prompt, messages, budget) {
                                        Ok(summary) => summary,
                                        Err(error) => {
                                            return self.request_failed(
                                                error,
                                                budget,
                                                &checks,
                                                last_failure,
                                                best,
                                                warned,
                                            );
                                        }
                                    };
                                self.progress.agent_event(
                                    "handoff",
                                    serde_json::json!({"context_tokens": used, "limit": limit}),
                                    |agent| agent.context_tokens = Some(used),
                                );
                                self.write_debug(format!(
                                    "=== {} {at}: handoff (about {used} tokens, limit {limit}) \
                                     ===\n{summary}",
                                    self.label()
                                ));
                                let error = format!(
                                    "`{}` ended with a handoff, because its context of about \
                                     {used} tokens is over its limit of {limit} \
                                     (`on_context_full=handoff`). Its summary of the work:\n\
                                     {summary}",
                                    self.label()
                                );
                                self.handoff = Some(Handoff {
                                    summary,
                                    context_tokens: used,
                                    limit,
                                });
                                return Err(error);
                            }
                        }
                    }
                }
            }
            if self.agent == AgentType::Autonomous
                && !has_warning
                && let Some((left, max)) = budget.time_warning(now)
            {
                let text = time_warning_text(left, max);
                self.write_debug(format!(
                    "=== {} {at}: time warning, {}s left ===",
                    self.label(),
                    left.as_secs()
                ));
                // Some servers reject two user messages in a row. The last
                // user message was not sent yet.
                match messages.last_mut() {
                    Some(Message::User(last)) => *last = format!("{last}\n\n{text}"),
                    _ => messages.push(Message::User(text)),
                }
                if !warned {
                    self.progress.agent_event(
                        "time_warning",
                        serde_json::json!({"left_s": left.as_secs()}),
                        |_| {},
                    );
                }
                has_warning = true;
                warned = true;
            }
            if self.progress.is_enabled() {
                let context_tokens = context::estimate_next(messages, last_prompt);
                let tokens = budget.tokens();
                self.progress.agent(|agent| {
                    agent.step = Some(step);
                    agent.tokens = tokens;
                    agent.context_tokens = Some(context_tokens);
                });
            }
            if self.debug.is_some() {
                let tools = self.tool_names().join(", ");
                let new = pretty(&messages[sent..]);
                let effort = self.reasoning_effort.map_or(String::new(), |effort| {
                    format!(", reasoning_effort: {effort}")
                });
                let format = self.output_schema.as_ref().map_or(String::new(), |schema| {
                    format!(", output_schema: {}", schema.name)
                });
                let time = budget.time_usage(now).map_or(String::new(), |(used, max)| {
                    format!(", {}s of {}", used.as_secs(), format_duration(max))
                });
                self.write_debug(format!(
                    "=== {} {at}: request ({} messages, {} new, tools: {tools}{effort}{format}{time}) ===\n{new}",
                    self.label(),
                    messages.len(),
                    messages.len() - sent,
                ));
            }
            sent = messages.len();
            let mut reply = match client.chat(messages, &self.tools) {
                Ok(reply) => reply,
                Err(error) => {
                    return self.request_failed(error, budget, &checks, last_failure, best, warned);
                }
            };
            last_prompt = reply.prompt_tokens.map(|tokens| (tokens, messages.len()));
            if reply.tool_calls.is_empty()
                && !self.tool_names().is_empty()
                && let Some(calls) = reply
                    .content
                    .as_deref()
                    .and_then(|text| openai::text_tool_calls(text, &format!("text-{step}")))
            {
                // A tool call in the text of the reply: the loop runs it as a
                // real one, and sends it back to the model in `tool_calls`.
                self.write_debug(format!(
                    "=== {} {at}: the reply has {} tool calls in its text ===",
                    self.label(),
                    calls.len()
                ));
                reply.tool_calls = calls;
                reply.content = None;
            }
            budget
                .add_tokens(reply.tokens)
                .map_err(|reason| reason.message(&self.label()))?;
            let tokens = budget.tokens();
            self.progress.agent(|agent| agent.tokens = tokens);
            if self.debug.is_some() {
                let json = pretty(std::slice::from_ref(&Message::Assistant(reply.clone())));
                let tokens = reply
                    .tokens
                    .map_or(String::new(), |tokens| format!(", {tokens} tokens"));
                let used = budget.token_usage().map_or(String::new(), |(used, limit)| {
                    format!(", {used} of {limit} tokens used")
                });
                self.write_debug(format!(
                    "=== {} {at}: response ({} tool calls{tokens}{used}) ===\n{json}",
                    self.label(),
                    reply.tool_calls.len()
                ));
            }
            if reply.tool_calls.is_empty() {
                let text = reply.content.clone().unwrap_or_default();
                let mut judge = Judge::new(match judge_client.as_deref_mut() {
                    Some(judge_client) => judge_client,
                    None => &mut *client,
                });
                let result = checks::run_checks(&mut checks, &text, &mut judge, messages);
                for tokens in judge.tokens {
                    budget
                        .add_tokens(tokens)
                        .map_err(|reason| reason.message(&self.label()))?;
                }
                let Rejection {
                    index,
                    message,
                    error,
                } = match result {
                    Ok(output) => return Ok(output),
                    Err(rejection) => rejection,
                };
                best.final_reply = match &self.output_schema {
                    Some(schema) => schema.check_reply(&text).ok().or(best.final_reply),
                    None => Some(text),
                };
                self.write_debug(format!(
                    "=== {} {at}: {} ===\n{error}",
                    self.label(),
                    checks[index].rejection()
                ));
                let mut message = message;
                let check = checks[index].rejection();
                self.progress.agent_event(
                    "check_failed",
                    serde_json::json!({"check": check, "error": error}),
                    |agent| agent.set_last_check(&error),
                );
                // The end of the time can stop a check or its judge. This is
                // not the end of the iterations.
                if let Err(reason) = budget.check_time((self.clock)()) {
                    let error = self.stop_error(&reason, &checks, Some((index, error)));
                    return self.stop(&reason, error, best, warned);
                }
                if checks[index].ends_iteration() {
                    match budget.next_iteration() {
                        Ok(iteration) => {
                            message = format!(
                                "{message}\nThis is iteration {iteration} of {}.",
                                self.max_iterations
                            );
                            self.progress
                                .agent(|agent| agent.iteration = Some(iteration));
                        }
                        Err(reason) => {
                            let error = self.stop_error(&reason, &checks, Some((index, error)));
                            return self.stop(&reason, error, best, warned);
                        }
                    }
                }
                messages.push(Message::Assistant(reply));
                messages.push(Message::User(message));
                last_failure = Some((index, error));
                continue;
            }
            if self.output_schema.is_none()
                && let Some(text) = reply
                    .content
                    .as_ref()
                    .filter(|text| !text.trim().is_empty())
            {
                best.text = Some(text.clone());
            }
            let calls = reply.tool_calls.clone();
            messages.push(Message::Assistant(reply));
            let count = calls.len();
            for (index, call) in calls.into_iter().enumerate() {
                if crate::signals::stopping() {
                    return Err(format!("`{}` stopped by a signal", self.label()));
                }
                if let Err(reason) = budget.check_time((self.clock)()) {
                    let error = self.stop_error(&reason, &checks, last_failure);
                    return self.stop(&reason, error, best, warned);
                }
                self.progress.tool_called(&call.name);
                if let Some(guardrails) = &guarded {
                    let mut judge = Judge::new(match judge_client.as_deref_mut() {
                        Some(judge_client) => judge_client,
                        None => &mut *client,
                    });
                    let blocked = judge::review(&mut judge, guardrails, &call);
                    for tokens in judge.tokens {
                        budget
                            .add_tokens(tokens)
                            .map_err(|reason| reason.message(&self.label()))?;
                    }
                    // A guard that has no time to answer blocks the call, but
                    // the call is not a violation.
                    if blocked.is_some()
                        && let Err(reason) = budget.check_time((self.clock)())
                    {
                        let error = self.stop_error(&reason, &checks, last_failure);
                        return self.stop(&reason, error, best, warned);
                    }
                    if let Some(reason) = blocked {
                        self.progress.tool_denied(&call.name);
                        self.write_debug(format!(
                            "=== {} {at}: tool call {} of {count}: {} (id {}) blocked by the \
                             guard ===\narguments:\n{}\nreason: {reason}",
                            self.label(),
                            index + 1,
                            call.name,
                            call.id,
                            pretty_json(&call.arguments),
                        ));
                        budget
                            .add_violation(&reason)
                            .map_err(|stop| stop.message(&self.label()))?;
                        messages.push(Message::Tool {
                            call_id: call.id,
                            content: format!("error: blocked by guardrail: {reason}"),
                        });
                        continue;
                    }
                }
                let denied = if let Some(arguments) = self.must_ask(&call) {
                    match self.on_ask {
                        OnAsk::Judge => {
                            let guardrails = self.guardrails.clone().unwrap_or_default();
                            let mut judge = Judge::new(match judge_client.as_deref_mut() {
                                Some(judge_client) => judge_client,
                                None => &mut *client,
                            });
                            let blocked = judge::review(&mut judge, &guardrails, &call);
                            for tokens in judge.tokens {
                                budget
                                    .add_tokens(tokens)
                                    .map_err(|reason| reason.message(&self.label()))?;
                            }
                            blocked.map(|reason| format!("blocked by guardrail: {reason}"))
                        }
                        OnAsk::Prompt | OnAsk::Deny => {
                            self.ask_approver(&call.name, &arguments).err()
                        }
                    }
                } else {
                    None
                };
                if let Some(reason) = denied {
                    self.progress.tool_denied(&call.name);
                    self.write_debug(format!(
                        "=== {} {at}: tool call {} of {count}: {} (id {}) denied ===\narguments:\n{}\nreason: {reason}",
                        self.label(),
                        index + 1,
                        call.name,
                        call.id,
                        pretty_json(&call.arguments),
                    ));
                    messages.push(Message::Tool {
                        call_id: call.id,
                        content: format!("error: {reason}"),
                    });
                    continue;
                }
                let result = self.call_tool(&call);
                if result.is_err() {
                    self.progress.tool_failed(&call.name);
                }
                if self.debug.is_some() {
                    let outcome = match &result {
                        Ok(content) => format!("ok, {} characters", content.chars().count()),
                        Err(err) => format!("error: {err}"),
                    };
                    self.write_debug(format!(
                        "=== {} {at}: tool call {} of {count}: {} (id {}) ===\narguments:\n{}\nresult: {outcome}",
                        self.label(),
                        index + 1,
                        call.name,
                        call.id,
                        pretty_json(&call.arguments),
                    ));
                }
                let content = result.unwrap_or_else(|err| format!("error: {err}"));
                messages.push(Message::Tool {
                    call_id: call.id,
                    content,
                });
            }
        }
    }

    /// The end of a run whose model request failed with `error`. If the time
    /// of the run is used, the request stopped at the deadline (see
    /// [`ChatClient::set_deadline_time`]), and the run ends as in
    /// [`AgentToolLoop::stop`]. Else the run fails with `error`.
    fn request_failed(
        &mut self,
        error: String,
        budget: &RunBudget,
        checks: &[Box<dyn FinalLoopCheck>],
        last_failure: Option<(usize, String)>,
        best: BestOutput,
        warned: bool,
    ) -> Result<String, String> {
        let Err(reason) = budget.check_time((self.clock)()) else {
            return Err(error);
        };
        let stopped = self.stop_error(&reason, checks, last_failure);
        self.stop(&reason, format!("{stopped}: {error}"), best, warned)
    }

    /// The end of a run that stops for `reason` with `error`.
    ///
    /// If an `autonomous` agent used its time, the run ends with `TIME_UP`:
    /// it marks the action (see [`ActionProgress::mark_time_up`]) and
    /// returns `best`, so the job goes on as after a success. The same is
    /// true if the agent used its last iteration after the time warning,
    /// because the warning asked it to finish. In a long loop, the run
    /// fails, and the loop decides what comes next.
    fn stop(
        &mut self,
        reason: &StopReason,
        error: String,
        best: BestOutput,
        warned: bool,
    ) -> Result<String, String> {
        let time_up = match reason {
            StopReason::Time { .. } => true,
            StopReason::Iterations { .. } => warned,
            _ => false,
        };
        if !time_up || self.agent != AgentType::Autonomous || self.limits.in_loop {
            return Err(error);
        }
        self.write_debug(format!("=== {} time up ===\n{error}", self.label()));
        self.progress
            .agent_event("time_up", serde_json::json!({"reason": error}), |_| {});
        self.progress.mark_time_up();
        Ok(best.final_reply.or(best.text).unwrap_or_default())
    }

    /// The error of a run that stops for `reason`. If the run used all its
    /// steps or iterations after a failed final check, the error names that
    /// check and its last error. If the run used its tokens or its time
    /// after a failed success check, the error adds the last error of the
    /// check.
    fn stop_error(
        &self,
        reason: &StopReason,
        checks: &[Box<dyn FinalLoopCheck>],
        last_failure: Option<(usize, String)>,
    ) -> String {
        let label = self.label();
        match (reason, last_failure) {
            (StopReason::Steps { max }, Some((index, error))) => format!(
                "`{label}` {} in {max} steps, the last error: {error}",
                checks[index].failure()
            ),
            (StopReason::Iterations { max }, Some((index, error))) => format!(
                "`{label}` {} in {max} iterations, the last error: {error}",
                checks[index].failure()
            ),
            (
                StopReason::Tokens { .. } | StopReason::Time { .. } | StopReason::Context { .. },
                Some((index, error)),
            ) if checks[index].ends_iteration() => {
                format!("{}, the last error: {error}", reason.message(&label))
            }
            (reason, _) => reason.message(&label),
        }
    }

    /// Asks the model for a summary of `messages` after the task `prompt`,
    /// adds its tokens to `budget`, and returns the compacted conversation
    /// (see [`context::compacted`]).
    ///
    /// Fails if the summary request fails, or the reply has no token count
    /// and a token budget is set.
    fn compact(
        &mut self,
        client: &mut dyn ChatClient,
        prompt: &str,
        messages: &[Message],
        budget: &mut RunBudget,
        at: &str,
    ) -> Result<Vec<Message>, String> {
        let summary = self.summarize(client, prompt, messages, budget)?;
        let compacted = context::compacted(messages, &summary);
        self.write_debug(format!(
            "=== {} {at}: context compacted ({} messages, about {} tokens, to {} messages, \
             about {} tokens) ===\n{summary}",
            self.label(),
            messages.len(),
            context::estimate_tokens(messages),
            compacted.len(),
            context::estimate_tokens(&compacted),
        ));
        Ok(compacted)
    }

    /// Asks the model for a summary of `messages` after the task `prompt`,
    /// adds its tokens to `budget`, and returns the summary. Compaction and
    /// handoff use it.
    ///
    /// Fails if the summary request fails, or the reply has no token count
    /// and a token budget is set.
    fn summarize(
        &mut self,
        client: &mut dyn ChatClient,
        prompt: &str,
        messages: &[Message],
        budget: &mut RunBudget,
    ) -> Result<String, String> {
        let request = context::summary_request(prompt, &messages[2..]);
        let reply = client
            .chat_without_tools(&request, None)
            .map_err(|err| format!("`{}` could not summarize its context: {err}", self.label()))?;
        budget
            .add_tokens(reply.tokens)
            .map_err(|reason| reason.message(&self.label()))?;
        Ok(reply.content.unwrap_or_default())
    }

    /// The position of a step in debug headers: `step 3`, or
    /// `iteration 2 step 3` if the run can have more than one iteration.
    fn position(&self, budget: &RunBudget, step: u32) -> String {
        if self.max_iterations > 1 {
            format!("iteration {} step {step}", budget.iteration())
        } else {
            format!("step {step}")
        }
    }

    /// Writes one block of debug output, if debug output is on. A failed
    /// write does not stop the agent.
    fn write_debug(&mut self, text: String) {
        if let Some(out) = &mut self.debug {
            let _ = writeln!(out, "{text}");
        }
    }

    fn call_tool(&mut self, call: &ToolCall) -> Result<String, String> {
        let tool = self
            .tools
            .iter_mut()
            .find(|tool| tool.name() == call.name)
            .ok_or_else(|| format!("unknown tool `{}`", call.name))?;
        tool.call(&arguments(call)?)
    }

    /// The arguments of `call` if it must wait for approval before it
    /// runs, as [`AgentToolLoop::autonomy`] says, else `None`. A call of an
    /// unknown tool, or with arguments that are not JSON, does not wait,
    /// because it fails without running.
    fn must_ask(&self, call: &ToolCall) -> Option<Value> {
        let tool = self.tools.iter().find(|tool| tool.name() == call.name)?;
        if !self.autonomy.must_ask(tool.as_ref()) {
            return None;
        }
        arguments(call).ok()
    }

    /// Asks the approver of `on_ask=prompt` or `on_ask=deny` about a call
    /// of `tool` with `arguments`. Makes the approver at the first call.
    /// `Err` has the reason of a denied call.
    fn ask_approver(&mut self, tool: &str, arguments: &Value) -> Result<(), String> {
        let on_ask = self.on_ask;
        let approver = self.approver.get_or_insert_with(|| match on_ask {
            OnAsk::Deny => Box::new(DenyApprover),
            OnAsk::Prompt | OnAsk::Judge => Box::new(PromptApprover::new()),
        });
        approver.approve(tool, arguments)
    }
}

/// The arguments of `call` as JSON. Some models send an empty string for a
/// call without arguments, which is an empty object.
fn arguments(call: &ToolCall) -> Result<Value, String> {
    if call.arguments.trim().is_empty() {
        return Ok(Value::Object(Default::default()));
    }
    serde_json::from_str(&call.arguments)
        .map_err(|err| format!("arguments of `{}` are not JSON: {err}", call.name))
}

/// The messages as a pretty JSON array in the chat completions format.
fn pretty(messages: &[Message]) -> String {
    let json: Vec<Value> = messages.iter().map(openai::message_json).collect();
    serde_json::to_string_pretty(&json).expect("JSON values always serialize")
}

/// JSON text, such as tool call arguments, as pretty JSON. Text that is not
/// JSON stays as it is.
fn pretty_json(text: &str) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(json) => serde_json::to_string_pretty(&json).expect("JSON values always serialize"),
        Err(_) => text.to_string(),
    }
}

/// The message that tells an `autonomous` agent to save its results, because
/// only `left` is left of its time limit `max`.
fn time_warning_text(left: Duration, max: Duration) -> String {
    let left = match left.as_secs() {
        seconds @ 0..120 => format!("{seconds} seconds"),
        seconds => format!("{} minutes", seconds.div_ceil(60)),
    };
    format!(
        "Time warning: about {left} are left of your time limit of {}. Save the best results \
         that you have so far now, in the files that the task names. After that, continue only \
         with work that you can finish in the time that is left. Before the time ends, reply \
         without tool calls, with your best result and a list of what is not done. At the end \
         of the time the run stops, and the next task gets the results that you saved.",
        format_duration(max)
    )
}

/// The task, followed by the input, or `None` if both are empty.
fn user_prompt(task: &str, input: &str) -> Option<String> {
    let input = input.trim();
    match (task.is_empty(), input.is_empty()) {
        (true, true) => None,
        (false, true) => Some(task.to_string()),
        (true, false) => Some(input.to_string()),
        (false, false) => Some(format!("{task}\n\nInput:\n{input}")),
    }
}

fn system_prompt(agent: AgentType) -> &'static str {
    match agent {
        AgentType::Coder => {
            "You are a coding agent that works in the current directory. Use the \
             tools to read, change and test code for the task. When you are done, \
             reply with a short summary of the changes, without tool calls."
        }
        AgentType::Autonomous => {
            "You are an autonomous agent that works in the current directory. Nobody \
             watches you while you work. Use the tools to do the task step by step. Read \
             before you change, and test your changes. When you think that the task is \
             done, reply with a short summary of the work, without tool calls."
        }
        AgentType::Summarizer => {
            "You are a summarizing agent. The user message has an instruction, an \
             expertise, a length limit for the summary, and the input text. Analyse the \
             input and find its key information. Then rewrite the input as a summary \
             that keeps all its key points. Keep the summary informative, concise and \
             to the point. If the input names numbers, quantities, dates or times, \
             names or concepts that are important to its key matter, keep them in the \
             summary. Do not add facts that are not in the input. Use the terms and the \
             point of view of the expertise. Stay within the length limit. Reply with \
             the summary only."
        }
    }
}
