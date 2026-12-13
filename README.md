# Atama 🧑🏻‍🦲

Atama runs automation pipelines that you write in markdown. Mixing scripts, api calls, simple agent, autonomous loop, local agent, together in the same job with ease. Your work flow, your control, like human.

## Pipeline format (markdown)

The top-level heading names the pipeline. Each second-level heading is a
task:

```markdown
# name of pipeline

description of the pipeline

## Task 1

description

- begin_if: <trigger condition>
- skip_if: exist(<output_file>)
- actions:
  - action1
  - action2
- if_fail: <hook action>
- if_succeed: <hook action>

## Task 2

...
```

A `config` block before the top-level heading defines model profiles for
agent actions (see [MODEL_PROFILE.md](MODEL_PROFILE.md)):

````markdown
```config
local-qwen: model=qwen3.5:0.8b, base_url=http://localhost:11434/v1
openai-gpt5: model=gpt-5, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY
```

# name of pipeline
````

The task id is its heading text, so `## Build` is `task(Build)`. Task ids
must be unique.

## Basic Example Markdown Jobs

See a collection of example jobs showcasing Atama features in `./jobs`.

````markdown
```config
local: model=qwen3.5:0.8b, base_url=http://localhost:11434/v1
cloud: model=gpt-5, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY
```

# Research and build

## Check API

- actions:
  - bash curl -fsS https://api.example.com/health

## Research

- actions:
  - websearch topic="Rust CLI argument parsing libraries" max_results=5
  - agent:summarizer
    - model=local
    - max_output=10 sentences

## Build

- actions:
  - agent:autonomous
    - model=cloud
    - task=Build a demo CLI with the best library from the research.
    - success_check=cargo test
    - max_iterations=10
    - max_time=2h
````

## Sample jobs

The `jobs/` directory has these sample jobs. The first samples need no
model. The last samples use more agent features. Each file explains its
tasks and its prerequisites at the top.

| Sample | Tasks | Agent types and features | Needs |
| --- | --- | --- | --- |
| [sample_long_running.md](jobs/sample_long_running.md) | Slow steps, one after the other → `foreach` over 4 items → 3 checks in parallel → a flaky upload → a cleanup only on failure → a report | <ul><li>No agent</li><li>`atama status --tree --watch`</li><li>`foreach`</li><li>`actions-parallel:max=2`</li><li>`retry=`</li><li>`begin_if: task(X) fail` / `succeed`</li></ul> | Nothing |
| [sample_api_calls.md](jobs/sample_api_calls.md) | GET items → PUT them back with a token → download a file → list the output → alert or record an error on failure | <ul><li>No agent</li><li>`api_call`</li><li>`auth=bearer:`</li><li>`download`</li><li>`mock`</li><li>`mock fail`</li><li>`write_file`</li><li>failure branches of `begin_if`</li></ul> | A mock server on `localhost:8080` |
| [sample_agents.md](jobs/sample_agents.md) | Search the web → keep the results → split them into files → summarize each result → save and print the summary | <ul><li>Agents: `summarizer`</li><li>`config` profiles</li><li>`websearch` with `fetch_content=`</li><li>`foreach agent:`</li><li>`expertise=`</li><li>`max_output=40%`</li><li>`read_file`</li></ul> | Ollama, `TAVILY_API_KEY`, `jq` |
| [sample_agent_with_structured_output.md](jobs/sample_agent_with_structured_output.md) | 5 cities → one search query each → search → shorten the results → read the temperatures as JSON → one file per city | <ul><li>Agents: `summarizer`</li><li>A `json:` schema block</li><li>`output_schema=`</li><li>`foreach tavily_search`</li><li>`thinking=false`</li></ul> | Ollama, `TAVILY_API_KEY`, `jq` |
| [sample_coder.md](jobs/sample_coder.md) | Read a coding task → two models write a program → run both programs → explain each program | <ul><li>Agents: `coder`, `summarizer`</li><li>`actions-parallel`</li><li>`token_budget=` on a profile and on an action</li><li>`bash-sandbox`</li><li>`begin_if: task(X) succeed`</li></ul> | Ollama, `python3`, macOS |
| [sample_approval.md](jobs/sample_approval.md) | Search the web → an agent trims the JSON → a Claude agent adds a takeaway to each result | <ul><li>Agents: `coder`, `claude-agent`</li><li>`autonomy=ask_if_risky`</li><li>`on_ask=prompt` (you approve each change on the terminal)</li><li>`local_tools=`</li><li>`success_check=`</li></ul> | `CLAUDE_API_KEY`, `TAVILY_API_KEY`, a terminal |
| [sample_claude_agent.md](jobs/sample_claude_agent.md) | Search football results → a Claude agent writes the matches as JSON → a second Claude agent writes the form of each winner | <ul><li>Agents: `claude-agent`</li><li>`effort=`</li><li>`claude-env:` block</li><li>`environment=`</li><li>`name=`</li><li>`system=`</li><li>`output_schema=`</li><li>`protect=`</li><li>`max_turns=`</li><li>`on_ask=deny`</li><li>`local_tools=`</li></ul> | `CLAUDE_API_KEY`, `TAVILY_API_KEY` |
| [sample_autonomous.md](jobs/sample_autonomous.md) | Search for an end-of-life API → an agent writes a checker → an agent downloads the data and writes a report until the checker passes | <ul><li>Agents: `coder`, `autonomous`</li><li>A `budget:` block</li><li>`success_check=`</li><li>`protect=`</li><li>`guardrails=`</li></ul> | macOS, `python3`, `CLAUDE_API_KEY`, `TAVILY_API_KEY` |
| [sample_autonomous_loop_render_html_graphics.md](jobs/sample_autonomous_loop_render_html_graphics.md) | One task, an HTML page with rotating 3D spheres → a normal loop of 3 iterations → a long loop of rounds → compare the scores and the diff | <ul><li>Agents: `autonomous`</li><li>A `loop:` block</li><li>`loop=`</li><li>`handoff: summary`</li><li>stall counting</li><li>`max_context=`</li><li>`token_budget=` on a profile</li><li>`protect=`</li></ul> | macOS, Ollama with `inkling-2-mini:26b-a5b`, `KUTI_API_KEY`, `python3` |
| [sample_judge_loop.md](jobs/sample_judge_loop.md) | Read rough notes → a small model writes a beginner guide in rounds → a larger model judges each round, until it accepts the guide → save the guide | <ul><li>Agents: `summarizer`</li><li>A `loop:` block with `success:` criteria</li><li>`judge_model:`, a larger judge than the writer</li><li>`max_output=250 words`</li><li>`total_token_budget:` with the judge tokens</li></ul> | `CLAUDE_API_KEY`, `OPENAI_API_KEY` |
| [auto_model_research.md](jobs/auto_model_research.md) | 9 model providers → search queries → search → models of each provider → GGUF builds of each model → a Markdown list | <ul><li>Agents: `summarizer`, `autonomous`</li><li>`skip_if: exist()` / `exists-nonempty()` for reruns</li><li>`list_files`</li><li>`foreach read_file`</li><li>`output_schema=`</li><li>a local and a cloud model</li></ul> | Ollama, `OPENAI_API_KEY`, `TAVILY_API_KEY`, `jq` |

## Actions

An action is one line in the `- actions:` list of a task. The first word is
the action type, and the other words are its parameters. For example:

- `bash npm ci`,
- `api_call GET https://example.com`,
- `websearch topic="latest Rust release"`.

An `agent:<type>` action is different. Its options are not on the line of
the action. They are a list under the action, one `- <key>=<value>` bullet
for each option:

```markdown
- actions:
  - agent:coder
    - model=local-qwen
    - max_steps=15
    - task=Fix the failing test.
```

Each action gets the output of the previous action or task as its input.
[ACTIONS.md](ACTIONS.md) describes all actions and their parameters.

### `actions-parallel`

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

## Triggers and hooks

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
also needs a file that is not empty.

## Agents

An `agent:<type>` action sends its task to a model. There are four agent
types:

- `coder` runs bash commands to do a task.
- `summarizer` summarizes its input. It has no tools.
- `autonomous` works in iterations until its success checks pass: a bash
  command, criteria for a judge model, or both. Limits on iterations,
  steps, tokens and time stop the run. A judge can block a tool call that
  breaks the guardrails. `protect=` names paths that the agent cannot
  write, enforced by the [macOS sandbox](ACTIONS.md#protected-paths).
- `claude-agent` runs a Claude Managed Agent (see below).

[ACTIONS.md](ACTIONS.md#agenttype) describes the options of each agent, and
[TOOLS.md](TOOLS.md) lists their tools. A ```` ```budget:<name> ```` block
shares limits and tools between `autonomous` actions (see
[Budget blocks](ACTIONS.md#budget-blocks)).

With `agent:coder` or `agent:autonomous`, the model can run any command with
your permissions. Use them only in a directory and with a model that you
trust. To approve each command before it runs, add `autonomy=ask_if_risky`
(see [Approval of the tool calls](ACTIONS.md#approval-of-the-tool-calls)).

### Three kinds of agent tasks

Each kind needs a model profile (see [MODEL_PROFILE.md](MODEL_PROFILE.md)).

1. A specific agent task (`agent:coder`, `agent:summarizer`) does one task
   in one attempt. Atama runs the loop with an OpenAI compatible
   `/chat/completions` endpoint, for example OpenAI, Ollama or vLLM.

   ```config
   local-qwen: model=qwen3.5:0.8b, base_url=http://localhost:11434/v1
   ```

2. An autonomous agent task (`agent:autonomous`) uses the same loop, in
   iterations, until its success checks pass or its budget is used.

   ```config
   gpt: model=gpt-6-luna, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY, thinking=false
   ```

3. A Claude agent task (`agent:claude-agent`) runs a Claude Managed Agent,
   and Anthropic runs the loop. Native tools of Claude, such as
   `web_search`, run in the cloud. Local tools of Atama run on your machine.
   See [ACTIONS.md](ACTIONS.md#agentclaude-agent) for the options.

   ```config
   claude: model=claude-opus-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY, effort=high
   ```

### Model profiles

A model profile is a name for one model on one server. Define each profile
on one line of the `config` block, and select it with `- model=<name>`:

```config
local-qwen: model=qwen3:8b, base_url=http://localhost:11434/v1, context_window=32_768
gpt: model=gpt-6-luna, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY, token_budget=100_000
```

`model=` and `base_url=` are required. `api_key=` names the environment
variable with the key, so the job file never holds a key. The other
settings are `token_budget=`, `thinking=`, `effort=` and `context_window=`.
[MODEL_PROFILE.md](MODEL_PROFILE.md) describes each setting, with profiles
for Ollama, LM Studio, vLLM, OpenAI and Claude.

### Context limit (optional)

An agent can act before its context is full. Set `context_window=` on the
model profile, or `max_context=` on the action. Over the limit, the agent
compacts its conversation into a summary, by default.
`on_context_full=handoff` ends the run with a summary of the work, and
`on_context_full=stop` fails it. See
[Context limit](ACTIONS.md#context-limit). Set `context_window=` for a
local model, because Ollama cuts a prompt that is too long without an
error.

### Long loops (optional)

`loop=<name>` runs an agent action again and again, in rounds, until the
checks of a ```` ```loop:<name> ```` block pass. Each round starts with a
new context and a short handoff from the earlier rounds, so a loop can run
for hours. The block must set `max_time:`, and it can set `max_rounds:`,
`success_check:`, `success:` for a judge, and a token budget for all
rounds. A loop also stops after rounds in a row without progress. See
[Long loops](ACTIONS.md#long-loops).

### Output schemas (optional)

`output_schema=` makes the output of an agent JSON that matches a JSON
schema. The next action can read it, for example with `bash jq .title`. The
value is one of these:

- The path of a schema file, as in `output_schema=./schemas/article.json`.
- The name of a schema block in the job file, as in `output_schema=article`.

A schema block comes before the `# <name>` heading. Its fence is
`json:<name>`:

````markdown
```json:article
{
  "type": "object",
  "properties": {
    "title": {"type": "string"},
    "points": {"type": "array", "items": {"type": "string"}}
  },
  "required": ["title", "points"]
}
```

# Summarize the news

## Summary

- actions:
  - agent:summarizer
    - model=local-qwen
    - output_schema=article
````

The job does not start if a block is invalid, a name is used twice, or an
action names an unknown schema. Atama reads a schema file when the action
starts, so an earlier task can write it. A `$ref` to a URL is not allowed.

Atama sends the schema in `response_format` and in the system prompt, and
makes sure that each reply matches it. If a reply does not match, the model
gets the errors and tries again, up to `max_steps` replies.

### Debug output

Add `--debug` to write the configuration, each request, reply and tool call
of an agent to stderr, as pretty JSON, without the API key. Each block
starts with a line such as
`=== agent:coder (local-qwen) step 1: tool call 1 of 2: bash (id call-1) ===`. To save
it in a file, add `2> debug.log`.

For `agent:claude-agent`, only `--debug` shows the link of the session in
the Claude Console, on a line that starts with `console`.

## Building

You need Rust with Cargo, from <https://rustup.rs>.

```sh
# Debug build, output in target/debug/atama
cargo build

# Optimized build, output in target/release/atama
cargo build --release
```

## Running

Atama takes the path of a job file:

```sh
# Build and run in one step (arguments after -- go to atama)
cargo run -- job_config_file.md

# Example: run the sample API job (it needs a server on localhost:8080)
cargo run -- jobs/sample_api_calls.md

# Or run a built binary directly
./target/release/atama job_config_file.md

# Print the job and log each action, but run nothing
cargo run -- --dry-run jobs/sample_api_calls.md

# Also print what each agent sends to its model and gets back (to stderr)
cargo run -- --debug jobs/sample_agents.md

# The same as `atama <file>`
cargo run -- run jobs/sample_long_running.md

# Show usage
cargo run -- --help
```

A job file named `run`, `status`, `jobserver` or `help` needs a path, as in
`./run`.

Atama runs the actions in the directory where you start it. The log shows
each action with `$` and each output line with `|`:

```text
2026-10-24 09:15:02 [Prepare] start
2026-10-24 09:15:02 [Prepare] $ bash mkdir -p ./output/agents
2026-10-24 09:15:02 [Prepare] succeeded
```

### Dry run

`--dry-run` parses the job, reports errors with their line numbers, and
logs each action without running it. Every action succeeds, so `if_fail`
hooks and failure triggers do not run. It needs no server and changes no
files.

```sh
cargo run -- --dry-run jobs/sample_api_calls.md

# Or with a built binary
./target/release/atama --dry-run jobs/sample_api_calls.md
```

### Progress of a running job

Each run of a job writes its state to `.atama/runs/<run-id>/` in the
working directory. The run ID is the start time and the process ID, as in
`20261130-214345-71088`. A dry run writes nothing.

To see the progress, run `atama status` in the same directory, for example
in a second terminal:

```sh
atama status                   # the state of the newest run, as JSON
atama status --tree            # the same state as a tree, in color on a terminal
atama status --tree --watch    # print the tree again every 2 seconds, until the run ends
atama status --run <id>        # the state of one run
atama status --list            # one line for each run, oldest first
```

`--interval <seconds>` changes the time between two prints of `--watch`.
On a terminal, `--watch` clears the screen before each print. The tree
shows the actions of a running or failed task, and the progress of each
running agent:

```text
Agent demo  running  5s  (run 20261130-221559-22688)
├── ✓ Prepare  0s
├── ▶ Inspect  5s
│   └── ▶ agent:coder (mock)  5s
│         step 3/8  tools 2 (last: bash)
│         tokens 3.6k/50k  context 190/4.0k (5%)
└── ○ Report  next
```

The colors of the tree:

- 🟢 Green: succeeded (`✓`).
- 🟡 Yellow: running (`▶`), and a context at its limit. Without `context_window=`, a context at 80% of `max_context=`.
- 🔴 Red: failed (`✗`), a job that died, stopped or is stale, and the error of an action.
- ⚪ Gray: pending (`○`), skipped (`-`) or not run (`·`).

`NO_COLOR` turns the colors off. If `LC_ALL`, `LC_CTYPE` or `LANG`
does not name UTF-8, the tree uses ASCII characters only.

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
    { "id": "Download", "status": "succeeded", "attempts": 1, "elapsed_s": 25, "actions": ["..."] },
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

A job has the status `running`, `succeeded`, `failed`, `died` (a `die`
hook), `stopped` (a signal) or `stale`. `stale` means that the state says
`running`, but its process does not exist, for example after `kill -9`. A
task or an action has the status `pending`, `running`, `succeeded`,
`failed`, `skipped` or `not_run`. A failed action has its `error`.

An agent action also has an `agent` object. Each field that the agent type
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
  the progress of a [long loop](#long-loops-optional).

Atama writes the agent fields at most every 0.5 seconds. A compaction or a
failed check writes at once.

`atama status` exits with 0 for a running or succeeded job, 1 for another
job, and 2 if it finds no run.

Each run also writes `events.jsonl`, with one JSON line and a timestamp
for each change. The agent events are `compacted`, `check_failed`,
`context_full` and `handoff`, and in a long loop `round_started`,
`round_ended` and `loop_passed`. A long loop also writes the handoff of
each round to `handoff-<task>-<action>-<round>.md`. Atama keeps the 20
newest runs. To keep another number, add `--keep-runs <n>` to the job
command. To use another state directory, set `ATAMA_STATE_DIR`, for both
the job and `atama status`.

## Job server queue

The job server runs jobs at a time that you set. The plan is in
`plans/job-server-queue.md`. Now, you can add jobs, list them, and run a
server that starts each job at its time. A new server recovers the jobs
that an earlier server left in `running/`. The server has no `cancel`,
`ps` or `logs` yet. These come in later phases.

The queue is a root directory. Its default is `~/.atama/jobserver`. To use
another root, give `--root <dir>` or set `ATAMA_JOBSERVER_ROOT`. The root
has one folder for each state of a job: `pending/`, `running/`, `done/`,
`failed/` and `cancelled/`. The folder of the job file is the state of the
job.

To add a job to the queue, run `atama jobserver submit`:

```sh
# Run the job at 02:00 local time, in the current directory
atama jobserver submit jobs/report.md --at "2026-12-14 02:00"

# Run the job as soon as the server can, in another directory
atama jobserver submit jobs/report.md --at now --workdir ~/code/docs
```

`--at` takes `now`, a local time such as `2026-12-14 02:00`, or a time with
an offset, such as `2026-12-14T02:00:00+01:00`. Atama parses the job first,
so an invalid job does not go into the queue. It then copies the job file
to `pending/<id>.md` and writes the schedule file `pending/<id>.schedule`.
It prints the job ID.

The job ID comes from the title of the job. Atama keeps the first five
words, in lowercase, with only ASCII letters and digits, and puts `-`
between the words. For example, `# Research & build: Rust CLI (v2.1)`
gets the ID `research-build-rust-cli-v21`. If a pending or running job
has the same ID, the new job gets `-2`, `-3` and so on.

A schedule file has one `<key>: <value>` line for each setting:

```text
at: 2026-12-14T02:00:00+01:00
workdir: /Users/me/code/docs
max_restarts: 3
args: --keep-runs 5
```

Only `at` is necessary. You can also copy a job file and write its
schedule file by hand. Write the job file first, and give it the job ID
of its title as its name.

To see all jobs, run `atama jobserver list`. It shows the running jobs,
the pending jobs in the order of their trigger times, and the newest done,
failed and cancelled jobs. It also shows each problem: an invalid job file,
a wrong name, a job without a schedule file, and files without a job file.
A job without a status file shows `-` for the data that it does not have.

```sh
atama jobserver list              # All jobs, 10 of each ended folder
atama jobserver list --limit 50   # 50 of each ended folder
atama jobserver list --schedule   # Only the pending jobs
atama jobserver list --json       # All jobs as JSON
```

To run the server, run `atama jobserver start`. It runs in the
foreground. To run it in the background, use `nohup`, `launchd` or
`systemd`. Only one server can run for a root. A second server stops
with the error `another job server runs with PID <pid> for <root>`.

```sh
# Run the server, with the settings of jobserver.conf
atama jobserver start

# Look at the queue every 5 seconds, and run up to 2 jobs at the same time
atama jobserver start --poll 5s --max-jobs-running 2

# Stop the server of the root (from another terminal)
atama jobserver stop
```

The server looks at `pending/` every `poll`. It starts each due job, in
the order of the trigger times, while fewer than `max_jobs_running` jobs
run. A due job waits if the limit is reached. To start a job, the server
moves its files to `running/`, and runs `atama run running/<id>.md` with
`args:` of the schedule file:

- The working directory is `workdir:` of the schedule file.
- The log `running/<id>.log` gets stdout and stderr of the job.
- `ATAMA_STATE_DIR` is `runs/<id>/` in the root, so
  `ATAMA_STATE_DIR=<root>/runs/<id> atama status --tree` shows the job.
- The job gets the environment variables of the server, with the API keys.

When a job ends, the server appends `atama jobserver: exit <code> after
<time>` to its log. It then moves the files of the job to `done/` (exit
status 0) or `failed/`, with the end date in the names, as in
`done/20261213-nightly-report.md`. The server writes its own log to
`jobserver.log` in the root, and also prints it.

At `SIGINT`, `SIGTERM` or `SIGHUP`, the server finishes its look at the
queue and stops. The jobs that run go on, because each job runs in its
own session. `atama jobserver stop` sends `SIGTERM` to the server, and
waits until the server stops.

When the server starts, it recovers each job in `running/`. It does the
same at each look for a job file that you put into `running/` yourself:

1. If the job ended before the server stopped, the server moves it to
   `done/` or `failed/`.
2. If the process of the job still runs, the server adopts it. The server
   makes sure that the process is the job: the command line of the
   process must name `running/<id>.md`. When the process ends, the status
   in its `state.json` decides between `done/` and `failed/`.
3. If the process is gone and its `state.json` says `succeeded`, the job
   goes to `done/`.
4. Else, the server starts the job again, from its first task, and the
   log of the job gets `atama jobserver: restart <n> of <max>, the
   process <pid> is gone`. After `max_restarts:` restarts of the schedule
   file (default 3), the job goes to `failed/`.

To move each lost job to `failed/` and restart none, give
`--ignore-failed-jobs` or set `ignore_failed_job: true`. A restart runs
the whole job again, so use `skip_if:` for tasks whose work must not run
twice.

Each file of a job follows its job file between `pending/` and
`running/`. So if a server stops in the middle of a move, the next server
finishes the move. If you move the job file of a running job out of
`running/`, the job goes on. When it ends, the server writes its status
file next to the job file, if one is there, and moves nothing.

The file `jobserver.conf` in the root holds the settings of the server.
It is optional. Each line is `<key>: <value>`:

```text
# The time between two looks at pending/ (default 1s): s, m, h or d
poll: 1s
# The most jobs that run at the same time (default 1)
max_jobs_running: 2
# true moves each lost job to failed/ at the start (default false)
ignore_failed_job: false
```

A flag of `start` replaces the value of the file. The server reads the
file at its start. `atama jobserver list` shows the settings on its
second line.

## Mock Server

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

## Testing

```sh
# Run all tests: unit tests in src/ and integration tests in tests/
cargo test

# Run only the tests whose name contains a filter string
cargo test <name_filter>

# Run only the integration tests in one file, e.g. tests/cli.rs
cargo test --test cli
```

Integration tests are in `tests/`, one file per test crate. The tests never
call a real model or the real Tavily API, so `cargo test` needs no network.

## Utilities / Scripts

If you run a local model with Ollama, list the models with their size,
quantization and context length:

```bash
./ollama-list-models.sh            # Ollama on localhost:11434
./ollama-list-models.sh gpu-box    # Ollama on another host
```

To set `context_window=` of a profile, use the `CONTEXT` column, or the
context length that `ollama show <model>` prints.
