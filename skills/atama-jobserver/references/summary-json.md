# The JSON of `summary`

`atama jobserver summary <id> --json` prints one object for the job. This is a
part of it:

```json
{
  "schema": 1,
  "id": "demo-report",
  "state": "done",
  "exit_code": 0,
  "wall_s": 2,
  "cpu": { "user_s": 0.075, "system_s": 0.085, "total_s": 0.16 },
  "tokens": 1710,
  "cost_usd": null,
  "models": [
    { "model": "qwen3-coder", "profile": "local", "agent_runs": 1, "tokens": 1710 }
  ],
  "judge_models": [],
  "tool_calls": {
    "calls": 2, "failed": 1, "denied": 0,
    "by_tool": { "bash": { "calls": 2, "failed": 1, "denied": 0 } }
  },
  "failures": [
    {
      "time": "2026-12-28T15:35:31+01:00",
      "run_id": "20261228-153529-42584",
      "task": "Fetch", "restarts": 0, "attempt": 1, "action": 0,
      "kind": "action",
      "error": "`sh` failed with exit status: 1: source not ready"
    }
  ],
  "missing_runs": [],
  "runs": ["..."]
}
```

## The job

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | number | The version of the format, now 1. |
| `id` | text | The ID of the job. |
| `state` | text | The folder of the job: `pending`, `running`, `done`, `failed` or `cancelled`. |
| `trigger_at`, `started_at`, `ended_at` | time or `null` | The times of the status file. |
| `exit_code` | number or `null` | The exit status of the job process. |
| `starts` | number | The starts in this attempt: 1, and 1 more for each restart of a lost job. |
| `attempt` | number | 2 after a retry or a requeue by the server, else 1. |
| `wall_s` | number | The seconds of all runs together, without the time in the queue. |
| `cpu` | object or `null` | `user_s`, `system_s` and `total_s`: the CPU seconds of Atama and its commands on this machine. |
| totals | | See [The totals](#the-totals). |
| `failures` | list | All failures, run by run. See [A failure](#a-failure). |
| `missing_runs` | list of text | The IDs of the runs whose state does not exist or does not read. |
| `runs` | list | One object for each run, the oldest first. |

A time is text with an offset, as in `2026-12-28T15:35:29+01:00`.

## A run

`summary.json` in a run directory has the same object.

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | number | The version of the format, now 1. |
| `run_id` | text | The ID of the run, and the name of its directory. |
| `job`, `file` | text | The title of the job, and its job file at the start. |
| `status` | text | `running`, `succeeded`, `failed`, `died`, `stopped` or `stale`. |
| `started_at`, `ended_at` | time or `null` | The start and the end. |
| `wall_s` | number | The seconds of the run. |
| `cpu` | object or `null` | The same as for the job. |
| `restarts` | number | The restarts of the job by a `restart` hook. |
| totals | | See [The totals](#the-totals). |
| `failures` | list | The failures of the run, the oldest first, without `run_id`. |
| `tasks` | list | One object for each task, in the order of the job file. |

## A task, an attempt and an action

A task has `id`, `status`, `elapsed_s` (the seconds of all its attempts), the
totals and `attempts`. A task that did not start has no attempts.

The status `time_up` means that an `autonomous` agent used its time limit. It
counts as a success, so the job goes on, and it is not in `failures`. But the
success checks of the agent did not pass, so its results can be incomplete.

An attempt has these fields. It has no totals:

| Field | Type | Meaning |
| --- | --- | --- |
| `restarts` | number | The restarts of the job before the attempt. |
| `attempt` | number | The number of the attempt, from 1. It starts again after a restart of the job. |
| `status` | text | `running`, `succeeded`, `time_up` or `failed`. |
| `started_at`, `ended_at` | time or `null` | The start and the end. |
| `elapsed_s` | number | The seconds of the attempt. |
| `actions` | list | One object for each action. |

An action has these fields, and the totals:

| Field | Type | Meaning |
| --- | --- | --- |
| `index` | number | The position in the task, from 0. |
| `action` | text | The action with its options. |
| `status` | text | `pending`, `running`, `succeeded`, `time_up`, `failed` or `not_run`. |
| `started_at`, `ended_at` | time or `null` | The start and the end. |
| `elapsed_s` | number or `null` | The seconds of the action. |
| `error` | text or `null` | The error of a failed action. |
| `agent` | text or `null` | The agent type, as in `coder`. |

## The totals

The job, each run, each task and each action have these fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `tokens` | number | All tokens, also those of the judges. |
| `cost_usd` | number or `null` | The cost. Only a `claude-agent` action has one. |
| `models` | list | One object for each model: `model` (the model ID or `null`), `profile`, `agent_runs` and `tokens`. |
| `judge_models` | list of text | The model IDs of the judges of `judge_model`. |
| `tool_calls` | object | `calls`, `failed` and `denied` for all tools, and the same three numbers for each tool in `by_tool`. |

`calls` includes the failed and the denied calls. A long loop or a `foreach` has
one agent run for each round or item.

## A failure

| Field | Type | Meaning |
| --- | --- | --- |
| `time` | time or `null` | The time of the failure. |
| `run_id` | text | The run. Only the list of the job has it. |
| `task` | text or `null` | The ID of the task. |
| `restarts`, `attempt` | number or `null` | The attempt of the task. |
| `action` | number or `null` | The `index` of the action. |
| `kind` | text | The kind of the failure. |
| `error` | text or `null` | The full error, which can have more than one line. |

The `kind` is one of these values:

- `action`: an action failed.
- `task`: a task failed without a failed action. The log has the reason.
- `check`: a final check of an agent failed. The agent can continue after it.
- `round`: a round of a long loop did not pass its checks.
- `run`: the process of a run ended without a result.

A job that succeeded can have failures, for example from an attempt before a
retry.

## Limits of the values

- The times have whole seconds, so a duration can be wrong by 1 second.
- The CPU time of a command counts when the command ends. A background process that Atama does not wait for does not count.
- The CPU time does not include a model server or the cloud container of a Claude agent. Atama does not measure the GPU.
- The tokens of a judge count for the model of the agent.
- If a model server sends no token count, its tokens count as 0.
- A run of an older Atama has no CPU time and no model ID. Its tool calls have the name `unknown`, and only the last attempt of each task counts.
