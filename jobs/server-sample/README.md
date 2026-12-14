# Sample job server root

This directory is a job server root with sample jobs in each state. Use it
to try the read-only commands of the job server without a running server.

| Folder     | Jobs                                                      |
| ---------- | --------------------------------------------------------- |
| `pending/` | `weekly-report` and `clean-temp-files`, due in 2099       |
| `running/` | `build-docs-site` and `run-test-matrix`, with parallel actions |
| `done/`    | `nightly-backup-check`                                    |
| `failed/`  | `fetch-weather-report`, exit status 1                     |

`runs/` holds the run directories of the jobs, the same `state.json` that
`atama status` reads. `jobserver.conf` sets `poll` and `max_jobs_running`.

Run these commands from the root of the project:

```sh
cargo run -- jobserver ps --root jobs/server-sample
cargo run -- jobserver ps --root jobs/server-sample --tree
cargo run -- jobserver list --root jobs/server-sample
cargo run -- jobserver logs --root jobs/server-sample fetch-weather-report
```

The running jobs have the PID 1. Process 1 always exists, so `ps` shows the
two jobs as running, and their elapsed time grows. A real server started
these jobs, and the sample keeps their files.

Do not start a server on this directory. The server changes the files of
the root. It restarts the running jobs, because PID 1 is not their process,
and it deletes the done jobs after 30 days. To start a server, copy the
sample first:

```sh
cp -R jobs/server-sample /tmp/server-sample
cargo run -- jobserver start --root /tmp/server-sample
```

The sample jobs use only `bash echo`, `bash sleep` and `read_file`, in the
working directory `/tmp`.
