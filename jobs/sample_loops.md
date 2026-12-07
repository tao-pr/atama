```config
local-qwen2: model=qwen2.5-coder:3b, base_url=http://localhost:11434/v1, token_budget=60000
```

```loop:until-done
max_rounds: 30
max_time: 3h
success_check: python3 ./jobs/scripts/check_toolkit.py ./output/loops/long_toolkit.py
max_stalls: 3
on_stall: continue
total_token_budget: 2_000_000
pause: 5s
handoff: summary
```

# Normal loop and long loop

Two `autonomous` agents get the same hard task: write a small Python
module with five functions and their edge cases. A fixed script,
`jobs/scripts/check_toolkit.py`, runs 30 cases on the module. The two
agents differ only in their loop:

- The normal loop is the iterations of one `autonomous` run. It has 3
  iterations at most, all in one conversation, so the model sees all of
  its earlier messages. It writes `normal_toolkit.py`.
- The long loop is `loop=until-done`. Each round is a new run with a
  fresh context and a handoff, a short text about the earlier rounds. The
  rounds go on until the checker passes, or until 30 rounds or 3 hours.
  It writes `long_toolkit.py`.

The last task prints the score of each module and the diff of the two
files. Every file goes into `./output/loops/`.

The configuration of the long loop is in the ```` ```loop:until-done ````
block:

- `success_check:` ends the loop when the checker passes.
- `max_rounds:` and `max_time:` stop the loop if the model never finishes.
- `max_stalls: 3` with `on_stall: continue` counts the rounds without
  progress, but does not stop the loop. After a stall, the handoff tells
  the model to try a different approach. The `output/` directory is in
  `.gitignore`, so in this repository only a change of the checker output
  counts as progress.
- `total_token_budget:` limits the tokens of all rounds together.
- `pause: 5s` gives the local server a short rest between two rounds.
- `handoff: summary` asks the model for a summary of a round that stops at
  a limit.

Each round also has the limits of the action: `max_iterations=2`,
`max_time=15m` and the 60,000 tokens of the profile. The action sets
`max_context=12000`, so a round that fills its context ends with a
handoff, and the next round starts fresh.

Prerequisites:

- macOS, because `protect=` uses `sandbox-exec`.
- Ollama on `localhost:11434` with `qwen2.5-coder:3b`. To download the
  model, run `ollama pull qwen2.5-coder:3b`.
- `python3`.

The agents run commands with your permissions. Run the job only in a
directory that you trust. Only one long loop can run in a working
directory at a time.

To run the job, and to watch the rounds in a second terminal:

```bash
cargo run -- jobs/sample_loops.md

# In a second terminal
cargo run -- status --tree --watch
```

The handoff of each round is in the run directory, as
`.atama/runs/<run id>/handoff-<task>-<action>-<round>.md`.

## Prepare

Delete the files of an earlier run, and make the output directory again.

- actions:
  - bash rm -rf ./output/loops
  - bash mkdir -p ./output/loops

## Normal loop

One `autonomous` run with at most 3 iterations. A failed check goes back
to the model as a message in the same conversation. If the module does
not pass after 3 iterations, the task fails, and the job goes on.

- actions:
  - agent:autonomous
    - model=local-qwen2
    - max_iterations=3
    - max_time=10m
    - max_steps=30
    - success_check=python3 ./jobs/scripts/check_toolkit.py ./output/loops/normal_toolkit.py
    - protect=./jobs/scripts
    - guardrails=Write files only in ./output/loops/.
    - task=Write the Python module ./output/loops/normal_toolkit.py with
      these five functions. Use only the standard library.
      1. to_roman(n) returns the Roman numeral of n as a string, for n from
      1 to 3999. Other values raise ValueError.
      2. from_roman(s) returns the integer of a Roman numeral. It raises
      ValueError for an empty string, for other letters, and for a numeral
      that is not in the standard form, for example IIII or IC.
      3. slugify(text) returns the text in lower case, with each run of
      characters that are not ASCII letters or digits replaced by one
      hyphen, and no hyphen at the start or the end.
      4. parse_duration(text) returns the seconds of a duration such as
      90s, 1h30m or 2h5s. The units are h, m and s, in this order, each
      at most once. Other text, also an empty string, raises ValueError.
      5. wrap(text, width) returns a list of lines. Each line has whole
      words, separated by one space, and is at most width characters
      long. A word longer than width is cut into parts of width
      characters. An empty text gives an empty list.
      To test the module, run
      python3 ./jobs/scripts/check_toolkit.py ./output/loops/normal_toolkit.py
      and fix each failure that it prints.

## Long loop

The same task, in rounds of `loop=until-done`. Each round is a new
`autonomous` run with at most 2 iterations. It starts with the task, the
handoff of the earlier rounds, and the files that they wrote.

- begin_if: prev task succeed or fail
- actions:
  - agent:autonomous
    - model=local-qwen2
    - loop=until-done
    - max_iterations=2
    - max_time=15m
    - max_steps=30
    - max_context=12000
    - success_check=python3 ./jobs/scripts/check_toolkit.py ./output/loops/long_toolkit.py
    - protect=./jobs/scripts
    - guardrails=Write files only in ./output/loops/.
    - task=Write the Python module ./output/loops/long_toolkit.py with
      these five functions. Use only the standard library.
      1. to_roman(n) returns the Roman numeral of n as a string, for n from
      1 to 3999. Other values raise ValueError.
      2. from_roman(s) returns the integer of a Roman numeral. It raises
      ValueError for an empty string, for other letters, and for a numeral
      that is not in the standard form, for example IIII or IC.
      3. slugify(text) returns the text in lower case, with each run of
      characters that are not ASCII letters or digits replaced by one
      hyphen, and no hyphen at the start or the end.
      4. parse_duration(text) returns the seconds of a duration such as
      90s, 1h30m or 2h5s. The units are h, m and s, in this order, each
      at most once. Other text, also an empty string, raises ValueError.
      5. wrap(text, width) returns a list of lines. Each line has whole
      words, separated by one space, and is at most width characters
      long. A word longer than width is cut into parts of width
      characters. An empty text gives an empty list.
      To test the module, run
      python3 ./jobs/scripts/check_toolkit.py ./output/loops/long_toolkit.py
      and fix each failure that it prints.

## Compare

Print the score of each module, and the diff of the two files. This task
runs also if a loop failed, so that you can see how far each loop got.

- begin_if: prev task succeed or fail
- actions:
  - bash ./jobs/scripts/compare_loops.sh ./output/loops/normal_toolkit.py ./output/loops/long_toolkit.py
  - write_file ./output/loops/compare.txt
