---
name: atama-jobserver
description: Run, schedule and manage Atama jobs with `atama jobserver`, a persistent job queue. Use it to start or stop the job server, submit a job for now or a later time, list the queue, see what a running job does, read or follow a job log, get the summary of a job (duration, CPU time, tokens, cost, models, tool calls, failures), wait for a job, cancel a job, retry or rerun a failed job, change a trigger time, or find out why a job failed or did not start. Use it when the user mentions the atama job server, job queue, scheduled or background Atama jobs, or files in ~/.atama/jobserver.
---

# Atama job server

The job server starts Atama jobs at their trigger times. An Atama job is a
markdown file that `atama run` can run. The queue is a directory, the root.
The folder of a job file is the state of the job:

```text
pending/ -> running/ -> done/ | failed/ | cancelled/
```

All commands work on the files of the root. Only a running server starts
the pending jobs.

Read these files when you need them:

- [references/job-file.md](references/job-file.md): write a small job file.
- [references/root-files.md](references/root-files.md): the schedule file,
  `jobserver.conf`, the status file, the JSON of `list` and `ps`, recovery,
  and changes by hand.
- [references/summary-json.md](references/summary-json.md): each field of
  `summary --json`.

## Rules

1. Before you start or stop a server, run `atama jobserver list`. The first
   line tells you if a server runs, and which root it uses.
2. If the user did not ask for it, do not run `stop`. It cancels all running
   jobs of the root, also the jobs of other people and agents.
3. Cancel only the job IDs that the user named or that you submitted.
4. Do not stop the server with `kill -9`. It can interrupt a move of job
   files, and then a job that ended can run again.
5. Use the ID that `submit` prints. Do not guess it from the file name.
6. Use `--json` when you read the result in a script.
7. Do not run a command that blocks without a limit: `start`, `logs -f` and
   `ps --watch`. Run it in the background, or give it a time limit.

## Select the root

Each command uses the first of these that is set:

1. `--root <dir>`
2. The environment variable `ATAMA_JOBSERVER_ROOT`
3. `~/.atama/jobserver`

Use the same root for each command. If a job seems to be missing, look at
the root in the first line of `list`.

For a test, use a root of your own, so that you do not touch the queue of
the user: `--root "$(mktemp -d)"`. Keep the path for the next commands.

## Quick start

```sh
atama jobserver list                               # does a server run?
atama run report.md --dry-run                      # is the job file valid?
id=$(atama jobserver submit report.md --at now)    # put it into the queue
atama jobserver ps "$id"                           # what does it do now?
atama jobserver logs "$id" --tail 50               # read its log
atama jobserver summary "$id" --json               # what did it use?
```

## Start the server

`start` runs in the foreground until it gets a signal. Only one server runs
for each root. A second `start` fails with exit status 1 and names the PID
of the first server.

If your tools can run a background process, run `atama jobserver start`
there. Else, start it like this:

```sh
(nohup atama jobserver start >/dev/null 2>&1 &)
sleep 1
atama jobserver list | head -1     # must say "running"
```

If the first line says "not running", run `start` in the foreground to see
the error. The server also writes its events to `jobserver.log` in the root.

The server stops at `SIGHUP`, also with `nohup`. For a server that must
survive a logout or a restart of the machine, use `launchd` or `systemd`.

Each job gets the environment of the server, not of `submit`. So set the
API keys before you start the server. To change them, you must restart it.

| Flag of `start` | Default | Meaning |
| --- | --- | --- |
| `--poll <duration>` | `1s` | The time between two looks at the queue. |
| `--max-jobs-running <n>` | `1` | The most jobs that run at the same time. |
| `--on-failed-job <ignore\|retry\|requeue>` | `ignore` | What to do when a job fails for the first time. |
| `--ignore-failed-jobs` | off | Move each lost job to `failed/`, and do not start it again. |
| `--clean-done-job <duration\|never>` | `30d` | Delete older jobs of `done/`. |
| `--clean-cancelled-job <duration\|never>` | `30d` | Delete older jobs of `cancelled/`. |

A duration is a number and `s`, `m`, `h` or `d`. `jobserver.conf` in the
root can hold the same settings. A flag replaces the value of the file. The
server reads them only at its start.

The server never deletes the jobs of `failed/`.

## Submit a job

```sh
atama jobserver submit <job.md> --at <time> [--workdir <dir>] [--max-time <duration>] \
  [--max-restarts <n>] [--on-failed-job <value>]
```

- `--at` is required: `now`, a local time as `"2026-12-14 02:00"`, or a time
  with an offset as `2026-12-14T02:00:00+01:00`. A time in the past is due
  at once.
- `--workdir` is the directory in which the job runs. The default is the
  current directory. The relative paths in the job file start there.
- `--max-time` is the time limit of the whole job, as `90s`, `20m` or `2h`. It
  counts from the first start, with each restart and the second attempt. At
  the limit, the server stops the job, and the job goes to `failed/` with
  `timed_out: true`. The default is no limit.
- `--max-restarts` is the most restarts after the process of the job is lost.
  The default is 3. Give 0 for a job that must not start again.
- `--on-failed-job` replaces the value of the server for this job. Give
  `ignore` for a job that must not run twice, for example one that sends an
  email.

`submit` makes sure that the job file is valid, copies it, and prints only
the job ID on stdout. Warnings go to stderr. A later change of your job file
does not change the job in the queue.

The ID comes from the title of the job, `# <title>`: the first 5 words, in
lowercase, with only ASCII letters and digits, joined with `-`. For example,
`# Fix the tests` gives `fix-the-tests`. If a pending or running job has the
ID, the new job gets `-2`, `-3` and so on. After a job ends, a new job can
get the same ID.

A job waits if `max_jobs_running` jobs already run. The jobs start in the
order of their trigger times.

A job has no terminal and no stdin. An agent action with `on_ask=prompt`
denies each tool call that needs approval. Use `on_ask=judge` or
`autonomy=no_ask` in the job file, if the user agrees.

The queue has no recurring jobs. Call `submit` from `cron` or `launchd`.

## See the queue

```sh
atama jobserver list                 # all groups
atama jobserver list --schedule      # only the pending jobs, in order
atama jobserver list --limit 50      # more ended jobs (default 10 per folder)
atama jobserver list --json
```

`list` shows the server, its settings, and the jobs of each folder. A pending
job with an error shows the reason in place of its trigger time, and it
never starts. In the JSON, the reason is in `problem`.

```sh
atama jobserver list --json | jq -r '.server.running'
atama jobserver list --json | jq -r '.pending[] | select(.problem) | "\(.id): \(.problem)"'
atama jobserver list --json | jq -r '.failed[] | "\(.id) exit \(.exit_code)"'
```

The settings in `list` come from `jobserver.conf`. They do not show the
flags of the running server. The first line of each start in
`jobserver.log` shows the real values.

## See what the running jobs do

```sh
atama jobserver ps                   # the task and the action of each job
atama jobserver ps <id> --tree       # all tasks and actions of one job
atama jobserver ps <id> --json
atama jobserver ps <id> --watch --interval 5    # blocks until the job ends
```

`ps <id>` gives exit status 1 if the job does not run, and the error names
its folder. The exit status is 2 if no job has the ID.

## Read a log

```sh
atama jobserver logs <id>            # the full log
atama jobserver logs <id> --tail 50
atama jobserver logs <id> --all      # list each log of this ID, print none
atama jobserver logs <id> -f         # blocks until the job ends
```

The log has stdout and stderr of the job, and lines of the server that start
with `atama jobserver:`. All attempts and restarts of a job are in one log.
If more than one job has the ID, `logs` takes the running one, then the
pending one, then the newest that ended.

## Get the summary of a job

```sh
atama jobserver summary <id>         # tables for a person
atama jobserver summary <id> --json  # all details for a script
```

`summary` adds up all runs of a job, with each retry and each restart: the
time, the CPU time, the tokens, the cost, the models, the tool calls and the
failures. It also works for a running job, and without a server. If more than
one job has the ID, it takes the same job as `logs`.

```sh
s=$(atama jobserver summary <id> --json)
jq '{state, wall_s, tokens, cost_usd}' <<<"$s"
jq '.models' <<<"$s"
jq '.tool_calls.by_tool' <<<"$s"
jq -r '.failures[] | "\(.time) \(.task) \(.kind): \(.error)"' <<<"$s"
# The time, the tokens and the tool calls of each task
jq -r '.runs[].tasks[] | "\(.id): \(.elapsed_s)s \(.tokens) \(.tool_calls.calls)"' <<<"$s"
```

The exit status is 0 if the job exists, also for a failed job, and 2 if no job
has the ID. Read `state` for the result. A job in `done/` can have `failures`,
for example from an attempt before a retry.

## Wait for a job

`logs -f` waits until the job ends. The exit status is the result: 0 for
`done/`, 1 for `failed/` or `cancelled/`, and 2 if no job has the ID.

```sh
atama jobserver logs "$id" -f; echo "result: $?"
```

It also waits for a pending job. If no server runs, it prints a warning and
waits without end. So make sure first that a server runs. For a job that
takes longer than the time limit of your tool, run this in the background,
or look at `ps <id>` from time to time.

## Cancel a job

```sh
atama jobserver cancel <id>            # waits for at most 30 seconds
atama jobserver cancel <id> --no-wait  # only asks for the cancel
```

A pending job goes to `cancelled/` at once. A running job gets `SIGTERM`, and
goes to `cancelled/` when it ends. A cancelled job never runs again. `cancel`
also works if no server runs.

| Exit status | Meaning |
| --- | --- |
| 0 | The job is in `cancelled/`. With `--no-wait`, the request is made. |
| 1 | The job already ended, or it did not stop in 30 seconds. |
| 2 | No job has the ID. |

After a timeout, the request stays, and the server finishes the cancel
later.

`cancel` takes one ID. To cancel all pending jobs, first show the list to
the user, and then run:

```sh
atama jobserver list --json | jq -r '.pending[].id' |
  while IFS= read -r id; do atama jobserver cancel "$id"; done
```

## Stop the server

```sh
atama jobserver stop
```

`stop` cancels the running jobs, waits for them, and then stops the server.
It can take up to 40 seconds. The pending jobs stay in the queue, and the
next server starts them. The cancelled jobs do not run again. To keep the
work of the running jobs, wait until `ps` shows no job before you run
`stop`. A pending job that becomes due can start in this time.

If no server runs, `stop` gives exit status 1.

## A job that fails

A job fails if its exit status is not 0. Then `on_failed_job` decides:

- `ignore`: the job goes to `failed/`.
- `retry`: the job runs again at once, and keeps its place.
- `requeue`: the job goes back to `pending/`, behind the jobs that are due.

A job gets at most one second attempt. Each attempt runs the whole job
again, from its first task. A job that cannot start, for example because its
`workdir` is missing, goes to `failed/` at once. A job that used its
`--max-time` also gets no second attempt, and `list` shows `timed out`.

To find the reason, do these steps:

1. Run `atama jobserver summary <id> --json | jq .failures`. It has the task,
   the action and the error of each failure.
2. If this is not enough, run `atama jobserver logs <id> --tail 80`. A failed
   task and its error are near the end.
3. If the log has only a line of the server, read the event in
   `jobserver.log` in the root.
4. Correct the cause: the job file, `workdir`, or the environment of the
   server.

To run an ended job again, submit its file from the ended folder. First read
the old `workdir` from its status file. `submit` does not keep it, and it
does not keep the other options:

```sh
root=~/.atama/jobserver
base=20261214-fetch-weather-report          # from `logs <id> --all`
dir=$(jq -r .workdir "$root/failed/$base.status.json")
atama jobserver submit "$root/failed/$base.md" --at now --workdir "$dir"
```

## A job that does not start

| What you see | Cause | What to do |
| --- | --- | --- |
| `list` says "not running" | No server runs for this root. | Start the server. |
| The job is due, but stays pending | `max_jobs_running` jobs already run. | Wait, or restart the server with a higher value. |
| An error in place of the trigger time | The schedule file or the name is wrong. | Correct the file. The server reads it again at each look. |
| The job is not in the list | Another root, or more than 10 ended jobs. | Look at `--root` and `--limit`. |

## Change a pending job

To change the trigger time, edit `at:` in `pending/<id>.schedule`. The
server reads the file again at each look. The same file holds `max_time`,
`max_restarts` and `args`. `submit` has no flag for `args`. See
[references/root-files.md](references/root-files.md).

To change the tasks of a pending job, cancel it, and submit the new file.

## A server that stopped

After a crash of the server, its jobs run on. Start the server again with the
same root. It continues to watch each job that still runs. It starts each
lost job again from the first task, at most 3 times by default. A lost job
is a job whose process is gone and that did not succeed. If the jobs must
not run twice, start the server with `--ignore-failed-jobs`.
