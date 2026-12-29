# The files of the root

```text
<root>/
├── jobserver.conf     the settings of the server (optional)
├── jobserver.lock     the lock and the PID of the server
├── jobserver.log      the events of the server
├── pending/           <id>.md and <id>.schedule
├── running/           also <id>.log, <id>.pid and <id>.status.json
├── done/              <yyyymmdd>-<id>.md, with its other files
├── failed/            the same names
├── cancelled/         the same names
└── runs/<id>/<run id>/  state.json, events.jsonl, and summary.json after the end
```

The date in a name is the end date. A second job with the same name gets
`_2`, then `_3`.

## The schedule file

`pending/<id>.schedule` has one `<key>: <value>` on each line. A line that
starts with `#` is a comment.

```text
at: 2026-12-14 02:00
workdir: /Users/me/code/reports
max_restarts: 3
max_time: 2h
on_failed_job: retry
args: --debug --keep-runs 5
```

| Key | Default | Meaning |
| --- | --- | --- |
| `at` | required | The trigger time, in the formats of `submit --at`. |
| `workdir` | the directory of the server | An absolute path. |
| `max_restarts` | `3` | The most restarts after a lost process. |
| `max_time` | no limit | The time limit of the job from its first start, as `90s`, `20m` or `2h`. |
| `on_failed_job` | the value of the server | `ignore`, `retry` or `requeue`. |
| `args` | none | More flags for `atama run`: `--debug`, `--keep-runs <n>` or `--dry-run`. |

`submit` has no flag for `args`. To set it, do these steps:

1. Submit the job with a trigger time that is far enough in the future.
2. Add the line to `pending/<id>.schedule`.
3. Change `at:` to the real trigger time.

Do not use `--at now` for this, because the server can start the job before
you change the file.

## The settings of the server

`jobserver.conf` has the same format. The server reads it only at its start.
An unknown key or a wrong value stops the start.

```text
poll: 1s
max_jobs_running: 2
ignore_failed_job: false
on_failed_job: ignore
clean_done_job: 30d
clean_cancelled_job: never
```

The key is `ignore_failed_job`, but the flag of `start` is
`--ignore-failed-jobs`.

## The JSON of `list` and `ps`

`list --json` has `root`, `server` (`running`, `pid`, `since`), `settings`,
and one list for each folder: `running`, `pending`, `done`, `failed` and
`cancelled`. `ps --json` has `root`, `time` and `running`.

Each job has these fields. A field without a value is `null`:

| Field | Meaning |
| --- | --- |
| `id`, `title`, `folder`, `file` | The job and its file. |
| `problem` | The reason why a pending job cannot start. |
| `trigger_at`, `started_at`, `ended_at` | Times with an offset. `started_at` is the last start. |
| `first_started_at` | The first start, from which `max_time` counts. |
| `elapsed_s` | The seconds that the job ran. |
| `exit_code` | `null` if the job runs, or if a new server took over the job. |
| `starts` | The starts in this attempt: 1, and 1 more for each restart. |
| `attempt` | 2 after a retry or a requeue, else 1. |
| `requeued_at`, `cancelled_at` | The time of the requeue or the cancel. |
| `was` | `pending` or `running`: the state of the job at its cancel. |
| `timed_out` | `true` if the job failed because it used its `max_time`. |
| `pid` | The process of the job. |

`ps --json` adds `task`, `action` and `run`, the full state of the run.

The status file `<id>.status.json` has most of these fields, and also
`workdir`, `state_dir`, `run_ids` and `requeue_wait_s`, the seconds in
`pending/` after a requeue.

`atama status` also shows a run of a job, if you give it the state directory:

```sh
ATAMA_STATE_DIR=<root>/runs/<id> atama status --tree
```

For the totals of a job, use `atama jobserver summary <id> --json` (see
[summary-json.md](summary-json.md)). `summary.json` in a run directory has only
that run.

## Recovery

At its start, the server looks at each job in `running/`:

1. If its process still runs, the server watches it until it ends.
2. If its process is gone and the run succeeded, the job goes to `done/`.
3. If it has a cancel request, it goes to `cancelled/`.
4. If it used its `max_time`, it goes to `failed/`.
5. Else, the server starts the job again from the first task, at most
   `max_restarts` times. With `--ignore-failed-jobs`, the job goes to
   `failed/`.

## Changes by hand

Use the commands when they can do the work. These changes are safe:

- Edit `pending/<id>.schedule`.
- Delete the files of a job in `done/`, `failed/` or `cancelled/`. Ask the
  user first.
- Put a job into `pending/` yourself. Write `<id>.md` first, with the ID of
  its title as its name. Write `<id>.schedule` last.

Do not change the files in `running/`, and do not delete `jobserver.lock`.
