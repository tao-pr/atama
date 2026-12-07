```config
mini-inkling: model=inkling-2-mini:26b-a5b, base_url=http://mini2026.local:11434/v1, api_key=KUTI_API_KEY, token_budget=150_000
```

```loop:until-done
max_rounds: 30
max_time: 3h
success_check: python3 ./jobs/scripts/check_spheres_html.py ./output/autonomous-html-render/long_spheres.html
max_stalls: 3
on_stall: continue
total_token_budget: 2_000_000
pause: 5s
handoff: summary
```

# Sample autonomous loop: render HTML graphics

Two `autonomous` agents get the same task from
`jobs/tasks/rotating_spheres_task.md`: write one self-contained HTML file
that renders rotating x, y and z axes with random spheres of different
colors and sizes. The file must not load other files or images. A fixed
script, `jobs/scripts/check_spheres_html.py`, runs 20 static checks on the
file. If `node` is installed, the script also makes sure that the syntax
of each inline script is valid. The checks cannot see the page, so open
each file in a browser to see the result. The two agents differ only in
their loop:

- The normal loop is the iterations of one `autonomous` run. It has 3
  iterations at most, all in one conversation, so the model sees all of
  its earlier messages. It writes `normal_spheres.html`.
- The long loop is `loop=until-done`. Each round is a new run with a
  fresh context and a handoff, a short text about the earlier rounds. The
  rounds go on until the checker passes, or until 30 rounds or 3 hours.
  It writes `long_spheres.html`.

The last task prints the score of each HTML file and the diff of the two
files. Every file goes into `./output/autonomous-html-render/`.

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
- `pause: 5s` gives the model server a short rest between two rounds.
- `handoff: summary` asks the model for a summary of a round that stops at
  a limit.

Each round also has the limits of the action: `max_iterations=2`,
`max_time=15m` and the 150,000 tokens of the profile. The action sets
`max_context=12000`, so a round that fills its context ends with a
handoff, and the next round starts fresh.

Prerequisites:

- macOS, because `protect=` uses `sandbox-exec`.
- Ollama on `mini2026.local:11434` with `inkling-2-mini:26b-a5b`. To
  download the model, run `ollama pull inkling-2-mini:26b-a5b` on that
  host. Atama sends its requests to the OpenAI compatible endpoint,
  `http://mini2026.local:11434/v1/chat/completions`.
- The API key of the server in the `KUTI_API_KEY` environment variable.
  The server rejects a request without the key.
- `python3`.

The agents run commands with your permissions. Run the job only in a
directory that you trust. Only one long loop can run in a working
directory at a time.

To run the job, and to watch the rounds in a second terminal:

```bash
cargo run -- jobs/sample_autonomous_loop_render_html_graphics.md

# In a second terminal
cargo run -- status --tree --watch
```

The handoff of each round is in the run directory, as
`.atama/runs/<run id>/handoff-<task>-<action>-<round>.md`.

## Prepare

Delete the files of an earlier run, and make the output directory again.

- actions:
  - bash rm -rf ./output/autonomous-html-render
  - bash mkdir -p ./output/autonomous-html-render

## Normal loop

One `autonomous` run with at most 3 iterations. A failed check goes back
to the model as a message in the same conversation. If the file does
not pass after 3 iterations, the task fails, and the job goes on.

`read_file` gives the task file to the agent as its input. Both loops read
the same file, so only the path of the HTML file differs.

- actions:
  - read_file ./jobs/tasks/rotating_spheres_task.md
  - agent:autonomous
    - model=mini-inkling
    - max_iterations=3
    - max_time=5m
    - max_steps=30
    - success_check=python3 ./jobs/scripts/check_spheres_html.py ./output/autonomous-html-render/normal_spheres.html
    - protect=./jobs/scripts
    - guardrails=Write files only in ./output/autonomous-html-render/.
    - task=Write the HTML file ./output/autonomous-html-render/normal_spheres.html that the
      input describes. To test it, run
      python3 ./jobs/scripts/check_spheres_html.py ./output/autonomous-html-render/normal_spheres.html
      and fix each failure that it prints.

## Long loop

The same task, in rounds of `loop=until-done`. Each round is a new
`autonomous` run with at most 2 iterations. Its input is the task file
and the handoff of the earlier rounds. It also sees the files that they
wrote.

- begin_if: prev task succeed or fail
- actions:
  - read_file ./jobs/tasks/rotating_spheres_task.md
  - agent:autonomous
    - model=mini-inkling
    - loop=until-done
    - max_iterations=2
    - max_time=15m
    - max_steps=30
    - max_context=12000
    - success_check=python3 ./jobs/scripts/check_spheres_html.py ./output/autonomous-html-render/long_spheres.html
    - protect=./jobs/scripts
    - guardrails=Write files only in ./output/autonomous-html-render/.
    - task=Write the HTML file ./output/autonomous-html-render/long_spheres.html that the
      input describes. To test it, run
      python3 ./jobs/scripts/check_spheres_html.py ./output/autonomous-html-render/long_spheres.html
      and fix each failure that it prints.

## Compare

Print the score of each HTML file, and the diff of the two files. This task
runs also if a loop failed, so that you can see how far each loop got.

- begin_if: prev task succeed or fail
- actions:
  - bash ./jobs/scripts/compare_loops.sh ./jobs/scripts/check_spheres_html.py ./output/autonomous-html-render/normal_spheres.html ./output/autonomous-html-render/long_spheres.html
  - write_file ./output/autonomous-html-render/compare.txt
