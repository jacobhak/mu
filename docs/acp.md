# Agent Client Protocol

`mu --acp` serves [ACP](https://agentclientprotocol.com) over stdio, so ACP clients such as [Paseo](https://paseo.sh) can drive it. In Paseo's `~/.paseo/config.json`:

```json
{"agents": {"providers": {"mu": {"extends": "acp", "label": "mu", "command": ["mu", "--acp"], "env": {"MU_PROFILE": "private"}}}}}
```

Each session runs its own agent in the `cwd` it was opened with.

ACP cancellation stops the turn and retains the user message. Recovering a withdrawn prompt in the composer is a mu client feature, not part of ACP cancellation.

`mu --acp` speaks **ACP v1 and ACP v2** side by side. `initialize` negotiates the protocol version per connection (selecting v1 for v1 clients and v2 for v2 or newer clients) and routes subsequent traffic to that version's handlers.

## Sessions

- **v1**: `session/new`, `load` (replays history), `resume`, `list`, `close`, `delete` (removes the session file; deleting one that is gone succeeds), `prompt` (text, images, embedded resources), `cancel` and `$/cancel_request`. A prompt responds when the turn finishes (`end_turn`, `cancelled`, or `-32603` on failure); overlapping prompts are rejected.
- **v2**: `session/new`, `list`, `resume` (with optional `replayFrom: {"type": "start"}`, ending with `replay_complete`, and a `state_update` before every resume response), `close` (waits for cancelled work to finish before responding), `delete`, `prompt`, `cancel`, `$/cancel_request`, `tool_call/cancel`, and `terminal/cancel`. `session/prompt` responds with `{messageId}` once inserted and emits `user_message` with that id, followed by `state_update` (`running`, `requires_action`, `idle` with `stopReason`). Prompts arriving during a turn are held in order and inserted when the turn ends, or answered `-32800` on `session/cancel` / `session/close`. Unknown sessions return `-32002` with `data.sessionId`.

Both versions accept per-session `mcpServers` (`stdio` and `http`; unsupported transports fail with `-32602`) and `systemPrompt` (`append` or `override`) on `session/new` and `session/resume` (and v1 `session/load`).

## Options and modes

Config options: `model` (the roles you have set, each with what it is for ([Model roles](model-roles.md)), then the advertised `provider/model` ids; a role selector such as `@slow:high` is also accepted, resolved as `--model` is; an unconfigured role fails with an invalid-params error that names what the role is for and its fallback), `thinking`, and `mode`. The modes are `default` plus every [mode](modes.md) with `command: true` (`plan` is read-only exploration that ends with a proposed plan).

In v1, `session/set_mode` and the `mode` option are the same switch, and `current_mode_update` reports changes the agent makes itself. In v2, modes are controlled exclusively through the `mode` config option (`configId: "mode"`, `category: "mode"`), and `session/new` / `session/resume` return both `configOptions` and `availableCommands`.

## Slash commands

The session advertises its commands (`available_commands_update` in v1; `availableCommands` in `session/new` / `session/resume` in v2), and a prompt that starts with one runs it: `/compact [focus]`, [`/context limit max|reset`](usage.md#context-limit), `/review [focus]`, a `/<name> [prompt]` per mode, such as `/plan` (toggles the mode; with a prompt, runs it in the mode) and `/rename <title>`, plus the prompt templates from `.omp/commands` and friends and `/skill:<name> [args]`. Anything else that starts with `/` goes to the model as typed. The commands that need an interactive UI (`/roles`, `/model`, `/login`, `/resume`, `/mcp`, ...) are not offered; use the options and the client's own pickers.

## Tool calls

Tool calls carry `name`, `kind` (`read`, `edit`, `search`, `execute`, `fetch`, `switch_mode`, else `other`), `rawInput`, and `locations` (the file of a `read` or `write`, every file an `edit` names). `rawOutput` is `{text}`, or `{output, exitCode}` for `bash`.

- **v1**: `tool_call` creates a call; finished `write`/`edit` calls carry `diff` content (`path`, `oldText`, `newText`; files over 512 KiB are left out); running `bash` output is streamed as throttled `in_progress` text updates (up to 16 KiB, secrets redacted).
- **v2**: `tool_call_update` upserts create and update calls (no `tool_call`). Finished `write`/`edit` calls carry structured v2 `diff` (`changes` + `git_patch` `patch`). `bash` calls use agent-owned display terminals (`terminal_update` with `command`, `cwd`, `exitStatus`, and base64 `terminal_output_chunk`s, linked via `{"type": "terminal", "terminalId": ...}`).

Background jobs (`task`, `bash` with `async`, and a command that kept running after a prompt released its call's wait) show as `job:<id>` tool calls (and display terminals for `bash` jobs in v2). In v2, active background jobs are listed in `state_update.background` and advertise `capabilities.cancel` for `tool_call/cancel` and `terminal/cancel`. Their results still reach the model as a notice, as in the TUI.

## Asking the client

- **Entering a mode.** The model's `enter_mode` call asks with `session/request_permission` (options: run it once, No) when the mode's `model_entry` is `ask`; the client then gets `current_mode_update` for the mode.
- **Documents.** In a mode, its exit tool (`propose_plan` in plan mode) asks for approval with `session/request_permission` (kind `switch_mode`, the document as content). The options are the mode's `exit.actions`, with the `keep` action (approve and keep the conversation) first, then the others in their order (plan: approve in a fresh session, approve and compact first, save for later (a rejection: it is parked, not run), keep planning). A client that auto-approves picks the first, so Paseo's Auto Accept implements the plan in this conversation. A cancelled request closes the review.
- **Review findings.** `/review` findings come as a `session/request_permission` with the review actions (send blocking findings, send all, choose, dismiss).
- **Tool permissions.** A tool call that needs approval (see [Tool permissions](permissions.md)) asks with `session/request_permission` (the call's id and title as `toolCall`, the reason and what it would do as content). Options: run it once, then the scopes the configuration offers for the exact call (this session, this project, everywhere), and No. The landmark widths and typed patterns are the terminal UI's own. Declining with no scope is a denial; `--permissions` sets the mode for every session the server opens.
- **Questions.** The model's `ask` tool is offered only when the client advertises `elicitation.form`; each question becomes a form field (a choice, many choices, plus an optional typed answer). Without it the tool is hidden and the model asks in prose.

## Notices

Retry waits, compaction and other notices go out as `notice` updates when the client advertises `session.notices`. Any other client gets them on stderr, and during a prompt also as an italic line of the reply, so a long retry wait is visible.

## Not supported

Client `terminal/*` and `fs/*` execution APIs (mu reads, writes and runs commands itself), per-turn token usage and cost (context size is reported with `usage_update`), authentication methods, and session fork.
