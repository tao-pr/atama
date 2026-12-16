# Atama 🧑🏻‍🦲

**Atama runs a workflow that you write in one markdown file, easy to read for human, easy to steer agents and scripts.** Each `##`
heading is a task, and each bullet is a step: a shell command, an API
call, a file action, or an AI agent. Atama runs it the same way each time. Easy to switch models without changing workflow.

- Write the workflow as markdown, and keep it in git with your code.
- Mix shell steps, API calls and agents in one job.
- Use one agent or many, on local models or with model providers, in one file.
- Set hard limits for agents: steps, tokens, time, cost and protected paths.
- Watch a running job as a live tree, and queue jobs on a job server.

## Quick start

You need Rust with Cargo, from <https://rustup.rs>.

```sh
# Build Atama, output in target/release/atama
cargo build --release

# Run a sample job that needs no model
./target/release/atama jobs/sample_long_running.md

# In a second terminal, in the same directory, watch its progress
./target/release/atama status --tree --watch
```

## A job is one markdown file

The `#` heading names the job. Each `##` heading is a task, and its name is
its ID. The bullets of a task set its steps and its rules:

```markdown
# Name of the job

What the job does.

## First task

- begin_if: <when the task starts>
- skip_if: exist(<file>)
- actions:
  - <action>
  - <action>
- if_fail: <hook>
- if_succeed: <hook>

## Second task

...
```

The tasks run one after the other. Each action gets the output of the
action before it as its input, and the output of a task goes to the next
task. Only `- actions:` is necessary. The other bullets are optional.

An agent needs a model profile: a name for one model on one server. You
define the profiles in a `config` block at the top of the file. The job
file holds only the name of the environment variable with the API key,
never the key:

````markdown
```config
local: model=qwen3:8b, base_url=http://localhost:11434/v1
gpt: model=gpt-6-luna, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY
```

# Name of the job
````

## Three examples, from simple to advanced

### 1. A script job, without an agent

This job fetches the orders of the day and makes a report. If the fetch
fails three times, an alert goes out:

```markdown
# Daily order sync

## Fetch

- actions:
  - api_call GET https://api.example.com/v1/orders?since=today
  - write_file ./data/orders.json
- if_fail: retry=3

## Report

- skip_if: exists-nonempty(./data/report.csv)
- actions:
  - bash ./scripts/make_report.sh ./data/orders.json
  - write_file ./data/report.csv

## Alert

- begin_if: task(Fetch) fail
- actions:
  - api_call POST https://hooks.example.com/alert payload=order-sync-failed
```

`skip_if` makes a second run of the job skip the report if it exists.
`begin_if` starts the alert only when the fetch fails.

### 2. Scripts and an agent

This job reads the commits of the day with `git`, lets a local model write
release notes for users, and posts them:

````markdown
```config
local: model=qwen3:8b, base_url=http://localhost:11434/v1
```

# Daily changelog

## Collect

- actions:
  - bash git log --since=yesterday --oneline

## Write

- actions:
  - agent:summarizer
    - model=local
    - task=Write release notes for these commits, for users, not for developers.
    - max_output=5 sentences
  - write_file ./output/changelog.md

## Post

- actions:
  - api_call POST https://hooks.example.com/changelog
- if_fail: retry=2
````

The options of an agent are a list under the agent, one `- key=value` on
each line.

### 3. A large model plans, small local models build

Claude reads a feature request and splits it into steps, as JSON. Then a
small model on your machine does each step, one after the other. The same
small model reviews the result:

````markdown
```config
claude: model=claude-opus-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY, effort=high
local: model=qwen2.5-coder:7b, base_url=http://localhost:11434/v1, token_budget=60_000
```

```json:plan
{
  "type": "object",
  "properties": {
    "steps": {"type": "array", "items": {"type": "string"}}
  },
  "required": ["steps"]
}
```

# Add a feature

## Plan

- actions:
  - read_file ./request.md
  - agent:claude-agent
    - model=claude
    - task=Split this feature request into 3 to 6 small coding steps. Each step must be one sentence.
    - output_schema=plan
  - write_file ./output/plan.json

## Build

- actions:
  - read_file ./output/plan.json
  - bash jq -r .steps[]
  - foreach agent:coder
    - model=local
    - max_steps=15
    - task=Do this step in the code of this directory. Run cargo test after the change.

## Review

- actions:
  - bash git diff
  - agent:summarizer
    - model=local
    - task=Review this diff. List the risks in short points.
  - write_file ./output/review.md
````

`output_schema=plan` makes the plan valid JSON. `jq` writes one step on
each line, and `foreach` runs the local `coder` agent once for each line.
The large model reads the request one time, and the local model does the
long work, so the job uses few paid tokens. `token_budget=` stops a local
run that goes on too long.

To plan with Gemini or another model with an OpenAI compatible API, give
it a profile and use `agent:summarizer` in place of `agent:claude-agent`.

## Sample jobs

The `jobs/` directory has sample jobs that you can run. The first ones
need no model. Each file explains its tasks and what it needs at the top.

| Sample | What it does | What it shows | Needs |
| --- | --- | --- | --- |
| [sample_long_running.md](jobs/sample_long_running.md) | Runs slow steps, a loop, checks in parallel and a flaky upload | Live progress, loops, parallel steps, retries, failure branches | Nothing |
| [sample_api_calls.md](jobs/sample_api_calls.md) | Gets items, puts them back, downloads a file | API calls with a token, downloads, failure branches | A [mock server](#mock-server) |
| [sample_agents.md](jobs/sample_agents.md) | Searches the web and summarizes each result | Web search, one agent for each item, length limits | Ollama, Tavily, `jq` |
| [sample_agent_with_structured_output.md](jobs/sample_agent_with_structured_output.md) | Finds the temperature of 5 cities, as JSON | JSON output with a schema | Ollama, Tavily, `jq` |
| [sample_coder.md](jobs/sample_coder.md) | Two local models write the same program, then explain it | Coding agents side by side, token limits, a sandbox | Ollama, `python3`, macOS |
| [sample_approval.md](jobs/sample_approval.md) | Trims search results, then Claude adds a takeaway | You approve each change at the terminal | Claude, Tavily |
| [sample_claude_agent.md](jobs/sample_claude_agent.md) | Two Claude agents turn football results into a report | Claude Managed Agents, protected files | Claude, Tavily |
| [sample_autonomous.md](jobs/sample_autonomous.md) | An agent writes a checker, another works until the checker passes | Autonomous agents, success checks, guardrails | Claude, Tavily, `python3`, macOS |
| [sample_autonomous_loop_render_html_graphics.md](jobs/sample_autonomous_loop_render_html_graphics.md) | Draws 3D spheres in HTML, in a short loop and in a long loop | Long loops with handoffs, context limits | Ollama, `KUTI_API_KEY`, `python3`, macOS |
| [sample_judge_loop.md](jobs/sample_judge_loop.md) | A small model writes a guide, a large model judges it | A judge model, rounds until it accepts | Claude, OpenAI |
| [auto_model_research.md](jobs/auto_model_research.md) | Lists the models of 9 providers and their GGUF builds | Local and cloud models together, safe reruns | Ollama, OpenAI, Tavily, `jq` |

"Claude", "OpenAI" and "Tavily" mean an API key in `CLAUDE_API_KEY`,
`OPENAI_API_KEY` or `TAVILY_API_KEY`.

## Run a job

```sh
atama jobs/sample_api_calls.md               # Run a job
atama run jobs/sample_api_calls.md           # The same
atama --dry-run jobs/sample_api_calls.md     # Print each step, but run nothing
atama --debug jobs/sample_agents.md          # Also print what each agent sends and gets, to stderr
atama --help                                 # Show usage
```

With Cargo, put `cargo run --` in place of `atama`. A job file named
`run`, `status`, `jobserver` or `help` needs a path, as in `./run`.

Atama runs the actions in the directory where you start it. The log shows
each action with `$` and each output line with `|`:

```text
2026-10-24 09:15:02 [Prepare] start
2026-10-24 09:15:02 [Prepare] $ bash mkdir -p ./output/agents
2026-10-24 09:15:02 [Prepare] succeeded
```

`--dry-run` parses the job, reports errors with their line numbers, and
logs each action without running it. Every action succeeds, so `if_fail`
hooks and failure triggers do not run. It needs no server and changes no
files.

## Write a job

### Actions

An action is one bullet in the `- actions:` list of a task. The first word
is the action type, and the other words are its parameters, for example
`bash npm ci`, `api_call GET https://example.com` or
`websearch topic="latest Rust release"`.

| Action | What it does |
| --- | --- |
| `bash` | Runs a command. `bash-sandbox` runs it without network, on macOS. |
| `api_call`, `download` | Sends an HTTP request, or saves a file from a URL. |
| `read_file`, `write_file`, `list_files` | Reads, writes or lists files. |
| `websearch`, `tavily_search` | Searches the web with Tavily. |
| `foreach <action>` | Runs the action once for each line of its input. |
| `agent:<type>` | Runs an AI agent (see [Agents](#agents)). |
| `mock`, `mock fail` | Passes the input on, or fails, for tests. |

A `bash` action passes its words to the command, so a pipe (`|`) or a `;`
does not work. Put a longer command in a script file.
[ACTIONS.md](ACTIONS.md) describes all actions and their parameters.

### Parallel actions

Use `- actions-parallel:` in place of `- actions:` to run the actions of a
task at the same time. Each action gets the input of the task. The next
task gets an empty input.

```markdown
## Notify

- actions-parallel:
  - write_file ./output/report.txt
  - api_call POST https://example.com/hook
```

`- actions-parallel:max=2` runs at most 2 actions at the same time. Without
`max=`, all actions start together. After all actions finish, the log shows
them in the order of the task. If an action fails, the task fails with the
errors of all failed actions, and a retry runs all actions again.

### Triggers, hooks and skips

Tasks run in sequence by default. A `begin_if` condition makes a task wait
for another task, or run in parallel with it. Atama makes a graph of the
tasks from these conditions:

- prev task succeed (default)
- prev task fail
- prev task succeed or fail
- task(id) succeed
- task(id) fail
- task(id) succeed or fail
- task(id) begin

The `if_fail` and `if_succeed` hooks run when a task finishes:

- `retry=N`: retry the failing task, up to N times.
- `die`: stop and skip all remaining tasks.
- `restart`: restart the job from the first task.
- `call_api(...)`: make an API call.
- `write_file(...)`: write the output to a file.
- `write_error_file(...)`: write stderr to a file.

If the file of `skip_if: exist(<file>)` exists, the task does not run. It
succeeds with the content of the file as its output. `exists-nonempty(<file>)`
also needs a file that is not empty. Use it to make a job safe to run
again.

## Agents

An `agent:<type>` action sends its task to a model. There are four agent
types:

| Type | What it does | Where the loop runs |
| --- | --- | --- |
| `summarizer` | Summarizes or rewrites its input. It has no tools. | Atama, with an OpenAI compatible API |
| `coder` | Runs bash commands to do one task. | Atama, with an OpenAI compatible API |
| `autonomous` | Works in iterations until its success checks pass. | Atama, with an OpenAI compatible API |
| `claude-agent` | Runs a Claude Managed Agent. | Anthropic, with local tools on your machine |

An OpenAI compatible API is any server with a `/chat/completions`
endpoint, for example OpenAI, Ollama, LM Studio or vLLM.

The options of an agent are a list under the action, one `- key=value`
bullet for each option:

```markdown
- actions:
  - agent:coder
    - model=local-qwen
    - max_steps=15
    - task=Fix the failing test.
```

[ACTIONS.md](ACTIONS.md#agenttype) describes the options of each agent, and
[TOOLS.md](TOOLS.md) lists their tools.

With `agent:coder` or `agent:autonomous`, the model can run any command
with your permissions. Use them only in a directory and with a model that
you trust. To approve each command before it runs, add
`autonomy=ask_if_risky` (see
[Approval of the tool calls](ACTIONS.md#approval-of-the-tool-calls)).

### Model profiles

Define each profile on one line of the `config` block, and select it with
`- model=<name>`:

```config
local-qwen: model=qwen3:8b, base_url=http://localhost:11434/v1, context_window=32_768
gpt: model=gpt-6-luna, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY, thinking=false
claude: model=claude-opus-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY, effort=high
```

`model=` and `base_url=` are required. `api_key=` names the environment
variable with the key. The other settings are `token_budget=`,
`thinking=`, `effort=` and `context_window=`. A `claude` profile works only
with `agent:claude-agent`. [MODEL_PROFILE.md](MODEL_PROFILE.md) describes
each setting, with profiles for Ollama, LM Studio, vLLM, OpenAI and
Claude.

### Autonomous agents and limits

An `autonomous` agent works until its success checks pass: a bash command
(`success_check=`), criteria for a judge model (`success=`), or both.
Limits on iterations, steps, tokens and time stop the run. A judge can
block a tool call that breaks the `guardrails=`. `protect=` names paths
that the agent cannot write, and the
[macOS sandbox](ACTIONS.md#protected-paths) enforces it. A
```` ```budget:<name> ```` block shares limits and tools between actions
(see [Budget blocks](ACTIONS.md#budget-blocks)).

### Context limit

An agent can act before its context is full. Set `context_window=` on the
model profile, or `max_context=` on the action. Over the limit, the agent
compacts its conversation into a summary, by default.
`on_context_full=handoff` ends the run with a summary of the work, and
`on_context_full=stop` fails it. See
[Context limit](ACTIONS.md#context-limit). Set `context_window=` for a
local model, because Ollama cuts a prompt that is too long without an
error.

### Long loops

`loop=<name>` runs an agent action again and again, in rounds, until the
checks of a ```` ```loop:<name> ```` block pass. Each round starts with a
new context and a short handoff from the earlier rounds, so a loop can run
for hours. The block must set `max_time:`, and it can set `max_rounds:`,
`success_check:`, `success:` for a judge, and a token budget for all
rounds. A loop also stops after rounds in a row without progress. See
[Long loops](ACTIONS.md#long-loops).

### Output schemas

`output_schema=` makes the output of an agent JSON that matches a JSON
schema. The next action can read it, for example with `bash jq .title`.
The value is the path of a schema file, as in
`output_schema=./schemas/article.json`, or the name of a schema block in
the job file, as in `output_schema=plan` in [example 3](#3-a-large-model-plans-small-local-models-build).

A schema block comes before the `# <name>` heading, and its fence is
`json:<name>`. The job does not start if a block is invalid, a name is
used twice, or an action names an unknown schema. Atama reads a schema
file when the action starts, so an earlier task can write it. A `$ref` to
a URL is not allowed.

Atama sends the schema in `response_format` and in the system prompt, and
makes sure that each reply matches it. If a reply does not match, the model
gets the errors and tries again, up to `max_steps` replies.

### Debug output

Add `--debug` to write the configuration, each request, reply and tool call
of an agent to stderr, as pretty JSON, without the API key. Each block
starts with a line such as
`=== agent:coder (local-qwen) step 1: tool call 1 of 2: bash (id call-1) ===`.
To save it in a file, add `2> debug.log`. For `agent:claude-agent`, only
`--debug` shows the link of the session in the Claude Console, on a line
that starts with `console`.

## Watch a running job

Each run of a job writes its state to `.atama/runs/<run-id>/` in the
working directory. The run ID is the start time and the process ID, as in
`20261130-214345-71088`. A dry run writes nothing. To see the progress,
run `atama status` in the same directory:

```sh
atama status                   # The state of the newest run, as JSON
atama status --tree            # The same state as a tree, in color on a terminal
atama status --tree --watch    # Print the tree again every 2 seconds, until the run ends
atama status --run <id>        # The state of one run
atama status --list            # One line for each run, oldest first
```

`--interval <seconds>` changes the time between two prints of `--watch`.
The tree shows the actions of a running or failed task, and the progress
of each running agent:

```text
Agent demo  running  5s  (run 20261130-221559-22688)
├── ✓ Prepare  0s
├── ▶ Inspect  5s
│   └── ▶ agent:coder (mock)  5s
│         step 3/8  tools 2 (last: bash)
│         tokens 3.6k/50k  context 190/4.0k (5%)
└── ○ Report  next
```

Green is succeeded (`✓`), yellow is running (`▶`) or a context at its
limit, red is failed (`✗`), and gray is pending (`○`), skipped (`-`) or
not run (`·`). `NO_COLOR` turns the colors off. If `LC_ALL`, `LC_CTYPE` or
`LANG` does not name UTF-8, the tree uses ASCII characters only.

A job has the status `running`, `succeeded`, `failed`, `died` (a `die`
hook), `stopped` (a signal) or `stale`. `stale` means that the state says
`running`, but its process does not exist, for example after `kill -9`.
`atama status` exits with 0 for a running or succeeded job, 1 for another
job, and 2 if it finds no run.

At `SIGINT` (Ctrl-C), `SIGTERM` or `SIGHUP`, Atama stops the job and its
actions. It sends the signal on to each running command, and kills a
command that still runs after 2 seconds. An agent stops before its next
request or tool call. A Claude agent tells its session to stop, so the
session does not run on and cost tokens. A long loop removes its lock
file. Atama waits up to 5 seconds for these steps, then stops with the
same signal. No new task starts. To stop at once, send the signal again.

<details>
<summary>The JSON of the state, and the events</summary>

The JSON has the job, its tasks, and the actions of each task. Each item
has a `status`, a start time, an end time and `elapsed_s`. `next` lists the
pending tasks whose `begin_if` can still be true. A shortened example:

```json
{
  "run_id": "20261130-214345-71088",
  "job": "Long running sample",
  "status": "running",
  "elapsed_s": 30,
  "tasks": [
    { "id": "Prepare", "status": "succeeded", "attempts": 1, "elapsed_s": 0, "actions": ["..."] },
    {
      "id": "Process items",
      "status": "running",
      "attempts": 1,
      "elapsed_s": 5,
      "actions": [
        { "index": 0, "action": "bash printf %s\\n alpha beta gamma delta", "status": "succeeded", "elapsed_s": 0 },
        { "index": 1, "action": "foreach bash ./jobs/scripts/slow_step.sh 8 -", "status": "running", "elapsed_s": 5 }
      ]
    },
    { "id": "Checks", "status": "pending", "attempts": 0, "elapsed_s": null, "actions": ["..."] }
  ],
  "next": ["Checks", "Upload", "Clean up after a failure", "Report"]
}
```

A task or an action has the status `pending`, `running`, `succeeded`,
`failed`, `skipped` or `not_run`. A failed action has its `error`. An
agent action also has an `agent` object. Each field that the agent type
does not use is `null`:

- `agent` and `profile`: the agent type and the name of the model profile.
- `step` and `max_steps`, `iteration` and `max_iterations` (`autonomous`),
  `turn` and `max_turns` (`claude-agent`).
- `tokens` and `token_budget`: the tokens that the run used, and its limit.
- `context_tokens`, `context_limit` and `context_window`: the estimated
  tokens of the conversation, the limit where the agent acts on it, and
  `context_window=` of the profile. `compactions` counts the summaries of
  the context.
- `tool_calls` and `last_tool`.
- `last_check`: the last failure of a success check or of the output
  schema, on one line.
- `time_limit_s`: `max_time=` in seconds. `session`: the session of a
  `claude-agent` action.
- `round`, `max_rounds`, `stalls`, `loop_tokens` and `loop_time_limit_s`:
  the progress of a [long loop](#long-loops).

Atama writes the agent fields at most every 0.5 seconds. A compaction or a
failed check writes at once.

Each run also writes `events.jsonl`, with one JSON line and a timestamp
for each change. The agent events are `compacted`, `check_failed`,
`context_full` and `handoff`, and in a long loop `round_started`,
`round_ended` and `loop_passed`. A long loop also writes the handoff of
each round to `handoff-<task>-<action>-<round>.md`.

</details>

Atama keeps the 20 newest runs. To keep another number, add
`--keep-runs <n>` to the job command. To use another state directory, set
`ATAMA_STATE_DIR`, for both the job and `atama status`.

## Job server

The job server runs your jobs at the times that you set, one after the
other or a few at the same time. You put a job into a queue with
`atama jobserver submit`, and the server starts it when it is due. If the
server stops or the machine restarts, the next server finds each job that
was running and continues.

### Architecture

![The CLI commands, the root directory and the server. The CLI and the server share only the files of the root.](docs/images/jobserver-architecture.svg)

The queue is a root directory. Its default is `~/.atama/jobserver`. To use
another root, give `--root <dir>` or set `ATAMA_JOBSERVER_ROOT`. The
server and the CLI commands never talk to each other: they only read and
write the files of the root.

- The folder of a job file is the state of the job: `pending/`,
  `running/`, `done/`, `failed/` or `cancelled/`.
- `atama jobserver start` runs the server. It holds a lock on
  `jobserver.lock`, so only one server runs for a root.
- Each job runs as a normal `atama run` process, in its own session. Its
  output goes to `<id>.log` next to the job file.
- The state of each job run goes to `runs/<id>/`, so `ps` can show it.
- `list`, `ps` and `logs` only read files, so they work also when no
  server runs.

### Life cycle of a job

![A job goes from pending to running, and then to done or failed. A lost job starts again.](docs/images/jobserver-lifecycle.svg)

1. `submit` parses the job file, and copies it to `pending/<id>.md` with a
   schedule file, `<id>.schedule`. The job ID comes from the title.
2. At each tick (default every second), the server looks at `pending/`.
   It starts each due job, in the order of the trigger times, while fewer
   than `max_jobs_running` jobs run.
3. To start a job, the server moves its files to `running/`, and runs
   `atama run running/<id>.md` in the `workdir:` of the schedule file.
4. When the job ends, the server appends
   `atama jobserver: exit <code> after <time>` to its log. It moves the
   files to `done/` (exit status 0) or `failed/`, with the end date in the
   names, as in `done/20261213-nightly-report.md`. With `on_failed_job:
   retry` or `requeue`, a job that fails gets one second attempt first
   (see "End of a job" below).
5. If the server gets `SIGTERM`, `SIGINT` (Ctrl-C) or `SIGHUP`, it cancels
   its running jobs, waits for them for at most 30 seconds, and stops. A
   second signal ends the wait. The pending jobs stay in the queue.
6. No process can react to `SIGKILL`. After a `SIGKILL` or a crash of the
   server, the jobs go on. The next server adopts each job
   whose process still runs. It starts each lost job again, up to
   `max_restarts:` times (default 3), and then moves it to `failed/`.
7. Once an hour, the server deletes the jobs of `done/` and `cancelled/`
   that are older than 30 days, by default.
8. `atama jobserver cancel <id>` moves a pending job to `cancelled/`, or
   stops a running job, which then goes to `cancelled/`. A cancelled job
   does not run again (see "Cancel a job" below).

### End of a job

![How one job ends: the server reaps it, ends it as a child or as an adopted job, and applies on_failed_job to a failure.](docs/images/jobserver-job-end.svg)

At each tick, the server asks each running job whether its process
ended. The server knows a job in one of two ways:

- The server started the job. The process is a child of the server, so
  the server gets its exit status. Exit status 0 is a success.
- The server adopted the job from an earlier server (step 6 of the life
  cycle above). The process is not a child of the server, so the server only
  sees that the process is gone. The status in the newest `state.json`
  of the job decides: `succeeded` is a success.

A success goes to `done/`. A failure goes to `failed/`, unless
`on_failed_job` gives the job a second attempt:

- `ignore` (the default): the job goes to `failed/`.
- `retry`: the server starts the job again at once. The job keeps its
  place in `max_jobs_running`, so no other job starts before it.
- `requeue`: the job goes back to `pending/`. Its trigger time is now the
  time of the failure, so the jobs that are already due start first.

You can set `on_failed_job` for the server and for one job. The value of
the job overrides the value of the server. The server uses the first of
these values that is set:

1. `on_failed_job:` in the schedule file of the job. `atama jobserver
   submit --on-failed-job <value>` writes it.
2. The flag `--on-failed-job` of `atama jobserver start`.
3. `on_failed_job:` in `jobserver.conf`.
4. The default, `ignore`.

For example, the server has `on_failed_job: retry`, but one job sends an
email and must not run twice. Give that job `on_failed_job: ignore`, and
it goes to `failed/` at its first failure:

```sh
atama jobserver submit send-email.md --at now --on-failed-job ignore
```

The server reads the value of the job when the job fails, so you can
change the schedule file while the job runs. If the value is wrong, a
pending job does not start, and `list` shows the error. For a running job,
the server writes the error to `jobserver.log` and uses its own value.

A job gets at most one second attempt. Its status file then has
`attempt: 2`, and `list` shows `ATTEMPT 2/2`. If the second attempt
fails, the job goes to `failed/`. The log of the job keeps both attempts,
with a line such as `atama jobserver: exit 1 after 2m10s, retry (attempt
2 of 2)`. A job also goes to `failed/` at once in these cases:

- The job cannot start, for example because its `workdir` is missing. A
  second start fails in the same way.
- You moved the job file out of `running/` while the job ran.
- A requeue cannot move the job to `pending/`, for example because a file
  with the same name is there. The log of the job names the error.

A restart after a lost process is not an attempt. So a job that the
server restarted after a crash still gets its retry.

A cancelled job goes to `cancelled/` at each of these ends, also after
exit status 0. It never gets a second attempt, and the server never
restarts it after a lost process. Its log line ends with `, cancelled`.

### Cancel a job

```sh
# Cancel a job, and wait until it is in cancelled/
atama jobserver cancel report

# Only ask for the cancel, and return at once
atama jobserver cancel report --no-wait

# Cancel each pending and running job (needs jq)
jobs/scripts/cancel_all_jobs.sh [--pending | --running] [--root <dir>]
```

`cancel` makes the empty file `<id>.cancel` next to the job file. The
server reads it at its next tick:

- A pending job goes to `cancelled/` at once. Its status file has
  `was: pending` and `cancelled_at`.
- A running job gets `SIGTERM` to its process group, once. It stops as
  with a Ctrl-C of `atama run`, and goes to `cancelled/` when it ends. Its
  status file has `was: running`.

If no server runs, `cancel` does the work of the server itself. It holds
the lock of the server for that time, so no server starts in the middle.
For a running job, it sends `SIGTERM` and waits until the process ends.

`cancel` waits at most 30 seconds, and prints the new name of the job.
The exit status is 0 when the job is in `cancelled/`, and 2 if no job has
the ID. It is 1 for a job that already ended, for a job that ended in
`done/` or `failed/` before the cancel, and after 30 seconds. After 30
seconds, the `.cancel` file stays, so the server finishes the cancel
later.

### Commands

| Command | What it does |
| --- | --- |
| `atama <job.md>`, `atama run <job.md>` | Runs a job. Flags: `--dry-run`, `--debug`, `--keep-runs <n>`. |
| `atama status` | Shows the state of a run in this directory. Flags: `--tree`, `--watch`, `--interval`, `--run <id>`, `--list`. |
| `atama jobserver submit <job.md> --at <time>` | Puts a job into the queue, and prints its ID. Flags: `--workdir <dir>`, `--on-failed-job <value>`. |
| `atama jobserver list` | Lists all jobs: running, pending, done, failed and cancelled. Flags: `--json`, `--schedule`, `--limit <n>`. |
| `atama jobserver ps [<id>]` | Shows the task and the action of each running job. Flags: `--tree`, `--json`, `--watch`, `--interval`. |
| `atama jobserver logs <id>` | Prints the log of a job. Flags: `--follow` (`-f`), `--tail <n>`, `--all`. |
| `atama jobserver start` | Runs the server in the foreground. Flags: `--poll`, `--max-jobs-running`, `--ignore-failed-jobs`, `--on-failed-job`, `--clean-done-job`, `--clean-cancelled-job`. |
| `atama jobserver cancel <id>` | Moves a pending job to `cancelled/`, or stops a running job. Flag: `--no-wait`. |
| `atama jobserver stop` | Stops the server of the root, which first cancels its running jobs. The pending jobs stay. |

Each `atama jobserver` command takes `--root <dir>`.

### Use the job server

```sh
# Run the server (in its own terminal, or with nohup, launchd or systemd)
atama jobserver start

# Run a job at 02:00 local time, in the current directory
atama jobserver submit jobs/report.md --at "2026-12-14 02:00"

# Run a job as soon as the server can, in another directory
atama jobserver submit jobs/report.md --at now --workdir ~/code/docs

# See the queue, and what the running jobs do
atama jobserver list
atama jobserver ps --tree --watch

# Follow the log of a job until it ends
atama jobserver logs report -f

# Cancel a job
atama jobserver cancel report

# Cancel the running jobs and stop the server (from another terminal)
atama jobserver stop
```

`--at` takes `now`, a local time such as `2026-12-14 02:00`, or a time with
an offset, such as `2026-12-14T02:00:00+01:00`. Atama parses the job
first, so an invalid job does not go into the queue.

`ps` shows the current task and action of each running job, from the same
`state.json` that `atama status` reads. An agent action also shows its
round, step, iteration or turn:

```text
ID          PID   ELAPSED  TASK             ACTION
build-docs  4242  14m02s   Write the guide  agent:summarizer (claude-haiku)  round 2/4
```

`logs` looks for the job in `running/`, then in `pending/`, then in the
ended folders, and takes the newest one. With `--follow`, it waits for a
pending job until it runs, and stops when the job is in an ended folder.
A requeued job goes back to `pending/` with its log, so `--follow` waits
for its second start and prints both attempts. The exit status is 0 for
a job that ends in `done/`, and 1 for another job.
For `ps <id>` and `logs`, the exit status is 2 if no job has the ID.

### Try the sample root

`jobs/server-sample/` is a root with sample jobs in each state. A real
server made its files. You can read it with `list`, `ps` and `logs`, and
no server must run:

```text
jobs/server-sample/
├── jobserver.conf                       settings of the server
├── jobserver.log                        one line for each start and end
├── pending/
│   ├── weekly-report.md                 the job file
│   ├── weekly-report.schedule           at: 2099-01-04 02:00
│   └── clean-temp-files.{md,schedule}
├── running/
│   ├── build-docs-site.md
│   ├── build-docs-site.schedule
│   ├── build-docs-site.status.json      the record of the server
│   ├── build-docs-site.pid
│   ├── build-docs-site.log              stdout and stderr of the job
│   └── run-test-matrix.{md,schedule,status.json,pid,log}
├── done/
│   ├── 20261214-nightly-backup-check.{md,schedule,status.json,log}
│   └── 20261215-sync-photo-archive.{md,schedule,status.json,log}   attempt 2
├── failed/
│   └── 20261214-fetch-weather-report.{md,schedule,status.json,log}
├── cancelled/
│   └── 20261215-export-user-data.{md,schedule,status.json,log}     was running
└── runs/
    ├── build-docs-site/20261214-153310-3089/{state.json,events.jsonl}
    └── ...                              one directory for each job run
```

`ps --tree` shows the tasks and the actions of each running job, with the
same tree as `atama status --tree`:

```text
$ atama jobserver ps --root jobs/server-sample --tree
build-docs-site  PID 1  3m48s
Build docs site  running  3m48s  (run 20261214-153310-3089)
├── ✓ Fetch sources  0s
└── ▶ Render pages  3m48s
    ├── ✓ bash echo rendering  0s
    └── ▶ bash sleep 3600  3m48s

run-test-matrix  PID 1  3m20s
Run test matrix  running  3m20s  (run 20261214-153338-3861)
└── ▶ Test  3m20s
    ├── ▶ bash sleep 3600  3m20s
    ├── ▶ bash sleep 3600  3m20s
    └── ▶ bash sleep 3600  3m20s
```

Also try `atama jobserver list --root jobs/server-sample` and
`atama jobserver logs --root jobs/server-sample fetch-weather-report`.
The running jobs have the PID 1, so `ps` shows them as running. Do not
start a server on this directory, because the server changes its files.
To start one, copy the directory first. See `jobs/server-sample/README.md`.

<details>
<summary>Job IDs, the schedule file and the settings</summary>

The job ID comes from the title of the job. Atama keeps the first five
words, in lowercase, with only ASCII letters and digits, and puts `-`
between the words. For example, `# Research & build: Rust CLI (v2.1)`
gets the ID `research-build-rust-cli-v21`. If a pending or running job
has the same ID, the new job gets `-2`, `-3` and so on.

A schedule file has one `<key>: <value>` line for each setting. Only `at`
is necessary:

```text
at: 2026-12-14T02:00:00+01:00
workdir: /Users/me/code/docs
max_restarts: 3
on_failed_job: retry
args: --keep-runs 5
```

`on_failed_job` overrides `on_failed_job` of the server for this job.
Without the line, the job uses the value of the server.

You can also copy a job file and write its schedule file by hand. Write
the job file first, and give it the job ID of its title as its name.

The job process gets these settings:

- The working directory is `workdir:` of the schedule file.
- The log `running/<id>.log` gets stdout and stderr of the job.
- `ATAMA_STATE_DIR` is `runs/<id>/` in the root, so
  `ATAMA_STATE_DIR=<root>/runs/<id> atama status --tree` also shows the
  job.
- The job gets the environment variables of the server, with the API keys.

When the server starts, it recovers each job in `running/`. It does the
same at each tick for a job file that you put into `running/` yourself:

1. If the job ended before the server stopped, the server moves it to
   `done/` or `failed/`.
2. If the process of the job still runs, the server adopts it. The command
   line of the process must name `running/<id>.md`. When the process ends,
   the status in its `state.json` decides between `done/` and `failed/`.
3. If the process is gone and its `state.json` says `succeeded`, the job
   goes to `done/`.
4. Else, the server starts the job again, from its first task, and the
   log of the job gets `atama jobserver: restart <n> of <max>, the
   process <pid> is gone`.

To move each lost job to `failed/` and restart none, give
`--ignore-failed-jobs` or set `ignore_failed_job: true`. A restart runs
the whole job again, so use `skip_if:` for tasks whose work must not run
twice. If you move the job file of a running job out of `running/`, the
job goes on. When it ends, the server writes its status file next to the
job file, and moves nothing.

The file `jobserver.conf` in the root holds the settings of the server.
It is optional. A flag of `start` replaces the value of the file:

```text
# The time between two ticks (default 1s): s, m, h or d
poll: 1s
# The most jobs that run at the same time (default 1)
max_jobs_running: 2
# true moves each lost job to failed/ at the start (default false)
ignore_failed_job: false
# What to do with a job that fails: ignore, retry or requeue (default ignore).
# on_failed_job in the schedule file of a job overrides it for that job
on_failed_job: ignore
# Delete a job of done/ that ended more than 30 days ago (default 30d)
clean_done_job: 30d
# The same for cancelled/. `never` keeps all jobs (default 30d)
clean_cancelled_job: never
```

The server reads the file at its start, and `list` shows the settings on
its second line. The cleanup deletes the files of each old job, and the
run directories of the job in `runs/<id>/`. It also deletes each run
directory that no job names and that did not change for
`clean_done_job`. It never deletes a file in `pending/`, `running/` or
`failed/`. The server writes one line to `jobserver.log` for each deleted
job.

At `SIGINT`, `SIGTERM` or `SIGHUP`, the server finishes its tick and
stops. `atama jobserver stop` sends `SIGTERM` to the server, and waits
until it stops. `tail -f` on a log also works, but `tail -F` stops when
the server moves the log. The plan of the job server is in
`plans/job-server-queue.md`.

</details>

## Development

### Build and test

```sh
cargo build                  # Debug build, output in target/debug/atama
cargo build --release        # Optimized build, output in target/release/atama
cargo test                   # All tests
cargo test <name_filter>     # Only the tests whose name contains the filter
cargo test --test cli        # Only the tests in tests/cli.rs
```

Integration tests are in `tests/`, one file per test crate. The tests never
call a real model or the real Tavily API, so `cargo test` needs no network.

### Mock server

To test API calls, you can run a mock server with
[siga](https://github.com/tao-pr/siga). It makes a mock API from an OpenAPI
v3 spec, with mock authentication and authorization.

```sh
# In the directory next to atama, build siga once
cd ../siga && cargo build --release && cd ../atama

# From the root of atama, start the mock API
../siga/target/release/siga --api jobs/sample-api.yaml
```

[jobs/sample_api_calls.md](jobs/sample_api_calls.md) uses this server.

### Local models

If you run a local model with Ollama, list the models with their size,
quantization and context length:

```bash
./ollama-list-models.sh            # Ollama on localhost:11434
./ollama-list-models.sh gpu-box    # Ollama on another host
```

To set `context_window=` of a profile, use the `CONTEXT` column, or the
context length that `ollama show <model>` prints.

If you run a local model with llama.cpp or mlx-lm, two other scripts list
the models. Without a host, each script lists the models that you
downloaded to this machine. Then it lists the models of the server on
`localhost:8080`, if a server answers there. With a host, it lists only
the models of the server on that host.

```bash
./llamacpp-list-models.sh                    # GGUF files and llama-server on localhost:8080
./llamacpp-list-models.sh --dir ~/models     # Also search ~/models for GGUF files
./llamacpp-list-models.sh gpu-box            # llama-server on gpu-box:8080
./mlx-list-models.sh                         # MLX models and mlx_lm.server on localhost:8080
./mlx-list-models.sh --all                   # Also the models that are not MLX models
./mlx-list-models.sh mac-mini:8081           # mlx_lm.server on another host
```

`llamacpp-list-models.sh` searches `LLAMA_CACHE` (else the default cache
of llama.cpp) and the Hugging Face cache. It reads the quantization from
the file name, and it shows a split model as one line. For a running
`llama-server`, the `CONTEXT` column is the context size of the server.
`mlx-list-models.sh` searches the Hugging Face cache, and reads the
quantization and the context length from `config.json`.
