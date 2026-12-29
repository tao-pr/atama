//! [`ClaudeAgentRun`]: one run of a `claude-agent` action.
//!
//! A run gets the agent and the environment (see [`super::lock`]), starts
//! a session, opens its event stream, and sends the task. Anthropic runs the
//! agent loop. Atama reads the events: it runs each local tool call, answers
//! each native tool call that waits for approval, and returns the last
//! message of the agent when the agent ends its turn. If the reply does not
//! match the output schema, or the `success_check=` command fails, the run
//! sends the error as the next `user.message`, up to `max_turns`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::api::{AgentsApi, EventStream, HttpAgentsApi};
use super::custom_tools::LocalTools;
use super::definition::{EnvironmentDefinition, check_existing_agent};
use super::events::{IdleStop, Permission, SessionEvent};
use super::lock::{AgentLock, LOCK_PATH};
use super::options::{AgentSource, ClaudeAgentConfig, EnvironmentSource, OnAsk};
use crate::actor::CLAUDE_AGENT;
use crate::agent_loop_openai_compat::ChatClient;
use crate::agent_loop_openai_compat::agent_options::{
    format_duration, named_profile, read_api_key,
};
use crate::agent_loop_openai_compat::checks::CommandCheck;
use crate::agent_loop_openai_compat::context::OnContextFull;
use crate::agent_loop_openai_compat::judge::JudgeApprover;
use crate::agent_loop_openai_compat::openai::OpenAiClient;
use crate::long_loop::{RoundLimits, RoundOutcome, RoundResult};
use crate::profile::ModelProfile;
use crate::progress::ActionProgress;
use crate::protect::Protect;
use crate::schema::{self, OutputSchema};
use crate::tools::{Approver, DenyApprover, PromptApprover};

/// How often the run checks the deadline and the signals while it waits for
/// an event.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// The most times that a run opens the stream again after it ends too
/// early.
pub const MAX_RECONNECTS: u32 = 3;

/// The message of a denied native tool call, if the approver gives no
/// reason.
const DENIED: &str = "the call was denied";

/// What the thread of the stream sends to the run.
enum StreamMessage {
    Event(SessionEvent),
    /// The stream ended, with the error if it failed.
    End(Option<String>),
}

/// One run of a `claude-agent` action.
///
/// The builder methods replace the parts of a run, for tests: the API
/// client, the lock file, the approver, the local tools and the clock.
pub struct ClaudeAgentRun<'a> {
    default_name: String,
    api: Option<Box<dyn AgentsApi + 'a>>,
    lock_path: PathBuf,
    approver: Option<Rc<RefCell<dyn Approver>>>,
    tools: Option<LocalTools>,
    schema_block: Option<OutputSchema>,
    environment_block: Option<EnvironmentDefinition>,
    debug: Option<Box<dyn Write + 'a>>,
    clock: Box<dyn Fn() -> Instant + 'a>,
    poll_interval: Duration,
    /// The model profile that `judge_model=` names.
    judge_profile: Option<ModelProfile>,
    /// The client of the judge of `on_ask=judge`. Without it, the run makes
    /// an [`OpenAiClient`] from the judge profile.
    judge_client: Option<Box<dyn ChatClient>>,
    /// The tokens that the judge used, for the token budget.
    judge_tokens: Rc<Cell<u64>>,
    /// `agent:claude-agent (<profile>)`, for the errors and the debug
    /// output.
    label: String,
    /// Gets the progress of the run, for `atama status`.
    progress: ActionProgress,
    /// The limits of a long loop on the run.
    limits: RoundLimits,
    /// The text of the last `agent.message` of the run.
    last_message: Option<String>,
    /// The handoff of a run that ends at a compaction of the server.
    handoff: Option<String>,
    /// The tokens of the session and of the judge.
    used_tokens: u64,
    /// The model ID of the agent, for the summary of the run.
    model: Option<String>,
    /// The cost of the session in cents, from the last `session.usage`.
    cost_cents: Option<u64>,
}

impl<'a> ClaudeAgentRun<'a> {
    /// A run whose agent has the name `default_name` without `name=`.
    pub fn new(default_name: &str) -> Self {
        ClaudeAgentRun {
            default_name: default_name.to_string(),
            api: None,
            lock_path: PathBuf::from(LOCK_PATH),
            approver: None,
            tools: None,
            schema_block: None,
            environment_block: None,
            debug: None,
            clock: Box::new(Instant::now),
            poll_interval: DEFAULT_POLL_INTERVAL,
            judge_profile: None,
            judge_client: None,
            judge_tokens: Rc::new(Cell::new(0)),
            label: CLAUDE_AGENT.to_string(),
            progress: ActionProgress::disabled(),
            limits: RoundLimits::default(),
            last_message: None,
            handoff: None,
            used_tokens: 0,
            cost_cents: None,
            model: None,
        }
    }

    /// Runs the action as one round of a long loop with `limits` (see
    /// [`crate::long_loop`]). The time, the tokens and the cost that the
    /// loop has left limit the run. A compaction of the server ends the run
    /// with a handoff, unless the action sets `on_context_full=`, and so
    /// does the compaction after `max_compactions=`. The handoff is the
    /// last message of the agent.
    pub fn round_limits(mut self, limits: RoundLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Reports the session, the turns, the tokens, the tool calls and the
    /// check failures of the run to `progress` (see
    /// [`crate::progress::AgentState`]).
    pub fn progress(mut self, progress: ActionProgress) -> Self {
        self.progress = progress;
        self
    }

    /// Uses `api` instead of an [`HttpAgentsApi`] for the profile.
    pub fn api(mut self, api: impl AgentsApi + 'a) -> Self {
        self.api = Some(Box::new(api));
        self
    }

    /// Uses the lock file at `path` instead of [`LOCK_PATH`].
    pub fn lock_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.lock_path = path.into();
        self
    }

    /// Uses `approver` instead of the approver of `on_ask=`.
    pub fn approver(mut self, approver: Rc<RefCell<dyn Approver>>) -> Self {
        self.approver = Some(approver);
        self
    }

    /// Uses `tools` instead of the tools of `local_tools=`.
    pub fn with_tools(mut self, tools: LocalTools) -> Self {
        self.tools = Some(tools);
        self
    }

    /// The schema block that `output_schema=<name>` names.
    pub fn schema_block(mut self, block: Option<OutputSchema>) -> Self {
        self.schema_block = block;
        self
    }

    /// The ```` ```claude-env:<name> ```` block that `environment=<name>`
    /// names.
    pub fn environment_block(mut self, block: Option<EnvironmentDefinition>) -> Self {
        self.environment_block = block;
        self
    }

    /// Writes the session, each event and each answer of the run to `out`.
    pub fn debug(mut self, out: impl Write + 'a) -> Self {
        self.debug = Some(Box::new(out));
        self
    }

    /// Uses `clock` instead of [`Instant::now`] for the time limit.
    pub fn clock(mut self, clock: impl Fn() -> Instant + 'a) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Checks the deadline and the signals every `interval` while the run
    /// waits for an event.
    pub fn poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = interval;
        self
    }

    /// The model profile that `judge_model=<name>` names. The judge of
    /// `on_ask=judge` uses it, as the judges of an `autonomous` agent do.
    pub fn judge_profile(mut self, profile: Option<ModelProfile>) -> Self {
        self.judge_profile = profile;
        self
    }

    /// Uses `client` for the judge of `on_ask=judge`, instead of a client
    /// of the judge profile.
    pub fn judge_client(mut self, client: impl ChatClient + 'static) -> Self {
        self.judge_client = Some(Box::new(client));
        self
    }

    /// Runs the action with the options `params`, the model profile
    /// `profile` and the input `input`, and returns how the round ended, for
    /// a long loop and for an action without a loop. It reads the
    /// environment of the process.
    pub fn run_round(
        self,
        params: &[String],
        profile: Option<&ModelProfile>,
        input: &str,
    ) -> RoundResult {
        self.run_round_with_env(params, profile, input, &|name| std::env::var(name).ok())
    }

    /// Runs the action as [`ClaudeAgentRun::run_round`] does, with the
    /// environment `env`, and returns the output or the error. Tests use it.
    pub fn run_with_env(
        self,
        params: &[String],
        profile: Option<&ModelProfile>,
        input: &str,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<String, String> {
        self.run_round_with_env(params, profile, input, env)
            .into_result()
    }

    /// Runs the round as [`ClaudeAgentRun::run_round`] does, with the
    /// environment `env`. An invalid configuration is
    /// [`RoundOutcome::Fatal`].
    pub fn run_round_with_env(
        mut self,
        params: &[String],
        profile: Option<&ModelProfile>,
        input: &str,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> RoundResult {
        if let Some(profile) = profile {
            self.label = format!("{CLAUDE_AGENT} ({})", profile.name);
        }
        let label = self.label.clone();
        let start = (self.clock)();
        let configured = ClaudeAgentConfig::from_params(
            params,
            profile,
            self.environment_block.as_ref(),
            &self.default_name,
            env,
        )
        .and_then(|mut config| {
            if config.on_ask == OnAsk::Judge && self.judge_client.is_none() {
                self.judge_client = Some(self.make_judge_client(&config, env)?);
            }
            let limits = self.limits;
            if let Some(max) = limits.max_time {
                config.max_time = config.max_time.min(max);
            }
            config.token_budget = RoundLimits::cap(config.token_budget, limits.token_budget);
            config.max_cost_cents = RoundLimits::cap(config.max_cost_cents, limits.max_cost_cents);
            if limits.in_loop && !params.iter().any(|p| p.starts_with("on_context_full=")) {
                config.on_context_full = OnContextFull::Handoff;
            }
            Ok(config)
        });
        let outcome = match configured {
            Err(error) => RoundOutcome::Fatal(format!("{label}: {error}")),
            Ok(config) => match self.run_with(&config, input, start) {
                Ok(output) => RoundOutcome::Done(output),
                Err(error) => {
                    let error = format!("{label}: {error}");
                    let summary = self.handoff.take().or_else(|| {
                        self.limits
                            .wants_summary()
                            .then(|| self.last_message.take())
                            .flatten()
                    });
                    match summary {
                        Some(summary) => RoundOutcome::Handoff { summary, error },
                        None => RoundOutcome::Failed(error),
                    }
                }
            },
        };
        let tokens = self.used_tokens + self.judge_tokens.get();
        if tokens > 0 {
            // The judge can answer after the last usage event.
            self.progress.agent(|agent| agent.tokens = tokens);
        }
        RoundResult {
            outcome,
            tokens,
            cost_cents: self.cost_cents,
        }
    }

    fn run_with(
        &mut self,
        config: &ClaudeAgentConfig,
        input: &str,
        start: Instant,
    ) -> Result<String, String> {
        let output_schema = config
            .output_schema
            .as_deref()
            .map(|value| schema::load(value, self.schema_block.as_ref()))
            .transpose()?;
        let protect = match config.protect.is_empty() {
            true => None,
            false => {
                let cwd = crate::protect::working_dir()?;
                Some(Arc::new(Protect::new(&config.protect, &cwd)?))
            }
        };
        #[cfg(not(target_os = "macos"))]
        if protect.is_some() && config.local_tools.iter().any(|tool| tool == "bash") {
            return Err(
                "`protect=` needs `sandbox-exec` for the local `bash` tool, which only macOS \
                 has. Remove `bash` from `local_tools=`"
                    .to_string(),
            );
        }
        let mut message = first_message(config, input, output_schema.as_ref(), protect.as_deref())?;
        let deadline = start + config.max_time;
        let success_check = config
            .success_check
            .clone()
            .map(|command| CommandCheck::new(command).with_deadline_time(Some(deadline)));

        let approver: Rc<RefCell<dyn Approver>> = match self.approver.clone() {
            Some(approver) => approver,
            None => match config.on_ask {
                OnAsk::Prompt => Rc::new(RefCell::new(PromptApprover::new())),
                OnAsk::Deny => Rc::new(RefCell::new(DenyApprover)),
                OnAsk::Judge => {
                    let mut client = self
                        .judge_client
                        .take()
                        .expect("run_with_env makes the client of the judge");
                    client.set_deadline_time(Some(deadline));
                    let guardrails = config.guardrails.as_deref().unwrap_or_default();
                    let judge = JudgeApprover::new(client, guardrails);
                    self.judge_tokens = judge.tokens();
                    Rc::new(RefCell::new(judge))
                }
            },
        };
        let denied = Rc::new(Cell::new(false));
        let approver: Rc<RefCell<dyn Approver>> = Rc::new(RefCell::new(NotedApprover {
            approver,
            denied: denied.clone(),
        }));
        let mut tools = match self.tools.take() {
            Some(tools) => tools,
            None => LocalTools::from_names(&config.local_tools, config.autonomy, approver.clone())?,
        };
        tools.set_deadline_time(Some(deadline));
        tools.set_protect(protect);

        let mut api = match self.api.take() {
            Some(api) => api,
            None => Box::new(HttpAgentsApi::new(&config.base_url, &config.api_key)),
        };
        let api = api.as_mut();
        // After a signal, Atama waits for the hold, so that the session
        // gets `user.interrupt` and does not run on without the job.
        let _hold = crate::signals::hold();
        let session = self.start_session(api, config)?;
        self.progress.agent_run_started(self.model.as_deref());
        self.progress.agent(|agent| {
            agent.agent = "claude-agent".to_string();
            agent.profile = Some(config.profile.clone());
            agent.turn = Some(1);
            agent.max_turns = Some(config.max_turns);
            agent.token_budget = config.token_budget;
            agent.time_limit_s = Some(config.max_time.as_secs());
            agent.session = Some(session.clone());
        });
        // The stream must be open before the first message, because it
        // gives only the events after it opens.
        let receiver = open_stream_for(api, &session)?;
        let mut run = Session {
            id: session,
            receiver,
            seen: HashSet::new(),
            last_reply: None,
            last_error: None,
            tokens: 0,
            turns: 1,
            compactions: 0,
            reconnects: 0,
        };
        api.send_events(&run.id, &[user_message(&message)])?;
        // The names of the native tool calls without a result, by their ID.
        let mut native_calls: HashMap<String, String> = HashMap::new();

        loop {
            let now = (self.clock)();
            if now >= deadline {
                interrupt(api, &run.id);
                return Err(format!(
                    "the session `{}` stopped after {}, because the time limit of the run is \
                     used",
                    run.id,
                    format_duration(config.max_time)
                ));
            }
            if crate::signals::stopping() {
                interrupt(api, &run.id);
                return Err(format!("the session `{}` stopped by a signal", run.id));
            }
            let events = match run.receiver.recv_timeout(self.poll_interval) {
                Ok(StreamMessage::Event(event)) => vec![event],
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(StreamMessage::End(error)) => run.reconnect(api, error)?,
                Err(RecvTimeoutError::Disconnected) => run.reconnect(api, None)?,
            };
            for event in events {
                if !event.id().is_empty() && !run.seen.insert(event.id().to_string()) {
                    continue;
                }
                let elapsed = (self.clock)().saturating_duration_since(start);
                self.write_debug(&format!(
                    "{} of {}: {}",
                    format_duration(Duration::from_secs(elapsed.as_secs())),
                    format_duration(config.max_time),
                    describe(&event)
                ));
                if let SessionEvent::AgentToolUse { name, .. }
                | SessionEvent::CustomToolUse { name, .. } = &event
                {
                    self.progress.tool_called(name);
                }
                match &event {
                    SessionEvent::AgentToolUse {
                        id,
                        name,
                        permission,
                        ..
                    } => {
                        if *permission == Permission::Deny {
                            self.progress.tool_denied(name);
                        } else {
                            native_calls.insert(id.clone(), name.clone());
                        }
                    }
                    SessionEvent::AgentToolResult {
                        tool_use_id: Some(id),
                        is_error,
                        ..
                    } => {
                        if let Some(name) = native_calls.remove(id)
                            && *is_error
                        {
                            self.progress.tool_failed(&name);
                        }
                    }
                    _ => {}
                }
                match event {
                    SessionEvent::AgentMessage { text, .. } => {
                        self.last_message = Some(text.clone());
                        run.last_reply = Some(text);
                    }
                    SessionEvent::CustomToolUse { id, name, input } => {
                        denied.set(false);
                        let (content, is_error) = match tools.call(&name, &input) {
                            Ok(result) => (result, false),
                            Err(error) => (error, true),
                        };
                        if denied.get() {
                            self.progress.tool_denied(&name);
                        } else if is_error {
                            self.progress.tool_failed(&name);
                        }
                        self.write_debug(&format!(
                            "{name} {}: {content}",
                            if is_error { "failed" } else { "returned" }
                        ));
                        api.send_events(
                            &run.id,
                            &[json!({
                                "type": "user.custom_tool_result",
                                "custom_tool_use_id": id,
                                "content": [{"type": "text", "text": content}],
                                "is_error": is_error,
                            })],
                        )?;
                        self.check_tokens(api, &run, config)?;
                    }
                    SessionEvent::AgentToolUse {
                        id,
                        name,
                        input,
                        permission: Permission::Ask,
                    } => {
                        let answer = approver.borrow_mut().approve(&name, &input);
                        if answer.is_err() {
                            // Its result is an error too, but it did not run.
                            native_calls.remove(&id);
                            self.progress.tool_denied(&name);
                        }
                        let confirmation = match answer {
                            Ok(()) => json!({
                                "type": "user.tool_confirmation",
                                "tool_use_id": id,
                                "result": "allow",
                            }),
                            Err(reason) => json!({
                                "type": "user.tool_confirmation",
                                "tool_use_id": id,
                                "result": "deny",
                                "deny_message": if reason.is_empty() { DENIED.to_string() } else { reason },
                            }),
                        };
                        self.write_debug(&format!(
                            "{name}: {}{}",
                            confirmation["result"].as_str().unwrap_or_default(),
                            confirmation["deny_message"]
                                .as_str()
                                .map(|reason| format!(" ({reason})"))
                                .unwrap_or_default()
                        ));
                        api.send_events(&run.id, &[confirmation])?;
                        self.check_tokens(api, &run, config)?;
                    }
                    SessionEvent::Usage { usage, .. } => {
                        run.tokens = usage.total_tokens();
                        self.used_tokens = run.tokens;
                        if let Some(cents) = usage.list_cost_cents {
                            let added = cents.saturating_sub(self.cost_cents.unwrap_or(0));
                            self.progress.usage(|usage| {
                                usage.cost_cents = Some(usage.cost_cents.unwrap_or(0) + added);
                            });
                            self.cost_cents = Some(cents);
                        }
                        let tokens = run.tokens + self.judge_tokens.get();
                        self.progress.agent(|agent| agent.tokens = tokens);
                        self.check_tokens(api, &run, config)?;
                    }
                    SessionEvent::Error { message, .. } => run.last_error = Some(message),
                    SessionEvent::ContextCompacted { .. } => {
                        run.compactions += 1;
                        let compactions = run.compactions;
                        self.progress.agent_event(
                            "compacted",
                            json!({"compactions": compactions}),
                            |agent| agent.compactions = compactions,
                        );
                        let ends = match config.on_context_full {
                            OnContextFull::Compact => compactions > config.max_compactions,
                            OnContextFull::Handoff | OnContextFull::Stop => true,
                        };
                        if ends {
                            interrupt(api, &run.id);
                            // In a long loop, the end of the compactions starts
                            // a new round.
                            let hands_off = config.on_context_full == OnContextFull::Handoff
                                || (self.limits.in_loop
                                    && config.on_context_full == OnContextFull::Compact);
                            if hands_off {
                                self.handoff = Some(self.last_message.clone().unwrap_or_else(|| {
                                    "The session compacted its context before the agent wrote a \
                                     message."
                                        .to_string()
                                }));
                            }
                            return Err(compaction_error(&run.id, compactions, config));
                        }
                    }
                    SessionEvent::StatusIdle { stop, .. } => match stop {
                        IdleStop::RequiresAction { .. } => {}
                        IdleStop::EndTurn => {
                            let reply = run.last_reply.take().ok_or_else(|| {
                                format!("the session `{}` ended its turn without a message", run.id)
                            })?;
                            let retry = match self.final_check(
                                reply,
                                output_schema.as_ref(),
                                success_check.as_ref(),
                            ) {
                                Ok(output) => return Ok(output),
                                Err(retry) => retry,
                            };
                            self.progress.agent_event(
                                "check_failed",
                                json!({"check": retry.failure, "error": retry.error}),
                                |agent| agent.set_last_check(&retry.error),
                            );
                            if run.turns >= config.max_turns {
                                return Err(format!(
                                    "{} after {} turns: {}",
                                    retry.failure, run.turns, retry.error
                                ));
                            }
                            message = retry.message;
                            api.send_events(&run.id, &[user_message(&message)])?;
                            run.turns += 1;
                            let turn = run.turns;
                            self.progress.agent(|agent| agent.turn = Some(turn));
                        }
                        IdleStop::RetriesExhausted => {
                            return Err(run.failure("failed after its retries"));
                        }
                        IdleStop::BudgetReached => {
                            let cost = config
                                .max_cost_cents
                                .map(|cents| format!(" of ${}.{:02}", cents / 100, cents % 100))
                                .unwrap_or_default();
                            return Err(format!("the session `{}` used its budget{cost}", run.id));
                        }
                        IdleStop::Other(reason) => {
                            return Err(run.failure(&format!("stopped with `{reason}`")));
                        }
                    },
                    SessionEvent::StatusTerminated { .. } => {
                        return Err(run.failure("ended before the agent finished its turn"));
                    }
                    _ => {}
                }
            }
        }
    }

    /// Gets the agent and the environment, and creates the session.
    /// Returns the ID of the session.
    fn start_session(
        &mut self,
        api: &mut dyn AgentsApi,
        config: &ClaudeAgentConfig,
    ) -> Result<String, String> {
        let needs_lock = matches!(config.agent, AgentSource::Managed(_))
            || matches!(config.environment, EnvironmentSource::Managed(_));
        let mut lock = match needs_lock {
            true => Some(AgentLock::load(&self.lock_path)?),
            false => None,
        };
        let agent = match &config.agent {
            AgentSource::Managed(definition) => {
                self.model = Some(definition.model.clone());
                let lock = lock
                    .as_mut()
                    .expect("the lock is loaded for a managed agent");
                let agent = lock.ensure_agent(api, &definition.name, &definition.to_json())?;
                json!({"type": "agent", "id": agent.id, "version": agent.version})
            }
            AgentSource::Existing(id) => {
                let agent = api.get_agent(id)?;
                check_existing_agent(&agent, &config.local_tools)?;
                // The API gives the model as an object or as its ID.
                self.model = agent["model"]["id"]
                    .as_str()
                    .or(agent["model"].as_str())
                    .map(str::to_string);
                match agent["version"].as_u64() {
                    Some(version) => json!({"type": "agent", "id": id, "version": version}),
                    None => json!(id),
                }
            }
        };
        let environment = match &config.environment {
            EnvironmentSource::Managed(definition) => {
                let lock = lock
                    .as_mut()
                    .expect("the lock is loaded for a managed environment");
                lock.ensure_environment(api, &definition.name, &definition.to_json())?
            }
            EnvironmentSource::Existing(id) => id.clone(),
        };
        let mut body = json!({
            "agent": agent,
            "environment_id": environment,
            "title": format!("atama: {}", self.default_name),
        });
        if let Some(cents) = config.max_cost_cents {
            body["budget"] = json!({
                "type": "limit",
                "max_list_cost": {"amount": cents.to_string(), "currency": "USD"},
            });
        }
        let session = api.create_session(&body)?;
        self.write_debug(&format!(
            "agent {} in environment {environment}, session {session}",
            agent["id"].as_str().or(agent.as_str()).unwrap_or_default()
        ));
        self.write_debug(&format!(
            "console https://platform.claude.com/workspaces/default/sessions/{session}"
        ));
        Ok(session)
    }

    /// Makes the client of the judge from the profile that `judge_model=`
    /// names, with the API key of that profile.
    fn make_judge_client(
        &self,
        config: &ClaudeAgentConfig,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Box<dyn ChatClient>, String> {
        let name = config.judge_model.as_deref().unwrap_or_default();
        let judge = named_profile(name, self.judge_profile.as_ref())?;
        let api_key = read_api_key(judge, env)?;
        self.progress.usage(|usage| {
            usage.judge_models.insert(judge.model.clone());
        });
        Ok(Box::new(
            OpenAiClient::new(&judge.base_url, &judge.model, api_key).with_thinking(judge.thinking),
        ))
    }

    /// Fails, and interrupts the session, if the session and the judge used
    /// more tokens than `token_budget=`.
    fn check_tokens(
        &self,
        api: &mut dyn AgentsApi,
        run: &Session,
        config: &ClaudeAgentConfig,
    ) -> Result<(), String> {
        let Some(budget) = config.token_budget else {
            return Ok(());
        };
        let judge = self.judge_tokens.get();
        let used = run.tokens + judge;
        if used <= budget {
            return Ok(());
        }
        interrupt(api, &run.id);
        let of_judge = match judge {
            0 => String::new(),
            n => format!(" ({n} of them by the judge)"),
        };
        Err(format!(
            "the session `{}` used {used} tokens{of_judge}, more than its budget of {budget}",
            run.id
        ))
    }

    /// Checks the reply at the end of a turn: first the output schema,
    /// then the success check. Returns the output, or what to send to the
    /// agent for the next turn.
    fn final_check(
        &mut self,
        reply: String,
        output_schema: Option<&OutputSchema>,
        success_check: Option<&CommandCheck>,
    ) -> Result<String, Retry> {
        let output = match output_schema {
            None => reply,
            Some(schema) => schema.check_reply(&reply).map_err(|error| Retry {
                message: format!(
                    "Your reply is not valid: {error}\nReply again with only the JSON value."
                ),
                failure: "the reply does not match the output schema".to_string(),
                error,
            })?,
        };
        let Some(check) = success_check else {
            return Ok(output);
        };
        match check.run() {
            Ok(()) => {
                self.write_debug(&format!("success check `{}` passed", check.command()));
                Ok(output)
            }
            Err(error) => {
                self.write_debug(&format!(
                    "success check `{}` failed: {error}",
                    check.command()
                ));
                Err(Retry {
                    message: check.retry_message(&error),
                    failure: format!("the success check `{}` failed", check.command()),
                    error,
                })
            }
        }
    }

    fn write_debug(&mut self, text: &str) {
        let label = &self.label;
        if let Some(out) = self.debug.as_mut() {
            let _ = writeln!(out, "=== {label} {text}");
        }
    }
}

/// A failed check at the end of a turn.
struct Retry {
    /// The next `user.message`.
    message: String,
    /// What failed, for the error of the run after the last turn.
    failure: String,
    error: String,
}

/// The state of an open session.
struct Session {
    id: String,
    receiver: Receiver<StreamMessage>,
    /// The IDs of the events that the run handled.
    seen: HashSet<String>,
    /// The text of the last `agent.message` of the turn.
    last_reply: Option<String>,
    /// The message of the last `session.error`.
    last_error: Option<String>,
    /// The tokens of the last `session.usage`.
    tokens: u64,
    /// The `user.message` events that the run sent.
    turns: u32,
    /// The `agent.thread_context_compacted` events.
    compactions: u32,
    reconnects: u32,
}

impl Session {
    /// Opens the stream again after it ended, and returns the events of the
    /// history of the session. The run skips the events that it handled.
    ///
    /// Fails after [`MAX_RECONNECTS`] times.
    fn reconnect(
        &mut self,
        api: &mut dyn AgentsApi,
        error: Option<String>,
    ) -> Result<Vec<SessionEvent>, String> {
        if self.reconnects >= MAX_RECONNECTS {
            let reason = error.map(|error| format!(": {error}")).unwrap_or_default();
            return Err(format!(
                "the stream of the session `{}` ended {MAX_RECONNECTS} times{reason}",
                self.id
            ));
        }
        self.reconnects += 1;
        self.receiver = open_stream_for(api, &self.id)?;
        Ok(api.list_events(&self.id)?)
    }

    fn failure(&self, what: &str) -> String {
        let reason = self
            .last_error
            .as_ref()
            .map(|error| format!(": {error}"))
            .unwrap_or_default();
        format!("the session `{}` {what}{reason}", self.id)
    }
}

/// Opens the stream of `session`, and starts a thread that sends its events
/// to the returned receiver.
fn open_stream_for(
    api: &mut dyn AgentsApi,
    session: &str,
) -> Result<Receiver<StreamMessage>, String> {
    let mut stream: Box<dyn EventStream> = api.open_stream(session)?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        loop {
            let message = match stream.next_event() {
                Ok(Some(event)) => StreamMessage::Event(event),
                Ok(None) => StreamMessage::End(None),
                Err(error) => StreamMessage::End(Some(error)),
            };
            let end = matches!(message, StreamMessage::End(_));
            if sender.send(message).is_err() || end {
                return;
            }
        }
    });
    Ok(receiver)
}

/// Sends `user.interrupt`. It ignores an error, because the run fails
/// anyway.
fn interrupt(api: &mut dyn AgentsApi, session: &str) {
    let _ = api.send_events(session, &[json!({"type": "user.interrupt"})]);
}

fn user_message(text: &str) -> Value {
    json!({"type": "user.message", "content": [{"type": "text", "text": text}]})
}

/// The text of the first `user.message`: the task and the input, as the
/// OpenAI loop writes them, then the instructions of the output schema and
/// of the protected paths.
///
/// Fails if the action has no task and no input.
fn first_message(
    config: &ClaudeAgentConfig,
    input: &str,
    output_schema: Option<&OutputSchema>,
    protect: Option<&Protect>,
) -> Result<String, String> {
    let input = input.trim();
    let mut text = match (config.task.is_empty(), input.is_empty()) {
        (true, true) => return Err("the action has no `task=` and no input".to_string()),
        (false, true) => config.task.clone(),
        (true, false) => input.to_string(),
        (false, false) => format!("{}\n\nInput:\n{input}", config.task),
    };
    if let Some(schema) = output_schema {
        text.push_str(&format!("\n\n{}", schema.instruction()));
    }
    if let Some(protect) = protect {
        text.push_str(&format!("\n\n{}", protect.instruction()));
    }
    Ok(text)
}

/// One line about `event`, for the debug output.
/// The error of a run that the compaction number `compactions` of the
/// server ends, with the `on_context_full=` of `config`.
fn compaction_error(session: &str, compactions: u32, config: &ClaudeAgentConfig) -> String {
    match config.on_context_full {
        OnContextFull::Compact => format!(
            "the session `{session}` compacted its context {compactions} times, more than \
             `max_compactions={}`",
            config.max_compactions
        ),
        on_full => format!(
            "the session `{session}` compacted its context, and `on_context_full={on_full}` \
             ends the run"
        ),
    }
}

/// An approver that notes a denied call, so that the summary of the run
/// counts it as denied and not as failed.
struct NotedApprover {
    approver: Rc<RefCell<dyn Approver>>,
    denied: Rc<Cell<bool>>,
}

impl Approver for NotedApprover {
    fn approve(&mut self, tool: &str, arguments: &Value) -> Result<(), String> {
        let answer = self.approver.borrow_mut().approve(tool, arguments);
        self.denied.set(answer.is_err());
        answer
    }
}

fn describe(event: &SessionEvent) -> String {
    match event {
        SessionEvent::AgentMessage { text, .. } => format!("agent.message: {text}"),
        SessionEvent::AgentToolUse {
            name,
            input,
            permission,
            ..
        } => format!("agent.tool_use {name} ({permission:?}): {input}"),
        SessionEvent::AgentToolResult { is_error, .. } => {
            format!(
                "agent.tool_result{}",
                if *is_error { " (error)" } else { "" }
            )
        }
        SessionEvent::CustomToolUse { name, input, .. } => {
            format!("agent.custom_tool_use {name}: {input}")
        }
        SessionEvent::StatusRunning { .. } => "session.status_running".to_string(),
        SessionEvent::StatusIdle { stop, .. } => format!("session.status_idle ({stop:?})"),
        SessionEvent::StatusRescheduled { .. } => "session.status_rescheduled".to_string(),
        SessionEvent::StatusTerminated { .. } => "session.status_terminated".to_string(),
        SessionEvent::ContextCompacted { .. } => "agent.thread_context_compacted".to_string(),
        SessionEvent::Usage { usage, .. } => format!(
            "session.usage: {} tokens{}",
            usage.total_tokens(),
            usage
                .list_cost_cents
                .map(|cents| format!(", ${}.{:02}", cents / 100, cents % 100))
                .unwrap_or_default()
        ),
        SessionEvent::Error { message, .. } => format!("session.error: {message}"),
        SessionEvent::Other { kind, .. } => kind.clone(),
    }
}
