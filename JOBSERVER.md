# Job server

This file describes the job server in detail: the root, the life cycle of a
job, failures, cancel, and the settings. For a short introduction and the list
of commands, see [README.md](README.md#job-server).

## The root

The queue is a directory, the root. Its default is `~/.atama/jobserver`. To use
another root, give `--root <dir>` or set `ATAMA_JOBSERVER_ROOT`.

The server and the CLI commands never talk to each other. They only read and
write the files of the root.

- The folder of a job file is the state of the job: `pending/`, `running/`, `done/`, `failed/` or `cancelled/`.
- `atama jobserver start` runs the server. It holds a lock on `jobserver.lock`, so only one server runs for a root.
- Each job runs as a normal `atama run` process, in its own session. Its output goes to `<id>.log` next to the job file.
- The state of each job run goes to `runs/<id>/`, so `ps` can show it.
- `list`, `ps`, `logs` and `summary` only read files, so they also work when no server runs.

### Try the sample root

`jobs/server-sample/` is a root with sample jobs in each state, made by a real
server. You can read it with `list`, `ps` and `logs` without a running server:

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

`ps --tree` shows the tasks and the actions of each running job, with the same
tree as `atama status --tree`:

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

Do not start a server on this directory, because the server changes its files.
To start one, copy the directory first. The
[README of the sample](jobs/server-sample/README.md) has the commands.

## Submit a job

```sh
atama jobserver submit jobs/report.md --at "2026-12-14 02:00"
```

`--at` takes `now`, a local time such as `2026-12-14 02:00`, or a time with an
offset, such as `2026-12-14T02:00:00+01:00`. Atama parses the job first, so an
invalid job does not go into the queue.

### Job ID

The ID comes from the title of the job: the first five words, in lowercase, with
only ASCII letters and digits, joined with `-`. For example,
`# Research & build: Rust CLI (v2.1)` gets the ID `research-build-rust-cli-v21`.
If a pending or running job has the same ID, the new job gets `-2`, `-3` and so
on.

### Schedule file

`submit` writes a schedule file, `<id>.schedule`, next to the job file. It has
one `<key>: <value>` line for each setting, and only `at` is necessary:

```text
at: 2026-12-14T02:00:00+01:00
workdir: /Users/me/code/docs
max_restarts: 3
max_time: 2h
on_failed_job: retry
args: --keep-runs 5
```

`submit` has a flag for each line except `args`: `--at`, `--workdir`,
`--max-restarts`, `--max-time` and `--on-failed-job`.

You can also copy a job file and write its schedule file by hand. Write the job
file first, and name it with the job ID of its title.

### Environment of a job

- The working directory is `workdir:` of the schedule file.
- The log `running/<id>.log` gets stdout and stderr of the job.
- `ATAMA_STATE_DIR` is `runs/<id>/` in the root, so `ATAMA_STATE_DIR=<root>/runs/<id> atama status --tree` also shows the job.
- The job gets the environment variables of the server, with the API keys.

## Life cycle of a job

![A job goes from pending to running, and then to done or failed. A lost job starts again.](docs/images/jobserver-lifecycle.svg)

1. `submit` copies the job file to `pending/<id>.md`, with its schedule file.
2. At each tick (default every second), the server starts the due jobs of `pending/`, in the order of their trigger times. At most `max_jobs_running` jobs run at the same time.
3. To start a job, the server moves its files to `running/`, and runs `atama run running/<id>.md` in its `workdir:`.
4. When the job ends, the server appends `atama jobserver: exit <code> after <time>` to its log. It moves the files to `done/` (exit status 0) or `failed/`, with the end date in the names, as in `done/20261213-nightly-report.md`.
5. Once an hour, the server deletes the old jobs of `done/` and `cancelled/` (see [Cleanup](#cleanup)).

A failed job can get one second attempt (see
[A job that fails](#a-job-that-fails)), and you can cancel a job (see
[Cancel a job](#cancel-a-job)).

### How the server sees the end of a job

![How one job ends: the server reaps it, ends it as a child or as an adopted job, and applies on_failed_job to a failure.](docs/images/jobserver-job-end.svg)

At each tick, the server asks each running job whether its process ended. The
server knows a job in one of two ways:

- The server started the job. The process is its child, so the server gets the exit status, and 0 is a success.
- The server adopted the job from an earlier server, so it only sees that the process is gone. The newest `state.json` of the job decides, and `succeeded` is a success.

## A job that fails

`on_failed_job` sets what happens after a failure:

- `ignore` (the default): the job goes to `failed/`.
- `retry`: the server starts the job again at once. The job keeps its place in `max_jobs_running`, so no other job starts before it.
- `requeue`: the job goes back to `pending/`. Its trigger time is now the time of the failure, so the jobs that are already due start first.

The server uses the first of these values that is set:

1. `on_failed_job:` in the schedule file of the job. `atama jobserver submit --on-failed-job <value>` writes it.
2. The flag `--on-failed-job` of `atama jobserver start`.
3. `on_failed_job:` in `jobserver.conf`.
4. The default, `ignore`.

For example, the server has `on_failed_job: retry`, but one job sends an email
and must not run twice. Give that job `ignore`:

```sh
atama jobserver submit send-email.md --at now --on-failed-job ignore
```

The server reads the value of the job when the job fails, so you can change the
schedule file while the job runs. If the value is wrong, a pending job does not
start, and `list` shows the error. For a running job, the server writes the error
to `jobserver.log` and uses its own value.

### The second attempt

A job gets at most one second attempt. Its status file then has `attempt: 2`,
and `list` shows `ATTEMPT 2/2`. The log keeps both attempts, with a line such as
`atama jobserver: exit 1 after 2m10s, retry (attempt 2 of 2)`.

A job goes to `failed/` without a second attempt in these cases:

- The job cannot start, for example because its `workdir` is missing. A second start fails in the same way.
- You moved the job file out of `running/` while the job ran.
- The job used its time limit (see [Time limit of a job](#time-limit-of-a-job)).
- A requeue cannot move the job to `pending/`, for example because a file with the same name is there. The log of the job names the error.

## Time limit of a job

```sh
atama jobserver submit report.md --at now --max-time 2h --max-restarts 0
```

`--max-time` limits the time of the whole job, as `90s`, `20m` or `2h`. Without
it, a job has no time limit. The time starts at the first start of the job:

- Each restart and the second attempt use the same time. They do not get new time.
- The time in `pending/` does not count, also after a requeue.
- The clock of the system counts, so the time while the Mac sleeps counts too.

At the first tick after the limit, the server sends `SIGTERM` to the process
group of the job, as for a cancel. If the job still runs 30 seconds later, the
server sends `SIGKILL`. The job then goes to `failed/`:

- Its status file and `list --json` have `timed_out: true`, and `list` shows `143, timed out` in the column `EXIT`.
- Its log has the lines `time limit of 2h, SIGTERM to the process group <pid>` and `exit 143 after 2h00m, timed out`.
- It gets no restart and no second attempt, also with `on_failed_job: retry`.

Some jobs reach the limit in a special case:

- A job that ends with exit status 0 goes to `done/`, also if it ends at the moment of the signal.
- A cancelled job goes to `cancelled/`, also if it used its time.
- If no server ran at the limit, the next server stops the job at its start. It does not start a lost job again after the limit.
- To run the job again, submit it again. It then gets its whole time.

The server reads `max_time:` when the job starts, so a change of the schedule
file does not change a job that runs. After a `SIGKILL`, a command that the job
started can still run, because Atama had no time to stop it.

`max_time=` of an `autonomous` agent is a different limit. At its end, only the
agent stops, and the job goes on (see [Time limit](ACTIONS.md#time-limit)).
Set `--max-time` higher than the sum of the limits of the agents, so that the
job can finish and write its results.

## Cancel a job

```sh
# Cancel a job, and wait until it is in cancelled/
atama jobserver cancel report

# Only ask for the cancel, and return at once
atama jobserver cancel report --no-wait

# Cancel each pending and running job (needs jq)
jobs/scripts/cancel_all_jobs.sh [--pending | --running] [--root <dir>]
```

`cancel` makes the empty file `<id>.cancel` next to the job file. The server
reads it at its next tick:

- A pending job goes to `cancelled/` at once. Its status file has `was: pending` and `cancelled_at`.
- A running job gets `SIGTERM` to its process group, once. It stops as with a Ctrl-C of `atama run`, and goes to `cancelled/` when it ends, with `was: running`.

A cancelled job goes to `cancelled/` also after exit status 0, and its log line
ends with `, cancelled`. It gets no second attempt and no restart.

If no server runs, `cancel` does the work itself. It holds the lock of the
server for that time, so no server starts in the middle. For a running job, it
sends `SIGTERM` and waits until the process ends.

`cancel` waits at most 30 seconds, and prints the new name of the job:

| Exit status | Meaning |
| --- | --- |
| 0 | The job is in `cancelled/`. |
| 1 | The job already ended, it ended in `done/` or `failed/` before the cancel, or 30 seconds passed. After 30 seconds, the `.cancel` file stays, so the server finishes the cancel later. |
| 2 | No job has the ID. |

## Stop and recovery

`atama jobserver stop` sends `SIGTERM` to the server, and waits until it stops.
At `SIGTERM`, `SIGINT` (Ctrl-C) or `SIGHUP`, the server cancels its running jobs,
waits for them for at most 30 seconds, and stops. A second signal ends the wait,
and the pending jobs stay in the queue.

No process can react to `SIGKILL`. After a `SIGKILL` or a crash of the server,
its jobs go on, and the next server recovers them.

When the server starts, it recovers each job in `running/`. At each tick, it
does the same for a job file that you put into `running/` yourself:

1. If the job ended before the server stopped, the server moves it to its ended folder.
2. If the process of the job still runs, the server adopts it. The command line of the process must name `running/<id>.md`.
3. If the process is gone and its `state.json` says `succeeded`, the job goes to `done/`.
4. Else, the job is lost, and the server starts it again from its first task. The log of the job gets `atama jobserver: restart <n> of <max>, the process <pid> is gone`.

The server restarts a lost job up to `max_restarts:` times (default 3), and then
moves it to `failed/`. A restart is not an attempt, so the job still gets its
retry. To restart no lost job, give `--ignore-failed-jobs` or set
`ignore_failed_job: true`. For one job, give `--max-restarts 0` to `submit`.

A restart or a second attempt runs the whole job again. Use `skip_if:` for tasks
whose work must not run twice.

If you move the job file of a running job out of `running/`, the job goes on.
When it ends, the server writes its status file next to the job file, and moves
nothing.

Known defect: if the server stops while it moves a failed or cancelled job to
its ended folder, the next server can run the job again.

## See the jobs

`list` shows the settings of the server on its second line, and all jobs. `ps`
shows the current task and action of each running job, from the same `state.json`
that `atama status` reads. An agent action also shows its round, step, iteration
or turn:

```text
ID          PID   ELAPSED  TASK             ACTION
build-docs  4242  14m02s   Write the guide  agent:summarizer (claude-haiku)  round 2/4
```

`logs` looks for the job in `running/`, then in `pending/`, then in the ended
folders, and takes the newest one.

With `--follow`, `logs` waits for a pending job until it runs, and stops when the
job is in an ended folder. A requeued job goes back to `pending/` with its log,
so `--follow` waits for its second start and prints both attempts. The exit
status is 0 for a job that ends in `done/`, and 1 for another job.

For `ps <id>`, `logs` and `summary`, the exit status is 2 if no job has the ID. `tail -f` on
a log also works, but `tail -F` stops when the server moves the log.

## Summary of a job

`summary` adds up all runs of one job, with each retry and each restart. It works
for an ended job and for a running job:

```sh
# Print the totals, the tasks, the models, the tools and the failures
atama jobserver summary build-docs

# Print the full summary as JSON
atama jobserver summary build-docs --json

# Print only the calls of each tool (needs jq)
atama jobserver summary build-docs --json | jq .tool_calls.by_tool
```

The exit status is 0 if the job exists, also for a failed job. Read `state` to
get the result.

Each run also writes its own summary to `summary.json` in its run directory when
it ends. After a `kill -9`, this file does not exist, but `summary` still works.

This is a part of the JSON of a job whose first task needed a retry:

```json
{
  "schema": 1,
  "id": "demo-report",
  "state": "done",
  "exit_code": 0,
  "wall_s": 2,
  "cpu": { "user_s": 0.075, "system_s": 0.085, "total_s": 0.16 },
  "tokens": 1710,
  "cost_usd": null,
  "models": [
    { "model": "qwen3-coder", "profile": "local", "agent_runs": 1, "tokens": 1710 }
  ],
  "judge_models": [],
  "tool_calls": {
    "calls": 2, "failed": 1, "denied": 0,
    "by_tool": { "bash": { "calls": 2, "failed": 1, "denied": 0 } }
  },
  "failures": [
    {
      "time": "2026-12-28T15:35:31+01:00",
      "run_id": "20261228-153529-42584",
      "task": "Fetch", "restarts": 0, "attempt": 1, "action": 0,
      "kind": "action",
      "error": "`sh` failed with exit status: 1: source not ready"
    }
  ],
  "missing_runs": [],
  "runs": ["..."]
}
```

### The job

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | number | The version of the format, now 1. |
| `id` | text | The ID of the job. |
| `state` | text | The folder of the job: `pending`, `running`, `done`, `failed` or `cancelled`. |
| `trigger_at`, `started_at`, `ended_at` | time or `null` | The times of the status file. |
| `exit_code` | number or `null` | The exit status of the job process. |
| `starts` | number | The starts in this attempt: 1, and 1 more for each restart of a lost job. |
| `attempt` | number | 2 after a retry or a requeue by the server, else 1. |
| `wall_s` | number | The seconds of all runs together, without the time in the queue. |
| `cpu` | object or `null` | `user_s`, `system_s` and `total_s`: the CPU seconds of Atama and its commands on this machine. |
| totals | | See [The totals](#the-totals). |
| `failures` | list | All failures, run by run. See [A failure](#a-failure). |
| `missing_runs` | list of text | The IDs of the runs whose state does not exist or does not read. |
| `runs` | list | One object for each run, the oldest first. |

A time is text with an offset, as in `2026-12-28T15:35:29+01:00`.

### A run

`summary.json` in a run directory has the same object.

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | number | The version of the format, now 1. |
| `run_id` | text | The ID of the run, and the name of its directory. |
| `job`, `file` | text | The title of the job, and its job file at the start. |
| `status` | text | `running`, `succeeded`, `failed`, `died`, `stopped` or `stale`. |
| `started_at`, `ended_at` | time or `null` | The start and the end. |
| `wall_s` | number | The seconds of the run. |
| `cpu` | object or `null` | The same as for the job. |
| `restarts` | number | The restarts of the job by a `restart` hook. |
| totals | | See [The totals](#the-totals). |
| `failures` | list | The failures of the run, the oldest first, without `run_id`. |
| `tasks` | list | One object for each task, in the order of the job file. |

### A task, an attempt and an action

A task has `id`, `status`, `elapsed_s` (the seconds of all its attempts), the
totals and `attempts`. A task that did not start has no attempts.

The status `time_up` means that an `autonomous` agent used its time limit. It
counts as a success, so the job goes on, and it is not in `failures`. But the
success checks of the agent did not pass, so its results can be incomplete.

An attempt has these fields. It has no totals:

| Field | Type | Meaning |
| --- | --- | --- |
| `restarts` | number | The restarts of the job before the attempt. |
| `attempt` | number | The number of the attempt, from 1. It starts again after a restart of the job. |
| `status` | text | `running`, `succeeded`, `time_up` or `failed`. |
| `started_at`, `ended_at` | time or `null` | The start and the end. |
| `elapsed_s` | number | The seconds of the attempt. |
| `actions` | list | One object for each action. |

An action has these fields, and the totals:

| Field | Type | Meaning |
| --- | --- | --- |
| `index` | number | The position in the task, from 0. |
| `action` | text | The action with its options. |
| `status` | text | `pending`, `running`, `succeeded`, `time_up`, `failed` or `not_run`. |
| `started_at`, `ended_at` | time or `null` | The start and the end. |
| `elapsed_s` | number or `null` | The seconds of the action. |
| `error` | text or `null` | The error of a failed action. |
| `agent` | text or `null` | The agent type, as in `coder`. |

### The totals

The job, each run, each task and each action have these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `tokens` | number | All tokens, also those of the judges. |
| `cost_usd` | number or `null` | The cost. Only a `claude-agent` action has one. |
| `models` | list | One object for each model: `model` (the model ID or `null`), `profile`, `agent_runs` and `tokens`. |
| `judge_models` | list of text | The model IDs of the judges of `judge_model`. |
| `tool_calls` | object | `calls`, `failed` and `denied` for all tools, and the same three numbers for each tool in `by_tool`. |

`calls` includes the failed and the denied calls. A long loop or a `foreach` has
one agent run for each round or item.

### A failure

| Field | Type | Meaning |
| --- | --- | --- |
| `time` | time or `null` | The time of the failure. |
| `run_id` | text | The run. Only the list of the job has it. |
| `task` | text or `null` | The ID of the task. |
| `restarts`, `attempt` | number or `null` | The attempt of the task. |
| `action` | number or `null` | The `index` of the action. |
| `kind` | text | The kind of the failure. |
| `error` | text or `null` | The full error, which can have more than one line. |

The `kind` is one of these values:

- `action`: an action failed.
- `task`: a task failed without a failed action. The log has the reason.
- `check`: a final check of an agent failed. The agent can continue after it.
- `round`: a round of a long loop did not pass its checks.
- `run`: the process of a run ended without a result.

A job that succeeded can have failures, for example from an attempt before a
retry.

### Limits of the values

- The times have whole seconds, so a duration can be wrong by 1 second.
- The CPU time of a command counts when the command ends. A background process that Atama does not wait for does not count.
- The CPU time does not include a model server or the cloud container of a Claude agent. Atama does not measure the GPU.
- The tokens of a judge count for the model of the agent.
- If a model server sends no token count, its tokens count as 0.
- A run of an older Atama has no CPU time and no model ID. Its tool calls have the name `unknown`, and only the last attempt of each task counts.

## Settings

The optional file `jobserver.conf` in the root holds the settings of the server.
The server reads it at its start, and a flag of `start` replaces the value of the
file:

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

### Cleanup

Once an hour, the server deletes the files of each job of `done/` and
`cancelled/` that is older than its setting, and the run directories of the job
in `runs/<id>/`. It also deletes each run directory that no job names and that
did not change for `clean_done_job`.

The server never deletes a file in `pending/`, `running/` or `failed/`. It writes
one line to `jobserver.log` for each deleted job.

The plan of the job server is in `plans/job-server-queue.md`.
