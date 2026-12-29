# Atama 🧑🏻‍🦲

**Atama runs a workflow that you write in one markdown file, easy to read for human, easy to steer agents and scripts.** Each `##`
heading is a task, and each bullet is an action: a shell command, an API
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
its ID. The bullets of a task set its actions and its rules:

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

Tasks run in order, and each action gets the output of the action before it,
also across tasks. Only `- actions:` is required.

An agent needs a model profile: a name for one model on one server, in a
`config` block at the top of the file. The job file holds only the name of the
environment variable with the API key, never the key:

````markdown
```config
local: model=qwen3:8b, base_url=http://localhost:11434/v1
gpt: model=gpt-6-luna, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY
```

# Name of the job
````

### Anatomy of a job

A job has tasks, and a task has actions. An action that runs an agent also has
iterations and steps:

![The levels of a job: job, task, action, iteration and step. A coder agent has one iteration. An autonomous agent starts another iteration when its success check fails.](docs/images/job-anatomy.svg)

- A step is one request to the model and its one reply. Atama runs the tool calls of the reply before the next step.
- An iteration is one attempt at the whole task. It ends when the agent replies without a tool call.
- Only an `autonomous` agent can have more than one iteration. If its success checks fail, it gets the reason and tries again, up to `max_iterations=` (default 5).
- `coder` and `summarizer` agents always have one iteration. A `claude-agent` counts turns, not iterations (see [ACTIONS.md](ACTIONS.md#agentclaude-agent)).
- A [long loop](#long-loops) adds rounds. Each round is a new run of the agent, with a new context.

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
logs each action without running it. It needs no server and changes no
files. Every action succeeds, so `if_fail` hooks and failure triggers do
not run.

## Write a job

### Actions

An action is one bullet in the `- actions:` list of a task. The first word
is the action type, and the other words are its parameters, for example
`bash npm ci`, `api_call GET https://example.com` or
`websearch topic="latest Rust release"`.

| Action | What it does |
| --- | --- |
| `bash` | Runs a command. `bash-sandbox` runs it without network, on macOS. |
| `api_call`, `download` | Sends an HTTP request, or saves a file from a URL. A download does not replace a file. |
| `read_file`, `write_file`, `list_files` | Reads, writes or lists files. |
| `websearch`, `tavily_search` | Searches the web with Tavily. |
| `foreach <action>` | Runs the action once for each line of its input. With `on_error=continue`, an error does not stop it. |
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
`max=`, all actions start together.

After all actions finish, the log shows them in the order of the task. If
an action fails, the task fails with the errors of all failed actions, and
a retry runs all actions again.

### Triggers, hooks and skips

Tasks run in sequence by default. A `begin_if` condition makes a task wait
for another task, or run in parallel with it:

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

If the file of `skip_if: exist(<file>)` exists, the task does not run, and
succeeds with the content of the file as its output.
`exists-nonempty(<file>)` also needs a file that is not empty. Use them to
make a job safe to run again.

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

`model=` and `base_url=` are required, and `api_key=` names the environment
variable with the key. A `claude` profile works only with
`agent:claude-agent`.

The other settings are `token_budget=`, `thinking=`, `effort=` and
`context_window=`. [MODEL_PROFILE.md](MODEL_PROFILE.md) describes each
setting, with profiles for Ollama, LM Studio, vLLM, OpenAI and Claude.

### Autonomous agents and limits

An `autonomous` agent works until its success checks pass: a bash command
(`success_check=`), criteria for a judge model (`success=`), or both. Limits
on iterations, steps, tokens and time stop the run.

When 10 minutes of `max_time=` are left, the agent gets a message to save its
best results. At the end of the time, the task gets the status `time_up`, and
the job goes on as after a success (see [Time limit](ACTIONS.md#time-limit)).

- `guardrails=` sets rules, and a judge can block a tool call that breaks them.
- `protect=` names paths that the agent cannot write, and the [macOS sandbox](ACTIONS.md#protected-paths) enforces it.
- `sandbox=workdir` keeps the tools of the agent in the working directory, and its commands have no network (see [Sandbox](ACTIONS.md#sandbox)).
- A ```` ```budget:<name> ```` block shares limits and tools between actions (see [Budget blocks](ACTIONS.md#budget-blocks)).

### Context limit

An agent can act before its context is full. Set `context_window=` on the
model profile, or `max_context=` on the action. `on_context_full=` sets what
happens over the limit (see [Context limit](ACTIONS.md#context-limit)):

- `compact` (the default) replaces the conversation with a summary.
- `handoff` ends the run with a summary of the work.
- `stop` fails the run.

Set `context_window=` for a local model, because Ollama cuts a prompt that
is too long without an error.

### Long loops

`loop=<name>` runs an agent action in rounds, until the checks of a
```` ```loop:<name> ```` block pass. Each round starts with a new context and
a short handoff from the earlier rounds, so a loop can run for hours.

The block must set `max_time:`. It can also set `max_rounds:`,
`success_check:`, `success:` for a judge, and a token budget for all rounds. A
loop also stops after rounds in a row without progress (see
[Long loops](ACTIONS.md#long-loops)).

### Output schemas

`output_schema=` makes the output of an agent JSON that matches a JSON
schema. The next action can read it, for example with `bash jq .title`.
The value is the path of a schema file, as in
`output_schema=./schemas/article.json`, or the name of a schema block in
the job file, as in `output_schema=plan` in [example 3](#3-a-large-model-plans-small-local-models-build).

A schema block comes before the `# <name>` heading, and its fence is
`json:<name>`. The job does not start if a block is invalid, a name is used
twice, or an action names an unknown schema.

Atama reads a schema file when the action starts, so an earlier task can
write it. A `$ref` to a URL is not allowed.

Atama sends the schema in `response_format` and in the system prompt, and
makes sure that each reply matches it. If a reply does not match, the model
gets the errors and tries again, up to `max_steps` replies.

### Debug output

Add `--debug` to write the configuration, each request, reply and tool call
of an agent to stderr, as pretty JSON, without the API key. To save it in a
file, add `2> debug.log`. Each block starts with a line such as
`=== agent:coder (local-qwen) step 1: tool call 1 of 2: bash (id call-1) ===`.

For `agent:claude-agent`, only `--debug` shows the link of the session in the
Claude Console, on a line that starts with `console`.

## Watch a running job

Each run of a job writes its state to `.atama/runs/<run-id>/` in the working
directory. The run ID is the start time and the process ID, as in
`20261130-214345-71088`. A dry run writes nothing.

To see the progress, run `atama status` in the same directory:

```sh
atama status                   # The state of the newest run, as JSON
atama status --tree            # The same state as a tree, in color on a terminal
atama status --tree --watch    # Print the tree again every 2 seconds, until the run ends
atama status --run <id>        # The state of one run
atama status --list            # One line for each run, oldest first
```

`--interval <seconds>` changes the time between two prints of `--watch`.
The tree shows the actions of a task that runs, failed or used its time, and
the progress of their agents:

```text
Agent demo  running  5s  (run 20261130-221559-22688)
├── ✓ Prepare  0s
├── ▶ Inspect  5s
│   └── ▶ agent:coder (mock)  5s
│         step 3/8  tools 2
│           1st read
│           2nd bash
│         tokens 3.6k/50k  context 190/4.0k (5%)
└── ○ Report  next
```

If an agent has a time limit, the tree shows the elapsed time and the limit, as
in `12m30s / 2h00m`. In a long loop, it is the limit of the whole loop. The task
shows the limit too, if it has only this action and did not run again. In a
`foreach`, the limit is for each item, so it is in the line of the step.

The names of the tool calls are below the line of the step. After more than 10
calls, the tree shows `...` and the last 10. In a long loop, the calls are those
of the current round.

Green is succeeded (`✓`), yellow is running (`▶`), time up (`◷`) or a context at its
limit, red is failed (`✗`), and gray is pending (`○`), skipped (`-`) or
not run (`·`). `NO_COLOR` turns the colors off. If `LC_ALL`, `LC_CTYPE` or
`LANG` does not name UTF-8, the tree uses ASCII characters only.

A job has one of these statuses:

| Status | Meaning | Exit status of `atama status` |
| --- | --- | --- |
| `running` | The job runs. | 0 |
| `succeeded` | The job ended well. | 0 |
| `failed` | A task failed. | 1 |
| `died` | A `die` hook ended the job. | 1 |
| `stopped` | A signal stopped the job. | 1 |
| `stale` | The state says `running`, but the process does not exist, for example after `kill -9`. | 1 |

If `atama status` finds no run, it exits with 2.

<details>
<summary>The JSON of the state, and the events</summary>

The JSON has the job, its tasks, and the actions of each task. Each item
has a `status`, a start time, an end time and `elapsed_s`. `next` lists the
pending tasks whose `begin_if` can still be true:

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
`time_up`, `failed`, `skipped` or `not_run`, and a failed action has its `error`. An
agent action also has an `agent` object, where a field that the agent type
does not use is `null`:

- `agent` and `profile`: the agent type and the name of the model profile.
- `step` and `max_steps`, `iteration` and `max_iterations` (`autonomous`),
  `turn` and `max_turns` (`claude-agent`).
- `tokens` and `token_budget`: the tokens that the run used, and its limit.
- `context_tokens`, `context_limit` and `context_window`: the estimated
  tokens of the conversation, the limit where the agent acts on it, and
  `context_window=` of the profile. `compactions` counts the summaries of
  the context.
- `tool_calls`, `last_tool`, and `recent_tools`: the number of tool calls, the
  name of the last one, and the names of the last 10, oldest first.
- `last_check`: the last failure of a success check or of the output
  schema, on one line.
- `time_limit_s`: `max_time=` in seconds. `session`: the session of a
  `claude-agent` action.
- `round`, `max_rounds`, `stalls`, `loop_tokens` and `loop_time_limit_s`:
  the progress of a [long loop](#long-loops).

An agent action also has a `usage` object: `model`, `judge_models`,
`agent_runs`, `tokens`, `cost_cents`, and the calls of each tool in `tools`.
These totals continue over the rounds of a long loop and the items of a
`foreach`. `cpu` of the job is its CPU time in seconds.

Atama writes the agent fields at most every 0.5 seconds. A compaction or a
failed check writes at once.

Each run also writes `events.jsonl`, with one JSON line and a timestamp
for each change. The agent events are `compacted`, `check_failed`,
`time_warning`, `time_up`, `context_full` and `handoff`, and in a long loop `round_started`,
`round_ended` and `loop_passed`. A long loop also writes the handoff of
each round to `handoff-<task>-<action>-<round>.md`. An `attempt_record` event
keeps the actions of an attempt before a retry or a restart clears them.

When a job ends, the run writes `summary.json`, with the totals of all attempts
(see [Summary of a job](JOBSERVER.md#summary-of-a-job)).

</details>

Atama keeps the 20 newest runs. To keep another number, add
`--keep-runs <n>` to the job command. To use another state directory, set
`ATAMA_STATE_DIR`, for both the job and `atama status`.

### Stop a job

At `SIGINT` (Ctrl-C), `SIGTERM` or `SIGHUP`, Atama starts no new task, stops
the job and its actions, and ends with the same signal. To stop at once,
send the signal again.

- A running command gets the signal. Atama kills it if it still runs after 2 seconds.
- An agent stops before its next request or tool call.
- A Claude agent tells its session to stop, so that it does not run on and cost tokens.
- A long loop removes its lock file.

Atama waits up to 5 seconds for an agent session or a loop to finish these
steps.

## Job server

The job server runs your jobs at the times that you set, one after the other or
a few at the same time. `atama jobserver submit` puts a job into a queue, and the
server starts it when it is due. If the server stops or the machine restarts, the
next server finds the jobs that were running and continues.

![The CLI commands, the root directory and the server. The CLI and the server share only the files of the root.](docs/images/jobserver-architecture.svg)

The queue is a directory, by default `~/.atama/jobserver`, and the folder of a
job file is the state of the job. [JOBSERVER.md](JOBSERVER.md) describes the life
cycle of a job, failures, recovery, cancel and the settings.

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

# Get the time, the tokens, the tool calls and the failures of a job
atama jobserver summary report --json

# Cancel a job
atama jobserver cancel report

# Cancel the running jobs and stop the server (from another terminal)
atama jobserver stop
```

To try the read-only commands without a server, use the sample root:
`atama jobserver list --root jobs/server-sample`. Do not start a server on it
(see [Try the sample root](JOBSERVER.md#try-the-sample-root)).

## Commands

| Command | What it does |
| --- | --- |
| `atama <job.md>`, `atama run <job.md>` | Runs a job. Flags: `--dry-run`, `--debug`, `--keep-runs <n>`. |
| `atama status` | Shows the state of a run in this directory. Flags: `--tree`, `--watch`, `--interval`, `--run <id>`, `--list`. |
| `atama jobserver submit <job.md> --at <time>` | Puts a job into the queue, and prints its ID. Flags: `--workdir <dir>`, `--max-time <duration>`, `--max-restarts <n>`, `--on-failed-job <value>`. |
| `atama jobserver list` | Lists all jobs: running, pending, done, failed and cancelled. Flags: `--json`, `--schedule`, `--limit <n>`. |
| `atama jobserver ps [<id>]` | Shows the task and the action of each running job. Flags: `--tree`, `--json`, `--watch`, `--interval`. |
| `atama jobserver logs <id>` | Prints the log of a job. Flags: `--follow` (`-f`), `--tail <n>`, `--all`. |
| `atama jobserver summary <id>` | Adds up the time, the tokens, the models, the tool calls and the failures of a job. Flag: `--json` (see [Summary of a job](JOBSERVER.md#summary-of-a-job)). |
| `atama jobserver start` | Runs the server in the foreground. Flags: `--poll`, `--max-jobs-running`, `--ignore-failed-jobs`, `--on-failed-job`, `--clean-done-job`, `--clean-cancelled-job`. |
| `atama jobserver cancel <id>` | Moves a pending job to `cancelled/`, or stops a running job. Flag: `--no-wait`. |
| `atama jobserver stop` | Stops the server of the root, which first cancels its running jobs. The pending jobs stay. |

Each `atama jobserver` command takes `--root <dir>`.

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

For llama.cpp or mlx-lm, two other scripts list the models. Without a host,
each script lists the models on this machine, and then those of the server
on `localhost:8080`, if one answers. With a host, it lists only the models of
the server on that host.

```bash
./llamacpp-list-models.sh                    # GGUF files and llama-server on localhost:8080
./llamacpp-list-models.sh --dir ~/models     # Also search ~/models for GGUF files
./llamacpp-list-models.sh gpu-box            # llama-server on gpu-box:8080
./mlx-list-models.sh                         # MLX models and mlx_lm.server on localhost:8080
./mlx-list-models.sh --all                   # Also the models that are not MLX models
./mlx-list-models.sh mac-mini:8081           # mlx_lm.server on another host
```

`llamacpp-list-models.sh` searches `LLAMA_CACHE` (else the default cache of
llama.cpp) and the Hugging Face cache. It reads the quantization from the
file name, and shows a split model as one line. For a running `llama-server`,
the `CONTEXT` column is the context size of the server.

`mlx-list-models.sh` searches the Hugging Face cache, and reads the
quantization and the context length from `config.json`.

## License

Atama is available under the GNU Affero General Public License, version 3 only
(`AGPL-3.0-only`). The full text is in [LICENSE](LICENSE).

- You can use, change and share Atama, also in commercial projects.
- If you share Atama or a work based on it, keep the copyright and license notices.
- If you distribute a work based on Atama, you must release its source under the same license.
- If you change Atama and users interact with it over a network, you must offer them the source of your version.

This list is only a summary. The text in `LICENSE` applies.
