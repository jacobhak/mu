# Tool experiment

An A/B test of mu's tool set in real sessions: does the model do as well without the file tools that repeat the shell?

```toml
[experiment]
tools = "random"   # "off" (default), "control", "shell" or "random"
```

| Arm | What changes |
|---|---|
| `control` | Nothing. The usual tools and prompt. |
| `shell` | No `grep`, `glob` or `write`. The prompt tells the model to search, find and read through `bash` (`rg`, `fd`, `cat`, ...) or with `read`, and to create or rewrite files with a heredoc. `edit` and `read` stay: `edit` anchors on the lines `read` shows. Scouts get `bash` in place of `grep` and `glob`, limited to read-only commands. Workers create files through `bash` too. |

`random` picks an arm for each new session, with even odds. `control` or `shell` puts every new session in that arm.

## What stays fixed

- A session keeps its arm when it is resumed, whatever the config picks now. A session from before the experiment stays outside it.
- `off` takes every session out of the test, resumed ones included.
- A subagent runs in its parent's arm, even if its own config says otherwise.

## Where the arm is recorded

When a session in the test creates its file, it writes a `custom` entry, `{"customType": "tool_experiment", "data": {"arm": "shell"}}`, and so does each subagent's session. Sessions outside the test have none. To compare the arms, group session files by that entry and compare tool errors, turns and cost per task.
