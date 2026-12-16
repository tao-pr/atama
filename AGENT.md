# Guideline for Agent

This project is developed in Rust. It should follow the official structure and convention.

## Generic Project Structure

- Cargo.lock
- Cargo.toml
- src/
 - *.rs
 - main.rs
 - bin/
   - foo-executable.rs
   - multi-executables/
     - foo-executable.rs
     - bar-executable.rs
- tests/
  - some-tests.rs
  - another-tests.rs
  - multi-file-tests
    - main.rs
    - test1.rs


This project structure allows us to conveniently package it into a Cargo package.

- The default executable file is src/main.rs
- The default library file is src/lib.rs

## Functionalities

The project Atama is an automation pipeline as code. It allows users to create 
a simple pipeline to run with or without agent of their choice in markdown format.
The conceptual structure of the pipeline looks like:

````markdown
```config
<profile name>: model=<id>, base_url=<url>, api_key=<ENV_VAR_NAME_OF_API_KEY>
```

# name of pipeline

description of the pipeline

## Task 1

description

- begin_if: <trigger condition>
- actions:
  - action1
  - action2
  - agent:<type>
    - model=<profile name>
    - <key>=<value>
- if_fail: <hook action>
- if_succeed: <hook action>

## Task 2

description

- begin_if: <trigger condition>
- actions:
- if_fail: <hook condition>
- if_succeed: <hook action>

## Task 3

## Last task

description

````

The optional `config` block defines model profiles for agent actions (see
"Model, debug output and tests" below). The options of an agent action are a
list under the action, one `- <key>=<value>` bullet for each option (see
"Options of an agent action" below).

### Parallel actions

A task can have `- actions-parallel:` in place of `- actions:`. Its actions
run at the same time, and each gets the input of the task. The task passes
no output on, so the next task always gets an empty input. `Task::parallel`
marks such a task. `- actions-parallel:max=<n>` sets
`Task::max_parallel`, the most actions that run at the same time
(`parallel_limit` in `src/parser.rs` reads it). `ActionRunner::run_parallel`
runs the actions: its default runs them one after the other, and
`ActorRunner` starts `max` threads, or one per action, that take the next
action until none is left. `Executor::run_parallel_actions` logs the outputs in the order of
the task, after all actions finish. The error of a failed action is on a
`! ` line right under the command of that action.

### Trigger conditions

The tasks are generally executed in sequence unless the `begin_if` hook instructs it to begin in parallel with other tasks. The possible trigger conditions are:

- prev task succeed (default if not set otherwise)
- prev task fail
- prev task succeed or fail
- task(id) succeed
- task(id) fail
- task(id) succeed or fail
- task(id) begin 

### Skip conditions

`- skip_if: exist(<file>)` is optional (`Task::skip_if`, `SkipIf`). If the
file exists, `Executor::run_pass` does not run the task. The task succeeds
with the content of the file as its output, and no hook runs. If the file
cannot be read, the task fails. `- skip_if: exists-nonempty(<file>)`
(`SkipIf::ExistsNonEmpty`) also needs a file of one byte or more.
`SkipIf::is_met` reads the condition. Tests are in `tests/executor.rs`.

### Hook conditions

Hooks are executed when the task fails or succeeds (or other criteria are met).
Supported hooks are:

- retry=N (retry the current failing task, it will retry max N times)
- die (this will ignore all other unexecuted jobs)
- restart (this will restart the whole job from the first job)
- call_api(...) make an api call. The parameter will be discussed later in the code.
- write_file(...) write the output to a file
- write_error_file(...) write the stderr to a file

## Execution of the job

The job is evaluated into a graph structure. The dependencies of tasks are evaluated 
with the begin hook.

## Actors

An actor is the code that carries out one action of a task. The `Actor` enum
is in `src/actor.rs`. The parser makes one actor from each action bullet.
The first word of the bullet selects the variant. An agent action also takes
the option bullets under it. `src/actor/display.rs` writes an actor back as
one line, with the options of an agent on the same line, for the log and
the `--dry-run` summary.

Each actor gets the output of the previous action as its input, and returns
its own output. The main actor types are:

- `BashScript` (`bash <cmd> [args...]`) runs a command in bash. The output is stdout.
- `BashSandbox` (`bash-sandbox <cmd> [args...]`) runs a command in bash inside `sandbox-exec`, on macOS only. The profile, `src/actor/bash_sandbox.sb`, denies the network, `sudo`, `su` and `login`, and files outside the working directory, except the system directories that programs need. `run_bash_sandbox` in `src/actor.rs` sets `PATH` to `SANDBOX_PATH` and stops if the user is root.
- `ApiCall` (`api_call <verb> <url> ...`) sends an HTTP request. The output is the response body.
- `DownloadFromUrl` (`download <url> ...`) saves a file. The output is the file path.
- `AgentTool` (`agent:<type>`, with its options in a list under it) runs an agent, `coder`, `summarizer` or `autonomous`. The output is the final reply of the model.
- `ClaudeAgent` (`agent:claude-agent`, with its options in a list under it) runs a Claude Managed Agent. `ClaudeAgentRun` runs it. The parser sets its profile, its schema block, its ```` ```claude-env:<name> ```` block and its `default_name`, `atama-<job>-<task>-<n>` (`Place::agent_name` in `src/parser.rs`). See "Claude agent" below.
- `TavilySearch` (`tavily_search ...`) searches the web with the Tavily API (`src/tavily.rs`). The output is the response JSON.
- `WebSearch` (`websearch topic=...`) searches one topic with Tavily (`src/websearch.rs`). The output is the response body, unchanged.
- `ForEach` (`foreach <action>`) runs the inner actor once for each line of its input that is not blank, with the line as the input. The output is the outputs of all runs, in order, each one ending with a newline. It stops at the first run that fails. `for_each` in `src/actor.rs` runs it, and `parse_action` in `src/parser.rs` also gives the profile to an agent inside it.
- `ReadFile` (`read_file [path]`) reads a text file. Without a path, the input, trimmed, is the path. It fails on an input with more than one line. The output is the content of the file, unchanged. `read_file` in `src/actor.rs` runs it.
- `ListFiles` (`list_files [dir=<path>] [pattern=<glob>]`) lists the files of one directory whose names match a glob. The default pattern is `*`. Without `dir=`, the input, trimmed, is the directory. It does not go into subdirectories. The output is one path per line, sorted. `src/actor/list_files.rs` runs it and has the glob matcher.
- `WriteFile` (`write_file <path>`) writes its input to a file, and makes the missing parent directories. The output is the input, unchanged, as with `tee`. `write_file` in `src/actor.rs` runs it.
- `Looped` (an agent action with `loop=<name>`) runs the agent action in rounds until the checks of its loop block pass. See "Long loops" below.
- `MockPlaceholder` (`mock`) passes its input on unchanged. `MockFail` (`mock fail`) always fails.

`ApiCall` and `DownloadFromUrl` can take an `Auth`. A `Passer` (`src/passer.rs`)
reads a secret value from data, a file, an environment variable, or the
stdout of a command.

## Agent actor

The `AgentTool` actor runs an agent loop. The only loop now is
`AgentToolLoop` in `src/agent_loop_openai_compat.rs`. It works with a server
that has an OpenAI compatible `/chat/completions` endpoint, for example
OpenAI, Ollama or vLLM.

The loop sends the task to the model through the `ChatClient` trait. If the
model asks for tool calls, the loop runs them and sends the results back. If
the model replies without a tool call, that reply is the output.
`max_steps` limits the number of model replies.

The code of the loop is in six files:

- `src/agent_loop_openai_compat.rs` has `AgentToolLoop`, the messages, and the `ChatClient` trait. It re-exports the `Tool` trait of `src/tools.rs`.
- `src/agent_loop_openai_compat/agent_options.rs` has the options of an agent action: `AgentConfig`, `WebSearchOptions`, `SummarizerOptions`, `MaxOutput`, and the defaults and environment variable names of the options.
- `src/agent_loop_openai_compat/openai.rs` has `OpenAiClient`, the HTTP client, and the JSON format of requests and replies.
- `src/agent_loop_openai_compat/tools.rs` has the tools of each `AgentType`. It re-exports the shared tools of `src/tools.rs` at their old paths.
- `src/agent_loop_openai_compat/budget.rs` has `RunBudget`, the limits of one run, and `StopReason`.
- `src/agent_loop_openai_compat/checks.rs` has the `FinalLoopCheck` trait and `SchemaCheck`.

A step is one request to the model and its one reply. An iteration is one
attempt at the whole task. It ends when the agent replies without tool
calls. `max_steps` counts the steps of the whole run. `coder` and
`summarizer` runs have one iteration.

`run_with` asks `RunBudget::start_step` before each request. The budget
fails with a `StopReason` if the run used its steps or its tokens. A reply
without tool calls goes through the final checks (`checks::run_checks`).
A failed check gives the model a user message, and the loop goes on. The
output schema check is `SchemaCheck`.

### Options of an agent action

Each param of an agent action is an option. Every agent needs
`model=<profile>` and takes `task=`, `max_steps=`, `token_budget=`,
`thinking=` and `output_schema=`, and a
`summarizer` agent also takes
`expertise=` and `max_output=`. An `autonomous` agent also takes
`success_check=`, `success=`, `max_iterations=`, `max_time=`, `guardrails=`,
`toolGuard=`, `max_violations=`, `protect=`, `budget=` and `judge_model=`. A
`coder` and an `autonomous` agent also take `autonomy=` and `on_ask=` (see
"Approval of the tool calls" below). Other
agent types fail on the options of another type (`only_for`).

The options of an agent action are not on the line of the action. They are
a list under it, one `- <key>=<value>` bullet on each line, indented more
than the action:

```markdown
- actions:
  - agent:coder
    - model=local-qwen
    - max_steps=15
    - task=Fix the failing test.
      Then run the tests again.
```

`parse_job` in `src/parser.rs` keeps the action in a `PendingAction` until
the next action, field or task, and adds each deeper bullet to its options.
`indentation` counts a tab as 4 columns. An indented line without a bullet
continues the last option, after a space. `flush` then calls `parse_action`
with the options. An option on the line of the action is a parse error.
An action on the line of the `- actions:` field takes no list, so an agent
action must be in its own bullet.
A list under an action that is not `agent:<type>` or
`foreach agent:<type>` is also a parse error. A value needs no quotes. If
the whole value is in double quotes, `unquote_option` removes them with
`split_quoted`. Inside quotes, `\"` is a quote and `\\` is a backslash.
`str::parse` alone still reads the options from one line, for tests.
Tests of the list are in `tests/parser.rs`. Its `listed` helper writes a
one-line agent action of a test as a list, for `parse_job`.

`Values::read` in `agent_options.rs` reads each param for
`AgentConfig::from_params`. It fails on a word without `=` and on an
unknown key. `src/actor/display.rs` writes an agent action as one line for
the log, with quotes around a value with spaces. The `websearch` action
uses `split_quoted` for its options on the line of the action.

### Steps of one agent run

`Actor::AgentTool` makes a loop with `AgentToolLoop::new` and calls
`run_loop`. One run has these steps:

1. Get the tools. `AgentToolLoop::new` gets the tools of the agent type from
   `tools::default_tools`. See "Tools of each agent type" below.
2. Read the configuration. `run_loop_with_env` reads the options of the
   action and the model profile with `AgentConfig::from_params`. `task=` becomes
   `AgentConfig::task`.
3. Make the task. For `summarizer`, `SummarizerOptions::task` puts the
   instruction, the expertise and the length limit into the task.
4. Start the conversation. `run_with` makes two messages: the system prompt
   of the agent type (`system_prompt`) and the user prompt (`user_prompt`).
   The user prompt is the task and the input of the action.
5. Make the request. `run_with` calls `ChatClient::chat` with all the
   messages and all the tools. `OpenAiClient::chat` makes the JSON body with
   `openai::request_body`, and sends `POST <base_url>/chat/completions`.
   The `tools` field of the body has the name, the description and the
   parameter schema of each tool.
6. Parse the reply. `openai::parse_reply` reads the text and the
   `tool_calls` of the first choice into a `Reply`. Each `ToolCall` has an
   id, the name of a tool, and the arguments as a JSON string.
7. Decide whether to stop. If the reply has no tool calls, `run_with`
   returns the text of the reply as the output. Else, `run_with` adds the
   reply to the conversation and goes on. Some small models write a tool
   call as JSON text, often in a code fence. If the agent has tools and the
   whole text is `{"name": ..., "arguments": ...}` or a list of them,
   `openai::text_tool_calls` reads them, and `run_with` runs them as tool
   calls.
8. Call the tools. `run_with` calls the tools in the order of the reply.
   `call_tool` finds the tool with the same name, parses the arguments as
   JSON, and calls `Tool::call`. The result goes into the conversation as a
   tool message with the id of the call.
9. Go back to step 5. If the model still calls tools after `max_steps`
   replies, the run fails. With a token budget, the run also fails if it
   used the budget before step 5 (see "Token budget" below).

The model, not Atama, decides which tools to call and with which
arguments. The request has no `tool_choice` field, so the server uses
`auto`: the model can call any tool in the list, or no tool. Atama
controls the choice only with the tool list, the tool descriptions and the
system prompt.

A failed tool call does not stop the loop. If the model names a tool that
is not in the list, `call_tool` fails with "unknown tool". If the arguments
are not JSON, or the tool fails, the call also fails. In each case, the
model gets the error text as the tool result, and it can try again.

### Tools of each agent type

`TOOLS.md` lists each tool for the users of Atama: the local tools and the
native tools of Claude. Update it when you add or change a tool.

The tools are in a shared tool layer, `src/tools.rs`, so that every agent
loop can use them. It does not depend on an API. The files are:

- `src/tools.rs` has the `Tool` trait, `MAX_RESULT_CHARS` and `truncate`.
- `src/tools/registry.rs` has the registry, `TOOL_NAMES` and `tool_by_name`.
- `src/tools/limited.rs` has `Limited`, `DEFAULT_MAX_CALLS` and `DEFAULT_MAX_FAILURES`.
- `src/tools/bash.rs` has `Bash`.
- `src/tools/files.rs` has `ReadFile`, `WriteFile` and `ListFiles`.
- `src/tools/web_search.rs` has `WebSearch`.

`src/agent_loop_openai_compat/tools.rs` re-exports these items, so that
the old paths, as in `agent_loop_openai_compat::tools::Bash`, still work.

A tool is a type that implements the `Tool` trait. The trait has four
methods: `name`, `description`, `parameters` (a JSON schema) and `call`.
The registry (`tools::tool_by_name` and `tools::TOOL_NAMES`) makes each
tool by its name: `bash`, `read_file`, `write_file`, `list_files` and
`web_search`. Each
call makes a new tool, so two agents do not share the state of a tool.
`agent_loop_openai_compat::tools::default_tool_names` names the tools of
each agent type, and `default_tools` makes them:

- `coder` gets `Bash` (`bash`).
- `summarizer` gets no tools. `request_body` then leaves out the `tools`
  field, so the model can only reply with text.
- `autonomous` gets `AUTONOMOUS_DEFAULT_TOOLS`: `bash`, `read_file`,
  `write_file` and `list_files`. Each one is in a `tools::Limited`, with
  `DEFAULT_MAX_CALLS` (50) and `DEFAULT_MAX_FAILURES` (10).

`Limited` counts the calls and the failed calls of a tool. A call at a
limit fails and does not run the tool. A tool at a limit is not available
(`Tool::available`), so `request_body` and `tool_names` leave it out.

The tools run the same code as the actions of a job file. `bash` runs an
`Actor::BashScript`. `read_file`, `write_file` and `list_files` run
`Actor::ReadFile`, `Actor::WriteFile` and `Actor::ListFiles`. No agent type
gets the file tools yet. `write_file` returns a short confirmation, not the
content. `web_search` runs `WebSearchOptions::search`, the code of the
`websearch` action, without `fetch_content`. No agent type gets it by
default, because each search uses Tavily credits. A budget block gives it
to an `autonomous` agent with `tools:`, and `local_tools=web_search` gives
it to a `claude-agent` as `local_web_search`. `WebSearch::new` takes the
base URL and the environment, so tests use a mock server and a fake key.
`WebSearch::default` uses the real environment. If a result is
longer than `MAX_RESULT_CHARS` (20,000 characters), `tools::truncate` cuts
it.

The model of an agent can call only the tools that `default_tools` gives to
its agent type. For example, a `summarizer` agent cannot run `bash`. To give an
agent type a new tool, do these steps:

1. Write a type that implements `Tool` in a file of `src/tools/`.
2. Add the tool to `TOOL_NAMES` and `tool_by_name` in `src/tools/registry.rs`.
3. Add its name to the match arm of the agent type in `default_tool_names`.
4. If the model must know when to use the tool, tell it in `system_prompt`.
5. Add tests of the tool to `tests/tools.rs`, and tests of the loop to
   `tests/agent_loop_openai_compat.rs`.

Tests of the options are in `tests/agent_options.rs`. Tests that run the
loop are in `tests/agent_loop_openai_compat.rs`. Tests of `RunBudget` are
in `tests/budget.rs`, and tests of the final checks are in
`tests/checks.rs`.

`AgentToolLoop::with_tools` replaces the tools of a loop. Tests use it to
give the loop mock tools.

### The `summarizer` agent

A `summarizer` agent summarizes the input of the action. It takes
`expertise=<text>` (default `DEFAULT_EXPERTISE`, `general`) and
`max_output=<size>`. `AgentConfig::from_params` reads them into
`SummarizerOptions` only for `summarizer`. `MaxOutput` is the parsed size:
`Percent`, `Sentences`, `Words` or `Paragraphs`. Without `max_output=`,
it is `None`, and the model chooses the length.

`SummarizerOptions::task` makes the task: the instruction, the expertise
and the length limit. The instruction is the value of `task=`, else
`DEFAULT_SUMMARIZER_PROMPT`. For `Percent`, the task also gives the number
of words that the percent allows. `user_prompt` adds the input after the
task. If the input is empty, `SummarizerOptions::task` fails, and the loop
does not ask the model.

Now, the expertise is only the name of a field in the task. A `TAOTODO`
comment on `SummarizerOptions::expertise` marks the plan to load domain
expertise as skills later.

### The `autonomous` agent

An `autonomous` agent works in iterations until its success checks pass.
It needs `success_check=<command>` or `success=<criteria>`, or both. It
takes `max_iterations=<n>` (default `DEFAULT_MAX_ITERATIONS`, 5),
`max_time=<duration>` (default `DEFAULT_MAX_TIME`, 30 minutes),
`guardrails=<text>`, `toolGuard=<prompt|judge>` (default `prompt`) and
`max_violations=<n>` (default `DEFAULT_MAX_VIOLATIONS`, 3). Its default
`max_steps` is `DEFAULT_AUTONOMOUS_MAX_STEPS` (50). `AgentConfig::from_params`
reads these options into `AutonomousOptions` only for `autonomous`. Other
agent types fail on them (`only_for`). `parse_duration` reads `90s`, `20m`
or `1h`, and `format_duration` writes it back.

`checks::CommandCheck` runs the success check with `bash -c`. It is a
`FinalLoopCheck` whose `ends_iteration` is true. If it fails, `run_with` calls
`RunBudget::next_iteration`, and gives the model the exit status and the
end of stdout and stderr (`checks::tail`, `MAX_CHECK_CHARS`). The output
schema check runs first, and its failure does not end the iteration.

`run_loop_with_env` starts the time when the action starts.
`RunBudget::check_time` stops the run before a request or a tool call if the
time is used. `AgentToolLoop::clock` replaces the clock in tests.

The deadline of the run (`deadline_time`, an `Instant`) is its start plus `max_time`. `run_with` gives it
to each tool with `Tool::set_deadline_time`, and to the success check with
`CommandCheck::with_deadline_time`. The `bash` tool runs its command with
`actor::run_bash`, with the deadline. At the deadline, `actor::run_process` kills the
whole process group of the command with `SIGKILL`, so that the child
processes stop too, and fails with "`<cmd>` stopped after <n>s, because the
time limit of the run is used". Tests of the deadline are in
`tests/timeout.rs`.

The debug headers of a run with more than one iteration name the
iteration, as in `iteration 2 step 3`. With a time limit, the request
header shows the used time, as in `41s of 30m`. Tests of the agent are in
`tests/autonomous.rs`.

### Judges of the `autonomous` agent

`success=<criteria>` adds `judge::SuccessJudge` to the final checks, after
the command check. `toolGuard=judge` makes `run_with` call `judge::review`
before each tool call. Both send a separate request with `judge::Judge`:
a system prompt, one user message, no tools, and a reply that must match
`judge::verdict_schema`, `{"pass": <bool>, "reason": <text>}`. The request
goes through `ChatClient::chat_without_tools` with its own
`response_format`. By default, the judges use the client and the model of
the agent. With `judge_model=<profile>`, `parse_action` puts the profile
that it names (`profile::find`) into `Actor::AgentTool::judge_profile`, in
a box. `run_loop_with_env` makes an `OpenAiClient` from it, with the API
key of that profile (`agent_options::read_api_key`), and sets it as
`AgentToolLoop::judge_client`. `run_with` sends the judge requests to that
client, and adds the tokens of each judge reply to the budget.
`judge_model=` needs `success=`, `toolGuard=judge` or `on_ask=judge`. The
context summary uses the model of the agent.

The success judge gets the task, the criteria, the tool calls and results
of the conversation (`judge::evidence`, the last `MAX_EVIDENCE_CHARS`) and
the final reply. If the judge fails or its reply is not valid, the check
fails with the error. The guard gets the guardrails, the tool name and the
arguments. A blocked call does not run, the model gets "blocked by
guardrail: <reason>", and `RunBudget::add_violation` counts it. A guard
that fails blocks the call. After `max_violations` blocked calls, the run
fails. `toolGuard=judge` needs `guardrails=`. Tests are in `tests/judge.rs`.

### Approval of the tool calls

`autonomy=<no_ask|ask_if_risky|always_ask>` and `on_ask=<prompt|deny|judge>`
work for a `coder` and an `autonomous` agent, as for a `claude-agent`
action. A `summarizer` agent has no tools, so it fails on them.
`ApprovalOptions::from_values` reads them into `AgentConfig::approval`.
`Autonomy`, `OnAsk` and the `Approver` are in `src/tools/approval.rs`.

The default of `autonomy=` is `DEFAULT_AUTONOMY`, `no_ask`, so a job without
the option runs each call, as before. This default is not the default of a
`claude-agent` action, `ask_if_risky`. `on_ask=` with `no_ask` is a parse
error, because no call waits. `always_ask` with `on_ask=deny` is also an
error.

Before each tool call, `run_with` calls `AgentToolLoop::must_ask`. It uses
`Autonomy::must_ask`, so with `ask_if_risky`, only a tool whose
`Tool::read_only` is false waits. A call of an unknown tool, or with
arguments that are not JSON, does not wait, because it fails without
running. A call that waits goes to the answer of `on_ask=`:

- `prompt` and `deny` call `AgentToolLoop::ask_approver`. It makes a
  `PromptApprover` or a `DenyApprover` at the first call.
  `AgentToolLoop::approver` replaces it in tests.
- `judge` calls `judge::review` with `guardrails=`, the guard of
  `toolGuard=judge`. It uses the judge client of `judge_model=`, or the
  client of the agent, and adds the tokens of the reply to the budget.

A denied call does not run. The model gets "error: <reason>", and the run
goes on. A denied call is not a violation, so `max_violations=` does not
count it. With `--debug`, the loop writes a `denied` block with the reason.

`on_ask=judge` needs `guardrails=`. A `coder` agent takes `guardrails=` and
`judge_model=` only with `on_ask=judge`. The guardrails also go into its
system prompt. `parse_action` resolves `judge_model=` for a `coder` and an
`autonomous` agent. `toolGuard=judge` and an `autonomy=` other than
`no_ask` cannot be together, because both examine each call. A budget
block can set `autonomy` and `on_ask`. Tests of the loop are in
`tests/approval_loop.rs`, and tests of the options are in
`tests/agent_options.rs`.

### Protected paths

`protect=<patterns>` names the paths that the tools of an `autonomous`
agent cannot write. The code is in `src/protect.rs`. Commas or new lines
separate the patterns. `protect=` is an option of the action, not of a
budget block.
`parse_patterns` and `check_pattern` read them when the job is parsed.

A pattern is a glob, relative to the working directory or absolute. `*`
and `?` match in one part of the path, also a name that starts with `.`.
`**` as a whole part matches any number of parts. A class, as in `[a-z]`
or `[!x]`, can have only letters, digits, `-`, `_` and `.`. A pattern also
protects the paths below the path that it matches.

`run_loop_with_env` makes a `Protect` with `Protect::new`. It resolves each
pattern against the working directory. The fixed part of the pattern, before
its first glob, becomes a real path without symbolic links. Each pattern
becomes one regular expression. `run_with` gives the `Protect` to each tool
with `Tool::set_protect`, and adds `Protect::instruction` to the system
prompt. Two tools use it:

- `write_file` calls `Protect::check_write` before it writes. The check
  resolves the real path of the target, so a symbolic link or a `..` does
  not get past it.
- `bash` runs its command with `actor::run_bash_in_sandbox`, inside
  `sandbox-exec` with `Protect::sandbox_profile`. The profile allows all,
  but denies writes to the protected paths. It also denies writes to the
  directories above them, so a command cannot delete or rename a parent
  directory. macOS enforces the profile, whatever the command is.

Only macOS has `sandbox-exec`. On another system, `run_loop_with_env`
fails if the agent has the `bash` tool and `protect=`. The success check
runs without the sandbox, because the job, not the model, writes it.
The sandbox does not stop a command that asks another process to write,
for example a daemon or `osascript`. Tests are in `tests/protect.rs`.

### Context compaction

`context::ContextPolicy` (`AgentConfig::context`, `AgentToolLoop::context`)
works for every agent type. It has `context_window=` of the model profile
(`ModelProfile::context_window`), `context_threshold=` (default
`DEFAULT_CONTEXT_THRESHOLD`, 80%), `max_context=`, `on_context_full=`
(`OnContextFull`, default `compact`) and `max_compactions=` (default
`DEFAULT_MAX_COMPACTIONS`, 5). `ContextPolicy::limit` is the threshold of
the window, or `max_context=`, the lower of the two. Without both, the loop
never acts on its context. `AgentConfig::from_params` fails on
`context_threshold=` without a window, and on `on_context_full=` or
`max_compactions=` without a limit.

Before each request, `run_with` estimates the tokens of the next request
with `context::estimate_next`. If the last reply had `usage.prompt_tokens`
(`Reply::prompt_tokens`), the estimate is that number and
`context::estimate_tokens` of the messages after that request. Else it is
`estimate_tokens` of all messages: the characters of their JSON, divided by
`CHARS_PER_TOKEN` (4). Over the limit, `run_with` does what
`on_context_full=` says:

- `compact`: `AgentToolLoop::compact` calls `AgentToolLoop::summarize`,
  which sends `context::summary_request` with
  `ChatClient::chat_without_tools` and no format, and adds the tokens of the
  reply to the budget. It replaces the conversation with
  `context::compacted`: the system prompt, the task, and one user message
  that starts with `SUMMARY_HEADER`. After `max_compactions`, the next time
  over the limit fails with `StopReason::Context` and
  `ContextStop::Compactions`.
- `handoff`: `summarize` makes the summary, and the run fails with it. The
  loop keeps it as a `context::Handoff` (`AgentToolLoop::handoff`). In a
  long loop, the next round starts from it (see "Long loops" below).
- `stop`: the run fails with `ContextStop::Full`.

If the first request (two messages) is over the limit of a window, the run
fails with `ContextStop::FirstRequest`. With `max_context=` alone, it goes,
as before. A failed summary request fails the run. `judge::evidence`
includes the summary, so the success judge sees the earlier work. The loop
reports each compaction, handoff and stop to the progress as the events
`compacted`, `handoff` and `context_full`. Tests are in `tests/context.rs`.

`agent:claude-agent` takes `on_context_full=` and `max_compactions=`
(`ClaudeAgentConfig`). The server compacts the session itself, and sends
`agent.thread_context_compacted` (`SessionEvent::ContextCompacted`).
`ClaudeAgentRun` counts the events in `Session::compactions`. With
`compact`, it interrupts the session and fails after more than
`max_compactions`. With `handoff` or `stop`, it does so at the first
event. It accepts `context_threshold=` and ignores it, and the parser
warns about it and about `context_window=` of its profile.

### Budget blocks

`src/budget_block.rs` reads ```` ```budget:<name> ```` blocks. `parse_job`
reads each block with `budget_block::parse_block` into a `BudgetBlock`: its
options as `key=value` params (`BudgetBlock::params`) and its `tools:` as
`ToolLimits`. A list of text becomes one value with a `- <item>` line for
each item. `BLOCK_KEYS` are the keys that a block can set, besides `tools`.
A budget block holds only the general configuration that many actions use,
for example limits and tools. `ACTION_KEYS` (`task`, `protect` and
`guardrails`) change with each action, so they are options of the action
only. `parse_block` fails on them.

For an `autonomous` action, `parse_action` uses `budget_block::resolve` to
put the block that `budget=<name>` names into `Actor::AgentTool::budget_block`.
`AgentToolLoop::run_loop_with_env` reads `BudgetBlock::merge`, the options of
the block and then the options of the action, so that an option of the
action replaces the option of the block. `BudgetBlock::make_tools` makes the
tools of `tools:`, each in a `Limited`, and they replace the default
tools. Tests are in `tests/budget_block.rs`.

`parse_action` also calls `AgentConfig::check` for each agent action, with
the options of its budget block. It reads the options as
`AgentConfig::from_params` does, but it does not read the API key. So an
invalid option stops the job before it starts.

## Long loops

An agent action with `loop=<name>` runs in rounds until the checks of the
```` ```loop:<name> ```` block pass. `ACTIONS.md` describes the keys for the
users of Atama. The code is in two files:

- `src/loop_block.rs` has `LoopBlock`, `OnStall`, `HandoffMode` and
  `parse_block`. `take` removes `loop=` from the options of an action and
  returns the block.
- `src/long_loop.rs` has `LongLoop`, `RoundOutcome`, `RoundResult`,
  `RoundLimits`, `LoopLock`, `fingerprint` and `check_hash`.

`parse_job` reads each block with `loop_block::parse_block`. `parse_action`
takes `loop=` before it reads the options of the agent, and `wrap_loop`
makes an `Actor::Looped` with the agent action, the block and the profile
of the judge. The judge profile is the profile of `judge_model:`, else the
profile of an `agent:<type>` action. `wrap_loop` also applies the rules
that stop a job: a loop without a check in the block or in the action,
`max_cost_usd:` on an action that is not `agent:claude-agent`, `success:`
on an `agent:claude-agent` action without `judge_model:`, and `loop=` in a
`foreach`. It warns about a tool call that waits at the terminal in a loop
of more than one hour.

`Actor::act_round` runs one round of an agent action with `RoundLimits`,
and returns a `RoundResult`: a `RoundOutcome`, the tokens and the cost of
the round. `Actor::act_reported` calls it with the default limits for an
action without a loop, and `RoundResult::into_result` makes the result
that existed before. The outcomes are:

- `Done`: the final reply, after the checks of the action.
- `Handoff`: the round ended without a final reply, but with a summary.
- `Failed`: the round ended without a final reply and without a summary.
- `Fatal`: the round failed before it read its configuration, so a next
  round fails the same way. It ends the loop.

`AgentToolLoop::round_limits` and `ClaudeAgentRun::round_limits` take the
limits. The run uses the lower of its own `max_time=`, `token_budget=` and
`max_cost_usd=` and the limits of the loop. In a loop, a full context ends
the round with a handoff, unless the options set `on_context_full=`, and
so does the compaction after `max_compactions=`. With `handoff: summary`,
`AgentToolLoop::run_with` asks the model for a summary of a run that
stopped at a limit (`summarize_failed_run`), but not after the time or the
token budget is used. `run_steps` keeps the conversation and the budget in
a `RunState`, so that they stay after an error. A `claude-agent` round
uses its last `agent.message` as the summary, and gets no extra request.
`AgentToolLoop::round_result` and `ClaudeAgentRun::run_round` make the
`RoundResult`.

`actor::run_looped` makes a `LongLoop` with the judge client, and calls
`LongLoop::run` with a closure that runs `Actor::act_round`. `LongLoop::run`
takes the lock `.atama/loop.lock` (`LOCK_PATH`), and then runs each round:

1. It stops at a signal, at `max_time`, at `total_token_budget` or at
   `max_cost_usd`.
2. It reports `round_started` and runs the round with `round_input`: the
   input of the action and the handoff under `HANDOFF_HEADER`.
3. `LongLoop::check` runs `success_check` with a `CommandCheck` and the
   deadline of the loop, then `success` with a `SuccessJudge`. The judge
   runs only on a `Done` round. Without a check in the block, a `Done`
   round passes. A `Fatal` round ends the loop.
4. If the checks failed, it compares `check_hash` of the failure and the
   `fingerprint` of the working directory with the round before, counts
   the stalls, adds the round to the handoff, writes the handoff file
   (`ActionProgress::write_handoff`), reports `round_ended`, and waits
   `pause`.

`handoff_text` keeps the handoff under `MAX_HANDOFF_CHARS`: the oldest
rounds get one line each, and then go away. The builder methods of
`LongLoop` (`judge_client`, `clock`, `sleep`, `lock_path`, `fingerprint`,
`progress`) replace its parts in tests. The agent state has `round`,
`max_rounds`, `stalls`, `loop_tokens` and `loop_time_limit_s`, and the tree
shows them.

Tests of the blocks are in `tests/loop_block.rs`, of the parser in
`tests/loop_parser.rs`, and of the loop in `tests/long_loop.rs`, with
closures as rounds. Tests of the rounds of the agents are in
`tests/agent_round.rs` and `tests/claude_agent.rs`. A test that takes the
lock file of the working directory must run alone in its test binary, so
`tests/agent_round.rs` runs them in one test. `tests/cli.rs` runs a whole
loop with a mock server.

## Claude agent

`src/agent_loop_claude.rs` is the start of the `claude-agent` agent type.
It runs a Claude Managed Agent with the Managed Agents API (`/v1/agents`,
`/v1/environments`, `/v1/sessions`), not with `/chat/completions`. It does
not change the OpenAI compatible loop. A job file can have an `agent:claude-agent`
action, and `ClaudeAgentRun` (`src/agent_loop_claude/run.rs`) runs it.

The modules are:

- `src/agent_loop_claude/api.rs` has the `AgentsApi` trait, its HTTP client `HttpAgentsApi`, and `ApiError`. Each request sends `x-api-key`, `anthropic-version` (`API_VERSION`) and `anthropic-beta` (`BETA`).
- `src/agent_loop_claude/sse.rs` has `SseReader`, which reads the server-sent events of the event stream.
- `src/agent_loop_claude/events.rs` has `SessionEvent` and `parse_event`. An unknown event type becomes `SessionEvent::Other`. `Usage` reads the cumulative usage of a `session.usage` event.
- `src/agent_loop_claude/options.rs` has `ClaudeAgentConfig`. `from_params` reads the options of the action and makes sure of the rules between them. `check` reads them without the API key. `parse_usd_cents` reads `max_cost_usd=`.
- `src/agent_loop_claude/native_tools.rs` has `NativeTool`, `NativeToolset`, `PermissionPolicy` and `DomainFilter`. `NativeToolset::to_json` writes the `agent_toolset_20260401` entry: each tool off, except the tools of `native_tools=`.
- `src/agent_loop_claude/custom_tools.rs` has `LocalTools`. Each local tool of `local_tools=` comes from the shared registry, in a `Limited` and an `Approval`, and has the API name `local_<name>`.
- `src/agent_loop_claude/definition.rs` has `AgentDefinition` and `EnvironmentDefinition`, and writes their JSON with a fixed order of keys. `check_existing_agent` makes sure that the local tools answer each custom tool of an agent of `agent_id=`.
- `src/agent_loop_claude/env_block.rs` reads the ```` ```claude-env:<name> ```` blocks. Each line is `<key>: <value>`.
- `src/agent_loop_claude/run.rs` has `ClaudeAgentRun`, one run of an action. It gets the agent and the environment through the lock file (or uses `agent_id=` and `environment_id=`), creates the session, opens the stream before it sends the first `user.message`, and reads the events on the main thread from a channel. A second thread reads the stream (`open_stream_for`). It runs each `agent.custom_tool_use` with `LocalTools`, and answers each `agent.tool_use` that waits (`evaluated_permission: ask`) with the `Approver`. At `end_turn`, the last `agent.message` is the output, after the output schema check and then the `success_check=` command (`CommandCheck`, on the local machine, with the deadline of the run). A failed check sends its error as the next `user.message` (`final_check`, `Retry`), up to `max_turns`. It fails at the deadline, at a signal, over the token budget, at `budget_reached`, `retries_exhausted` or `session.status_terminated`, and sends `user.interrupt` when it stops the session itself. If the stream ends too early, `Session::reconnect` opens it again and reads `list_events`, and the run skips the events that it handled. The builder methods (`api`, `lock_path`, `approver`, `with_tools`, `judge_client`, `clock`, `poll_interval`, `debug`) replace the parts of a run in tests.
- `src/agent_loop_claude/lock.rs` has `AgentLock`, which keeps the IDs of the agents and the environments in `.atama/claude-lock.json`. It creates an agent once, uses it while its body is the same, and updates it with the stored version when the body changes.

`autonomy=<no_ask|ask_if_risky|always_ask>` sets when a tool call waits for
approval, and `on_ask=<prompt|deny|judge>` sets who answers. The levels are in
the shared tool layer, `src/tools/approval.rs`: `Autonomy`, the `Approver`
trait with `PromptApprover` and `DenyApprover`, and the `Approval` wrapper.
With `ask_if_risky`, a tool waits unless `Tool::read_only` is true.
`read_file` and `list_files` are read-only.

`on_ask=judge` reuses the guard of `toolGuard=judge` of the `autonomous`
agent. `judge::JudgeApprover` (`src/agent_loop_openai_compat/judge.rs`) is
an `Approver` that calls `judge::review` with `guardrails=` and the tool
call. It needs `judge_model=<profile>` and `guardrails=`, and
`ClaudeAgentConfig::from_params` fails without them, with
`autonomy=no_ask`, or with them but without `on_ask=judge`. `parse_action`
puts the profile of `judge_model=` into `Actor::ClaudeAgent::judge_profile`.
`ClaudeAgentRun::make_judge_client` makes an `OpenAiClient` from it, as
`run_loop_with_env` does for an `autonomous` agent.
`ClaudeAgentRun::judge_client` replaces the client in tests. The tokens of
the judge (`JudgeApprover::tokens`) count in `token_budget=` with the
tokens of the session (`ClaudeAgentRun::check_tokens`).

`parse_job` reads the ```` ```claude-env:<name> ```` blocks with
`env_block::parse_block`, and calls `ClaudeAgentConfig::check` for each
`agent:claude-agent` action. `effort=<low|medium|high|xhigh|max>` of a
model profile (`ModelProfile::effort`, `profile::parse_effort`) goes to
the agent definition. The other agents ignore it, so `parse_action` adds a
`ParseWarning` when a profile with `effort=` is the `model=` or the
`judge_model=` of an `agent:<type>` action. `parse_job_with_warnings`
returns the warnings, and `parse_job` drops them. `main` prints each one in
red with `print_warning`, and the job runs. Tests of the parser are in
`tests/claude_parser.rs`.

Tests are in `tests/claude_api.rs`, `tests/claude_sse.rs`,
`tests/claude_events.rs`, `tests/claude_options.rs`,
`tests/claude_native_tools.rs`, `tests/claude_definition.rs` and
`tests/claude_lock.rs`. Tests of a whole run are in `tests/claude_agent.rs`, with a mock `AgentsApi` and scripted streams. Tests of `approval.rs` are in `tests/tools.rs`. Tests must not call the real API. Use a local
mock server, as `tests/claude_api.rs` does, or a mock `AgentsApi`.

## Progress

`src/progress.rs` records the progress of each job run, for the
`atama status` command. `plans/long-loop.md` has the plan, and the plan
is done: tasks, actions, the progress of agents, the tree view, the
context policy, the long loop and its samples. Its "Left out" section
lists the items that it did not finish.

The CLI in `src/main.rs` has two subcommands. `atama run <file>` runs a
job, and `atama <file>` does the same (`args_conflicts_with_subcommands`
of clap). `atama status` prints the state of a run.

A run that is not a dry run calls `Progress::start`. It makes the
directory `<state dir>/<run id>/`. The state directory is
`ATAMA_STATE_DIR`, else `.atama/runs` (`progress::state_dir`). The run ID
is `<yyyymmdd-hhmmss>-<pid>`, with `-2`, `-3` and so on if the directory
exists. `progress::prune` then removes the oldest runs, so that
`--keep-runs` runs stay (default `DEFAULT_KEEP_RUNS`, 20). It never
removes a running run whose process exists. If Atama cannot make the
directory, `main` prints a warning, and the job runs with
`Progress::disabled`.

`Executor::progress` gives the handle to the executor. The executor reports
each pass, each task start and end, and each action start and end. Before
each report, it sets `next` with `executor::next_tasks`: the tasks that did
not run yet and whose `begin_if` can still be true.

`Progress::action` makes an `ActionProgress`, the handle of one action.
The executor gives it to the runner with `ActionRunner::run_reported` and
`ActionRunner::run_parallel_reported`. Their defaults ignore it, so a test
runner needs only `run`. `ActorRunner` passes it to `Actor::act_reported`,
which gives it to `AgentToolLoop::progress`, `ClaudeAgentRun::progress`
and each run of a `foreach`. For parallel actions, each thread of
`ActorRunner` reports the start and the end of its own action.
`Progress::action_ended` changes nothing for an action that does not run,
so the executor can report the end again without harm.

An agent reports an `AgentState` with `ActionProgress::agent`: its step,
iteration or turn, tokens, estimated context, tool calls, last check
failure, time limit and session. These reports only change the state and
wake the writer thread (`spawn_writer`). The thread writes the state at
most every `WRITE_INTERVAL` (500 ms), so the agent never waits for the
disk. It holds a `Weak` reference, and stops when the run is gone.
`ActionProgress::agent_event` writes an event and the state at once. The
loop uses it for `compacted` and `check_failed`. `Progress::flush` writes
the state now. `AgentState::set_last_check` joins the lines of an error
with ` / `, and cuts the text after `MAX_CHECK_CHARS`.

Each report (`Progress::update`) changes the state, appends one line to
`events.jsonl`, and writes `state.json`, all under one lock. It writes the
state to `state.json.tmp` and renames it. The lock matters, because the
signal watcher thread calls `Progress::stopped` while the executor can
still report. After the job ended, a report changes nothing. A failed write
prints one warning, and the job goes on.

`atama status` reads the state with `progress::read_state`. If the state
says `running` and `progress::process_alive` finds no process with its
`pid`, the status becomes `stale`. For a running job, `read_state`
computes `elapsed_s` of the job and of each running task and action again,
so a reader gets the current time without new writes.
`progress::exit_code` gives 0 for a running or succeeded job, and 1 for
another job. No run is 2. `progress::list_line` makes a line of `--list`.

`src/status_tree.rs` writes a state as a tree for `--tree`
(`status_tree::render`). It shows the actions of a running or failed task,
and the agent lines of a running or failed action. It colors by status,
with `printer::paint`, and shows the context in yellow at
`CONTEXT_WARNING` (80%). `status_tree::unicode_allowed` reads `LC_ALL`,
`LC_CTYPE` and `LANG`. Without UTF-8, the tree uses ASCII. `--watch`
prints again every `--interval` seconds until the status is not
`running`, and clears the screen only on a terminal.

Tests of the module and of the reports of the executor are in
`tests/progress.rs`, with a fake clock (`Progress::start_with`). Tests of
the reports of the OpenAI compatible loop are in `tests/agent_progress.rs`,
and of `ClaudeAgentRun` in `tests/claude_agent.rs`. Tests of the tree are
in `tests/status_tree.rs`. Tests of the subcommands are in `tests/cli.rs`. Each test that runs `atama` sets
`ATAMA_STATE_DIR` to a temporary directory, so that no test writes to
`.atama/runs` of the project.

## Job server

`plans/job-server-queue.md` has the plan of the job server, in six
phases, and `plans/job-server-queue-diagrams.html` has its diagrams.
Phase 1 is done: the root, the schedule file, `atama jobserver submit`
and `atama jobserver list`. Phase 2 is done: `jobserver.conf`, the lock,
the launcher, the main loop, `atama jobserver start` and `stop`. Phase 3
is done: the recovery of the jobs in `running/`. Phase 5 is done:
`atama jobserver ps`, `atama jobserver logs` and the cleanup of `done/`
and `cancelled/`. Phase 4 is done: `on_failed_job` works (steps 1
and 2), the cancel works (steps 3 to 5: `ended_job_states`, step 3 of
the main loop and `atama jobserver cancel`), and `logs --follow` follows
a requeued job (step 7). At a signal, the server cancels its running
jobs (step 6). `cancel.rs`,
`lock.rs`, `launch.rs`, `recover.rs` and `server.rs` are for Unix only
(`#[cfg(unix)]`).

The code is in `src/jobserver.rs` and `src/jobserver/`:

- `src/jobserver.rs` has `root_path`. The root is `--root`, else
  `ATAMA_JOBSERVER_ROOT` (`ROOT_VAR`), else `~/.atama/jobserver`
  (`DEFAULT_ROOT`).
- `root.rs` has `Root`, `Folder`, `Kind`, `JobFiles` and `job_id`. The
  folder of the job file is the state of the job. `Root::scan` groups the
  files of a folder by base name, and skips hidden and `.tmp` files.
  `Root::move_job` moves the files of a job in `Kind::MOVE_ORDER`, with the
  job file last, and fails before it moves anything if a target exists.
  The names in an ended folder are `<yyyymmdd>-<id>[_<n>]` (`ended_base`,
  `Root::free_ended_base`). `write_new` never replaces a file, and
  `write_atomic` writes a `.tmp` file and renames it.
- `schedule.rs` has `Schedule` and `At`. `Schedule::parse` reads the
  `<key>: <value>` lines `at`, `workdir`, `max_restarts`,
  `on_failed_job` and `args`, and `Schedule::to_text` writes them.
  `Schedule::on_failed_job` is `None` without the key, and overrides
  `ServerConfig::on_failed_job` with it. `args:` uses `split_quoted` of
  `src/parser.rs`.
- `status.rs` has `JobStatus`, the status file `<id>.status.json`. A
  missing field reads as `None` or its default.
- `config.rs` has `ServerConfig`, the settings of `jobserver.conf`: `poll`,
  `max_jobs_running`, `ignore_failed_job`, `on_failed_job` (`OnFailedJob`:
  `ignore`, `retry` or `requeue`, default `ignore`), `clean_done_job` and
  `clean_cancelled_job`.
  A cleanup key is a duration or `never` (`None`), with `parse_age` and
  `format_age`, and its default is `DEFAULT_CLEAN_AGE`, 30 days. `ServerConfig::set` applies a flag of `start`. Its
  `parse_duration` also reads `d`. `parse_duration` of `agent_options.rs`
  does not change, so `max_time=` still has no `d`.
- `lock.rs` has `ServerLock`, an exclusive `flock` on `jobserver.lock`
  with the PID and the start time. `std::fs` opens the file with
  close-on-exec, so a job does not keep the lock. `holder` gives the PID
  of the server only if a process holds the lock. `stop` calls a signal
  function (`terminate` in `main`) and waits for the lock.
  `ServerLock::acquire_for_cancel` takes the lock for `cancel`, with the
  third line `cancel` (`root::CANCEL_LINE`, `root::is_cancel`). `holder`
  and `view::server_state` see no server in such a lock file.
- `launch.rs` has the `Launcher` and `JobProcess` traits, and
  `ProcessLauncher`, which starts `<exe> run <job file> <args>` in
  `workdir`, with the log as stdout and stderr, `ATAMA_STATE_DIR`, and
  `setsid` in `pre_exec`. `exit_code` gives 128 and the signal for a
  process that a signal stopped.
- `recover.rs` has the `Processes` trait (`alive` and `command`) and
  `SystemProcesses`, which runs `ps -o command= -p <pid>`. `newest_run`
  reads the newest `state.json` in `runs/<id>/`, and skips a run that
  started before the job, because it belongs to an earlier job with the
  same ID. `examine` gives a `Found`: `Adopt` if the process exists, its
  command line names `running/<id>.md`, and the run names no other PID.
  Else `Succeeded` or `Lost`. It also has the `Signaler` trait
  (`terminate_group`) and `SystemSignaler`, which sends `SIGTERM` to the
  process group `-<pid>`. It refuses PID 0 and 1, because `kill(-1)`
  reaches each process of the user, and the sample root has jobs with
  PID 1. `JobServer::signaler` replaces it in tests.
- `server.rs` has `JobServer`. `start_up` makes the folders and calls
  `check_running`, step 2 of the main loop. `tick` reaps the jobs that
  ended, calls `check_running`, calls `cancel_requested`, and starts the
  due jobs of `pending/` while fewer than `max_jobs_running` run.
  `cancel_requested` (step 3) moves each pending job with a `.cancel`
  file to `cancelled/` with `cancel::move_cancelled`, and sends `SIGTERM`
  once to each running job with a `.cancel` file (`RunningJob::signaled`).
  It sets `cancelled_at` and `was: running` in the status file then.
  `queue` skips a pending job with a `.cancel` file. `ended_job_states`
  gives the ended state of a job as its folder: cancelled if
  `is_cancelled` (a `.cancel` file in `running/`, or `cancelled_at` in the
  status), else done or failed. `end`, `end_adopted`, a failed start in
  `launch`, and steps 1, 6 and 7 of `recover` use it, so a cancelled job
  never reaches `fail` or `restart`. `finish` gives a cancelled job
  `cancelled_at`, `was: running` and `, cancelled` at the end of the log
  line, and `move_ended` deletes the `.cancel` file after the move. A running job has a `Handle`:
  `Child`, which `try_wait` reaps, or `Adopted`, which ends when
  `Processes::alive` is false. `reap` finds all jobs that ended first,
  and then ends them, so that a job that a retry starts again is not
  asked in the same tick. Two methods end a job:
  - `end` ends a `Child`. It writes `exit_code`, `ended_at` and the run
    IDs. Exit code 0 goes to `finish` with `done/`.
  - `end_adopted` ends an `Adopted` job. The server is not its parent,
    so it has no exit code. The status of the newest `state.json` of the
    job (`recover::newest_run`) decides: `succeeded` goes to `finish`
    with `done/`.

  Each failure goes to `fail`, which applies `on_failed_job`
  (`OnFailedJob`, plan 6.5). `on_failed_job` of the schedule file of the
  job overrides the value of the server, also with `ignore`. `fail` reads
  the schedule file at the failure, and uses the value of the server if
  the file does not read. The job goes to `failed/` with `ignore`,
  with `attempt` 2, or if its job file left
  `running/`. Else `attempt` becomes 2 and `starts` 0. `retry` appends
  the log line, deletes the `.pid` file, and calls `launch` again. It
  writes no status file before the launch, because a status file with
  `ended_at` in `running/` is an ended job for recovery. `requeue` sets
  `requeued_at` to `ended_at`, writes the status file, and calls
  `move_requeued`, which moves the job to `pending/`. If the move fails,
  the job goes to `failed/` with its first status. Step 1 of `recover`
  calls `move_requeued` for a status whose `ended_at` is `requeued_at`,
  a requeue that stopped before the move. `start` gives no trigger time
  to `launch` for a requeued job, so `trigger_at` keeps the time of the
  schedule file. `plans/job-server-queue-diagrams.html` (diagram 7) and
  `docs/images/jobserver-job-end.svg` draw this path. `check_running` moves each file to the folder of
  its job file between `pending/` and `running/` (`follow`), and calls
  `recover` for each job file in `running/` that the server does not
  know. `recover` finishes the move of an ended job, adopts, moves a job
  that succeeded to `done/`, or calls `restart`. `restart` honors
  `ignore_failed_job` and `max_restarts`, and calls `launch`. `finish`
  of a job whose job file left `running/` calls `finish_elsewhere`, which
  moves nothing. A status file that does not read leaves the job in
  `running/`. `log_once` keeps an error of a step that runs at each tick
  to one line of the log. `run` calls `tick`
  every `poll` until the stop flag of `install_stop_handler` is set. Then
  `shut_down` makes a `.cancel` file for each running job, sends `SIGTERM`
  (`signal_cancelled`), and reaps until all jobs ended, for at most
  `SHUTDOWN_WAIT` (30 seconds) or until a second signal sets the second
  flag. The pending jobs do not change. After a `SIGKILL`, the jobs run
  on, and the next server adopts them. `JobServer::sleep` replaces the
  sleep of `shut_down` in tests. A job
  that ends goes to `done/` or `failed/` with a dated name, after the
  status file, the `exit` line of the log and the deletion of the `.pid`
  file. `run_ids` reads the run directories of the PID of the job in
  `runs/<id>/`. Each error of a file goes to the log of the server
  (`report`), and the job goes on. The builder methods `clock` and `echo`
  replace parts in tests.
- `cancel.rs` has `cancel` for `atama jobserver cancel <id> [--no-wait]`.
  It makes `<id>.cancel` next to the job file. If no server runs, it
  takes the lock with `acquire_for_cancel`, and does the cancel itself
  (`cancel_alone`): a pending job moves at once, and for a running job,
  `recover::examine` finds the process, `SIGTERM` goes to its group, and
  `cancel` waits until it ends. Else it waits until the server moved the
  job out of `pending/` and `running/`, and names the newest ended job of
  the ID. `CANCEL_WAIT` is 30 seconds. `CancelError::exit_code` gives 2
  for an unknown ID, else 1. `move_cancelled` writes the status file with
  `cancelled_at` and `was`, appends the log line, deletes the `.pid` file,
  moves the job to `cancelled/` and deletes the `.cancel` file.
  `Canceller` holds the clock, the sleep, the process table, the signaler
  and the wait, so that tests replace them.
- `submit.rs` has `submit`. It parses the job, makes the ID with
  `Root::free_id`, writes the job file with `write_new`, and writes the
  schedule file last.
- `view.rs` has `collect`, `render` and `Listing::to_json` for `list`.
  `server_state` reads the PID of `jobserver.lock`. A pending job with a
  problem (`Entry::problem`) comes after the jobs that can start. A file
  without a job file is an orphan, unless its job file is in the other of
  `pending/` and `running/`. `table`, `short_time` and `or_dash` also
  write the text of `ps`.
- `ps.rs` has `collect`, `render`, `render_tree` and `to_json` for `ps`.
  `current_run` reads the newest run in `runs/<id>/` with
  `progress::read_state`, and skips a run that started before
  `started_at` of the status file. `current` gives the running task and
  its running action. An agent action shows its profile and the first of
  its round, step, iteration and turn.
- `logs.rs` has `find`, `print`, `list`, `tail` and `follow` for `logs`.
  `find` gives the job of an ID in `running/`, then `pending/`, then the
  ended folders, the newest first. `follow` waits for a pending job, reads
  the new bytes of the log every `FOLLOW_INTERVAL`, and ends when the job
  is in an ended folder. It reads the job file before the last read of
  the log, because the server moves the log first. `folder_of` finds the
  new folder by the device and the inode of the open log. If the log is
  in `pending/` (a requeue), `follow` keeps the open file and waits for
  the next start, which moves the same file back. If the log stays in
  `running/` without its job file (a job file moved by hand), the folder
  of the job file decides. `Follower`
  holds the sleep, the server check and the warning, so that tests
  replace them.
- `clean.rs` has `clean`, step 6 of the main loop. It deletes each job of
  `done/` and `cancelled/` that ended before its age, the job file first,
  and the runs of its `run_ids`. It deletes each run that no status file
  names and that did not change for `clean_done_job`, but not the runs of
  a job in `pending/` or `running/`, because a running job names its run
  only at its end. A run ID with a `/` or `..` deletes nothing. It
  returns the lines of the log. `JobServer::tick` calls it at the first
  tick and then every `CLEAN_INTERVAL`, one hour, of the clock of the
  server.

`main` has `Command::Jobserver` with `JobserverCommand::Start`, `Stop`,
`Submit`, `List`, `Ps`, `Logs` and `Cancel`. `ps <id>` and `logs <id>` give exit
status 2 if no job has the ID. `ps <id>` gives 1 for a job that does not
run. `logs --follow` gives 0 for a job that ends in `done/`, else 1. `list` shows the settings on its second line
(`Listing::settings`). `start` makes the root absolute first, because a job runs in
its `workdir` and must find its job file and its state directory.

Tests are in `tests/jobserver_root.rs`, `tests/jobserver_schedule.rs`,
`tests/jobserver_status.rs`, `tests/jobserver_submit.rs` and
`tests/jobserver_view.rs`, `tests/jobserver_config.rs`,
`tests/jobserver_lock.rs`, `tests/jobserver.rs`,
`tests/jobserver_recover.rs`, `tests/jobserver_ps.rs`,
`tests/jobserver_logs.rs`, `tests/jobserver_clean.rs`,
`tests/jobserver_failed.rs` and `tests/jobserver_cancel.rs`, each with its
own temporary root. `tests/jobserver_logs.rs` runs `follow` with a fake
sleep that moves the job. `tests/jobserver_clean.rs` makes directories
read-only to test the errors, and skips that test as the root user.
`tests/jobserver_support/mod.rs` has the fake launcher, the fake process
table (`FakeProcesses`, empty at first), the fake signaler
(`FakeSignaler`), the fake clock and `Setup`. `Setup` gives each server
the fake signaler, so that no test sends `SIGTERM` to a fake PID.
`tests/jobserver.rs` runs the loop with them, and runs `ProcessLauncher`
with the `atama` binary of the build. `tests/jobserver_recover.rs` tests
the recovery, `tests/jobserver_failed.rs` tests `on_failed_job`, and
`tests/jobserver_cancel.rs` tests the cancel and `cancel`. Tests of the subcommands are in `tests/cli.rs`. They also run
a real server, and kill one with `SIGKILL` to make sure that a job does
not keep the lock, and that the next server adopts the job. One test runs
`ps`, `ps --watch` and `logs --follow` on a real job that waits for a
file. They give `--root` or
`ATAMA_JOBSERVER_ROOT` to the child process, so no test writes to
`~/.atama/jobserver`.

## Signals

`actor::run_process` runs every command in its own process group, and puts
the group on the list of `src/signals.rs` (`signals::register`) while the
command runs. `main` calls `signals::install`, which handles `SIGINT`,
`SIGTERM` and `SIGHUP`:

1. The signal handler sets the stopping flag and writes the signal number to a pipe.
2. A watcher thread reads the pipe and calls `signals::terminate_groups`. It sends the same signal to each running group.
3. After `GRACE` (2 seconds), it kills the groups that still run with `SIGKILL`.
4. It waits until each `signals::Hold` ends, for at most `CLEANUP_GRACE` (5 seconds), with `signals::wait_for_holds`.
5. It calls the function of `signals::on_stop`, if `main` set one. `main` uses it to write the `stopped` state of the run (see "Progress" above).
6. Atama stops with the same signal, so the exit status names it.

An action that must finish its own stop takes a hold with `signals::hold`,
and returns soon after `signals::stopping` is true. `ClaudeAgentRun` holds
its session, so that it sends `user.interrupt` before Atama stops, and the
session does not run on without the job. `LongLoop::run` holds the loop,
so that it removes `.atama/loop.lock`. It stops after a round at a signal,
before its checks start a command. `AgentToolLoop::run_with` stops before
each request and each tool call at a signal, with the error
"`<label>` stopped by a signal". The executor calls `wait_if_stopping`
before `Progress::finish`, so the state of a stopped job is `stopped`,
also when its action returns before the watcher thread ends. A second
signal stops Atama at once, in the signal handler.

After the signal, `signals::wait_if_stopping` makes a thread that is about
to start a command, and `main` at the end of the job, wait for the watcher
thread. The executor also calls it before it reports the start of a task or
an action. So no new command or task starts, and the state does not say
that one started. A command that started just
before the signal also gets the signal, because each pass of
`terminate_groups` reads the list again. The
background commands of a bash script ignore `SIGINT`, so Ctrl-C kills them
after `GRACE`. Tests are in `tests/signals.rs` and `tests/cli.rs`. The CLI tests stop a
`claude-agent` action with a mock of the Managed Agents API
(`mock_agents_api`), a long loop, an agent between two requests, and a job
that gets two signals. In a coverage build (`cfg(coverage)`), the watcher
thread, and the handler at a second signal, write the coverage data before
Atama stops, so that the coverage of these tests counts.

### Token budget

`token_budget=<n>` limits the tokens of one run. A model profile can set
it, and the option of the action replaces the value of the profile
(`AgentConfig::from_params`). `profile::parse_token_budget` reads both.
An `_` between two digits separates groups of digits, as in `100_000`.
`openai::parse_reply` reads `usage.total_tokens` into `Reply::tokens`.

`RunBudget::add_tokens` adds up the tokens of each reply. Before each
request, `RunBudget::start_step` fails
if the run used the budget. So a run can go over the budget by the tokens
of its last step, and a final reply in that step is still the output. If a
budget is set and a reply has no `tokens`, the run fails. The debug header
of each reply shows its tokens and the used budget.
`AgentToolLoop::token_budget` sets the budget in tests.

### Model, debug output and tests

`MODEL_PROFILE.md` describes each setting of a model profile for the users
of Atama. Update it when you add or change a setting.

`thinking=false` makes `AgentConfig::thinking` `Some(false)`. A model
profile can also set `thinking=`, and the option of the action replaces
it, as with `token_budget=`. The judge client uses the `thinking` of its
profile. For example, `gpt-6-luna` rejects tools on `/chat/completions`
unless `reasoning_effort` is `none`, so its profile sets `thinking=false`. Then
`openai::request_body` adds `"reasoning_effort": "none"`, which turns off
the thinking of the model on Ollama. Without `thinking=`, or with
`thinking=true`, the body has no `reasoning_effort`, and the server uses
its default.

The model comes from a model profile (`src/profile.rs`). A job file can
start with a ```` ```config ```` block, before the `# <name>` heading. Each
line is `<name>: model=<id>, base_url=<url>[, api_key=<ENV_VAR>][, token_budget=<n>][, thinking=<true|false>][, effort=<level>][, context_window=<n>]`, and
`ModelProfile::from_str` reads it. `parse_job` reads the block with
`profile::parse_profiles`, and `parse_action` uses `profile::resolve` to
put the profile that `model=<name>` names into `Actor::AgentTool::profile`.
An unknown name is a parse error. An action parsed with `str::parse` alone
has `profile: None`, and it fails when it runs.

`AgentConfig::from_params` takes the profile. It reads the model identifier
and the base URL from the profile, and the API key from the environment
variable that `api_key=` names. If that variable is not set, it fails. The
job file never holds a key. With `--debug`, the loop writes the profile
name, each request, reply and tool call to stderr. Each debug header names
the agent and its profile, as in `=== agent:coder (local-qwen3) step 1 ...`
(`AgentToolLoop::label`). The errors of the loop also name the profile. The header of each
request also has `reasoning_effort` if the request sends it.

`run_loop` reads the real environment. Tests call `run_loop_with_env` with a
fake environment.

In tests, use a mock `ChatClient` and mock tools, or a `ModelProfile` whose
`base_url` is a local mock server. Tests must not call a real model.

### Output schemas

`output_schema=<name|path>` makes the output of an agent a JSON value that
matches a JSON schema. The code is in `src/schema.rs`, and the
`jsonschema` crate checks the schemas.

- A value with only ASCII letters, digits, `_` and `-` is a name
  (`schema::is_name`). Any other value is a path.
- A job file can have ```` ```json:<name> ```` blocks before the
  `# <name>` heading. `parse_job` reads each block with
  `schema::parse_block`, which makes sure that it is JSON, a JSON object
  and a valid schema (`schema::check_schema`).
- `parse_action` uses `schema::resolve` to put the block that a name
  selects into `Actor::AgentTool::output_schema`. An unknown name is a
  parse error. The parser does not read a path.
- `AgentConfig::output_schema` is the raw value. `run_loop_with_env` uses
  `schema::load`, which takes the block from `AgentToolLoop::schema_block`
  for a name, and reads the file for a path.
- `openai::request_body` adds `response_format` with the schema, without
  `strict`. `run_with` adds `OutputSchema::instruction` to the system
  prompt, because some servers ignore `response_format`.
- `run_with` makes sure that the final reply matches the schema with
  `OutputSchema::check_reply`. If it does not match, the loop sends the
  errors to the model as a user message and goes on. Each try counts in
  `max_steps`.

Tests of the module are in `tests/schema.rs`. Tests set a schema on a loop
with `AgentToolLoop::output_schema`.

## Tavily client

`src/tavily.rs` is a small client for the Tavily search API. It sends
`POST <base_url>/search` with `ureq`, without an SDK. The API key comes only
from the `TAVILY_API_KEY` environment variable, and Atama sends it as a
bearer token.

- `SearchConfig::from_params` reads the options and the query of an action.
- `SearchConfig::request_body` makes the JSON body. It has only the options that are set.
- `SearchConfig::search` sends the request and returns the response body unchanged.

Two actions and one tool use the client. The output of each is the
response body. The `web_search` tool (`src/tools/web_search.rs`) is
described in "Tools of each agent type".
The `tavily_search` action (`Actor::TavilySearch`) takes the options of
`SearchConfig` and a free-text query. The `websearch` action
(`Actor::WebSearch`) takes fewer options, in `src/websearch.rs`:

- `websearch topic=<text> [max_results=<n>] [fetch_content=<true|false>] [base_url=<url>]`.
- The parser reads the options into `WebSearchOptions` with `split_quoted`,
  `parse_options` and `WebSearchOptions::from_values`, so a wrong option
  stops the job before it starts.
- `WebSearchOptions::search` builds a `SearchConfig` and returns the body
  without changes. `fetch_content=true` sets `include_raw_content` to
  `markdown`. The action ignores its input and asks no model.
- `agent:websearch` was the old name. The parser rejects it with a message
  that names the `websearch` action.

Tests must not call the real Tavily API. Set `base_url=` to a local mock
server, as `tests/websearch.rs` and `tests/tavily.rs` do. Tests call
`WebSearchOptions::search` with a fake environment. Do not call `std::env::set_var`
in tests, because other tests read the environment in parallel. To test
with `TAVILY_API_KEY`, give the key to a child `atama` process, as
`tests/cli.rs` does.

## Test coverage

The project uses `cargo-llvm-cov` to measure test coverage. Test coverage is the part of the code that the tests run.
The tool shows which lines, functions and regions of `src/` the tests in `tests/` do not run.

To install the tool, run these commands once:

```sh
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov --locked
```

To measure coverage, run these commands from the project root:

```sh
# Run all tests and show a coverage table for each file in src/
cargo llvm-cov

# Write a line-by-line report to target/llvm-cov/html and open it in the browser
cargo llvm-cov --html --open

# Measure coverage for one test file only, for example tests/actor.rs.
# Only the rows for the code that this file tests are useful.
cargo llvm-cov --test actor
```

When you add or change code, follow these rules:

1. Add tests in `tests/` for the new or changed code.
2. Run `cargo llvm-cov` before and after the change.
3. Make sure that line coverage for each changed file does not decrease.
4. If a line has no test, open the HTML report to find it.
