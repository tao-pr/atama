# Guideline for Agent

This project is developed in Rust. It follows the official Cargo structure and
conventions. Keep each paragraph and list item of this file at three sentences
or fewer.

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

The default executable is `src/main.rs`, and the default library is
`src/lib.rs`. This structure lets us package the project with Cargo.

## User documents to keep in step

- `ACTIONS.md` describes each action, its options, and the loop and budget blocks.
- `TOOLS.md` lists each local tool and each native tool of Claude. Update it when you add or change a tool.
- `JOBSERVER.md` describes the job server. `README.md` has only a short part and the list of commands.
- `JOBSERVER.md` and `skills/atama-jobserver/references/summary-json.md` list each field of `summary --json`. A test in `tests/jobserver_summary.rs` fails if a field is not in both.
- `skills/atama-jobserver/` is the skill for agents that use the job server. Update it when you change a `jobserver` command.
- `MODEL_PROFILE.md` describes each setting of a model profile. Update it when you add or change a setting.

## Functionalities

Atama is an automation pipeline as code. Users write a pipeline in markdown,
with or without agents of their choice:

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

The optional `config` block defines model profiles (see "Model profiles and
requests"). The options of an agent action are a list under it (see "Options
of an agent action").

### Parallel actions

`- actions-parallel:` in place of `- actions:` runs the actions at the same
time (`Task::parallel`). Each action gets the input of the task. The task
passes no output on, so the next task always gets an empty input.

- `- actions-parallel:max=<n>` sets `Task::max_parallel`, the most actions that run at the same time (`parallel_limit` in `src/parser.rs`).
- `ActionRunner::run_parallel` runs the actions one after the other by default. `ActorRunner` starts `max` threads, or one per action, that take the next action until none is left.
- `Executor::run_parallel_actions` logs the outputs in the order of the task, after all actions finish. The error of a failed action is on a `! ` line right under its command.

### Trigger conditions

The job becomes a graph, and `begin_if` gives the dependencies of each task.
Tasks run in sequence unless `begin_if` says otherwise:

- prev task succeed (default)
- prev task fail
- prev task succeed or fail
- task(id) succeed
- task(id) fail
- task(id) succeed or fail
- task(id) begin (runs in parallel with that task)

### Skip conditions

`- skip_if: exist(<file>)` is optional (`Task::skip_if`, `SkipIf`,
`SkipIf::is_met`). `- skip_if: exists-nonempty(<file>)`
(`SkipIf::ExistsNonEmpty`) also needs a file of one byte or more.

If the condition is met, `Executor::run_pass` does not run the task. The task
succeeds with the content of the file as its output, and no hook runs. If the
file cannot be read, the task fails.

### Hook conditions

Hooks run when a task fails (`if_fail`) or succeeds (`if_succeed`):

- `retry=N`: retry the failing task, at most N times.
- `die`: ignore all tasks that did not run.
- `restart`: restart the whole job from the first task.
- `call_api(...)`: make an API call.
- `write_file(...)`: write the output to a file.
- `write_error_file(...)`: write the stderr to a file.

Tests of tasks, skips and hooks are in `tests/executor.rs`.

## Actors

An actor carries out one action of a task (the `Actor` enum in
`src/actor.rs`). The parser makes one from each action bullet, and the first
word selects the variant. Each actor gets the output of the previous action as
its input, and returns its own output.

`src/actor/display.rs` writes an actor back as one line, with the options of an
agent on the same line, for the log and the `--dry-run` summary.

- `BashScript` (`bash <cmd> [args...]`) runs a command in bash. The output is stdout.
- `BashSandbox` (`bash-sandbox <cmd> [args...]`) does the same inside `sandbox-exec`, on macOS only.
  - The profile `src/actor/bash_sandbox.sb` denies the network, `sudo`, `su`, `login`, and files outside the working directory, except the system directories that programs need.
  - `run_bash_sandbox` sets `PATH` to `SANDBOX_PATH`, and stops if the user is root.
- `ApiCall` (`api_call <verb> <url> ...`) sends an HTTP request. The output is the response body.
- `DownloadFromUrl` (`download [url] ...`) saves a file with `src/download.rs`. The output is the file path.
  - `create_new` in `src/download.rs` never replaces a file and never follows a link. It adds a number to the name, also for two processes at the same time. `overwrite=true` writes a part file and renames it.
  - `public_only=true` uses `GuardedResolver`. `ureq` calls it for each connection, also after a redirect, and connects only to the addresses that it returns.
  - `Resolver` of `ureq` is not a stable interface, so an update of `ureq` can break the build. Run `tests/download.rs` after an update.
  - A new type for `allow_mime=` goes into `EXTENSIONS`.
- `AgentTool` (`agent:<type>`) runs a `coder`, `summarizer` or `autonomous` agent. The output is the final reply of the model.
- `ClaudeAgent` (`agent:claude-agent`) runs a Claude Managed Agent with `ClaudeAgentRun`. The parser sets its profile, its schema block, its ```` ```claude-env:<name> ```` block and its `default_name`, `atama-<job>-<task>-<n>` (`Place::agent_name` in `src/parser.rs`).
- `TavilySearch` (`tavily_search ...`) and `WebSearch` (`websearch topic=...`) search the web. The output is the response JSON, unchanged (see "Tavily client").
- `ForEach` (`foreach [options] <action>`) runs the inner actor once for each input line that is not blank, with the line as the input (`for_each`).
  - The output is the outputs of all runs, in order, each one ending with a newline. It stops at the first run that fails.
  - With `max_items=`, only the first lines run. With `on_error=continue`, it does not stop, and the output is one JSON line for each item (`ForEachOptions`).
  - `parse_action` in `src/parser.rs` also gives the profile to an agent inside it.
- `ReadFile` (`read_file [path]`) outputs the content of a text file, unchanged. Without a path, the trimmed input is the path, and an input with more than one line fails.
- `ListFiles` (`list_files [dir=<path>] [pattern=<glob>]`) lists the matching files of one directory, one path per line, sorted, without subdirectories.
  - The default pattern is `*`. Without `dir=`, the trimmed input is the directory.
  - `src/actor/list_files.rs` runs it and has the glob matcher.
- `WriteFile` (`write_file <path>`) writes its input to a file, and makes the missing parent directories. The output is the input, as with `tee`.
- `Looped` (an agent action with `loop=<name>`) runs the agent in rounds (see "Long loops").
- `MockPlaceholder` (`mock`) passes its input on unchanged. `MockFail` (`mock fail`) always fails.

`ApiCall` and `DownloadFromUrl` can take an `Auth`. A `Passer`
(`src/passer.rs`) reads a secret value from data, a file, an environment
variable, or the stdout of a command.

## Agent actor

`AgentTool` runs `AgentToolLoop` (`src/agent_loop_openai_compat.rs`) against a
server with an OpenAI compatible `/chat/completions` endpoint, such as OpenAI,
Ollama or vLLM. The loop sends the task through the `ChatClient` trait, runs the
tool calls of each reply, and sends the results back. A reply without a tool
call is the output.

The code of the loop:

- `src/agent_loop_openai_compat.rs` has `AgentToolLoop`, the messages and the `ChatClient` trait. It re-exports the `Tool` trait of `src/tools.rs`.
- The other files are in `src/agent_loop_openai_compat/`:
  - `agent_options.rs` has `AgentConfig`, `SummarizerOptions`, `MaxOutput`, and the defaults and environment variable names of the options.
  - `openai.rs` has `OpenAiClient`, the HTTP client, and the JSON format of requests and replies.
  - `tools.rs` has the tools of each `AgentType`. It re-exports `src/tools.rs`, so old paths such as `agent_loop_openai_compat::tools::Bash` still work.
  - `budget.rs` has `RunBudget`, the limits of one run, and `StopReason`.
  - `checks.rs` has the `FinalLoopCheck` trait, `SchemaCheck` and `CommandCheck`.
  - `judge.rs` has the judges, and `context.rs` has the context policy.

A step is one request and its one reply. An iteration is one attempt at the
whole task, and it ends when the agent replies without tool calls.
`max_steps` counts the steps of the whole run, and `coder` and `summarizer`
runs have one iteration.

### Options of an agent action

| Agents | Options |
| --- | --- |
| All | `model=<profile>` (required), `task=`, `max_steps=`, `token_budget=`, `thinking=`, `output_schema=`, `loop=`, and the options of "Context compaction" |
| `summarizer` | `expertise=`, `max_output=` |
| `autonomous` | `success_check=`, `success=`, `max_iterations=`, `max_time=`, `guardrails=`, `toolGuard=`, `max_violations=`, `protect=`, `sandbox=`, `budget=`, `judge_model=` |
| `coder`, `autonomous` | `autonomy=`, `on_ask=` (see "Approval of the tool calls") |

An agent fails on the options of another type (`only_for`). The options are
not on the line of the action. They are a list under it, one
`- <key>=<value>` bullet per line, indented more than the action:

```markdown
- actions:
  - agent:coder
    - model=local-qwen
    - max_steps=15
    - task=Fix the failing test.
      Then run the tests again.
```

How `parse_job` in `src/parser.rs` reads the list:

- It keeps the action in a `PendingAction` until the next action, field or task, and adds each deeper bullet to its options. Then `flush` calls `parse_action` with the options.
- `indentation` counts a tab as 4 columns. An indented line without a bullet continues the last option, after a space.
- These are parse errors: an option on the line of the action, and a list under an action that is not `agent:<type>` or `foreach agent:<type>`.
- An action on the line of the `- actions:` field takes no list, so an agent action must be in its own bullet.
- A value needs no quotes. If the whole value is in double quotes, `unquote_option` removes them with `split_quoted`, where `\"` is a quote and `\\` is a backslash.

`Values::read` in `agent_options.rs` reads each param for
`AgentConfig::from_params`, and fails on a word without `=` or an unknown key.
`parse_action` also calls `AgentConfig::check` with the options of the budget
block. It reads the same options without the API key, so an invalid option
stops the job before it starts.

`str::parse` alone still reads the options from one line, for tests. The
`listed` helper of `tests/parser.rs` writes a one-line agent action as a list
for `parse_job`.

### Steps of one agent run

`Actor::AgentTool` makes a loop with `AgentToolLoop::new` and calls `run_loop`:

1. Get the tools. `AgentToolLoop::new` gets them from `tools::default_tools`.
2. Read the configuration. `run_loop_with_env` reads the options and the profile with `AgentConfig::from_params`, and `task=` becomes `AgentConfig::task`.
3. Make the task. For `summarizer`, `SummarizerOptions::task` adds the instruction, the expertise and the length limit.
4. Start the conversation. `run_with` makes the system prompt of the agent type (`system_prompt`) and the user prompt (`user_prompt`), which is the task and the input of the action.
5. Make the request. `run_with` asks `RunBudget::start_step`, which fails with a `StopReason` if the steps or the tokens are used. Then `OpenAiClient::chat` (`ChatClient::chat`) sends the body of `openai::request_body`, with all messages and the name, description and parameter schema of each tool, to `POST <base_url>/chat/completions`.
6. Parse the reply. `openai::parse_reply` reads the text and the `tool_calls` of the first choice into a `Reply`. Each `ToolCall` has an id, a tool name, and the arguments as a JSON string.
7. Decide whether to stop. A reply without tool calls goes through the final checks (`checks::run_checks`), and becomes the output if they pass. A failed check gives the model a user message, and the loop goes on.
8. Call the tools in the order of the reply. `call_tool` finds the tool by name, parses the arguments and calls `Tool::call`. The result goes into the conversation as a tool message with the id of the call.
9. Go back to step 5.

Some small models write a tool call as JSON text, often in a code fence. If the
agent has tools and the whole text is `{"name": ..., "arguments": ...}` or a
list of them, `openai::text_tool_calls` reads them, and `run_with` runs them.

The request has no `tool_choice` field, so the server uses `auto`, and the
model decides which tools to call. Atama controls the choice only with the tool
list, the tool descriptions and the system prompt.

A failed tool call does not stop the loop. For an unknown tool ("unknown
tool"), arguments that are not JSON, or a tool that fails, the model gets the
error text as the result and can try again.

### Tools of each agent type

The tools are in a shared layer, `src/tools.rs`, that does not depend on an
API, so every agent loop can use them:

- `src/tools.rs` has the `Tool` trait, `MAX_RESULT_CHARS` (20,000) and `truncate`, which cuts a longer result.
- `src/tools/registry.rs` has `TOOL_NAMES` and `tool_by_name`. Each call makes a new tool, so two agents do not share the state of a tool.
- `src/tools/limited.rs` has `Limited`, `DEFAULT_MAX_CALLS` (50) and `DEFAULT_MAX_FAILURES` (10).
- `src/tools/approval.rs` has the approval of tool calls.
- `src/tools/bash.rs` has `Bash`, `src/tools/files.rs` has `ReadFile`, `WriteFile` and `ListFiles`, and `src/tools/web_search.rs` has `WebSearch`.

A type that implements `Tool` has four main methods: `name`, `description`,
`parameters` (a JSON schema) and `call`. `default_tool_names` in
`src/agent_loop_openai_compat/tools.rs` names the tools of each agent type, and
`default_tools` makes them. The model can call only these tools:

- `coder` gets `bash`.
- `summarizer` gets no tools. `request_body` then leaves out the `tools` field, so the model can only reply with text.
- `autonomous` gets `AUTONOMOUS_DEFAULT_TOOLS`: `bash`, `read_file`, `write_file` and `list_files`, each in a `Limited`.

`Limited` counts the calls and the failed calls of a tool. At a limit, a call
fails without running the tool. The tool is then not available
(`Tool::available`), so `request_body` and `tool_names` leave it out.

The tools run the same code as the actions: `Actor::BashScript`,
`Actor::ReadFile`, `Actor::WriteFile` and `Actor::ListFiles`. The `write_file`
tool returns a short confirmation, not the content.

`web_search` runs `WebSearchOptions::search` without `fetch_content`. No agent
type gets it by default, because each search uses Tavily credits. `tools:` of a
budget block gives it to an `autonomous` agent, and `local_tools=web_search`
gives it to a `claude-agent` as `local_web_search`.

`WebSearch::new` takes the base URL and the environment, so tests use a mock
server and a fake key. `WebSearch::default` uses the real environment.

To give an agent type a new tool:

1. Write a type that implements `Tool` in a file of `src/tools/`.
2. Add it to `TOOL_NAMES` and `tool_by_name` in `src/tools/registry.rs`.
3. Add its name to the match arm of the agent type in `default_tool_names`.
4. If the model must know when to use it, say so in `system_prompt`.
5. Add tests of the tool to `tests/tools.rs`, and of the loop to `tests/agent_loop_openai_compat.rs`.
6. Update `TOOLS.md`.

Tests of the options are in `tests/agent_options.rs`, of `RunBudget` in
`tests/budget.rs`, and of the final checks in `tests/checks.rs`.
`AgentToolLoop::with_tools` gives a loop mock tools.

### The `summarizer` agent

It summarizes the input of the action. `AgentConfig::from_params` reads its
options into `SummarizerOptions`:

- `expertise=<text>` has the default `DEFAULT_EXPERTISE`, `general`. Now it is only the name of a field in the task, and a `TAOTODO` comment on `SummarizerOptions::expertise` marks the plan to load domain expertise as skills.
- `max_output=<size>` becomes a `MaxOutput`: `Percent`, `Sentences`, `Words` or `Paragraphs`. Without it, the value is `None`, and the model chooses the length.

`SummarizerOptions::task` makes the task from the instruction (`task=`, else
`DEFAULT_SUMMARIZER_PROMPT`), the expertise and the length limit. For
`Percent`, the task also gives the number of words that the percent allows. If
the input is empty, it fails, and the loop does not ask the model.

### The `autonomous` agent

It works in iterations until its success checks pass. It needs
`success_check=<command>` or `success=<criteria>`, or both.
`AgentConfig::from_params` reads its options into `AutonomousOptions`:

| Option | Default |
| --- | --- |
| `max_iterations=<n>` | `DEFAULT_MAX_ITERATIONS`, 5 |
| `max_steps=<n>` | `DEFAULT_AUTONOMOUS_MAX_STEPS`, 50 |
| `max_time=<duration>` | `DEFAULT_MAX_TIME`, 30 minutes |
| `toolGuard=<prompt\|judge>` | `prompt` |
| `max_violations=<n>` | `DEFAULT_MAX_VIOLATIONS`, 3 |
| `guardrails=<text>` | none |

`parse_duration` reads `90s`, `20m` or `1h`, and `format_duration` writes it
back.

`checks::CommandCheck` runs the success check with `bash -c`. If it fails,
`run_with` calls `RunBudget::next_iteration`, and gives the model the exit
status and the end of stdout and stderr (`checks::tail`, `MAX_CHECK_CHARS`).
Its `ends_iteration` is true, but the output schema check runs first, and its
failure does not end the iteration.

The time starts when the action starts (`run_loop_with_env`).
`RunBudget::check_time` stops the run before a request or a tool call if the
time is used. `AgentToolLoop::clock` replaces the clock in tests.

The deadline (`deadline_time`, an `Instant`) is the start plus `max_time`.
`run_with` gives it to each tool with `Tool::set_deadline_time`, and to the
success check with `CommandCheck::with_deadline_time`. The `bash` tool passes it
to `actor::run_bash`.

At the deadline, `actor::run_process` kills the whole process group of the
command with `SIGKILL`, child processes included. It fails with "`<cmd>` stopped
after <n>s, because the time limit of the run is used".

`run_with` also gives the deadline to the clients of the model and of the judge
with `ChatClient::set_deadline_time`. `OpenAiClient` then limits each request to
the time that is left, and closes the connection at the deadline. The judge of a
long loop and the judge of a Claude agent get their deadline in the same way.

If a model request fails, `AgentToolLoop::request_failed` looks at the time. If
the time is used, the run ends as in `stop`, else it fails with the error. A
success check or a guard that ends after the deadline also ends the run with
`stop`, not as a failed iteration or a violation.

At the end of the time, `AgentToolLoop::stop` returns the best output as `Ok`
and calls `ActionProgress::mark_time_up`. `ActionProgress` keeps this mark also
without a run directory, and the executor reads it for `TaskStatus::TimeUp`
(`time_up`). `TaskStatus::is_success` is true for it, so hooks and `begin_if`
see a success.

- `RunBudget::time_warning` says when the model gets `time_warning_text`: at `TIME_WARNING` (10 minutes) before the end, or at half of a shorter limit.
- After a compaction, the loop sends the warning again.
- The last iteration after the warning also ends with `time_up`.
- In a long loop (`RoundLimits::in_loop`), `stop` gives the error, so the round fails.

The debug headers name the iteration, as in `iteration 2 step 3`, if a run has
more than one. With a time limit, the request header shows the used time, as in
`41s of 30m`. Tests are in `tests/autonomous.rs`,
`tests/timeout.rs` and `tests/request_deadline.rs`.

### Judges of the `autonomous` agent

- The success judge: `success=<criteria>` adds `judge::SuccessJudge` to the final checks, after the command check.
- The guard: `toolGuard=judge` makes `run_with` call `judge::review` before each tool call. It needs `guardrails=`.

Both send a separate request with `judge::Judge`: a system prompt, one user
message and no tools. The reply must match `judge::verdict_schema`,
`{"pass": <bool>, "reason": <text>}`. The request goes through
`ChatClient::chat_without_tools` with its own `response_format`.

By default, the judges use the client and the model of the agent.
`judge_model=<profile>` replaces them, and needs `success=`, `toolGuard=judge`
or `on_ask=judge`. The context summary always uses the model of the agent.

- `parse_action` finds the judge profile (`profile::find`) and puts it, boxed, into `Actor::AgentTool::judge_profile`.
- `run_loop_with_env` makes an `OpenAiClient` from it, with its API key (`agent_options::read_api_key`), and sets it as `AgentToolLoop::judge_client`.
- `run_with` adds the tokens of each judge reply to the budget.

The success judge gets the task, the criteria, the final reply, and the tool
calls and results (`judge::evidence`, the last `MAX_EVIDENCE_CHARS`). If the
judge fails or its reply is not valid, the check fails with the error.

The guard gets the guardrails, the tool name and the arguments. A blocked call
does not run, the model gets "blocked by guardrail: <reason>", and
`RunBudget::add_violation` counts it. A guard that fails blocks the call, and
after `max_violations` blocked calls the run fails.

Tests are in `tests/judge.rs`.

### Approval of the tool calls

`autonomy=<no_ask|ask_if_risky|always_ask>` sets which calls wait, and
`on_ask=<prompt|deny|judge>` sets who answers. `ApprovalOptions::from_values`
reads them into `AgentConfig::approval`. `Autonomy`, `OnAsk` and the `Approver`
are in `src/tools/approval.rs`, and a `claude-agent` shares them.

The default here is `DEFAULT_AUTONOMY`, `no_ask`, so a job without the option
runs each call. The default of a `claude-agent` action is `ask_if_risky`.

Before each tool call, `run_with` calls `AgentToolLoop::must_ask`, which uses
`Autonomy::must_ask`. With `ask_if_risky`, only a tool whose `Tool::read_only`
is false waits. A call of an unknown tool, or with arguments that are not JSON,
does not wait, because it fails without running.

A call that waits goes to the answer of `on_ask=`:

- `prompt` and `deny` call `AgentToolLoop::ask_approver`, which makes a `PromptApprover` or a `DenyApprover` at the first call. `AgentToolLoop::approver` replaces it in tests.
- `judge` calls `judge::review` with `guardrails=`, the guard of `toolGuard=judge`. It uses the judge client, or the client of the agent, and adds the tokens to the budget.

A denied call does not run, the model gets "error: <reason>", and the run goes
on. It is not a violation, so `max_violations=` does not count it. With
`--debug`, the loop writes a `denied` block with the reason.

Rules between the options:

- `on_ask=` with `no_ask`, `always_ask` with `on_ask=deny`, and either option on a `summarizer` are errors.
- `on_ask=judge` needs `guardrails=`, which also go into the system prompt.
- A `coder` agent takes `guardrails=` and `judge_model=` only with `on_ask=judge`.
- `toolGuard=judge` and an `autonomy=` other than `no_ask` cannot be together, because both examine each call.
- A budget block can set `autonomy` and `on_ask`.

Tests are in `tests/approval_loop.rs` (the loop) and `tests/agent_options.rs`
(the options).

### Protected paths

`protect=<patterns>` names the paths that the tools of an `autonomous` agent
cannot write (`src/protect.rs`). It is an option of the action, not of a budget
block. Commas or new lines separate the patterns, and `parse_patterns` and
`check_pattern` read them when the job is parsed.

A pattern is a glob, relative to the working directory or absolute. It also
protects the paths below the path that it matches:

- `*` and `?` match in one part of the path, also a name that starts with `.`.
- `**` as a whole part matches any number of parts.
- A class, as in `[a-z]` or `[!x]`, can have only letters, digits, `-`, `_` and `.`.

`run_loop_with_env` makes a `Protect` with `Protect::new`, which resolves each
pattern against the working directory. The fixed part before the first glob
becomes a real path without symbolic links, and each pattern becomes one regular
expression. `run_with` gives the `Protect` to each tool with
`Tool::set_protect`, and adds `Protect::instruction` to the system prompt.

- `write_file` calls `Protect::check_write` first. It resolves the real path of the target, so a symbolic link or a `..` does not get past it.
- `bash` runs its command with `actor::run_bash_in_sandbox`, inside `sandbox-exec` with `Protect::sandbox_profile`. The profile allows all, but denies writes to the protected paths and to the directories above them, so a command cannot delete or rename a parent.

Limits of the protection:

- Only macOS has `sandbox-exec`. On another system, `run_loop_with_env` fails if the agent has the `bash` tool and `protect=`.
- The success check runs without the sandbox, because the job, not the model, writes it.
- The sandbox does not stop a command that asks another process to write, for example a daemon or `osascript`.

Tests are in `tests/protect.rs`.

### Sandbox

`sandbox=workdir` keeps the tools of an `autonomous` agent in the working
directory (`src/sandbox.rs`). It is an option of the action, not of a budget
block. `run_loop_with_env` makes a `Sandbox` with `Sandbox::new`, and `run_with`
gives it to each tool with `Tool::set_sandbox` and adds
`Sandbox::instruction` to the system prompt.

- `read_file` and `list_files` call `Sandbox::check_read`, and `write_file` calls `Sandbox::check_write`, which also refuses `.atama/`. Both use `protect::real_path`, which follows a symbolic link also if its target does not exist yet.
- `bash` and `CommandCheck` use `Sandbox::run`. It runs `sandbox-exec` with `Sandbox::profile` and a new environment, without the variables of Atama.
- `Sandbox::profile` is `SANDBOX_PROFILE` of `bash-sandbox`, then `Protect::deny_rules` for `.atama/` and for `protect=`. In a profile, the last rule that matches decides, so the deny rules must come last.
- `COMMAND_HINT` and `CHECK_HINT` tell the model about the sandbox after a failed command. Atama cannot know the cause of the failure, so the text says "if".

`run_looped` gives a `Sandbox` to the `LongLoop` too. Its `success_check:` then
runs in the sandbox, and it uses `file_fingerprint`, because git can run a
program from a `.git/config` that the agent wrote.

The actions `read_file`, `write_file` and `download` use `check_read` and
`check_write` too, if they have `sandbox=workdir`. They run in Atama itself,
so without the option they follow a link that an agent made.

A new tool that uses files or runs commands must implement `set_sandbox`, and
`Limited` and `Approval` pass it on. A new command that Atama runs in the
working directory of a sandboxed agent must also use `Sandbox::run`.

Tests are in `tests/sandbox.rs`.

### Context compaction

`context::ContextPolicy` (`AgentConfig::context`, `AgentToolLoop::context`)
works for every agent type:

| Setting | Meaning |
| --- | --- |
| `context_window=` | The window of the model profile (`ModelProfile::context_window`). |
| `context_threshold=` | Percent of the window. The default is `DEFAULT_CONTEXT_THRESHOLD`, 80%. |
| `max_context=` | A limit in tokens. |
| `on_context_full=` | `OnContextFull`, default `compact`. |
| `max_compactions=` | Default `DEFAULT_MAX_COMPACTIONS`, 5. |

`ContextPolicy::limit` is the threshold of the window or `max_context=`, the
lower of the two. Without both, the loop never acts on its context.
`AgentConfig::from_params` fails on `context_threshold=` without a window, and
on `on_context_full=` or `max_compactions=` without a limit.

Before each request, `run_with` estimates its tokens with
`context::estimate_next`. If the last reply had `usage.prompt_tokens`
(`Reply::prompt_tokens`), the estimate is that number plus
`context::estimate_tokens` of the later messages. Else it is `estimate_tokens`
of all messages: the characters of their JSON divided by `CHARS_PER_TOKEN` (4).

Over the limit, `on_context_full=` decides:

- `compact`: `AgentToolLoop::compact` replaces the conversation with `context::compacted`: the system prompt, the task, and one user message that starts with `SUMMARY_HEADER`. After `max_compactions`, the next time over the limit fails with `StopReason::Context` and `ContextStop::Compactions`.
- `handoff`: the run fails with a summary, which the loop keeps as a `context::Handoff` (`AgentToolLoop::handoff`). In a long loop, the next round starts from it.
- `stop`: the run fails with `ContextStop::Full`.

`AgentToolLoop::summarize` makes the summary. It sends
`context::summary_request` with `ChatClient::chat_without_tools` and no format,
and adds the tokens to the budget. A failed summary request fails the run.

If the first request (two messages) is over the limit of a window, the run fails
with `ContextStop::FirstRequest`. With `max_context=` alone, it goes.
`judge::evidence` includes the summary, so the success judge sees the earlier
work.

The loop reports the events `compacted`, `handoff` and `context_full` to the
progress. Tests are in `tests/context.rs`.

For `agent:claude-agent`, the server compacts the session itself and sends
`agent.thread_context_compacted` (`SessionEvent::ContextCompacted`).
`ClaudeAgentRun` counts the events in `Session::compactions`, and
`ClaudeAgentConfig` takes `on_context_full=` and `max_compactions=`:

- With `compact`, the run interrupts the session and fails after more than `max_compactions`. With `handoff` or `stop`, it does so at the first event.
- It ignores `context_threshold=` and `context_window=` of its profile, and the parser warns about both.

### Budget blocks

`src/budget_block.rs` reads ```` ```budget:<name> ```` blocks, the limits and
tools that many `autonomous` actions share. `parse_job` reads each one with
`budget_block::parse_block` into a `BudgetBlock`: its options as `key=value`
params (`BudgetBlock::params`) and its `tools:` as `ToolLimits`. A list of text
becomes one value with a `- <item>` line for each item.

`BLOCK_KEYS` are the keys that a block can set, besides `tools`. `ACTION_KEYS`
(`task`, `protect`, `sandbox` and `guardrails`) change with each action, so `parse_block`
fails on them.

- `parse_action` uses `budget_block::resolve` to put the block of `budget=<name>` into `Actor::AgentTool::budget_block`.
- `run_loop_with_env` reads `BudgetBlock::merge`: the options of the block, then those of the action, so an option of the action wins.
- `BudgetBlock::make_tools` makes the tools of `tools:`, each in a `Limited`, and they replace the default tools.
- `max_total_calls=` of a tool becomes a `TotalCalls` (`src/tools/limited.rs`), a limit with a shared counter. The clones of the block in the actions use the same counter, which starts at 0 each time `parse_job` reads the job.

Tests are in `tests/budget_block.rs`, and `tests/budget_total.rs` runs a whole
job with `max_total_calls=`.

### Token budget

`token_budget=<n>` limits the tokens of one run. The option of the action
replaces the value of the profile (`AgentConfig::from_params`).
`profile::parse_token_budget` reads both, and an `_` between two digits
separates groups, as in `100_000`.

`openai::parse_reply` reads `usage.total_tokens` into `Reply::tokens`, and
`RunBudget::add_tokens` adds them up. `RunBudget::start_step` fails before a
request if the budget is used. So a run can go over the budget by its last step,
and a final reply in that step is still the output.

If a budget is set and a reply has no `tokens`, the run fails. The debug header
of each reply shows its tokens and the used budget.
`AgentToolLoop::token_budget` sets the budget in tests.

### Model profiles and requests

A job file can start with a ```` ```config ```` block, before the `# <name>`
heading. `parse_job` reads it with `profile::parse_profiles`
(`src/profile.rs`), and `ModelProfile::from_str` reads each line:

```text
<name>: model=<id>, base_url=<url>[, api_key=<ENV_VAR>][, token_budget=<n>][, thinking=<true|false>][, effort=<level>][, context_window=<n>]
```

`parse_action` uses `profile::resolve` to put the profile of `model=<name>`
into `Actor::AgentTool::profile`. An unknown name is a parse error. An action
parsed with `str::parse` alone has `profile: None`, and fails when it runs.

The API key comes from the environment variable that `api_key=` names, and the
action fails if the variable is not set. The job file never holds a key.

- `thinking=false` sets `AgentConfig::thinking` to `Some(false)`, and `openai::request_body` adds `"reasoning_effort": "none"`, which turns off thinking on Ollama. Without it, or with `true`, the body has no `reasoning_effort`, and the server uses its default.
- The `thinking=` of the action replaces the value of the profile. The judge client uses the `thinking` of its own profile.
- `gpt-6-luna` rejects tools on `/chat/completions` unless `reasoning_effort` is `none`, so its profile sets `thinking=false`.
- `effort=` is for `claude-agent` only (see "Claude agent").

With `--debug`, the loop writes the profile name, each request, reply and tool
call to stderr. Each header names the agent and its profile, as in
`=== agent:coder (local-qwen3) step 1 ...` (`AgentToolLoop::label`), and
`reasoning_effort` if the request sends it. The errors of the loop also name the
profile.

`run_loop` reads the real environment, and tests call `run_loop_with_env` with a
fake one. Tests must not call a real model: use a mock `ChatClient` and mock
tools, or a `ModelProfile` whose `base_url` is a local mock server.

### Output schemas

`output_schema=<name|path>` makes the output of an agent a JSON value that
matches a JSON schema (`src/schema.rs`, with the `jsonschema` crate). A value
with only ASCII letters, digits, `_` and `-` is a name (`schema::is_name`), and
any other value is a path.

- `parse_job` reads each ```` ```json:<name> ```` block before the `# <name>` heading with `schema::parse_block`. It makes sure that the block is a JSON object and a valid schema (`schema::check_schema`).
- `parse_action` uses `schema::resolve` to put the named block into `Actor::AgentTool::output_schema`. An unknown name is a parse error, but the parser does not read a path.
- `AgentConfig::output_schema` is the raw value. `run_loop_with_env` uses `schema::load`, which takes the block from `AgentToolLoop::schema_block` for a name, and reads the file for a path.
- `openai::request_body` adds `response_format` with the schema, without `strict`. `run_with` also adds `OutputSchema::instruction` to the system prompt, because some servers ignore `response_format`.
- `SchemaCheck` checks the final reply with `OutputSchema::check_reply`. If it does not match, the model gets the errors as a user message and tries again, and each try counts in `max_steps`.

Tests are in `tests/schema.rs`. Tests set a schema on a loop with
`AgentToolLoop::output_schema`.

## Long loops

An agent action with `loop=<name>` runs in rounds until the checks of the
```` ```loop:<name> ```` block pass. `ACTIONS.md` describes the keys.

- `src/loop_block.rs` has `LoopBlock`, `OnStall`, `HandoffMode` and `parse_block`. `take` removes `loop=` from the options of an action and returns the block.
- `src/long_loop.rs` has `LongLoop`, `RoundOutcome`, `RoundResult`, `RoundLimits`, `LoopLock`, `fingerprint` and `check_hash`.

### Parsing a loop

`parse_job` reads each block with `loop_block::parse_block`. `parse_action`
takes `loop=` before it reads the options of the agent, and `wrap_loop` makes an
`Actor::Looped` with the agent action, the block and the judge profile. That is
the profile of `judge_model:`, else the profile of an `agent:<type>` action.

`wrap_loop` stops the job for:

- a loop without a check in the block or in the action
- `max_cost_usd:` on an action that is not `agent:claude-agent`
- `success:` on an `agent:claude-agent` action without `judge_model:`
- `loop=` in a `foreach`

It warns about a tool call that waits at the terminal in a loop of more than one
hour.

### One round

`Actor::act_round` runs one round with `RoundLimits`, and returns a
`RoundResult`: a `RoundOutcome`, the tokens and the cost. For an action without
a loop, `Actor::act_reported` calls it with the default limits, and
`RoundResult::into_result` makes the normal result. The outcomes are:

- `Done`: the final reply, after the checks of the action.
- `Handoff`: no final reply, but a summary.
- `Failed`: no final reply and no summary.
- `Fatal`: the round failed before it read its configuration, so a next round fails the same way. It ends the loop.

`AgentToolLoop::round_limits` and `ClaudeAgentRun::round_limits` take the
limits. The run uses the lower of its own `max_time=`, `token_budget=` and
`max_cost_usd=` and the limits of the loop. `AgentToolLoop::round_result` and
`ClaudeAgentRun::run_round` make the `RoundResult`.

In a loop, a full context ends the round with a handoff, unless the options set
`on_context_full=`. The compaction after `max_compactions=` also ends it with a
handoff.

With `handoff: summary`, `AgentToolLoop::run_with` asks the model for a summary
of a run that stopped at a limit (`summarize_failed_run`), but not after the
time or the token budget is used. `run_steps` keeps the conversation and the
budget in a `RunState`, so that they stay after an error. A `claude-agent` round
uses its last `agent.message` as the summary, without an extra request.

### The loop

`actor::run_looped` makes a `LongLoop` with the judge client, and calls
`LongLoop::run` with a closure that runs `Actor::act_round`. The loop takes the
lock `.atama/loop.lock` (`LOCK_PATH`), and then runs each round:

1. Stop at a signal, at `max_time`, at `total_token_budget` or at `max_cost_usd`.
2. Report `round_started`, and run the round with `round_input`: the input of the action and the handoff under `HANDOFF_HEADER`.
3. Run `LongLoop::check`: `success_check` with a `CommandCheck` and the deadline of the loop, then `success` with a `SuccessJudge`.
   - The judge runs only on a `Done` round. Without a check in the block, a `Done` round passes.
4. If the checks failed, compare `check_hash` of the failure and the `fingerprint` of the working directory with the round before, and count the stalls.
5. Add the round to the handoff, write the handoff file (`ActionProgress::write_handoff`), report `round_ended`, and wait `pause`.

`handoff_text` keeps the handoff under `MAX_HANDOFF_CHARS`: the oldest rounds
get one line each, and then go away. The agent state has `round`, `max_rounds`,
`stalls`, `loop_tokens` and `loop_time_limit_s`, and the tree shows them.

### Tests of long loops

The builder methods of `LongLoop` (`judge_client`, `clock`, `sleep`,
`lock_path`, `fingerprint`, `progress`) replace its parts in tests.

- `tests/loop_block.rs` tests the blocks, and `tests/loop_parser.rs` the parser.
- `tests/long_loop.rs` tests the loop, with closures as rounds.
- `tests/agent_round.rs` and `tests/claude_agent.rs` test the rounds of the agents.
- `tests/cli.rs` runs a whole loop with a mock server.

A test that takes the lock file of the working directory must run alone in its
test binary, so `tests/agent_round.rs` runs them in one test.

## Claude agent

`agent:claude-agent` runs a Claude Managed Agent with the Managed Agents API
(`/v1/agents`, `/v1/environments`, `/v1/sessions`), not with
`/chat/completions`. `src/agent_loop_claude.rs` is its root module, and
`ClaudeAgentRun` runs one action. The modules are in `src/agent_loop_claude/`:

- `api.rs` has the `AgentsApi` trait, its HTTP client `HttpAgentsApi`, and `ApiError`. Each request sends `x-api-key`, `anthropic-version` (`API_VERSION`) and `anthropic-beta` (`BETA`).
- `sse.rs` has `SseReader`, which reads the server-sent events of the stream.
- `events.rs` has `SessionEvent` and `parse_event`. An unknown event type becomes `SessionEvent::Other`, and `Usage` reads the cumulative usage of a `session.usage` event.
- `options.rs` has `ClaudeAgentConfig`. `from_params` reads the options and applies the rules between them, `check` does it without the API key, and `parse_usd_cents` reads `max_cost_usd=`.
- `native_tools.rs` has `NativeTool`, `NativeToolset`, `PermissionPolicy` and `DomainFilter`. `NativeToolset::to_json` writes the `agent_toolset_20260401` entry: each tool off, except those of `native_tools=`.
- `custom_tools.rs` has `LocalTools`. Each tool of `local_tools=` comes from the shared registry, in a `Limited` and an `Approval`, with the API name `local_<name>`.
- `definition.rs` has `AgentDefinition` and `EnvironmentDefinition`, and writes their JSON with a fixed order of keys. `check_existing_agent` makes sure that the local tools answer each custom tool of an agent of `agent_id=`.
- `env_block.rs` reads the ```` ```claude-env:<name> ```` blocks, with `<key>: <value>` lines.
- `run.rs` has `ClaudeAgentRun`.
- `lock.rs` has `AgentLock`, which keeps the IDs of agents and environments in `.atama/claude-lock.json`. It creates an agent once, uses it while its body is the same, and updates it with the stored version when the body changes.

### One run of a Claude agent

1. Get the agent and the environment through the lock file, or use `agent_id=` and `environment_id=`.
2. Create the session, and open the stream before sending the first `user.message`. A second thread reads the stream (`open_stream_for`), and the main thread reads the events from a channel.
3. Run each `agent.custom_tool_use` with `LocalTools`. Answer each `agent.tool_use` that waits (`evaluated_permission: ask`) with the `Approver`.
4. At `end_turn`, the last `agent.message` is the output, after `final_check`: the output schema check, then the `success_check=` command.
   - The command is a `CommandCheck` on the local machine, with the deadline of the run.
   - A failed check (`Retry`) sends its error as the next `user.message`, up to `max_turns`.

The run fails at the deadline, at a signal, over the token budget, at
`budget_reached`, `retries_exhausted` or `session.status_terminated`. It sends
`user.interrupt` when it stops the session itself.

If the stream ends too early, `Session::reconnect` opens it again and reads
`list_events`. The run skips the events that it already handled.

### Approval and judge of a Claude agent

`autonomy=` and `on_ask=` use `Autonomy`, the `Approver` trait (`PromptApprover`
and `DenyApprover`) and the `Approval` wrapper of `src/tools/approval.rs`. With
`ask_if_risky`, a tool waits unless `Tool::read_only` is true, as it is for
`read_file`, `list_files` and `web_search`.

`on_ask=judge` reuses the guard of `toolGuard=judge`. `judge::JudgeApprover`
(`src/agent_loop_openai_compat/judge.rs`) is an `Approver` that calls
`judge::review` with `guardrails=` and the tool call.

- It needs `judge_model=<profile>` and `guardrails=`. `ClaudeAgentConfig::from_params` fails without them, with `autonomy=no_ask`, or with them but without `on_ask=judge`.
- `parse_action` puts the profile into `Actor::ClaudeAgent::judge_profile`, and `ClaudeAgentRun::make_judge_client` makes an `OpenAiClient` from it.
- The tokens of the judge (`JudgeApprover::tokens`) count in `token_budget=` with those of the session (`ClaudeAgentRun::check_tokens`).

### Parsing and warnings

`parse_job` reads the environment blocks with `env_block::parse_block`, and
calls `ClaudeAgentConfig::check` for each `agent:claude-agent` action.

`effort=<low|medium|high|xhigh|max>` of a model profile
(`ModelProfile::effort`, `profile::parse_effort`) goes to the agent definition.
The other agents ignore it, so `parse_action` adds a `ParseWarning` when their
`model=` or `judge_model=` profile has it.

`parse_job_with_warnings` returns the warnings, and `parse_job` drops them.
`main` prints each one in red with `print_warning`, and the job runs.

### Tests of the Claude agent

Tests must not call the real API. Use a local mock server, as
`tests/claude_api.rs` does, or a mock `AgentsApi`. The builder methods of
`ClaudeAgentRun` (`api`, `lock_path`, `approver`, `with_tools`, `judge_client`,
`clock`, `poll_interval`, `debug`) replace the parts of a run.

- `tests/claude_agent.rs` tests whole runs, with a mock `AgentsApi` and scripted streams.
- `tests/claude_parser.rs` tests the parser, and `tests/tools.rs` tests `approval.rs`.
- The modules have `tests/claude_api.rs`, `tests/claude_sse.rs`, `tests/claude_events.rs`, `tests/claude_options.rs`, `tests/claude_native_tools.rs`, `tests/claude_definition.rs` and `tests/claude_lock.rs`.

## Progress

`src/progress.rs` records each job run for `atama status`. `plans/long-loop.md`
has the plan, which is done, and its "Left out" section lists what it did not
finish.

In `src/main.rs`, `atama run <file>` runs a job, and `atama <file>` does the
same (`args_conflicts_with_subcommands` of clap). `atama status` prints the
state of a run.

### The run directory

A run that is not a dry run calls `Progress::start`, which makes
`<state dir>/<run id>/`. If it cannot, `main` prints a warning, and the job runs
with `Progress::disabled`.

- The state directory is `ATAMA_STATE_DIR`, else `.atama/runs` (`progress::state_dir`).
- The run ID is `<yyyymmdd-hhmmss>-<pid>`, with `-2`, `-3` and so on if the directory exists.
- `progress::prune` removes the oldest runs, so that `--keep-runs` runs stay (default `DEFAULT_KEEP_RUNS`, 20). It never removes a running run whose process exists.

### Reports

`Executor::progress` gives the handle to the executor, which reports each pass
and the start and end of each task and action. Before each report, it sets
`next` with `executor::next_tasks`: the tasks that did not run yet and whose
`begin_if` can still be true.

`Progress::action` makes an `ActionProgress`, the handle of one action:

- The executor passes it with `ActionRunner::run_reported` and `ActionRunner::run_parallel_reported`. Their defaults ignore it, so a test runner needs only `run`.
- `ActorRunner` passes it to `Actor::act_reported`, which gives it to `AgentToolLoop::progress`, `ClaudeAgentRun::progress` and each run of a `foreach`.
- For parallel actions, each thread of `ActorRunner` reports its own action. `Progress::action_ended` ignores an action that does not run, so the executor can safely report the end again.

An agent reports an `AgentState` with `ActionProgress::agent`: its step,
iteration or turn, tokens, estimated context, tool calls, last check failure,
time limit and session. `AgentState::set_last_check` joins the lines of an error
with ` / `, and cuts the text after `MAX_CHECK_CHARS`.

These agent reports only change the state and wake the writer thread
(`spawn_writer`), so the agent never waits for the disk. The thread writes at
most every `WRITE_INTERVAL` (500 ms). It holds a `Weak` reference, and stops
when the run is gone.

`ActionProgress::agent_event` writes an event and the state at once, for example
for `compacted` and `check_failed`. `Progress::flush` writes the state now.

Each report (`Progress::update`) changes the state, appends one line to
`events.jsonl`, and writes `state.json` through `state.json.tmp` and a rename.
All of it is under one lock, because the signal watcher thread calls
`Progress::stopped` while the executor can still report.

After the job ended, a report changes nothing. A failed write prints one
warning, and the job goes on.

### Summary of a run

`src/run_summary.rs` makes the summary of a run (`summarize`) from its state and
its events. `Progress::end` writes it to `summary.json` with `run_summary::write`.

- `AgentUsage` (`ActionState::usage`) has the model ID, the tokens, the cost and the calls of each tool. It goes on over the rounds of a loop and the items of a `foreach`, but `AgentState` starts again.
- `ActionState::change_agent` adds each increase of `AgentState::tokens` to the usage. An agent calls `ActionProgress::agent_run_started` first, which sets the tokens to 0.
- `tool_called`, `tool_failed` and `tool_denied` of `ActionProgress` count the calls.
- `Progress::record_attempt` writes an `attempt_record` event before a retry or a restart clears the actions of a task. So the summary has all attempts, and `state.json` stays small.
- `Totals` adds up the actions. `cpu_json` reads the CPU time with `getrusage`.

### Reading the state

`progress::read_state` reads the state for `atama status`:

- If the state says `running` but `progress::process_alive` finds no process with its `pid`, the status becomes `stale`.
- For a running job, it computes `elapsed_s` of the job and of each running task and action again, so a reader gets the current time without new writes.

`progress::exit_code` gives 0 for a running or succeeded job, and 1 for another
job. No run is 2. `progress::list_line` makes a line of `--list`.

`src/status_tree.rs` writes a state for `--tree` (`status_tree::render`). It
shows the actions and the agent lines of a task that runs, failed or used its
time.

- It colors by status with `printer::paint`, and shows the context in yellow at `CONTEXT_WARNING` (80%).
- `elapsed_of_limit` adds the time limit of the agent to the time of its action, and of its task with one action and one attempt. The limit of a `foreach` is for each item, so `agent_lines` shows it.
- `tool_lines` lists `AgentState::recent_tools`, which keeps the last `MAX_RECENT_TOOLS` (10) names, and numbers them from `tool_calls`.
- `status_tree::unicode_allowed` reads `LC_ALL`, `LC_CTYPE` and `LANG`. Without UTF-8, the tree uses ASCII.
- `--watch` prints again every `--interval` seconds until the status is not `running`, and clears the screen only on a terminal.

### Tests of the progress

- `tests/progress.rs` tests the module and the reports of the executor, with a fake clock (`Progress::start_with`).
- `tests/agent_progress.rs` tests the reports of the OpenAI compatible loop, and `tests/claude_agent.rs` those of `ClaudeAgentRun`.
- `tests/run_summary.rs` tests the summary of a run.
- `tests/status_tree.rs` tests the tree, and `tests/cli.rs` the subcommands.

Each test that runs `atama` sets `ATAMA_STATE_DIR` to a temporary directory, so
that no test writes to `.atama/runs` of the project.

## Job server

`plans/job-server-queue.md` has the plan, and
`plans/job-server-queue-diagrams.html` has its diagrams. Phases 1 to 6 are done,
and phases 7 to 9 are open. Phase 7 repairs a defect: after a stop in the middle
of a move, a failed or cancelled job can run again (plan 7.1).

The code is in `src/jobserver.rs` and `src/jobserver/`. `cancel.rs`, `lock.rs`,
`launch.rs`, `recover.rs` and `server.rs` are for Unix only (`#[cfg(unix)]`).

### Files of the root

`src/jobserver.rs` has `root_path`. The root is `--root`, else
`ATAMA_JOBSERVER_ROOT` (`ROOT_VAR`), else `~/.atama/jobserver`
(`DEFAULT_ROOT`).

`root.rs` has `Root`, `Folder`, `Kind`, `JobFiles` and `job_id`. The folder of
the job file is the state of the job.

- `Root::scan` groups the files of a folder by base name, and skips hidden and `.tmp` files.
- `Root::move_job` moves the files of a job in `Kind::MOVE_ORDER`, the job file last. It fails before it moves anything if a target exists.
- The names in an ended folder are `<yyyymmdd>-<id>[_<n>]` (`ended_base`, `Root::free_ended_base`).
- `write_new` never replaces a file. `write_atomic` writes a `.tmp` file and renames it.

`schedule.rs` has `Schedule` and `At`. `Schedule::parse` reads the
`<key>: <value>` lines `at`, `workdir`, `max_restarts`, `max_time`,
`on_failed_job` and `args`, and `Schedule::to_text` writes them. `args:` uses `split_quoted` of
`src/parser.rs`.

`status.rs` has `JobStatus`, the status file `<id>.status.json`. A missing field
reads as `None` or its default.

`config.rs` has `ServerConfig`, the settings of `jobserver.conf`.
`ServerConfig::set` applies a flag of `start`.

- The keys are `poll`, `max_jobs_running`, `ignore_failed_job`, `on_failed_job` (`OnFailedJob`: `ignore`, `retry` or `requeue`, default `ignore`), `clean_done_job` and `clean_cancelled_job`.
- A cleanup key is a duration or `never` (`None`), with `parse_age` and `format_age`. Its default is `DEFAULT_CLEAN_AGE`, 30 days.
- Its `parse_duration` also reads `d`. The `parse_duration` of `agent_options.rs` does not, so `max_time=` has no `d`.

### Locks, processes and signals

`lock.rs` has `ServerLock`, an exclusive `flock` on `jobserver.lock` with the
PID and the start time. `std::fs` opens the file with close-on-exec, so a job
does not keep the lock.

- `holder` gives the PID of the server only if a process holds the lock.
- `stop` calls a signal function (`terminate` in `main`) and waits for the lock.
- `ServerLock::acquire_for_cancel` takes the lock for `cancel`, with the third line `cancel` (`root::CANCEL_LINE`, `root::is_cancel`). `holder` and `view::server_state` see no server in such a lock file.

`launch.rs` has the `Launcher` and `JobProcess` traits, and `ProcessLauncher`.
It starts `<exe> run <job file> <args>` in `workdir`, with the log as stdout and
stderr, `ATAMA_STATE_DIR`, and `setsid` in `pre_exec`. `exit_code` gives 128
plus the signal for a process that a signal stopped.

`recover.rs` finds out what happened to a job in `running/`:

- The `Processes` trait has `alive` and `command`, and `SystemProcesses` runs `ps -o command= -p <pid>`.
- `newest_run` reads the newest `state.json` in `runs/<id>/`. It skips a run that started before the job, because it belongs to an earlier job with the same ID.
- `examine` gives a `Found`: `Adopt` if the process exists, its command line names `running/<id>.md`, and the run names no other PID. Else `Succeeded` or `Lost`.
- The `Signaler` trait (`terminate_group` and `kill_group`) and `SystemSignaler` send `SIGTERM` or `SIGKILL` to the process group `-<pid>`. It refuses PID 0 and 1, because `kill(-1)` reaches each process of the user, and the sample root has jobs with PID 1.

### The main loop

`server.rs` has `JobServer`. `start_up` makes the folders and calls
`check_running`. `run` calls `tick` every `poll` until the stop flag of
`install_stop_handler` is set, and each `tick` does this:

1. `reap` the jobs that ended. It finds all of them first and then ends them, so that a job that a retry starts again is not asked in the same tick.
2. `check_running`. It moves each file to the folder of its job file between `pending/` and `running/` (`follow`), and calls `recover` for each job file in `running/` that the server does not know.
3. `cancel_requested` (see "Cancel"), and then `stop_timed_out` (see "Time limit of a job").
4. `start_due`: start the due jobs of `pending/` while fewer than `max_jobs_running` run.
5. At the first tick and then every `CLEAN_INTERVAL` (one hour of the server clock), `clean`.

The comments in the code and the plan number the steps of the main loop in their
own way: `check_running` is step 2, `cancel_requested` is step 3 and `clean` is
step 6.

`recover` finishes the move of an ended job, adopts a job, moves a job that
succeeded to `done/`, or calls `restart`. `restart` honors `ignore_failed_job`
and `max_restarts`, and calls `launch`. A status file that does not read leaves
the job in `running/`.

Each error of a file goes to the log of the server (`report`), and the job goes
on. `log_once` keeps an error of a step that runs at each tick to one line.

### End of a job

A running job has a `Handle`: `Child`, which `try_wait` reaps, or `Adopted`,
which ends when `Processes::alive` is false.

- `end` ends a `Child`. It writes `exit_code`, `ended_at` and the run IDs, and exit code 0 goes to `finish` with `done/`.
- `end_adopted` ends an `Adopted` job, which has no exit code, because the server is not its parent. The status of `recover::newest_run` decides, and `succeeded` goes to `finish` with `done/`.

`finish` writes the status file and the `exit` line of the log, deletes the
`.pid` file, and then moves the job to its ended folder with a dated name.
`run_ids` reads the run directories of the PID of the job in `runs/<id>/`. If
the job file left `running/`, `finish` calls `finish_elsewhere`, which moves
nothing.

`ended_job_states` gives the ended state of a job as its folder. It is cancelled
if `is_cancelled` (a `.cancel` file in `running/`, or `cancelled_at` in the
status), else done or failed. `end`, `end_adopted`, a failed start in `launch`,
and steps 1, 6 and 7 of `recover` use it, so a cancelled job never reaches
`fail` or `restart`.

### A job that fails

Each failure goes to `fail`, which applies `on_failed_job` (plan 6.5).
`Schedule::on_failed_job` is `None` without the key, and otherwise overrides
`ServerConfig::on_failed_job`, also with `ignore`. `fail` reads the schedule file
at the failure, and uses the value of the server if the file does not read.

The job goes to `failed/` with `ignore`, with `attempt` 2, or if its job file
left `running/`. Else `attempt` becomes 2 and `starts` 0:

- `retry` appends the log line, deletes the `.pid` file, and calls `launch` again. It writes no status file before the launch, because a status file with `ended_at` in `running/` is an ended job for recovery.
- `requeue` sets `requeued_at` to `ended_at`, writes the status file, and calls `move_requeued`, which moves the job to `pending/`. If the move fails, the job goes to `failed/` with its first status.
  - Step 1 of `recover` calls `move_requeued` for a status whose `ended_at` is `requeued_at`, a requeue that stopped before the move.
  - `start` gives no trigger time to `launch` for a requeued job, so `trigger_at` keeps the time of the schedule file.

Diagram 7 of `plans/job-server-queue-diagrams.html` and
`docs/images/jobserver-job-end.svg` draw this path.

### Time limit of a job

`max_time:` of the schedule file becomes `Schedule::max_time`, and a
`RunningJob` keeps it from its start or its adoption. `JobStatus::used_time`
compares it with the time since `first_started_at`, without `requeue_wait_s`.

- `launch` sets `first_started_at` only once, so a restart and a second attempt keep it.
- `start` sets `requeue_wait_s` for a requeued job (`JobStatus::is_requeued`). For each other pending job, it starts the time again.
- `stop_timed_out` sets `timed_out`, writes the status file, and sends `SIGTERM`. After `KILL_WAIT` (30 seconds), it sends `SIGKILL`.
- `fail` and `restart` send a job that used its time to `failed/`. `finish` keeps `timed_out` only for `failed/`, so a success and a cancel win.

The time of the `SIGTERM` is only in memory. A new server that adopts the job
sends `SIGTERM` again, and waits again for `KILL_WAIT`.

### Cancel

`cancel.rs` has `cancel` for `atama jobserver cancel <id> [--no-wait]`. It makes
`<id>.cancel` next to the job file. The server acts on it in `cancel_requested`:

- A pending job goes to `cancelled/` with `cancel::move_cancelled`, and `queue` skips a pending job with a `.cancel` file.
- A running job gets `SIGTERM` once (`RunningJob::signaled`), and its status file gets `cancelled_at` and `was: running` then.
- When the job ends, `finish` sets the same fields, and adds `, cancelled` to the end of the log line. `move_ended` deletes the `.cancel` file after the move.

`move_cancelled` writes the status file with `cancelled_at` and `was`, appends
the log line, deletes the `.pid` file, moves the job to `cancelled/` and deletes
the `.cancel` file.

If a server runs, `cancel` waits until the job left `pending/` and `running/`,
and names the newest ended job of the ID. If no server runs, it takes the lock
with `acquire_for_cancel` and does the cancel itself (`cancel_alone`). A pending
job moves at once, and for a running job, `recover::examine` finds the process,
`SIGTERM` goes to its group, and `cancel` waits until it ends.

`CANCEL_WAIT` is 30 seconds. `CancelError::exit_code` gives 2 for an unknown ID,
else 1. `Canceller` holds the clock, the sleep, the process table, the signaler
and the wait, so that tests replace them.

### Stop of the server

At a signal, `shut_down` makes a `.cancel` file for each running job, sends
`SIGTERM` (`signal_cancelled`), and reaps until all jobs ended. It waits at most
`SHUTDOWN_WAIT` (30 seconds), or until a second signal sets the second flag. The
pending jobs do not change.

After a `SIGKILL` of the server, the jobs run on, and the next server adopts
them.

### Submit, views and cleanup

`submit.rs` has `submit`. It parses the job, makes the ID with `Root::free_id`,
writes the job file with `write_new`, and writes the schedule file last.

`view.rs` has `collect`, `render` and `Listing::to_json` for `list`:

- `server_state` reads the PID of `jobserver.lock`, and `Listing::settings` makes the second line, the settings.
- A pending job with a problem (`Entry::problem`) comes after the jobs that can start.
- A file without a job file is an orphan, unless its job file is in the other of `pending/` and `running/`.
- `table`, `short_time` and `or_dash` also write the text of `ps`.

`ps.rs` has `collect`, `render`, `render_tree` and `to_json` for `ps`:

- `current_run` reads the newest run in `runs/<id>/` with `progress::read_state`, and skips a run that started before `started_at` of the status file.
- `current` gives the running task and its running action. An agent action shows its profile and the first of its round, step, iteration and turn.

`summary.rs` has `collect` and `render` for `summary`. It adds up the runs of
`run_ids`, and for a running job also the runs of its PID (`current_runs`).

`logs.rs` has `find`, `print`, `list`, `tail` and `follow` for `logs`. `find`
looks in `running/`, then `pending/`, then the ended folders, the newest first.

`follow` waits for a pending job, reads the new bytes of the log every
`FOLLOW_INTERVAL`, and ends when the job is in an ended folder:

- It reads the job file before the last read of the log, because the server moves the log first.
- `folder_of` finds the new folder by the device and the inode of the open log.
- If the log is in `pending/` (a requeue), it keeps the open file and waits for the next start, which moves the same file back.
- If the log stays in `running/` without its job file (moved by hand), the folder of the job file decides.
- `Follower` holds the sleep, the server check and the warning, so that tests replace them.

`clean.rs` has `clean`, which returns the lines of the log:

- It deletes each job of `done/` and `cancelled/` that ended before its age, the job file first, and the runs of its `run_ids`.
- It deletes each run that no status file names and that did not change for `clean_done_job`. It keeps the runs of a job in `pending/` or `running/`, because a running job names its run only at its end.
- A run ID with a `/` or `..` deletes nothing.

### Subcommands

`main` has `Command::Jobserver` with `JobserverCommand::Start`, `Stop`,
`Submit`, `List`, `Ps`, `Logs`, `Summary` and `Cancel`. `start` makes the root absolute
first, because a job runs in its `workdir` and must find its job file and its
state directory.

`ps <id>`, `logs <id>` and `summary <id>` exit with 2 if no job has the ID. `ps <id>` gives 1
for a job that does not run. `logs --follow` gives 0 for a job that ends in
`done/`, else 1.

### Tests of the job server

Each test file has its own temporary root. `tests/jobserver_support/mod.rs` has
the fake launcher, the fake process table (`FakeProcesses`, empty at first), the
fake signaler (`FakeSignaler`), the fake clock and `Setup`. `Setup` gives each
server the fake signaler, so that no test sends `SIGTERM` to a fake PID.

The builder methods `clock`, `echo`, `JobServer::signaler` and
`JobServer::sleep` (the sleep of `shut_down`) replace parts of the server.

- `tests/jobserver.rs` runs the loop with the fakes, and `ProcessLauncher` with the `atama` binary of the build.
- `tests/jobserver_recover.rs` tests the recovery, `tests/jobserver_failed.rs` tests `on_failed_job`, and `tests/jobserver_cancel.rs` tests the cancel.
- `tests/jobserver_timeout.rs` tests the time limit of a job.
- `tests/jobserver_logs.rs` runs `follow` with a fake sleep that moves the job.
- `tests/jobserver_clean.rs` makes directories read-only to test the errors, and skips that test as the root user.
- The other modules have `tests/jobserver_root.rs`, `tests/jobserver_schedule.rs`, `tests/jobserver_status.rs`, `tests/jobserver_submit.rs`, `tests/jobserver_view.rs`, `tests/jobserver_config.rs`, `tests/jobserver_lock.rs`, `tests/jobserver_ps.rs` and `tests/jobserver_summary.rs`.

`tests/cli.rs` tests the subcommands with a real server:

- It kills one server with `SIGKILL` to make sure that a job does not keep the lock, and that the next server adopts the job.
- One test runs `ps`, `ps --watch` and `logs --follow` on a real job that waits for a file.
- The tests give `--root` or `ATAMA_JOBSERVER_ROOT` to the child process, so no test writes to `~/.atama/jobserver`.

## Signals

`actor::run_process` runs every command in its own process group. The group is
on the list of `src/signals.rs` (`signals::register`) while the command runs.
`main` calls `signals::install`, which handles `SIGINT`, `SIGTERM` and `SIGHUP`:

1. The signal handler sets the stopping flag and writes the signal number to a pipe.
2. A watcher thread reads the pipe and calls `signals::terminate_groups`, which sends the same signal to each running group.
3. After `GRACE` (2 seconds), it kills the groups that still run with `SIGKILL`.
4. It waits until each `signals::Hold` ends, for at most `CLEANUP_GRACE` (5 seconds), with `signals::wait_for_holds`.
5. It calls the function of `signals::on_stop`, if `main` set one. `main` uses it to write the `stopped` state of the run.
6. Atama stops with the same signal, so the exit status names it.

A second signal stops Atama at once, in the signal handler. The background
commands of a bash script ignore `SIGINT`, so Ctrl-C kills them after `GRACE`.

An action that must finish its own stop takes a hold with `signals::hold`, and
returns soon after `signals::stopping` is true:

- `ClaudeAgentRun` holds its session, so that it sends `user.interrupt` and the session does not run on without the job.
- `LongLoop::run` holds the loop, so that it removes `.atama/loop.lock`. It stops after a round at a signal, before its checks start a command.

`AgentToolLoop::run_with` stops before each request and each tool call at a
signal, with the error "`<label>` stopped by a signal".

`signals::wait_if_stopping` makes a thread wait for the watcher thread after a
signal, so that no new command or task starts. These places call it:

- a thread that is about to start a command, and `main` at the end of the job
- the executor, before it reports the start of a task or an action, so the state does not name one that did not start
- the executor, before `Progress::finish`, so the state of a stopped job is `stopped`, also when its action returns before the watcher thread ends

A command that started just before the signal also gets it, because each pass of
`terminate_groups` reads the list again.

Tests are in `tests/signals.rs` and `tests/cli.rs`. The CLI tests stop a
`claude-agent` action with a mock of the Managed Agents API
(`mock_agents_api`), a long loop, an agent between two requests, and a job that
gets two signals. In a coverage build (`cfg(coverage)`), the watcher thread, and
the handler at a second signal, write the coverage data before Atama stops.

## Tavily client

`src/tavily.rs` is a small client for the Tavily search API. It sends
`POST <base_url>/search` with `ureq`, without an SDK. The API key comes only
from the `TAVILY_API_KEY` environment variable, and goes out as a bearer token.

- `SearchConfig::from_params` reads the options and the query of an action.
- `SearchConfig::request_body` makes the JSON body, with only the options that are set.
- `SearchConfig::search` sends the request and returns the response body unchanged. It fails after `SEARCH_TIME_LIMIT` (30 seconds).
- `SearchConfig::search_within` does the same with another time limit. The `web_search` tool uses it to stop at the deadline of the run.

Three callers use it:

- The `tavily_search` action (`Actor::TavilySearch`) takes the options of `SearchConfig` and a free-text query.
- The `websearch` action (`Actor::WebSearch`, `src/websearch.rs`) is `websearch topic=<text> [max_results=<n>] [fetch_content=<true|false>] [base_url=<url>]`. It ignores its input and asks no model.
- The `web_search` tool (`src/tools/web_search.rs`) is in "Tools of each agent type".

For `websearch`, the parser reads the options into `WebSearchOptions` with
`split_quoted`, `parse_options` and `WebSearchOptions::from_values`, so a wrong
option stops the job before it starts. `WebSearchOptions::search` builds a
`SearchConfig`, and `fetch_content=true` sets `include_raw_content` to
`markdown`. The parser rejects the old name `agent:websearch` with a message
that names the `websearch` action.

Tests must not call the real Tavily API. Set `base_url=` to a local mock server,
as `tests/websearch.rs` and `tests/tavily.rs` do, and call
`WebSearchOptions::search` with a fake environment.

Do not call `std::env::set_var` in tests, because other tests read the
environment in parallel. To test with `TAVILY_API_KEY`, give the key to a child
`atama` process, as `tests/cli.rs` does.

## Test coverage

`cargo-llvm-cov` measures which lines, functions and regions of `src/` the tests
in `tests/` run. To install it, run these commands once:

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
