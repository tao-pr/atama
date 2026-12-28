# Sample job server root

This directory is a job server root with sample jobs in each state. Use it
to try the read-only commands of the job server without a running server.

| Folder     | Jobs                                                      |
| ---------- | --------------------------------------------------------- |
| `pending/` | `weekly-report` and `clean-temp-files`, due in 2099       |
| `running/` | `build-docs-site` and `run-test-matrix`, with parallel actions |
| `done/`    | `nightly-backup-check`, and `sync-photo-archive`, which failed once |
| `failed/`  | `fetch-weather-report`, exit status 1                     |
| `cancelled/` | `export-user-data`, cancelled while it ran              |

`sync-photo-archive` ran on a server with `--on-failed-job retry`. Its
first attempt failed, and its second attempt succeeded. Its status file has
`attempt: 2` and two run IDs, and its log has both attempts. The script of
the job is `jobs/scripts/fail_once.sh`.

`atama jobserver cancel export-user-data` stopped the job
`export-user-data`. Its status file has `cancelled_at`, the time of the
cancel, and `was: running`. The exit code 143 is 128 and the number of
`SIGTERM`, 15.

`runs/` holds the run directories of the jobs, the same `state.json` that
`atama status` reads. `jobserver.conf` sets `poll` and `max_jobs_running`.

Run these commands from the root of the project:

```sh
cargo run -- jobserver ps --root jobs/server-sample
cargo run -- jobserver ps --root jobs/server-sample --tree
cargo run -- jobserver list --root jobs/server-sample
cargo run -- jobserver logs --root jobs/server-sample fetch-weather-report
cargo run -- jobserver logs --root jobs/server-sample sync-photo-archive
cargo run -- jobserver logs --root jobs/server-sample export-user-data
cargo run -- jobserver summary --root jobs/server-sample sync-photo-archive --json
```

The running jobs have the PID 1. Process 1 always exists, so `ps` shows the
two jobs as running, and their elapsed time grows. A real server started
these jobs, and the sample keeps their files.

Do not start a server on this directory. The server changes the files of
the root. It restarts the running jobs, because PID 1 is not their process,
and it deletes the done and cancelled jobs after 30 days. When it stops, it
cancels its running jobs. To start a server, copy the
sample first:

```sh
cp -R jobs/server-sample /tmp/server-sample
cargo run -- jobserver start --root /tmp/server-sample
```

The sample jobs use only `bash echo`, `bash sleep`, `read_file` and
`fail_once.sh`, in the working directory `/tmp`.
