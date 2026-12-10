```config
claude-haiku: model=claude-haiku-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY
openai-sol: model=gpt-6.2-sol, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY
```

```loop:editor
max_rounds: 4
max_time: 10m
success:
  - A beginner who knows only git add and git commit can follow each step.
  - It covers a commit that is not pushed and a commit that is pushed, and it uses git revert for a pushed commit.
  - Each command exists in git, and its flags are correct.
  - A warning that git reset --hard deletes the uncommitted changes comes before that command.
  - It is Markdown with one # heading, and it has 250 words at most.
judge_model: openai-sol
total_token_budget: 150_000
```

# Write a guide with an editor

A small model writes a short guide from rough notes, and a larger model
reviews it, as an editor does. The writer is a `summarizer` agent on Claude
Haiku. The editor is a judge on GPT-6.2 Sol. The notes are in
`jobs/tasks/git_undo_notes.md`, and the guide tells a beginner how to undo
the last git commit. Every file goes into `./output/judge/`.

The `loop=editor` option runs the writer in rounds. After each round, the
judge reads the guide and the `success:` criteria of the loop block
(```` ```loop:editor ````), and replies "pass" or "fail" with a reason.
If the guide fails, the reason goes into the handoff, and the next round
writes the guide again from the notes and the handoff. The loop ends when
the judge accepts the guide:

- `success:` gives the criteria of the judge, one on each line.
- `judge_model: openai-sol` makes the judge a different model from the
  writer. Without it, the writer judges its own work.
- `max_rounds:`, `max_time:` and `total_token_budget:` stop the loop if
  the judge never accepts the guide. The tokens of the judge count in the
  budget too.

The judge sees the task, the criteria and the guide, but not the notes.
So each criterion is something that the judge can make sure of from the
guide alone.

Prerequisites:

- A Claude API key, for the writer:

  ```bash
  export CLAUDE_API_KEY=<your Claude key>
  ```

- An OpenAI API key, for the judge:

  ```bash
  export OPENAI_API_KEY=<your OpenAI key>
  ```

To run the job, and to see the request of each judge and its verdict:

```bash
cargo run -- jobs/sample_judge_loop.md
cargo run -- --debug jobs/sample_judge_loop.md 2> debug.log
```

The handoff of each failed round, with the reason of the judge, is in the
run directory, as `.atama/runs/<run id>/handoff-<task>-<action>-<round>.md`.

## Prepare

Delete the files of an earlier run, and make the output directory again.

- actions:
  - bash rm -rf ./output/judge
  - bash mkdir -p ./output/judge

## Write the guide

`read_file` gives the notes to the writer as its input. The writer turns
them into a guide in each round, until the judge accepts it. `write_file`
saves the accepted guide.

- actions:
  - read_file ./jobs/tasks/git_undo_notes.md
  - agent:summarizer
    - model=claude-haiku
    - loop=editor
    - expertise=git, for beginners
    - max_output=250 words
    - task=Turn these rough notes into a short guide for a developer who is new
      to git: how to undo the last commit. Start with one # heading. Give one
      short section for each case, with the command in a code block. If the
      input has feedback from an editor, fix each point of it.
  - write_file ./output/judge/git_undo_guide.md
