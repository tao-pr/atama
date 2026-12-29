//! Actors: the implementations that carry out a task's actions.

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ureq::http::Response;
use ureq::{Agent, Body, RequestBuilder};

use crate::agent_loop_claude::ClaudeAgentRun;
use crate::agent_loop_claude::definition::EnvironmentDefinition;
use crate::agent_loop_openai_compat::AgentToolLoop;
use crate::budget_block::BudgetBlock;
use crate::download::{self, DownloadOptions};
use crate::http::{agent, read_response};
use crate::long_loop::{LongLoop, RoundLimits, RoundResult};
use crate::loop_block::LoopBlock;
use crate::passer::Passer;
use crate::profile::ModelProfile;
use crate::progress::ActionProgress;
use crate::sandbox::Sandbox;
use crate::schema::OutputSchema;
use crate::tavily::SearchConfig;
use crate::websearch::WebSearchOptions;

mod display;
pub mod list_files;

pub use display::CLAUDE_AGENT;

/// The options of a `foreach` action. The default runs each line, and stops
/// at the first error.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ForEachOptions {
    /// `max_items=`: the most lines that run.
    pub max_items: Option<usize>,
    /// `on_error=continue`: a failed line does not stop the others, and the
    /// output is one JSON line for each line of the input.
    pub continue_on_error: bool,
}

/// One action of a task, and how to carry it out.
///
/// The parser makes an actor from each action statement in the job file. The
/// first word of the statement selects the variant (see the `FromStr` impl in
/// [`crate::parser`]), and [`std::fmt::Display`] writes the statement back
/// (see `src/actor/display.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// Runs a command in bash.
    /// Always carry stdout as output
    BashScript {
        /// The command or script to run.
        cmd: String,
        /// Arguments passed to the command, in order.
        params: Vec<String>,
    },
    /// Sends an HTTP request.
    /// ApiCall carries response body as output
    ApiCall {
        verb: ApiVerb,
        url: String,
        input_file: Option<String>,
        payload: Option<String>,
        auth: Option<Auth>,
    },
    /// Downloads a file.
    /// Download from URL carries downloaded file path as output
    DownloadFromUrl {
        /// The address. `None` takes the address from the input.
        url: Option<String>,
        auth: Option<Auth>,
        /// Specify MIME type of the output if aware of
        mime: Option<String>,
        /// Output dir it not specified, will write to temp dir
        output_dir: Option<String>,
        /// The rules for the address, the type, the size, the time and the
        /// place of the file.
        options: DownloadOptions,
    },
    /// Runs an agent of the given type.
    AgentTool {
        agent: AgentType,
        /// Options of the agent, in order, such as `task=Fix the tests`.
        /// The parser removes the quotes around a value (see
        /// [`crate::agent_loop_openai_compat::agent_options::AgentConfig`]).
        params: Vec<String>,
        /// The model profile that `model=` names. The job parser sets it
        /// from the ```` ```config ```` block of the job (see
        /// [`crate::profile`]). An action parsed on its own has `None`.
        profile: Option<ModelProfile>,
        /// The schema block that `output_schema=<name>` names. The job
        /// parser sets it from the ```` ```json:<name> ```` blocks of the job
        /// (see [`crate::schema`]). It is `None` if the action has no
        /// `output_schema=`, its value is a path, or the action is parsed on
        /// its own.
        output_schema: Option<OutputSchema>,
        /// The budget block that `budget=<name>` names. The job parser sets it
        /// from the ```` ```budget:<name> ```` blocks of the job (see
        /// [`crate::budget_block`]). It is `None` if the action has no
        /// `budget=`, or the action is parsed on its own.
        budget_block: Option<BudgetBlock>,
        /// The model profile that `judge_model=` names. The job parser sets
        /// it from the ```` ```config ```` block of the job. It is `None` if
        /// the action has no `judge_model=`, or it is parsed on its own. It
        /// is in a box, so that it does not make every `Actor` larger.
        judge_profile: Option<Box<ModelProfile>>,
    },
    /// Runs a Claude Managed Agent (`agent:claude-agent`) with
    /// [`ClaudeAgentRun`]. Carries the last message of the agent as output.
    ClaudeAgent {
        /// Options of the agent, in order, such as `task=Fix the tests`.
        params: Vec<String>,
        /// The model profile that `model=` names. The job parser sets it.
        /// An action parsed on its own has `None`.
        profile: Option<ModelProfile>,
        /// The schema block that `output_schema=<name>` names, as for
        /// [`Actor::AgentTool`].
        output_schema: Option<OutputSchema>,
        /// The ```` ```claude-env:<name> ```` block that `environment=<name>`
        /// names. The job parser sets it.
        environment: Option<EnvironmentDefinition>,
        /// The name of the agent without `name=`, as in
        /// `atama-my-job-search-1`. The job parser makes it from the names
        /// of the job and the task, and the number of the action.
        default_name: String,
        /// The model profile that `judge_model=` names, for `on_ask=judge`,
        /// as for [`Actor::AgentTool`].
        judge_profile: Option<Box<ModelProfile>>,
    },
    /// Searches the web with the Tavily API.
    /// Carries the search response as JSON as output
    TavilySearch {
        /// Options and query words, in order (see
        /// [`SearchConfig::from_params`]).
        params: Vec<String>,
    },
    /// Searches the web for a topic with the Tavily API. Carries the
    /// response body from Tavily, unchanged, as output.
    WebSearch(WebSearchOptions),
    /// Runs the action once for each line of its input, with that line as
    /// the input. Carries the outputs of all runs, in order, one after the
    /// other, as output (see [`ForEachOptions`]).
    ForEach(Box<Actor>, ForEachOptions),
    /// Reads a text file. The path is `path`, or else the input of the
    /// action. Carries the content of the file, unchanged, as output.
    ReadFile {
        /// The path from the action statement. `None` reads the path from
        /// the input.
        path: Option<String>,
        /// From `sandbox=workdir`: read only in the working directory.
        sandbox: bool,
    },
    /// Lists the files of one directory whose names match a glob pattern,
    /// without going into subdirectories. Carries one path per line, sorted
    /// by name, as output (see [`list_files::list_files`]).
    ListFiles {
        /// The directory from `dir=`. `None` reads the directory from the
        /// input.
        dir: Option<String>,
        /// The glob pattern of the file names, from `pattern=`. The default
        /// is [`list_files::DEFAULT_PATTERN`].
        pattern: String,
    },
    /// Writes its input to the file at `path`. Carries its input, unchanged,
    /// as output.
    WriteFile {
        /// The path of the file.
        path: String,
        /// From `sandbox=workdir`: write only in the working directory.
        sandbox: bool,
    },
    /// Runs a command in bash inside the macOS sandbox (`sandbox-exec`), with
    /// the profile [`SANDBOX_PROFILE`]. Carries stdout as output.
    BashSandbox { cmd: String, params: Vec<String> },
    /// Runs an agent action again and again, in rounds, until the checks of
    /// its loop block pass (see [`crate::long_loop`]). Carries the output of
    /// the round whose checks passed as output.
    Looped {
        /// The agent action of each round.
        inner: Box<Actor>,
        /// The ```` ```loop:<name> ```` block that `loop=<name>` names.
        block: Box<LoopBlock>,
        /// The profile of the judge of `success:`: the profile of
        /// `judge_model:` of the block, else the profile of the action. The
        /// job parser sets it.
        judge_profile: Option<Box<ModelProfile>>,
    },
    /// Does nothing. Carries its input as output unchanged.
    MockPlaceholder,
    /// Always fails, to emulate a failing action.
    MockFail,
}

/// Verbs https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Methods
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiVerb {
    GET,
    POST,
    PUT,
    DELETE,
    PATCH,
    HEAD,
}

/// The type of agent that an [`Actor::AgentTool`] runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentType {
    /// Writes code.
    Coder,
    /// Summarizes its input.
    Summarizer,
    /// Works on a task in iterations until its success check passes or a
    /// limit stops it.
    Autonomous,
}

/// How an [`Actor::ApiCall`] authenticates with the API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auth {
    /// Sends `Authorization: Bearer <token>`.
    Bearer {
        /// The opaque access token.
        token: Passer,
    },
    /// Sends a signed JSON Web Token as `Authorization: Bearer <token>`.
    Jwt {
        /// The encoded JWT (`header.payload.signature`).
        token: Passer,
    },
    /// OAuth 2.0 client credentials grant: fetches an access token from
    /// `token_url`, then sends it as a bearer token.
    OAuth2 {
        /// The authorization server's token endpoint.
        token_url: String,
        client_id: Passer,
        client_secret: Passer,
        /// Scopes to request. Empty to use the server's default scopes.
        scopes: Vec<String>,
    },
    /// Sends a static key in a request header.
    ApiKey {
        /// Name of the header that carries the key, e.g. `X-API-Key`.
        header: String,
        /// The key value.
        key: Passer,
    },
}

impl Actor {
    /// Carries out the action and returns its output.
    ///
    /// `input` is the output of the previous action in the task. For the
    /// first action of a task, it is the output of the previous task. It is
    /// empty when there is no previous output.
    ///
    /// - [`Actor::BashScript`] runs `cmd` in bash with `params` as its
    ///   arguments and `input` on stdin, and returns stdout.
    /// - [`Actor::ApiCall`] sends a request and returns the response body.
    ///   The request body is `payload`, else the contents of `input_file`,
    ///   else `input`. `GET`, `DELETE` and `HEAD` send no body. A `HEAD`
    ///   response has no body, so its output is empty.
    /// - [`Actor::DownloadFromUrl`] sends a `GET` request, saves the response
    ///   body to a file, and returns the file path. The file is in
    ///   `output_dir`, or in `atama/` in the system temp directory, and is
    ///   named after the last part of the URL path. Without a URL, the URL
    ///   is `input` (see [`mod@crate::download`]).
    /// - [`Actor::AgentTool`] runs an [`AgentToolLoop`] with `params` and
    ///   `input`, and returns the final reply of the model.
    /// - [`Actor::TavilySearch`] sends a Tavily search request and returns the
    ///   response as JSON. The query is the words of `params`, else `input`.
    /// - [`Actor::WebSearch`] searches its topic with Tavily and returns the
    ///   response body unchanged. It ignores `input`.
    /// - [`Actor::ForEach`] runs its action once for each line of `input`
    ///   that is not blank, in order, with the line as the input (see
    ///   [`for_each`]). It returns the outputs one after the other, and
    ///   each output ends with a newline.
    /// - [`Actor::ReadFile`] returns the content of the file at its path, or
    ///   at the path in `input` (see [`read_file`]).
    /// - [`Actor::ListFiles`] returns the paths of the files in its directory,
    ///   or in the directory in `input`, whose names match its pattern.
    /// - [`Actor::WriteFile`] writes `input` to the file at its path, and
    ///   returns `input` (see [`write_file`]).
    /// - [`Actor::MockPlaceholder`] returns `input` unchanged.
    /// - [`Actor::MockFail`] always fails.
    ///
    /// Fails if the command exits with a non-zero status, the server
    /// responds with a non-2xx status, or a value cannot be read or written.
    pub fn act(&self, input: &str) -> Result<String, String> {
        self.act_with(input, None)
    }

    /// Carries out the action like [`Actor::act`]. If `debug` is set, an
    /// [`Actor::AgentTool`] writes each request to the model, each reply and
    /// each tool call to it (see [`AgentToolLoop::debug`]). An
    /// [`Actor::WebSearch`] writes its options and the Tavily response to it
    /// (see [`WebSearchOptions::search`]). The other actors ignore `debug`.
    pub fn act_with(&self, input: &str, debug: Option<&mut dyn Write>) -> Result<String, String> {
        self.act_reported(input, debug, &ActionProgress::disabled())
    }

    /// Carries out the action like [`Actor::act_with`]. An
    /// [`Actor::AgentTool`] and an [`Actor::ClaudeAgent`] report their
    /// steps, tokens and context to `progress` (see
    /// [`crate::progress::AgentState`]). A [`Actor::ForEach`] passes it to
    /// each run. The other actors ignore it.
    pub fn act_reported(
        &self,
        input: &str,
        debug: Option<&mut dyn Write>,
        progress: &ActionProgress,
    ) -> Result<String, String> {
        match self {
            Actor::BashScript { cmd, params } => run_bash(cmd, params, input, None),
            Actor::BashSandbox { cmd, params } => run_bash_sandbox(cmd, params, input),
            Actor::ApiCall {
                verb,
                url,
                input_file,
                payload,
                auth,
            } => {
                let body = match (payload, input_file) {
                    (Some(payload), _) => payload.clone(),
                    (None, Some(path)) => fs::read_to_string(path)
                        .map_err(|err| format!("cannot read input file `{path}`: {err}"))?,
                    (None, None) => input.to_string(),
                };
                call_api(verb, url, &body, auth.as_ref())
            }
            Actor::DownloadFromUrl {
                url,
                auth,
                mime,
                output_dir,
                options,
            } => download::download(
                download::address(url.as_deref(), input)?,
                auth.as_ref(),
                mime.as_deref(),
                output_dir.as_deref(),
                options,
            ),
            Actor::AgentTool { .. } | Actor::ClaudeAgent { .. } => self
                .act_round(input, debug, progress, RoundLimits::default())
                .into_result(),
            Actor::Looped {
                inner,
                block,
                judge_profile,
            } => run_looped(
                inner,
                block,
                judge_profile.as_deref(),
                input,
                debug,
                progress,
                &|name| std::env::var(name).ok(),
            ),
            Actor::TavilySearch { params } => {
                SearchConfig::from_params(params, input, |name| std::env::var(name).ok())?.search()
            }
            Actor::WebSearch(options) => options.search(&|name| std::env::var(name).ok(), debug),
            Actor::ForEach(action, options) => for_each(action, *options, input, debug, progress),
            Actor::ReadFile { path, sandbox } => read_file(path.as_deref(), *sandbox, input),
            Actor::ListFiles { dir, pattern } => {
                list_files::list_files(dir.as_deref(), pattern, input)
            }
            Actor::WriteFile { path, sandbox } => write_file(path, *sandbox, input),
            Actor::MockPlaceholder => Ok(input.to_string()),
            Actor::MockFail => Err("mock failure".to_string()),
        }
    }
}

impl Actor {
    /// Carries out the action like [`Actor::act_reported`], as one round of
    /// a long loop with `limits`, and returns how the round ended and what it
    /// used (see [`crate::long_loop`]). Only an [`Actor::AgentTool`] and an
    /// [`Actor::ClaudeAgent`] use `limits`, and only they can end with a
    /// handoff. Each other actor ends with its output or its error.
    pub fn act_round(
        &self,
        input: &str,
        debug: Option<&mut dyn Write>,
        progress: &ActionProgress,
        limits: RoundLimits,
    ) -> RoundResult {
        match self {
            Actor::AgentTool {
                agent,
                params,
                profile,
                output_schema,
                budget_block,
                judge_profile,
            } => {
                let mut agent_loop = AgentToolLoop::new(*agent)
                    .schema_block(output_schema.clone())
                    .budget_block(budget_block.clone())
                    .judge_profile(judge_profile.as_deref().cloned())
                    .round_limits(limits)
                    .progress(progress.clone());
                let result = match debug {
                    Some(debug) => {
                        let mut agent_loop = agent_loop.debug(debug);
                        let result = agent_loop.run_loop(params, profile.as_ref(), input);
                        return agent_loop.round_result(result);
                    }
                    None => agent_loop.run_loop(params, profile.as_ref(), input),
                };
                agent_loop.round_result(result)
            }
            Actor::ClaudeAgent {
                params,
                profile,
                output_schema,
                environment,
                default_name,
                judge_profile,
            } => {
                let run = ClaudeAgentRun::new(default_name)
                    .schema_block(output_schema.clone())
                    .environment_block(environment.clone())
                    .judge_profile(judge_profile.as_deref().cloned())
                    .round_limits(limits)
                    .progress(progress.clone());
                match debug {
                    Some(debug) => run.debug(debug).run_round(params, profile.as_ref(), input),
                    None => run.run_round(params, profile.as_ref(), input),
                }
            }
            other => RoundResult::from_result(other.act_reported(input, debug, progress)),
        }
    }

    /// The options of an agent action, or no options for another action.
    pub fn agent_params(&self) -> &[String] {
        match self {
            Actor::AgentTool { params, .. } | Actor::ClaudeAgent { params, .. } => params,
            _ => &[],
        }
    }

    /// Whether the action is an agent with `sandbox=workdir`.
    fn has_sandbox(&self) -> bool {
        let option = format!("sandbox={}", crate::sandbox::WORKDIR);
        self.agent_params().contains(&option)
    }

    /// The `task=` of an agent action, or an empty text.
    pub fn task(&self) -> &str {
        self.agent_params()
            .iter()
            .find_map(|param| param.strip_prefix("task="))
            .unwrap_or_default()
    }
}

/// Runs `inner` in rounds with the loop `block` (see [`LongLoop::run`]).
/// With `success:`, the judge uses `judge_profile`, with the API key from
/// `env`.
///
/// Fails if the loop fails, or the API key of the judge is not set.
pub fn run_looped(
    inner: &Actor,
    block: &LoopBlock,
    judge_profile: Option<&ModelProfile>,
    input: &str,
    debug: Option<&mut dyn Write>,
    progress: &ActionProgress,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    use crate::agent_loop_openai_compat::agent_options::read_api_key;
    use crate::agent_loop_openai_compat::openai::OpenAiClient;

    let mut long_loop = LongLoop::new(block.clone(), inner.task()).progress(progress.clone());
    if inner.has_sandbox() {
        let sandbox = Sandbox::new(&crate::protect::working_dir()?)?;
        if block.success_check.is_some() {
            Sandbox::check_system()?;
        }
        long_loop = long_loop.sandbox(Arc::new(sandbox));
    }
    if block.success.is_some()
        && let Some(judge) = judge_profile
    {
        let api_key =
            read_api_key(judge, env).map_err(|error| format!("loop `{}`: {error}", block.name))?;
        progress.usage(|usage| {
            usage.judge_models.insert(judge.model.clone());
        });
        long_loop = long_loop.judge_client(
            OpenAiClient::new(&judge.base_url, &judge.model, api_key).with_thinking(judge.thinking),
        );
    }
    long_loop.run(input, debug, &mut |input, limits, debug| {
        inner.act_round(input, debug, progress, limits)
    })
}

/// Runs `action` once for each line of `input` that is not blank, with the
/// line, without its newline, as the input. Returns the outputs in order,
/// one after the other. An output that does not end with a newline gets
/// one, so that the output of each line starts on a new line. `debug` and
/// `progress` go to each run.
///
/// Fails at the first run that fails, and says which line it was.
///
/// With `max_items`, only the first lines run. With `continue_on_error`, a
/// failed run does not stop the others, and the output has one JSON line for
/// each line of `input`, also for a line after `max_items`:
/// `{"item": <line>, "output": <text>}` or `{"item": <line>, "error": <text>}`.
fn for_each(
    action: &Actor,
    options: ForEachOptions,
    input: &str,
    mut debug: Option<&mut dyn Write>,
    progress: &ActionProgress,
) -> Result<String, String> {
    let mut output = String::new();
    for (index, line) in input
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
    {
        let skipped = options.max_items.filter(|max| index >= *max);
        if skipped.is_some() && !options.continue_on_error {
            break;
        }
        let result = match skipped {
            Some(max) => Err(format!("not run, because of `max_items={max}`")),
            None => action.act_reported(
                line,
                debug.as_mut().map(|out| &mut **out as &mut dyn Write),
                progress,
            ),
        };
        if options.continue_on_error {
            let json = match result {
                Ok(text) => serde_json::json!({"item": line, "output": text}),
                Err(error) => serde_json::json!({"item": line, "error": error}),
            };
            output.push_str(&format!("{json}\n"));
            continue;
        }
        let item = result
            .map_err(|err| format!("`foreach` failed at item {} (`{line}`): {err}", index + 1))?;
        output.push_str(&item);
        if !item.ends_with('\n') {
            output.push('\n');
        }
    }
    Ok(output)
}

/// Reads the text file at `path`, or at the path in `input` if `path` is
/// `None`, and returns its content unchanged, with all its line endings.
/// The path in `input` is trimmed, so the newline of the previous output
/// is not part of it.
///
/// Fails if `path` is `None` and `input` has no path or more than one line,
/// or the file cannot be read or is not UTF-8 text. With `sandbox`, it also
/// fails if the file is outside the working directory.
fn read_file(path: Option<&str>, sandbox: bool, input: &str) -> Result<String, String> {
    let path = match path {
        Some(path) => path,
        None => {
            let path = input.trim();
            if path.is_empty() {
                return Err("`read_file` needs a path in its params or an input".to_string());
            }
            if path.lines().count() > 1 {
                return Err(format!(
                    "`read_file` reads one path, but its input has {} lines. To read one \
                     file for each line, use `foreach read_file`",
                    path.lines().count()
                ));
            }
            path
        }
    };
    if sandbox {
        Sandbox::new(&crate::protect::working_dir()?)?.check_read(path)?;
    }
    fs::read_to_string(path).map_err(|err| format!("cannot read file `{path}`: {err}"))
}

/// Writes `input` to the file at `path`, unchanged, and returns `input`, as
/// `tee` does. Makes the missing parent directories of `path`. An existing
/// file is replaced.
///
/// Fails if a parent directory cannot be made or the file cannot be
/// written. With `sandbox`, it also fails if the file is outside the working
/// directory or in `.atama/`.
fn write_file(path: &str, sandbox: bool, input: &str) -> Result<String, String> {
    if sandbox {
        Sandbox::new(&crate::protect::working_dir()?)?.check_write(path)?;
    }
    if let Some(parent) = Path::new(path)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "cannot make directory `{}` for file `{path}`: {err}",
                parent.display()
            )
        })?;
    }
    fs::write(path, input).map_err(|err| format!("cannot write file `{path}`: {err}"))?;
    Ok(input.to_string())
}

/// The script that runs `cmd` with `params`. With params, `"$@"` passes them
/// to `cmd` as separate arguments, unchanged. Without params, the script is
/// `cmd` alone, because a `"$@"` after the last line of `cmd` changes it.
/// For example, it changes the end line of a heredoc, `EOF`, to `EOF "$@"`,
/// and then bash does not end the heredoc.
fn bash_script(cmd: &str, params: &[String]) -> String {
    if params.is_empty() {
        cmd.to_string()
    } else {
        format!("{cmd} \"$@\"")
    }
}

/// Runs `cmd` with `params` in bash, with `input` on stdin, until
/// `deadline_time`, and returns its stdout. [`Actor::BashScript`] runs it
/// without a deadline, and the `bash` tool of the agent loop with the
/// deadline of the run.
///
/// Fails as [`run_command`] fails.
pub fn run_bash(
    cmd: &str,
    params: &[String],
    input: &str,
    deadline_time: Option<Instant>,
) -> Result<String, String> {
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg(bash_script(cmd, params))
        .arg("bash")
        .args(params);
    run_command(command, "bash", cmd, input, deadline_time)
}

/// Runs `cmd` in bash inside `sandbox-exec` with the sandbox profile
/// `profile`, until `deadline_time`, and returns its stdout. The `bash`
/// tool of an agent with `protect=` runs its commands so (see
/// [`crate::protect::Protect::sandbox_profile`]).
///
/// Fails as [`run_command`] fails, for example if the sandbox denies a
/// write and the command then exits with a non-zero status.
#[cfg(target_os = "macos")]
pub fn run_bash_in_sandbox(
    cmd: &str,
    profile: &str,
    deadline_time: Option<Instant>,
) -> Result<String, String> {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .arg("-p")
        .arg(profile)
        .arg("bash")
        .arg("-c")
        .arg(cmd);
    run_command(command, "sandbox-exec", cmd, "", deadline_time)
}

/// Fails, because only macOS has `sandbox-exec`.
#[cfg(not(target_os = "macos"))]
pub fn run_bash_in_sandbox(
    _cmd: &str,
    _profile: &str,
    _deadline_time: Option<Instant>,
) -> Result<String, String> {
    Err("`protect=` needs `sandbox-exec` for the `bash` tool, which only macOS has".to_string())
}

/// The macOS sandbox profile of [`Actor::BashSandbox`]: no network, no
/// `sudo`, `su` or `login`, and files only in the working directory, which
/// is the `CWD` parameter. The command can also read the system
/// directories that it needs to run programs.
pub const SANDBOX_PROFILE: &str = include_str!("actor/bash_sandbox.sb");

/// The `PATH` in the sandbox. The sandbox cannot read the home directory,
/// so it cannot run programs there, such as the shims of `pyenv`.
pub const SANDBOX_PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

/// Runs `cmd` with `params` in bash inside `sandbox-exec`, with
/// [`SANDBOX_PROFILE`] and the working directory of the process as `CWD`.
/// The command gets [`SANDBOX_PATH`] as its `PATH`. It stops at once if it
/// runs as root.
///
/// Fails if the working directory cannot be read, or the command fails,
/// for example because the sandbox denies it.
#[cfg(target_os = "macos")]
fn run_bash_sandbox(cmd: &str, params: &[String], input: &str) -> Result<String, String> {
    // A sandbox rule matches the real path, without symbolic links, such as
    // `/private/tmp` for `/tmp`.
    let cwd = std::env::current_dir().and_then(|dir| dir.canonicalize());
    let cwd = cwd.map_err(|err| format!("cannot read the working directory: {err}"))?;
    let script = format!(
        "if [ \"$EUID\" -eq 0 ]; then echo '`bash-sandbox` does not run as root' >&2; exit 1; fi\n\
         export PATH={SANDBOX_PATH}\n\
         {}",
        bash_script(cmd, params)
    );
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .arg("-D")
        .arg(format!("CWD={}", cwd.display()))
        .arg("-p")
        .arg(SANDBOX_PROFILE)
        .arg("/bin/bash")
        .arg("-c")
        .arg(script)
        .arg("bash")
        .args(params);
    run_command(command, "sandbox-exec", cmd, input, None)
}

/// Fails, because only macOS has `sandbox-exec`.
#[cfg(not(target_os = "macos"))]
fn run_bash_sandbox(_cmd: &str, _params: &[String], _input: &str) -> Result<String, String> {
    Err("`bash-sandbox` needs `sandbox-exec`, which only macOS has".to_string())
}

/// Runs `command` with `input` on stdin, until `deadline_time` (see
/// [`run_process`]), and returns its stdout. `program` names the program in
/// the error if it cannot start, and `cmd` names the command in the other
/// errors.
///
/// Fails if the program cannot start, the command still runs at
/// `deadline_time`, or it exits with a non-zero status or prints output that is
/// not UTF-8.
fn run_command(
    command: Command,
    program: &str,
    cmd: &str,
    input: &str,
    deadline_time: Option<Instant>,
) -> Result<String, String> {
    command_output(
        run_process(command, program, cmd, input, deadline_time)?,
        cmd,
    )
}

/// The stdout of the command `cmd` that ended with `output`.
///
/// Fails if the command exited with a non-zero status, with its stderr in
/// the error, or if its stdout is not UTF-8.
pub(crate) fn command_output(output: Output, cmd: &str) -> Result<String, String> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`{cmd}` failed with {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map_err(|_| format!("`{cmd}` printed output that is not UTF-8"))
}

/// Runs `command` with `input` on stdin, and returns its exit status,
/// stdout and stderr. `program` names the program in the error if it
/// cannot start, and `cmd` names the command if it stops at the deadline_time.
///
/// The command runs in its own process group, which is on the list of
/// [`crate::signals`] while the command runs. So a termination signal to
/// Atama reaches the command and its child processes. With a `deadline_time`, if
/// the command still runs at `deadline_time`, Atama kills the whole group.
///
/// Fails if the program cannot start, or the command still runs at
/// `deadline_time`.
pub fn run_process(
    mut command: Command,
    program: &str,
    cmd: &str,
    input: &str,
    deadline_time: Option<Instant>,
) -> Result<Output, String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    crate::signals::wait_if_stopping();
    let start = Instant::now();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("cannot start {program}: {err}"))?;
    // The id of the process group is the id of the command.
    let _registered = crate::signals::register(child.id() as i32);

    // Write stdin and read stdout and stderr in other threads, so a command
    // that prints a lot before it reads its input cannot block forever.
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let input = input.to_owned();
    let writer = thread::spawn(move || {
        // A command that does not read stdin closes it early. That is not an error.
        let _ = stdin.write_all(input.as_bytes());
    });
    let stdout = read_all(child.stdout.take().expect("stdout is piped"));
    let stderr = read_all(child.stderr.take().expect("stderr is piped"));

    let status = match deadline_time {
        None => child.wait(),
        Some(deadline_time) => match wait_until(&mut child, deadline_time) {
            Some(status) => status,
            None => {
                // The reader threads can still wait for a process that left
                // the group, so they are not joined.
                return Err(format!(
                    "`{cmd}` stopped after {}s, because the time limit of the run is used",
                    start.elapsed().as_secs()
                ));
            }
        },
    }
    .map_err(|err| format!("cannot run `{cmd}`: {err}"))?;
    let _ = writer.join();
    Ok(Output {
        status,
        stdout: stdout.join().expect("the reader thread does not panic"),
        stderr: stderr.join().expect("the reader thread does not panic"),
    })
}

/// Reads all of `pipe` in another thread.
fn read_all(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    })
}

/// Waits until `child` exits or `deadline_time` comes. Returns the result of the
/// wait, or `None` if Atama killed the process group of `child` at
/// `deadline_time`.
fn wait_until(
    child: &mut Child,
    deadline_time: Instant,
) -> Option<io::Result<std::process::ExitStatus>> {
    loop {
        if let Some(result) = child.try_wait().transpose() {
            return Some(result);
        }
        let now = Instant::now();
        if now >= deadline_time {
            // The id of the process group is the id of `child`.
            #[cfg(unix)]
            crate::signals::kill_group(child.id() as i32, libc::SIGKILL);
            #[cfg(not(unix))]
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep((deadline_time - now).min(Duration::from_millis(10)));
    }
}

/// An HTTP client that returns 4xx and 5xx responses instead of an error, so
/// the error message can include the response body.
fn call_api(verb: &ApiVerb, url: &str, body: &str, auth: Option<&Auth>) -> Result<String, String> {
    let agent = agent();
    let response = match verb {
        ApiVerb::GET => with_auth(&agent, agent.get(url), auth)?.call(),
        ApiVerb::DELETE => with_auth(&agent, agent.delete(url), auth)?.call(),
        ApiVerb::POST => send(with_auth(&agent, agent.post(url), auth)?, body),
        ApiVerb::PUT => send(with_auth(&agent, agent.put(url), auth)?, body),
        ApiVerb::HEAD => with_auth(&agent, agent.head(url), auth)?.call(),
        ApiVerb::PATCH => send(with_auth(&agent, agent.patch(url), auth)?, body),
    };
    read_response(url, response)
}

/// Sends `body`, as JSON if it is valid JSON, else as plain text.
fn send(
    request: RequestBuilder<ureq::typestate::WithBody>,
    body: &str,
) -> Result<Response<Body>, ureq::Error> {
    let content_type = if serde_json::from_str::<serde_json::Value>(body).is_ok() {
        "application/json"
    } else {
        "text/plain; charset=utf-8"
    };
    request.content_type(content_type).send(body)
}

/// Adds the authentication header for `auth` to the request.
pub(crate) fn with_auth<B>(
    agent: &Agent,
    request: RequestBuilder<B>,
    auth: Option<&Auth>,
) -> Result<RequestBuilder<B>, String> {
    let Some(auth) = auth else {
        return Ok(request);
    };
    Ok(match auth {
        Auth::Bearer { token } | Auth::Jwt { token } => {
            request.header("Authorization", format!("Bearer {}", token.get()?))
        }
        Auth::ApiKey { header, key } => request.header(header.as_str(), key.get()?),
        Auth::OAuth2 {
            token_url,
            client_id,
            client_secret,
            scopes,
        } => {
            let token = fetch_oauth2_token(
                agent,
                token_url,
                &client_id.get()?,
                &client_secret.get()?,
                scopes,
            )?;
            request.header("Authorization", format!("Bearer {token}"))
        }
    })
}

/// Gets an access token with the OAuth 2.0 client credentials grant.
fn fetch_oauth2_token(
    agent: &Agent,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    scopes: &[String],
) -> Result<String, String> {
    let scope = scopes.join(" ");
    let mut form = vec![
        ("grant_type", "client_credentials"),
        ("client_id", client_id),
        ("client_secret", client_secret),
    ];
    if !scopes.is_empty() {
        form.push(("scope", &scope));
    }

    let body = read_response(token_url, agent.post(token_url).send_form(form))?;
    let json: serde_json::Value = serde_json::from_str(&body)
        .map_err(|err| format!("token response from `{token_url}` is not JSON: {err}"))?;
    json.get("access_token")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("token response from `{token_url}` has no `access_token`"))
}
