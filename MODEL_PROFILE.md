# Model profiles

A model profile is a name for one model on one server. An agent action
selects a profile by its name, with `- model=<name>`. This file tells you
how to write a profile, and describes each setting.

For the options of an agent action, see [ACTIONS.md](ACTIONS.md#agenttype).
For the format of a job file, see [README.md](README.md).

## A basic profile

Put the profiles in a ```` ```config ```` block at the start of the job
file, before the `# <name>` heading. Each line is one profile:

````markdown
```config
local-qwen: model=qwen3.5:0.8b, base_url=http://localhost:11434/v1
```

# My job

## Summarize

- actions:
  - agent:summarizer
    - model=local-qwen
````

A profile needs only two settings:

- `model=<id>`: the identifier of the model on the server.
- `base_url=<url>`: the URL of the API of the server.

The line has the form `<name>: <key>=<value>, <key>=<value>, ...`. The
name is one word without spaces. Commas separate the settings, and spaces
around them do not matter.

## Profiles for common servers

```config
local-qwen: model=qwen3:8b, base_url=http://localhost:11434/v1, context_window=32_768
studio: model=qwen3-8b, base_url=http://localhost:1234/v1
vllm: model=Qwen/Qwen3-32B, base_url=http://gpu-box:8000/v1
gpt: model=gpt-6-luna, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY, thinking=false
claude: model=claude-opus-5-5, base_url=https://api.anthropic.com/v1, api_key=CLAUDE_API_KEY, effort=high
```

- `local-qwen` is Ollama on this machine. It needs no API key.
- `studio` is LM Studio on this machine.
- `vllm` is vLLM on another machine of your network.
- `gpt` is OpenAI. The key is in the environment variable `OPENAI_API_KEY`.
- `claude` is Claude, for `agent:claude-agent` only.

Each line of the block must be a profile or blank. A comment line is an
error.

`coder`, `summarizer` and `autonomous` agents need a server with an OpenAI
compatible `/chat/completions` endpoint. The model must support tool calls,
except for a `summarizer`, which has no tools. `agent:claude-agent` needs
the Anthropic API.

## All settings

| Setting | Required | Agents | Description |
| --- | --- | --- | --- |
| `model=<id>` | Yes | All | The model identifier on the server, as in `qwen3.5:0.8b` or `gpt-6-luna`. |
| `base_url=<url>` | Yes | All | The base URL of the API, as in `http://localhost:11434/v1`. Atama adds `/chat/completions` for the OpenAI compatible agents. |
| `api_key=<ENV_VAR>` | No | All, and required for `claude-agent` | The name of the environment variable that holds the API key. Leave it out for a server without a key, such as Ollama. |
| `token_budget=<n>` | No | All | The most tokens that one run of an agent can use. See [Token budget](#token-budget). |
| `thinking=<true\|false>` | No | `coder`, `summarizer`, `autonomous` | `false` turns off the thinking of the model. See [Thinking](#thinking). |
| `effort=<level>` | No | `claude-agent` | The effort of a Claude model: `low`, `medium`, `high`, `xhigh` or `max`. |
| `context_window=<n>` | No | `coder`, `summarizer`, `autonomous` | The context window of the model in tokens. See [Context window](#context-window). |

A number can have `_` between two digits, as in `100_000`, so that it is
easier to read.

### API key

`api_key=` names an environment variable. It is never the key itself, so
the job file is safe to share:

```config
gpt: model=gpt-6-luna, base_url=https://api.openai.com/v1, api_key=OPENAI_API_KEY
```

```sh
export OPENAI_API_KEY=<your key>
cargo run -- jobs/my_job.md
```

If the variable is not set, the action fails before it sends a request. The
debug output (`--debug`) shows only whether the key is set, never the key.

### Token budget

`token_budget=<n>` limits the tokens of one run of an agent. Atama adds up
`usage.total_tokens` from each reply of the server. When the run used the
budget, Atama sends no new request, and the action fails. The last request
can go over the budget, and if it gives the final reply, the action
succeeds.

If a budget is set and the server sends no `usage`, the action fails. The
option `- token_budget=<n>` of an action replaces the value of the profile.

### Thinking

`thinking=false` sends `"reasoning_effort": "none"` with each request. On
Ollama, it turns off the thinking of the model. Some models need it, for
example `gpt-6-luna` takes tools only without reasoning. Other servers can
reject the field. `thinking=true` is the same as no setting: the server
uses its default.

The option `- thinking=<true|false>` of an action replaces the value of
the profile. A `claude-agent` action fails on a profile with `thinking=`.

### Effort

`effort=<level>` sets how much a Claude model thinks, in the agent of a
`claude-agent` action. The other agents ignore it, and the parser writes a
red warning when an action or a judge of another agent uses such a
profile. The job still runs.

### Context window

`context_window=<n>` is the number of tokens that the model can read in
one request. Atama cannot ask the server for it, so you set it. With a
window, an agent acts on its context before the context is full:

1. Before each request, Atama estimates the tokens of the conversation.
   If the server sent `usage.prompt_tokens` for the last request, the
   estimate starts from that number. Else it counts 4 characters as one
   token.
2. The limit is `context_threshold=` percent of the window, by default
   80%. With `max_context=<n>` on the action too, the lower limit applies.
3. Over the limit, the agent does what `on_context_full=` says: `compact`
   (the default), `handoff` or `stop`.
4. If the first request, the task and the input alone, is over the limit,
   the action fails, because no summary can make it shorter.

[ACTIONS.md](ACTIONS.md#context-limit) describes `context_threshold=`,
`on_context_full=` and `max_compactions=`.

Set the window for a local model. Ollama cuts a prompt that is longer than
its context size (`num_ctx`), and it sends no error. The model then loses
the start of the conversation, often the task. To see the context size of
a model, run `ollama show <model>`. Ollama can use a smaller size than the
model supports, so use the size that your server runs with.

`agent:claude-agent` ignores `context_window=`, and the parser writes a
warning. The server of a Managed Agent compacts the context itself.

## Where a profile is used

- `- model=<name>` of an agent action selects the model of the agent.
- `- judge_model=<name>` selects the model of the judge of an `autonomous`
  agent, or of the judge of `on_ask=judge` (see
  [ACTIONS.md](ACTIONS.md#approval-of-the-tool-calls)). A judge profile is
  always an OpenAI compatible one, also for a `claude-agent` action. A
  small local model can judge the work of a large one.

The options of an action replace these settings of the profile:

| Profile setting | Action option |
| --- | --- |
| `token_budget=` | `- token_budget=<n>` |
| `thinking=` | `- thinking=<true\|false>` |

The other settings come only from the profile.

## Errors

These errors stop the job before it starts, with the line of the error:

- A setting is unknown, has no value, or is set twice.
- `model=` or `base_url=` is missing.
- A number is not a positive whole number.
- `thinking=` is not `true` or `false`, or `effort=` is not a known level.
- Two profiles have the same name.
- An action names a profile that the job does not have.
- An action has `context_threshold=` but its profile has no
  `context_window=`.

The variable of `api_key=` is read when the action starts. If it is not
set, only that action fails.
