```config
claude-haiku: model=claude-haiku-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY
claude-sonnet: model=claude-sonnet-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY
```

# Approve the changes

Searches the web for news about Rust, and then two agents change the
downloaded search results. Each change waits for your approval on the
terminal. The first agent is an OpenAI compatible `coder` agent. The second
agent is a Claude Managed Agent (`agent:claude-agent`) with local tools.
Needs `TAVILY_API_KEY` and `CLAUDE_API_KEY`. Every file goes into
`./output/approval/`.

Run the job in a terminal, because each agent asks `allow? [y/N]` before a
call that can change a file. Type `y` to let the call run. Any other answer
denies the call, and the agent gets the reason. If stdin is not a terminal,
for example in CI, Atama denies each of these calls, and the checks after
the agents fail.

```bash
cargo run -- --dry-run jobs/sample_approval.md
cargo run -- jobs/sample_approval.md
```

## Prepare

The step removes the files of an earlier run.

- actions:
  - bash mkdir -p ./output/approval
  - bash rm -f ./output/approval/search.json

## Search

Tavily searches the web. The output is the Tavily response JSON, with a
short text of each page.

- actions:
  - websearch max_results=5 topic="Rust programming language news this month"
  - write_file ./output/approval/search.json

## Trim the Results

The `coder` agent rewrites `search.json` in place, and keeps only the
fields that the next step needs. Its only tool is `bash`, which is not
read-only. With `autonomy=ask_if_risky`, each `bash` command waits, and
`on_ask=prompt` asks you on the terminal. The `bash` action after the agent
runs `jobs/scripts/check_search_json.py`. It makes sure that the file is
still valid JSON, with only the fields of the task.

- actions:
  - agent:coder
    - model=claude-haiku
    - autonomy=ask_if_risky
    - on_ask=prompt
    - max_steps=6
    - token_budget=50_000
    - task=The file ./output/approval/search.json is the JSON response of a
      web search. Rewrite the file in place with one bash command that runs
      python3. Keep only the "query" field and the "results" list. In each
      result, keep only "title", "url" and "content". Do not print the
      file. When you are done, reply with one sentence.
  - bash python3 ./jobs/scripts/check_search_json.py trimmed ./output/approval/search.json

## Add Takeaways

The Claude agent reads the trimmed file with the local `read_file` tool,
and writes it back with a "takeaway" in each result with the local
`write_file` tool. With `autonomy=ask_if_risky`, `read_file` runs without
approval, because it is read-only. Each `write_file` call waits, and
`on_ask=prompt` asks you on the terminal. The success check runs
`jobs/scripts/check_search_json.py` on this machine. It makes sure that each
result has a takeaway and keeps its other fields. If it fails, the agent
gets the error and tries again, 3 turns at most.

The agent has no native tools, so it cannot run commands or read pages in
its cloud container.

- actions:
  - agent:claude-agent
    - model=claude-sonnet
    - local_tools=read_file, write_file
    - autonomy=ask_if_risky
    - on_ask=prompt
    - success_check=python3 ./jobs/scripts/check_search_json.py takeaways ./output/approval/search.json
    - max_time=10m
    - max_cost_usd=0.50
    - token_budget=100_000
    - task=Read ./output/approval/search.json with the read_file tool. It is
      a list of web search results about Rust. Add a "takeaway" field to
      each result: one sentence on what the result means for a Rust
      developer, from its title and content only. Keep all the other
      fields unchanged. Write the whole JSON value back to
      ./output/approval/search.json with the write_file tool. Then reply
      with the number of results that you changed.
