# Actions

This file describes each action of an Atama job and all of its parameters.
For the format of a job file, see [README.md](README.md). For the tools
that the model of an agent can call, see [TOOLS.md](TOOLS.md).

An action is one line in the `- actions:` list of a task. The first word is
the action type, and the other words are its parameters.

Each action gets the output of the action before it as its input. The first
action of a task gets the output of the last task that succeeded. If an
action fails, the task fails, and the next actions of the task do not run.

| Action | What it does | Output |
| --- | --- | --- |
| [`bash`](#bash) | Runs a command in bash. | stdout |
| [`bash-sandbox`](#bash-sandbox) | Runs a command in bash in the macOS sandbox. | stdout |
| [`api_call`](#api_call) | Sends an HTTP request. | The response body |
| [`download`](#download) | Downloads a file. | The file path |
| [`websearch`](#websearch) | Searches the web for one topic with Tavily. | The response JSON, unchanged |
| [`tavily_search`](#tavily_search) | Searches the web with Tavily. | The response JSON, unchanged |
| [`agent:<type>`](#agenttype) | Runs a `coder`, `summarizer` or `autonomous` agent. | The final reply of the model |
| [`read_file`](#read_file) | Reads a text file. | The content of the file, unchanged |
| [`list_files`](#list_files) | Lists the files of a directory. | One path per line |
| [`write_file`](#write_file) | Writes the input to a file. | The input, unchanged |
| [`foreach`](#foreach) | Runs an action once for each input line. | All outputs, one after the other |
| [`mock`](#mock) | Does nothing. | The input, unchanged |
| [`mock fail`](#mock-fail) | Always fails. | None |

## Quotes in parameters

Some actions accept a value in double quotes, so that the value can have
spaces, as in `task="Fix the failing test."`. Inside quotes, `\"` is a quote
and `\\` is a backslash. Atama removes the quotes before it uses the value.

`websearch`, `read_file`, `list_files` and `write_file` accept quotes. The
options of `agent:<type>` also accept them, but do not need them (see
[`agent:<type>`](#agenttype)). The other actions split the line at each space,
and keep quote characters as they are.

## `bash`

```text
bash <command> [args...]
```

Runs a command in bash, in the directory where you start Atama.

| Parameter | Required | Description |
| --- | --- | --- |
| `<command>` | Yes | The command or script to run, as in `npm`. |
| `[args...]` | No | The arguments of the command, in order. |

The input of the action goes to the stdin of the command, and the output is
its stdout. The action fails if the command exits with a status that is not 0,
with the stderr of the command in the error. It also fails if stdout is not
UTF-8 text.

Bash does not read the arguments as shell syntax. For example, in
`bash ls | wc -l`, the command `ls` gets `|`, `wc` and `-l` as arguments. To
use pipes or redirection, put the script in a file and run the file, as in
`bash ./scripts/count.sh`.

```markdown
- actions:
  - bash npm ci
  - bash npm test
```

## `bash-sandbox`

```text
bash-sandbox <command> [args...]
```

Runs a command as [`bash`](#bash) does, but inside the macOS sandbox
(`sandbox-exec`). The parameters, the input and the output are the same as
for `bash`.

The sandbox has these limits:

- The command has no network.
- The command can read and write files only in the working directory.
- The command can read the system directories that programs need, such as `/usr` and `/opt/homebrew`.
- The command cannot run `sudo`, `su` or `login`.
- `PATH` is `/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin`.

The home directory is closed, so programs such as `pyenv` shims do not run.
The action stops if Atama runs as root. The sandbox profile is
`src/actor/bash_sandbox.sb`.

`bash-sandbox` works only on macOS. On other systems, the action fails. A
tool that needs a temporary directory outside the working directory can fail
or print warnings.

```markdown
- actions:
  - bash-sandbox python3 ./scripts/check.py
```

## `api_call`

```text
api_call <verb> <url> [payload=<text>] [input_file=<path>] [auth=bearer:<token>]
```

Sends an HTTP request. The output is the response body.

| Parameter | Required | Description |
| --- | --- | --- |
| `<verb>` | Yes | `GET`, `POST`, `PUT`, `DELETE`, `PATCH` or `HEAD`, in uppercase or lowercase. |
| `<url>` | Yes | The URL of the request. |
| `payload=<text>` | No | The request body. The text cannot have spaces. |
| `input_file=<path>` | No | A file whose content is the request body. |
| `auth=bearer:<token>` | No | Sends the header `Authorization: Bearer <token>`. The log shows the token as `***`. |

The request body is `payload=`, else the content of `input_file=`, else the
input of the action. `GET`, `DELETE` and `HEAD` send no body. The
`Content-Type` is `application/json` for a JSON body, else
`text/plain; charset=utf-8`.

A `HEAD` response has no body, so its output is empty. The action fails if
the server responds with a status that is not 2xx, and the error has the
response body.

Each option can occur only once. An unknown option, or a word without `=`,
stops the job before it starts.

```markdown
- actions:
  - api_call GET http://localhost:8080/pets auth=bearer:secret-token
  - api_call POST http://localhost:8080/pets input_file=./data/pet.json
```

## `download`

```text
download [url] [mime=<type>] [output_dir=<dir>] [auth=bearer:<token>]
         [overwrite=true] [public_only=true] [allow_mime=<types>]
         [max_mb=<n>] [timeout=<duration>] [sandbox=workdir]
```

Sends a `GET` request and saves the response body to a file. The output is
the path of the file.

| Parameter | Required | Description |
| --- | --- | --- |
| `[url]` | No | The URL of the file. The default is the input, which must be one line. |
| `mime=<type>` | No | Sends the header `Accept: <type>`, as in `mime=application/pdf`. |
| `output_dir=<dir>` | No | The directory of the file. The default is `atama/` in the temporary directory of the system. Atama makes the directory if it does not exist. |
| `auth=bearer:<token>` | No | Sends the header `Authorization: Bearer <token>`. The log shows the token as `***`. It needs a URL in the job file. |
| `overwrite=true` | No | Replaces an existing file with the same name. |
| `public_only=true` | No | Allows only `https` on port 443, and only public IP addresses. |
| `allow_mime=<types>` | No | Saves only these types, as in `allow_mime=application/pdf,text/csv`. |
| `max_mb=<n>` | No | Stops at this size. One MB is 1,000,000 bytes. |
| `timeout=<duration>` | No | The most time for the file, as in `60s`. |
| `sandbox=workdir` | No | Saves only in the working directory, but not in `.atama/`. It needs `output_dir=`. |

The name of the file is the last part of the URL path, without the query, or
`download` if the path has no name. The action does not replace a file. If the
name exists, the new file gets a number: `report.pdf`, `report-2.pdf`,
`report-3.pdf`. The output has the name that the file got.

The action fails if the server responds with a status that is not 2xx, or if
an option refuses the file. A failed download leaves no file. With
`overwrite=true`, the old file then stays.

```markdown
- actions:
  - download https://example.com/report.pdf output_dir=./output mime=application/pdf
```

### Downloads from a list

If a model or a person wrote the addresses, use the options that limit the
download:

```markdown
- actions:
  - read_file ./downloads.txt sandbox=workdir
  - foreach max_items=20 on_error=continue download output_dir=./files public_only=true allow_mime=application/pdf,text/csv max_mb=25 timeout=60s sandbox=workdir
  - write_file ./downloads.jsonl sandbox=workdir
```

- `public_only=true` examines the IP address when Atama connects, for the first address and for each redirect. It does not use the proxy variables of the environment, because a proxy hides the address of the server.
- `allow_mime=` compares the header `Content-Type`. If the header is missing or its type is not in the list, Atama saves nothing. If the name of the file does not have an extension of its type, Atama adds one, so `2401.12345` becomes `2401.12345.pdf`.
- `allow_mime=` knows the types of PDF, Word, Excel and PowerPoint files, `text/csv`, `text/plain`, `text/html`, `text/markdown`, `text/xml`, `application/json`, `application/xml`, `application/zip`, `application/gzip`, and GIF, JPEG, PNG, SVG and WebP images. An error in the job file shows the full list.

Atama does not examine the content of the file, so a server can send a wrong
type. The action also does not log in and does not run the scripts of a page.
A server that sends `application/octet-stream` for a PDF file does not pass
`allow_mime=`.

## `websearch`

```text
websearch topic="<text>" [max_results=<n>] [fetch_content=<true|false>] [max_images=<n>] [base_url=<url>]
```

Searches one topic with the
[Tavily search API](https://docs.tavily.com/documentation/api-reference/endpoint/search).
The output is the Tavily response JSON, unchanged, except with `max_images=`.
The action ignores its input and asks no model.

| Parameter | Required | Description |
| --- | --- | --- |
| `topic="<text>"` | Yes | What to search for. |
| `max_results=<n>` | No | The number of results, from 1 to 20. The default is 5. |
| `fetch_content=<true\|false>` | No | If `true`, each result also has its page as markdown, in `raw_content`. The default is `false`. |
| `max_images=<n>` | No | Also asks for images with descriptions, and keeps at most `n` images of the image search, from 1 to 20. The images of the result pages are removed. Without it, the search asks for no images. |
| `base_url=<url>` | No | The server. The default is `https://api.tavily.com`. |

Before you run the action, set your Tavily API key:

```sh
export TAVILY_API_KEY=<your key>
```

Atama reads the key only from `TAVILY_API_KEY`, and it never writes the key
in the log. Each search uses Tavily API credits. If the response is not
complete after 30 seconds, the action fails.

A missing topic, an unknown option or a bad value stops the job before it
starts. With `--debug`, the action writes its options and the response to
stderr. The old name `agent:websearch` is an error.

```markdown
- actions:
  - websearch max_results=5 fetch_content=true topic="latest stable Rust release"
  - write_file ./search.json
```

## `tavily_search`

```text
tavily_search [options...] [query...]
```

Searches the web with the
[Tavily search API](https://docs.tavily.com/documentation/api-reference/endpoint/search).
The output is the Tavily response JSON, unchanged. Each word that is not an
option is a word of the query, and without query words, the input is the
query.

| Parameter | Required | Description |
| --- | --- | --- |
| `[query...]` | No | The words of the query. The default is the input. |
| `max_results=<n>` | No | The most results. |
| `search_depth=<depth>` | No | `basic` or `advanced`. |
| `topic=<topic>` | No | `general`, `news` or `finance`. |
| `include_answer=<value>` | No | `true`, `false`, `basic` or `advanced`. |
| `include_raw_content=<value>` | No | `true`, `false`, `markdown` or `text`. |
| `base_url=<url>` | No | The server. The default is `https://api.tavily.com`. |

If you do not set an option, Tavily uses its default. The action needs
`TAVILY_API_KEY`, and it has the same time limit of 30 seconds, as
[`websearch`](#websearch) does.

The action reads its options when it runs, not when the job starts. It
fails if an option has no value or is set twice, if `max_results` is not a
number, or if the query is empty. A word with an unknown key, as in
`lang=en`, is a word of the query.

```markdown
- actions:
  - tavily_search max_results=3 topic=news latest stable Rust release
  - bash jq -r .results[].url
```

## `agent:<type>`

```text
agent:<type>
  - model=<profile>
  - <key>=<value>
  - ...
```

Sends a task to a chat model and runs the tools that the model asks for. The
first reply without a tool call is the output. The type is `coder`,
`summarizer` or `autonomous`.

The model must support tool calls, on a server with an OpenAI compatible
`/chat/completions` endpoint, such as OpenAI, Ollama, vLLM or LM Studio. To
set up the model, see [MODEL_PROFILE.md](MODEL_PROFILE.md).

The options are a list under the action, one `- <key>=<value>` bullet on
each line, indented more than the action. An option on the line of the
action, an unknown option, or an item without `=` stops the job before it
starts.

A value needs no quotes, and Atama removes quotes around a whole value. To
continue a long value, indent the next lines more than the bullet. Atama joins
the lines with one space:

```markdown
- actions:
  - agent:coder
    - model=local-qwen
    - max_steps=15
    - task=Write a Python program that prints the first 10 prime numbers.
      Save it to ./output/primes.py and run it with python3.
```

In a `foreach agent:<type>` action, the list goes under the `foreach` line.

Options of every agent:

| Parameter | Required | Description |
| --- | --- | --- |
| `model=<profile>` | Yes | The name of a model profile in the `config` block (see [MODEL_PROFILE.md](MODEL_PROFILE.md)). An unknown name stops the job before it starts. |
| `task="<text>"` | No | The instruction. The input of the action goes below it. The action fails if it has no task and no input. |
| `max_steps=<n>` | No | The most model replies in one run, a number above 0. The default is 10, and 50 for `autonomous`. |
| `token_budget=<n>` | No | The most tokens in one run, as in `100_000`. It replaces the value of the model profile, and without both, there is no limit. See [Token budget](MODEL_PROFILE.md#token-budget). |
| `max_context=<n>` | No | A context limit in tokens. See [Context limit](#context-limit). |
| `context_threshold=<percent>` | No | The context limit as a percent of `context_window=` of the model profile, from 1 to 100. The default is `80%`. It needs `context_window=`. |
| `on_context_full=<compact\|handoff\|stop>` | No | What the agent does over the context limit. The default is `compact`. It needs a context limit. |
| `max_compactions=<n>` | No | The most compactions of one run. The default is 5. It needs a context limit. |
| `thinking=<true\|false>` | No | `false` sends `"reasoning_effort": "none"`, which turns off thinking on Ollama. Other servers can reject it. `true` is the same as no option. |
| `output_schema=<name\|path>` | No | Makes the output a JSON value that matches a schema. See "Output schemas" in [README.md](README.md). |

For `--debug`, see "Debug output" in [README.md](README.md). These agents
ignore `effort=` of a model profile, and Atama writes a red warning if
their `model=` or `judge_model=` profile has it.

### Context limit

An agent acts on its context before a request that is over its context
limit. The limit is `context_threshold=` percent of `context_window=` of
the model profile, or `max_context=`, the lower of the two. Without both,
there is no limit.

Atama estimates the tokens of the next request. If the server sent
`usage.prompt_tokens` for the last request, the estimate is that number and
the new messages. Else Atama counts 4 characters as one token.

Over the limit, the agent does what `on_context_full=` says:

- `compact`, the default, asks the model for a summary of the work, which
  costs tokens of the budget. The next request has only the system prompt,
  the task and the summary. After `max_compactions=` compactions (default 5),
  the next time over the limit fails the action.
- `handoff` asks the model for a summary of the work, and ends the run.
  In a [long loop](#long-loops), the next round starts with a new context and
  the summary. Outside a loop, the action fails, and its error has the
  summary.
- `stop` fails the action at once, without a summary.

If the first request, the task and the input alone, is over the limit of a
`context_window=`, the action fails before it asks the model, because no
summary can make that request shorter. With `max_context=` alone, the request
goes.

```markdown
- actions:
  - agent:autonomous
    - model=local-qwen
    - task=Make all tests pass.
    - success_check=cargo test
    - context_threshold=70%
    - on_context_full=compact
    - max_compactions=3
```

With `--debug`, a compaction and a handoff write their summary. The tree
of `atama status --tree` shows the context of a running agent (see
[Watch a running job](README.md#watch-a-running-job)).

### Approval of the tool calls

A `coder` and an `autonomous` agent take `autonomy=`, which sets the tool
calls that wait for approval, and `on_ask=`, which sets who answers them.

| Parameter | Required | Description |
| --- | --- | --- |
| `autonomy=<no_ask\|ask_if_risky\|always_ask>` | No | `no_ask`, the default, runs each call. `ask_if_risky` lets a read-only tool run, `read_file`, `list_files` or `web_search`, and each other call waits. `always_ask` makes each call wait. |
| `on_ask=<prompt\|deny\|judge>` | No | `prompt`, the default, asks you `allow? [y/N]` on the terminal, and denies the call if stdin is not a terminal, for example in CI. `deny` denies the call, and `judge` asks a judge model with `guardrails=`. `on_ask=` needs `autonomy=ask_if_risky` or `always_ask`. |
| `guardrails="<text>"` | With `on_ask=judge` | The rules that the judge applies. Atama also puts them into the system prompt. |
| `judge_model=<profile>` | No | The model profile of the judge. Without it, the judge uses the model of the agent. |

The default `no_ask` differs from the `ask_if_risky` default of a
`claude-agent` action. A denied call does not run, the model gets the reason
as its result, and the call does not count in `max_violations=`. The tokens of
the judge count in the token budget.

These rules stop the job before it starts:

1. `on_ask=` with `autonomy=no_ask`, because no call waits.
2. `autonomy=always_ask` with `on_ask=deny`, because each call is denied.
3. `on_ask=judge` without `guardrails=`.
4. For a `coder` agent, `guardrails=` or `judge_model=` without
   `on_ask=judge`.
5. For an `autonomous` agent, `toolGuard=judge` with `autonomy=` other than
   `no_ask`. Both examine each call, so use one of them.
6. `autonomy=` or `on_ask=` for a `summarizer` agent, which has no tools.

```markdown
- actions:
  - agent:coder
    - model=local-qwen
    - autonomy=ask_if_risky
    - task=Fix the failing test.
  - agent:coder
    - model=local-qwen
    - autonomy=always_ask
    - on_ask=judge
    - judge_model=small-judge
    - guardrails=Do not run git push. Do not delete files.
    - task=Clean up the build scripts.
```

In the first action, each `bash` command asks you on the terminal before
it runs. In the second action, a judge model decides each call, so the job
can run alone.

### Long loops

`loop=<name>` runs an agent action again and again, in rounds, until the
checks of a loop block pass. It works for each agent type.

Each round starts with a new context. Its input is the input of the action and
a handoff: a short text about the earlier rounds and their failed checks. So a
loop can run for hours, and each round sees only the task, the handoff and the
current files.

A ```` ```loop:<name> ```` block before the `# <name>` heading holds the
configuration of the loop:

````markdown
```loop:overnight
max_rounds: 40
max_time: 8h
success_check: cargo test --quiet
success:
  - All tests pass.
  - The README describes each new option.
judge_model: local-judge
total_token_budget: 5_000_000
pause: 10s
```

# Fix the tests

## Fix

- actions:
  - agent:coder
    - model=local-qwen
    - loop=overnight
    - task=Make all tests pass.
````

| Key | Default | Description |
| --- | --- | --- |
| `max_time` | none | The most time of the whole loop. A block must set it, so that no loop runs forever. |
| `max_rounds` | 10 | The most rounds. |
| `success_check` | none | A bash command. Exit status 0 ends the loop with success. |
| `success` | none | Criteria for a judge model. A list of `- <item>` lines is also valid. |
| `judge_model` | the profile of the action | The profile of the judge. An `agent:claude-agent` action needs it with `success:`. |
| `max_stalls` | 3 | The most rounds in a row without progress. |
| `on_stall` | `stop` | `stop` fails the loop at `max_stalls`. `continue` goes on. |
| `total_token_budget` | none | The most tokens of all rounds together, judge and summary requests included. |
| `max_cost_usd` | none | The most cost of all rounds of an `agent:claude-agent` action. |
| `pause` | `0s` | The wait between two rounds, for example for a local server. |
| `handoff` | `summary` | `summary` asks the model for a summary of a round that stops at a limit. `reply` uses the last reply or the error only. |

A round runs these steps:

1. The agent runs with the input and the handoff. The time, the tokens and
   the cost that the loop has left limit the round.
2. The checks of the block run: first `success_check`, then the judge of
   `success`. The judge runs only on a round with a final reply.
3. If the checks pass, the output of the round is the output of the
   action. Else the loop adds the round to the handoff, and the next round
   starts.

If the block has no check, a round passes when the checks of the action
pass, for example `success_check=` of an `autonomous` agent. A loop
without a check in the block and in the action is an error.

A round that fails, for example at its step limit, does not end the loop, and
its error goes into the handoff. With `handoff: summary`, the model first
writes a summary of the work of the round. These events end the loop:

- The checks pass. The action succeeds.
- The loop used `max_rounds`, `max_time`, `total_token_budget` or
  `max_cost_usd`. The action fails, and its error has the last check
  failure.
- `max_stalls` rounds in a row made no progress, with `on_stall: stop`.
- A signal, as `Ctrl-C`.
- An error that a next round cannot fix, for example an invalid option or
  a missing API key.

In a loop, a full context ends the round with a handoff, unless the action
sets `on_context_full=`. The last compaction of `max_compactions=` also
ends the round with a handoff.

A round has no progress if the failure of the checks is the same as in the
round before, and the files did not change. Atama ignores numbers that look
like durations or times of day in the failure, because they change in each test
run.

To find changed files in a git repository, Atama compares `git status`,
`git diff` and the untracked files. Else it compares the size and the time of
change of the files, at most 10,000. It ignores `.git`, `.atama`, `.sandbox`
and `target`. With [`sandbox=workdir`](#sandbox), it never uses git.

After a stall, the handoff tells the model to try a different approach.

Only one long loop can run in a working directory at a time. The loop writes
its process ID to `.atama/loop.lock`, and removes the file at its end. Atama
ignores the lock of a process that does not exist.

Each handoff is in the run directory as `handoff-<task>-<action>-<round>.md`.
`atama status --tree` shows the round, the stalls and the tokens of the
loop.

These errors stop the job before it starts:

- `loop=` names an unknown block, or the block has no `max_time:`.
- The block and the action have no check.
- `loop=` is on the agent of a `foreach` action.
- `max_cost_usd:` is on a block of an action other than `agent:claude-agent`.
- `success:` is on a block of an `agent:claude-agent` action without
  `judge_model:`.

If a tool call can wait for an answer at the terminal, and the loop can run
for more than one hour, Atama writes a warning. For a loop that runs at night,
set `on_ask=judge` or `on_ask=deny`.

### `agent:coder`

A `coder` agent has the `bash` tool, which runs a command in the directory
where you start Atama. Atama cuts a tool result after 20,000 characters.
The agent fails on the options of `summarizer` and `autonomous`.

Without `autonomy=`, the model can run any command with your permissions.
Use it only in a directory and with a model that you trust.

```markdown
- actions:
  - agent:coder
    - model=local-qwen
    - task=Fix the failing test.
```

### `agent:summarizer`

A `summarizer` agent summarizes its input and keeps the key facts, such as
numbers, dates and names. It has no tools, and it fails if the input is empty.
The default task is "Summarize the input."

It takes two more options:

| Parameter | Required | Description |
| --- | --- | --- |
| `expertise="<text>"` | No | The field of the reader, as in `expertise="molecular biology"`. The default is `general`. |
| `max_output="<size>"` | No | The most that the summary can be. See the sizes below. Without it, the summary is as short as it can be. |

The size of `max_output=` is one of these:

- A percent of the input, from 1 to 100, as in `60%`.
- A number of sentences, as in `"3 sentences"` or `"1 sentence"`.
- A number of words, as in `"200 words"`.
- A number of paragraphs, as in `"2 paragraphs"`.

```markdown
- actions:
  - read_file ./notes.md
  - agent:summarizer
    - model=local-qwen
    - expertise=software engineering
    - max_output=3 sentences
```

### `agent:autonomous`

An `autonomous` agent works on its task in iterations until its success
checks pass. An iteration is one attempt at the whole task, and it ends when
the agent replies without tool calls. Then the success checks run, and if one
fails, the agent gets the reason and the next iteration starts.

You must give `success_check=` (a bash command), `success=` (criteria for a
judge model), or both. With both, the judge runs only if the command passes.

A step is one request to the model and its one reply. For example, if the
agent reads a file, edits it, runs the tests and says that it is done, that
is 4 steps in iteration 1. `max_steps=` limits the steps of the whole run.

The run stops at the first of these events:

- The success checks pass. The action succeeds, and the output is the last reply.
- The run used its time. The action ends with the status `time_up` (see [Time limit](#time-limit)).
- The run used all its iterations, steps or tokens. The action fails, and the error has the last error of the success checks.
- The guard blocked `max_violations` tool calls. The action fails.

The agent has the tools `bash`, `read_file`, `write_file` and `list_files`,
each with a limit of 50 calls and 10 failed calls in one run. A tool at a
limit is no longer offered. The agent takes these options:

| Parameter | Required | Description |
| --- | --- | --- |
| `success_check="<command>"` | One of the two | A bash command. Exit status 0 means that the task is done. The agent gets the exit status and the last 5,000 characters of stdout and stderr of a failed check. |
| `success="<criteria>"` | One of the two | Success criteria in natural language, which the judge examines. The agent gets the reason of a failed check. |
| `max_iterations=<n>` | No | The most iterations, a number above 0. The default is 5. |
| `max_time=<duration>` | No | The most wall clock time of the action, as in `90s`, `20m` or `1h`. The default is `30m`. At the limit, a running `bash` call or success check stops, with all its child processes. See [Time limit](#time-limit). |
| `guardrails="<text>"` | No | Rules that the agent must obey, in natural language. Atama puts them into the system prompt. |
| `toolGuard=<prompt\|judge>` | No | `prompt`, the default, only puts the guardrails into the system prompt. `judge` needs `guardrails=`, and also sends each tool call to the judge before it runs. A call that breaks a guardrail does not run, and the agent gets the reason. |
| `max_violations=<n>` | No | The most tool calls that the guard blocks before the action fails. The default is 3. |
| `protect="<patterns>"` | No | Globs of the paths that the tools cannot write, separated by commas, as in `protect="src/**,Cargo.toml"`. See [Protected paths](#protected-paths). |
| `sandbox=workdir` | No | The tools and the success check can use only files in the working directory, and commands have no network. See [Sandbox](#sandbox). |
| `judge_model=<profile>` | No | The name of a model profile in the `config` block for the judge and the guard. Without it, they use the model of the agent. It needs `success=`, `toolGuard=judge` or `on_ask=judge`. |
| `autonomy=<no_ask\|ask_if_risky\|always_ask>` | No | Which tool calls wait for approval, by default `no_ask`. It cannot be with `toolGuard=judge`. See [Approval of the tool calls](#approval-of-the-tool-calls). |
| `on_ask=<prompt\|deny\|judge>` | No | Who answers a call that waits. `judge` uses the guard of `toolGuard=judge` with `guardrails=`, but a denied call is not a violation. |
| `budget=<name>` | No | The name of a budget block with the general limits and tools of the agent. See [Budget blocks](#budget-blocks). |

With `judge_model=`, a small local model can judge the work of a large one.
The tokens of the judge and the guard count in the token budget, and with
`toolGuard=judge` each tool call costs one more request.

A model reads the guardrails, so they cannot promise that a rule holds. For a
rule about files, use `protect=` or `sandbox=workdir`, which Atama enforces
without a model.

With `--debug`, the headers show the iteration and the used time, as in
`iteration 2 step 3` and `41s of 30m`.

Without `autonomy=`, the model can run any command with your permissions.
Use it only in a directory and with a model that you trust. `protect=`
limits only writes to the paths that you name. `sandbox=workdir` keeps the
agent in the working directory.

```markdown
- actions:
  - agent:autonomous
    - model=local-qwen
    - task=Make all tests pass.
    - success_check=cargo test
    - max_time=20m
    - protect=tests/**
  - agent:autonomous
    - model=local-qwen
    - task=Write a README for this project.
    - success=The README explains how to install, configure and run the tool.
    - guardrails=Do not change source files.
    - toolGuard=judge
```

#### Time limit

When 10 minutes of `max_time=` are left, the model gets a message to save its
best results in the files that the task names, and then to finish. If
`max_time=` is below 20 minutes, the message comes when half of the time is
left. The message goes with the next request, so a long tool call or a long
reply of the model can delay it.

At the end of the time, Atama also stops the work that still runs. It kills a
`bash` command, ends a `web_search`, and closes the connection of a model
request, so that the server can stop the model. The text of a reply that is not complete is lost.

If the success checks pass before the end of the time, the action succeeds as
usual. At the end of the time, the action and its task get the status
`time_up` in place of `succeeded` or `failed`:

- The job goes on as after a success. The next actions of the task run, `if_succeed` runs, and `begin_if: task(<id>) succeed` is true. `if_fail` and its retries do not run.
- The output is the last reply without tool calls, also if its checks failed. Before the first such reply, it is the last text of the model, or empty.
- With `output_schema=`, the output is the last reply that matches the schema, or empty.
- The files that the agent wrote stay.

The action also ends with `time_up` if the agent used its last iteration after
the message. If an action of the task fails, the task fails.

The success checks did not pass, so the next task can get incomplete results.
If the next task needs complete results, examine them there first.

In a [long loop](#long-loops), the model gets the message too, but a round that
used its time fails, and the loop starts the next round. A loop that used the
`max_time:` of its block fails.

#### Steps of a run

A run of an `autonomous` agent has these steps. The names in code font are
the types and functions in `src/agent_loop_openai_compat/`.

1. The loop starts with the system prompt and the task. It makes the list of `FinalLoopCheck`s from the options: `SchemaCheck`, `CommandCheck`, then `SuccessJudge`.
2. Before each step, `RunBudget` makes sure that the run still has steps, tokens and time. If little time is left, the model gets the message of [Time limit](#time-limit). With a context limit, the loop compacts, hands off or stops (see [Context limit](#context-limit)).
3. The loop sends the conversation to the model. The model replies with tool calls or with a final text.
4. With `toolGuard=judge`, `judge::review` asks the `Judge` about each tool call. If the `Verdict` has `pass: false`, the call does not run, and it counts as a violation. With `autonomy=`, a call that waits goes to the answer of `on_ask=` instead, and a denied call does not run but is not a violation.
5. If the guard allows the call, the tool runs. With `protect=`, a write to a protected path fails. With `sandbox=workdir`, a use of a file outside the working directory fails. The result goes into the conversation, and the loop goes back to step 2.
6. A reply without tool calls goes through the `FinalLoopCheck`s in order. `SchemaCheck` and `CommandCheck` decide without a model.
7. `SuccessJudge` asks the `Judge` with the criteria, the evidence and the reply. The `Verdict` becomes `Done` if `pass` is true, else `Retry` with its `reason`.
8. If all checks give `Done`, the run ends. The output of the last check is the output of the action.
9. If a check gives `Retry`, the model gets its message, and the loop goes on. A failed `CommandCheck` or `SuccessJudge` also starts the next iteration.

The `Judge` sends a separate request to the model. Its answer, the
`Verdict`, has `pass` and a `reason`. A `FinalLoopCheck` is a rule that the
final reply of an iteration must pass.

#### Protected paths

`protect=` names the paths that the agent cannot write, delete or rename,
and the paths below them. The agent also cannot delete or rename a
directory above a protected path. It can still read the protected paths.

Each pattern is a glob of a path, relative to the working directory or
absolute:

- `*` matches any text in one part of the path, also a name that starts with `.`.
- `?` matches one character in one part of the path.
- `**` as a whole part matches any number of parts, as in `src/**/*.rs`.
- `[a-z]` matches one character in the range, and `[!x]` one character that is not `x`. A class can have only letters, digits, `-`, `_` and `.`.

Atama enforces the patterns in each tool, without a model:

- `write_file` does not write a protected path. It follows symbolic links and `..`.
- `bash` runs each command inside the macOS sandbox, `sandbox-exec`, which denies each write to a protected path. For example, `rm -rf`, `mv`, a redirect and a script all fail.

The system prompt names the protected paths. A blocked call fails, and it
counts as a failed call of the tool, not as a violation of the guard.

With `bash`, `protect=` needs macOS. On another system, the action fails
before the first request, unless you remove `bash` from `tools:` of the
budget block.

The success check runs without the rules of `protect=`. They do not stop a
program that already runs, such as a daemon or `osascript`, if a command asks
it to write a file. To stop this too, add [`sandbox=workdir`](#sandbox).

```markdown
- actions:
  - agent:autonomous
    - model=local-qwen
    - task=Fix the bug in the parser.
    - success_check=cargo test
    - protect=tests/**,Cargo.toml,.env
```

#### Sandbox

`sandbox=workdir` keeps an `autonomous` agent in the working directory. Use it
for a job whose task or input comes from another person or from the web.
Without it, the agent has all rights of the user who runs Atama.

| Tool | With `sandbox=workdir` |
| --- | --- |
| `read_file`, `list_files` | Only files in the working directory. |
| `write_file` | Only files in the working directory, but not in `.atama/`. |
| `bash`, and the command of `success_check=` | The limits of [`bash-sandbox`](#bash-sandbox): no network, only files in the working directory, and no `sudo`. The commands also cannot write in `.atama/`. |
| `web_search` | No change, because Atama itself sends the search. |

More rules:

- Atama uses the real path of a file, so a symbolic link or a `..` does not get past the sandbox.
- A command sees only the environment variables `PATH`, `LANG`, `HOME` and `TMPDIR`, so it does not see an API key. `HOME` is `.sandbox/` in the working directory, and `TMPDIR` is `.sandbox/tmp/`.
- `protect=` works together with the sandbox, for the tools of the agent. The success check can still write a protected path.
- With `loop=`, the `success_check:` of the loop block runs in the sandbox too. The loop then finds changed files without git, because an agent can write a git configuration that starts a program.
- The other actions of the job run without the sandbox. Do not run a file there that the agent wrote. `read_file`, `write_file` and `download` have their own option `sandbox=workdir`.

A call that the sandbox refuses fails, and counts as a failed call of the tool
(`max_failures=`, 10 by default). The agent continues, and the tool still works
for other calls. The model knows the limits from the system prompt, and each
failed command also gets a line about the sandbox:

```text
error: `cat /Users/me/.zshrc` failed with exit status: 1: cat: /Users/me/.zshrc: Operation not permitted
This command ran in a sandbox: files only in the working directory, and no network. If this caused the error, do not try the same access again. Use a file in the working directory, or a different tool. `bash` still works for other commands.
```

Limits of the sandbox:

- Commands need macOS. On another system, the action fails before the first request if the agent has `bash` or a `success_check=`.
- A program in the home directory does not run, for example `cargo` in `~/.cargo/bin` or a shim of `pyenv`. A success check can use the programs of the system and of Homebrew.
- A background process of `bash` can replace a file with a link between the check of a file tool and its use of the file. If this is a risk for your job, remove `bash` from `tools:` of the budget block.
- The working directory cannot be `/`. If it is your home directory, the agent can use all files in it.

```markdown
- actions:
  - agent:autonomous
    - model=local-qwen
    - task=Read brief.md and write the answer to report.md.
    - success_check=test -s report.md
    - sandbox=workdir
    - protect=brief.md
```

#### Budget blocks

A ```` ```budget:<name> ```` block before the `# <name>` heading holds the
limits and tools that many `autonomous` actions share. An action selects it
with `budget=<name>`. `task`, `protect`, `sandbox` and `guardrails` belong to the
action only, and a block with them stops the job.

````markdown
```budget:standard
max_iterations: 5
max_time: 20m
token_budget: 200_000
toolGuard: judge
tools:
  - read_file
  - list_files
  - write_file max_calls=20
  - bash max_calls=40 max_failures=5
```

# Fix the tests

## Fix

- actions:
  - agent:autonomous
    - model=local-qwen
    - budget=standard
    - task=Make all tests pass.
    - success_check=cargo test --quiet
    - protect=tests/**,Cargo.toml
    - guardrails=Do not run git push or git reset.
````

Each line is `<key>: <value>`. A key with no value starts a list, with one
`- <item>` line for each item. The agent gets a list of text, such as
`success:`, in the same form.

The keys are the options `max_steps`, `token_budget`, `max_context`,
`context_threshold`, `on_context_full`, `max_compactions`, `thinking`,
`max_iterations`, `max_time`, `success_check`, `success`, `toolGuard`,
`max_violations`, `judge_model`, `autonomy`, `on_ask`, and `tools`. An option
of the action replaces the same option of the block. The action still needs
`model=`.

`tools:` selects from `bash`, `read_file`, `write_file`, `list_files` and
`web_search`, each with optional limits:

| Limit | Default | Counts |
| --- | --- | --- |
| `max_calls=<n>` | 50 | The calls of one run of an agent. |
| `max_failures=<n>` | 10 | The failed calls of one run of an agent. |
| `max_total_calls=<n>` | No limit | The calls of all actions that use the block, in one run of the job. |

`web_search` also takes `max_images=<n>`: see [TOOLS.md](TOOLS.md#web_search).

At a limit, the model no longer sees the tool, and the agent goes on with its
other tools.

Use `max_total_calls=` for a tool that costs money, such as `web_search`:

```text
tools:
  - web_search max_calls=10 max_total_calls=40
```

- Tasks, parallel actions, rounds of a [long loop](#long-loops), retries and items of a `foreach` share the count.
- A failed call counts. A call that the guard or the approval stops does not count.
- The first actions can use all calls. If later tasks need the tool too, set `max_calls=` so that enough calls are left.
- A new run of the job starts at 0, also if the job server runs the job again after a failure or a restart.
- The limit does not count the calls of a `websearch` action.

Without `tools:`, the agent gets the default
tools, without `web_search`, because each search uses Tavily credits. See
[TOOLS.md](TOOLS.md#local-tools).

An unknown key or tool, an invalid option, or a missing success check stops
the job before it starts, with the line of the error.

## `agent:claude-agent`

```text
agent:claude-agent
  - model=<profile>
  - <key>=<value>
  - ...
```

Runs a Claude Managed Agent, and Anthropic runs the agent loop. Atama
creates the agent and the environment once, and keeps their IDs in
`.atama/claude-lock.json`.

For each run, Atama starts a session, sends the task and the input, runs the
local tools, and answers each native tool call that waits for approval. The
output is the last message of the agent.

`success_check=<command>` runs on this machine at the end of each turn, after
the check of `output_schema=`. Exit status 0 means that the task is done. Else,
the agent gets the exit status and the last 5,000 characters of stdout and
stderr.

The check cannot see the cloud files, so the agent must work with
`local_tools=`. `max_turns=` (default 3) limits the messages that Atama sends,
the task included.

The run fails at `max_time=`, at `max_cost_usd=`, over `token_budget=`, or
if the session fails, and Atama sends `user.interrupt`. Atama keeps the
session for the Claude Console. Only `--debug` shows its link, with each
event.

The options are a list under the action, as for `agent:<type>`. The model
profile needs `api_key=`, cannot have `thinking=`, and can set `effort=`
(see [MODEL_PROFILE.md](MODEL_PROFILE.md)).

The server compacts the context of the session itself, and decides when.
Each compaction is an `agent.thread_context_compacted` event. The action
ignores `context_threshold=` and `context_window=`, with a warning.

With `on_context_full=compact`, the default, the run fails after more than
`max_compactions=` compactions (default 5). With `handoff` or `stop`, Atama
interrupts the session at the first compaction, and the run fails.

A ```` ```claude-env:<name> ```` block before the `# <name>` heading
defines a cloud environment, and `environment=<name>` selects it. Each line
is `<key>: <value>`:

````markdown
```claude-env:research
networking: limited
allowed_hosts: arxiv.org, *.docs.rs
```
````

Without `name=`, the agent gets the name `atama-<job>-<task>-<n>`, in lower
case, where `<n>` is the number of the action in its task.

### Remote tools and local tools

A `claude-agent` action can use two kinds of tools. Without a tool option,
the agent has no tools and only replies with text. [TOOLS.md](TOOLS.md)
describes each tool.

| | Remote tools | Local tools |
| --- | --- | --- |
| Option | `native_tools=` | `local_tools=` |
| Tools | `bash`, `read`, `write`, `edit`, `glob`, `grep`, `web_fetch`, `web_search`, or `all` | `bash`, `read_file`, `write_file`, `list_files`, `web_search` |
| Where they run | In the cloud container of the session | On this machine, in the working directory of Atama |
| Who runs them | Anthropic | Atama, when the agent calls `local_<name>` |
| Files | Stay in the container. This machine cannot read them. | Are on this machine. `success_check=` and the next actions can read them. |
| Network | The environment of the session (`environment=`) limits it. | The network of this machine. |
| Approval | `autonomy=` sets the permission policy of the API. | `autonomy=` and `on_ask=`, in Atama. |
| Protection | `allowed_domains=` and `blocked_domains=` for the web tools | `protect=` |

Commas separate the names of a list. An action can have both options.

#### Remote tools

The remote tools are the native tools of the Claude agent. Use them when
the work does not need the files of this machine, for example to search
the web, to read pages, or to run code in a clean container.

````markdown
```claude-env:web
networking: limited
allowed_hosts: *.python.org, docs.rs
```

- actions:
  - agent:claude-agent
    - model=claude
    - environment=web
    - native_tools=web_search, web_fetch
    - allowed_domains=python.org, docs.rs
    - autonomy=ask_if_risky
    - max_cost_usd=0.50
    - task=Find the release date of the newest Python version.
````

These rules apply to the remote tools:

1. `web_search` and `web_fetch` need an `environment=` block with
   `allowed_hosts:` or `networking: unrestricted`. The default environment,
   `atama-default`, has no hosts, and the job stops before it starts.
2. `allowed_domains=` names the only hosts that the web tools can reach, and
   `blocked_domains=` names the hosts that they cannot reach. Use only one of
   the two lists, and only with `web_search` or `web_fetch`. The API rejects a
   host that the crawler of Anthropic cannot reach.
3. `autonomy=` becomes the permission policy of the API, and `on_ask=` sets
   who answers a call that waits.
   - `no_ask` lets each call run, and `always_ask` asks about each call.
   - `ask_if_risky`, the default, lets a safe call run, denies a high-risk
     call, and asks about an unclear call.
   - `on_ask=prompt` asks you on the terminal, `deny` denies the call, and
     `judge` asks a judge model (see "A judge for the calls that wait" below).
4. The web tools can read many pages, and each page costs tokens. Set
   `max_cost_usd=` or `token_budget=`. If you only need search results,
   the `websearch` action in an earlier step costs less.
5. An action with `agent_id=` uses an agent that exists, so it cannot set
   `native_tools=`. The agent keeps its own tools.

#### Local tools

The local tools are the tools of Atama. Use them when the agent must read
or write the files of this machine, or when `success_check=` must see its
work.

```markdown
- actions:
  - agent:claude-agent
    - model=claude
    - local_tools=read_file, write_file
    - autonomy=no_ask
    - protect=./jobs, ./src
    - success_check=test -s ./output/report.json
    - task=Write a report of ./data/results.csv to ./output/report.json.
```

These rules apply to the local tools:

1. The agent sees each tool with the prefix `local_`, as in
   `local_write_file`. Atama runs the call and sends the result back.
2. With `ask_if_risky`, `read_file`, `list_files` and `web_search` run, and
   `bash` and `write_file` wait for approval. With no terminal, for example in
   CI, `on_ask=prompt` denies the call. So for a job that runs alone, use
   `autonomy=no_ask` with `protect=`, or `on_ask=judge`.
3. `protect=` names the paths that the local tools cannot write. It needs
   `local_tools=`, and it does not apply to the remote tools.
4. Each local tool can run 50 times at most, and can fail 10 times at
   most.

#### A judge for the calls that wait

`on_ask=judge` sends each tool call that waits for approval to a judge
model, instead of to you. It is the guard of `toolGuard=judge` of an
[`agent:autonomous`](#agentautonomous) action, so the same judge profile
and guardrails work here.

| Option | Required | Description |
| --- | --- | --- |
| `on_ask=judge` | No | A judge decides each call that waits. |
| `judge_model=<profile>` | With `on_ask=judge` | An OpenAI compatible model profile for the judge. |
| `guardrails=<rules>` | With `on_ask=judge` | The rules in natural language that the judge applies. |

To change an `autonomous` action with `toolGuard=judge` to a
`claude-agent` action, keep `judge_model=` and `guardrails=`, and replace
`toolGuard=judge` with `on_ask=judge`:

````markdown
```config
claude: model=claude-opus-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY
local: model=qwen3, base_url=http://localhost:11434/v1, thinking=false
```

- actions:
  - agent:claude-agent
    - model=claude
    - local_tools=bash, write_file
    - autonomy=ask_if_risky
    - on_ask=judge
    - judge_model=local
    - guardrails=Write files only in ./output. Never delete files.
    - task=Make a report of the logs in ./logs in ./output/report.md.
````

These rules apply to the judge:

1. The judge gets the guardrails, the tool name and its input. If the call
   breaks a guardrail, or the judge fails, the agent gets
   "blocked by guardrail: <reason>".
2. The judge decides only the calls that wait. With `ask_if_risky`, a remote
   call that the API finds safe and a local `read_file`, `list_files` or
   `web_search` run without the judge. `autonomy=no_ask` with `on_ask=judge`
   stops the job.
3. The tokens of the judge count in `token_budget=`, but not in
   `max_cost_usd=`.
4. `judge_model=` and `guardrails=` need `on_ask=judge`. To give the agent
   rules without a judge, put them in `system=`.
5. A denied call does not stop the run, and no limit counts the denied
   calls. With `--debug`, Atama writes each answer and reason to stderr.

#### Both kinds

An action can use both kinds, for example `web_fetch` to read a page in
the cloud and `local_write_file` to save the result on this machine. The
agent decides which tool to call, so name the tool in the task:

```markdown
- actions:
  - agent:claude-agent
    - model=claude
    - environment=web
    - native_tools=web_fetch
    - local_tools=write_file
    - autonomy=no_ask
    - protect=./jobs
    - task=Read https://docs.python.org/3/whatsnew/ with web_fetch.
      Then save a list of the new features to ./output/python.md with
      local_write_file.
```

A file that a remote tool writes stays in the container. To get it on
this machine, the agent must write it again with a local tool.

## `read_file`

```text
read_file [path] [sandbox=workdir]
```

Reads a text file. The output is the content of the file, with every line
unchanged.

| Parameter | Required | Description |
| --- | --- | --- |
| `[path]` | No | The path of the file. Put a path with spaces in quotes, as in `read_file "my notes.txt"`. The default is the input. |
| `sandbox=workdir` | No | Reads only a file in the working directory. Use it for a file that an agent made, because an agent can put a link to another file there. |

Without a path, the trimmed input is the path, and it must be one line. To
read one file for each line, use `foreach read_file`. The action fails if
the file is not UTF-8 text.

```markdown
- actions:
  - read_file ./notes.txt
```

## `list_files`

```text
list_files [dir=<path>] [pattern=<glob>]
```

Lists the files of one directory whose names match a pattern. The output
has one path per line, sorted by name. Each line ends with a newline.

| Parameter | Required | Description |
| --- | --- | --- |
| `dir=<path>` | No | The directory. Put a path with spaces in quotes, as in `dir="my docs"`. The default is the input. |
| `pattern=<glob>` | No | The pattern of the file names. The default is `*`. |

Without `dir=`, the trimmed input is the directory, and it must be one line.
The action does not list subdirectories or go into them, but it lists a
symbolic link to a file.

Each path is the directory joined with the file name, so that
`foreach read_file` can read the files. If no file matches, the output is
empty, and the action succeeds.

A pattern (a glob) can have these special characters:

| Pattern | Matches |
| --- | --- |
| `*` | Any text, also no text. |
| `?` | One character. |
| `[abc]`, `[a-z]` | One character in the class or in the range. |
| `[!abc]`, `[^abc]` | One character that is not in the class. |
| `\*` | The character after `\`, as a plain character. |

As in a shell, a pattern matches a name that starts with `.` only if the
pattern also starts with `.`. For example, `*` does not match `.env`, but
`.*` does. A pattern with `/` is an error.

```markdown
- actions:
  - list_files dir=./notes pattern=*.md
  - foreach read_file
```

## `write_file`

```text
write_file <path> [sandbox=workdir]
```

Writes its input to a file, unchanged, and passes the input on as its
output, as `tee` does.

| Parameter | Required | Description |
| --- | --- | --- |
| `<path>` | Yes | The path of the file. Put a path with spaces in quotes. |
| `sandbox=workdir` | No | Writes only in the working directory, but not in `.atama/`. Use it if an agent worked in the directory before. |

The action makes the missing parent directories, and it replaces an
existing file. The `write_file(...)` hook is a different thing, because it
runs after a task.

```markdown
- actions:
  - bash date
  - write_file ./output/result.txt
```

## `foreach`

```text
foreach [max_items=<n>] [on_error=<stop|continue>] <action>
```

Runs an action once for each line of its input, with that line as the
input. The output is the outputs of all runs, in order. Each output ends
with a newline.

| Parameter | Required | Description |
| --- | --- | --- |
| `max_items=<n>` | No | Runs only the first `n` lines. |
| `on_error=continue` | No | A failed run does not stop the others. The output changes to JSON lines. The default is `stop`. |
| `<action>` | Yes | Any action line except another `foreach`. |

The options come before the action. Atama skips blank lines. If one run fails,
`foreach` stops, and the error names the item, as in "`foreach` failed at item
2 (`banana`): ...".

With `on_error=continue`, `foreach` always succeeds. The output has one line
of JSON for each item, with its output or its error. An item after
`max_items=` has an error too:

```json
{"item":"https://example.com/a.pdf","output":"./files/a.pdf"}
{"item":"https://example.com/b","error":"`https://example.com/b` has the type `text/html`, which `allow_mime=` does not allow"}
{"item":"https://example.com/c.pdf","error":"not run, because of `max_items=2`"}
```

```markdown
## List items

- actions:
  - bash printf %s\n apple banana cherry

## Describe each item

- actions:
  - foreach bash awk {print"[item:",$0"]","has",length($0),"characters"}
```

## `mock`

```text
mock
```

Does nothing, and takes no parameters. The output is the input, unchanged. Use
it as a placeholder for an action that you add later.

## `mock fail`

```text
mock fail
```

Always fails with the error "mock failure". The action has no other
parameters. Use it to test the `if_fail` hooks and the failure triggers of
a job.
