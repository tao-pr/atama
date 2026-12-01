# Long running sample

Simulates a long job, so that you can try `atama status`. Each step only
waits, with `jobs/scripts/slow_step.sh`, and prints a start line and a done
line. The job needs no model, no API key and no network. It takes about
100 seconds. Every file goes into `./output/long_running/`.

The job has each kind of progress that `atama status` shows:

- tasks that run one after the other, with more than one action,
- a `foreach` action that runs once for each item,
- parallel actions, at most 2 at the same time,
- a flaky task that fails once and succeeds at its retry,
- a task that the job skips, because its `begin_if` is not met.

Run the job from the root of the project, and watch it in a second
terminal, in the same directory:

```bash
cargo run -- jobs/sample_long_running.md

# In a second terminal
cargo run -- status --tree --watch
```

To run the whole job in a few seconds, for example to test it, set
`SLOW_STEP_SECONDS=0`. Then each step waits 0 seconds.

## Prepare

Delete the output of an earlier run, and make the output directory again.
The marker file of the flaky task is in this directory, so the flaky task
fails again at its first try.

- actions:
  - bash rm -rf ./output/long_running
  - bash mkdir -p ./output/long_running

## Download

Two slow actions, one after the other.

- actions:
  - bash ./jobs/scripts/slow_step.sh 15 download
  - bash ./jobs/scripts/slow_step.sh 10 unpack

## Process items

Print four items, one on each line. `foreach` then runs the slow step once
for each item, with the item on stdin. The label `-` tells the script to
read the label from stdin.

- actions:
  - bash printf %s\n alpha beta gamma delta
  - foreach bash ./jobs/scripts/slow_step.sh 8 -

## Checks

Three actions in parallel, at most 2 at the same time. `docs` waits until
`lint` ends, and then runs while `test` still runs.

- actions-parallel:max=2
  - bash ./jobs/scripts/slow_step.sh 10 lint
  - bash ./jobs/scripts/slow_step.sh 20 test
  - bash ./jobs/scripts/slow_step.sh 8 docs

## Upload

A flaky task. `fail_once.sh` fails at the first try, so the task fails,
and its `retry=2` hook runs it again. The second try succeeds, so the task
has 2 attempts.

- actions:
  - bash ./jobs/scripts/slow_step.sh 6 upload
  - bash ./jobs/scripts/fail_once.sh ./output/long_running/upload.marker
- if_fail: retry=2

## Clean up after a failure

Runs only if `Upload` fails after its retries. In a normal run, the job
skips it.

- begin_if: task(Upload) fail
- actions:
  - bash ./jobs/scripts/slow_step.sh 5 cleanup

## Report

Runs after `Upload` succeeds, and writes the output of its slow step to a
file.

- begin_if: task(Upload) succeed
- actions:
  - bash ./jobs/scripts/slow_step.sh 8 report
  - write_file ./output/long_running/report.txt
