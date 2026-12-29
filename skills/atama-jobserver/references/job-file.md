# A small job file

A job is a markdown file with one title, and one `##` heading for each task.
The tasks run in order. If a task fails, the next tasks do not run.

```markdown
# Nightly report

Counts the source files and writes a report.

## Count the files

- actions:
  - bash bash count.sh
  - write_file output/count.txt

## Show the report

- actions:
  - read_file output/count.txt
```

The title makes the job ID, here `nightly-report`.

Each action gets the output of the action before it as its input. These
actions need no model:

| Action | What it does |
| --- | --- |
| `bash <command> [args...]` | Runs one command. The input goes to its stdin. |
| `write_file <path>` | Writes the input to a file. |
| `read_file <path>` | Reads a text file. |
| `download <url> ...` | Downloads a file. If the name exists, the new file gets a number, as in `report-2.pdf`. |
| `api_call <verb> <url> ...` | Sends an HTTP request. |

`bash` does not read its arguments as shell syntax. Pipes, `&&`, `$VAR` and
quotes do not work on the action line. Put such commands into a script, and
run the script, as in `bash bash count.sh`.

Relative paths start at the `workdir` of the job, not at the directory of the
job file. So the script `count.sh` must be in the `workdir`.

A job can run twice, after a retry or after a crash of the server. To skip a
task whose result exists, add a `skip_if` line before its actions:

```markdown
## Count the files

- skip_if: exist(output/count.txt)
- actions:
  - bash bash count.sh
  - write_file output/count.txt
```

A task can also have `- if_fail: retry=2`, which runs the failed task again
at most 2 times.

Before you submit a job, make sure that it is valid. This command runs no
action:

```sh
atama run report.md --dry-run
```
