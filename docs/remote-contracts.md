# Remote contracts: what a program that reaches other machines builds on

mu's core knows no transport: nothing in it speaks ssh, Kubernetes or any other way to reach a machine. A separate program plugs in through five contracts, and nothing else of mu. [`mu-remote`](../plugins/remote/README.md) (in `plugins/remote`, shipped with mu) is one such program, and the worked example; anyone can write another, in any language.

```
 this machine                                        far side
 ┌──────────────────────────┐  attach command   ┌──────────────────────────────┐
 │ mu --attach 'COMMAND'    │ ───stdin/stdout──▶│ mu attach --stdio ID         │
 │ (the terminal UI)        │ ◀─────────────────│   │ raw lines                │
 └──────────────────────────┘   (your transport)│   ▼                          │
                                                │ mu agent (the session)       │
                                                └──────────────────────────────┘
```

The transport is whatever `COMMAND` runs over: `ssh`, `kubectl exec -i`, a socket helper of your own. mu sees one pipe.

## Versions

| Contract | Name | Version | Environment |
|---|---|---|---|
| A | launcher | 2 | `MU_TASK_CONTRACT` |
| B | agents | 1 | - |
| C | attach | 1 | - |
| D | sources | 2 | `MU_SOURCES_CONTRACT` |
| E | helper | 1 | `MU_ATTACH_HELPER_CONTRACT` |
| - | wire | 39 | - |
| - | min_wire | 26 | - |

`mu contracts` prints the current numbers as one JSON line: `{"wire":39,"min_wire":26,"launcher":2,"agents":1,"attach":1,"sources":2,"helper":1}`. mu sets the environment variable in the environment of the program it runs under that contract (A: the launcher; D: each session source; E: the attach helper). A program that speaks one number checks it and refuses another, with a message that names both.

**Policy.** A contract's number goes up when a program written for the old number could break: a removed or renamed field, verb or flag, a changed meaning, a new required input. An optional addition keeps the number and gets a line in the contract's history list below. A program may therefore ignore fields and verbs it does not know, and must.

**The wire** is the protocol between an attached UI and its agent (`WireCommand`, `WireEvent`, the host calls). It is internal to mu and changes with every release that touches it. `wire` goes up on every additive change, so a capability is told by the number; `min_wire` (the oldest wire a build still speaks) goes up only for a change an older peer cannot ignore. Two ends settle on the highest wire both speak: with each side's range `min_wire..=wire`, the connection runs at `min(agent wire, client wire)` when `max(agent min_wire, client min_wire)` is not above it, and is refused otherwise. A peer that does not say `min_wire` (wire 26) speaks its `wire` only. A reader skips a line, event or command variant it does not know, and ignores fields it does not know. A transport carries it opaquely, line by line, and must not parse or buffer it. Only the first line of each side is stable:

- client to agent: `{"hello":{"wire":N,"min_wire":M,"version":"…", …}}` (more fields may follow; wire 21 adds `role` (`control` or `observe`, default `control`) and `attend` (default `true`); wire 27 adds `min_wire`);
- agent to client: `{"hello":{"wire":N,"min_wire":M,"version":"…", …}}`, where `wire` is the negotiated wire and `min_wire` the oldest the agent speaks, or, when the ranges do not overlap, `{"error":"the agent speaks wire 26..=27, the client wire 29: the agent is behind: update mu on the remote"}` (or `this client is behind: update this mu`) and the agent closes the connection.

Wire 39 lets a client requesting `Recent` history without a snapshot opt in with `history_checkpoint: ""` in its hello. If the agent can issue a checkpoint, it pushes `history_checkpoint` with an opaque string after the stored history. After `CaughtUp`, the client may offer the string on reconnect while it retains that history. `hello.host.history_retained: true` means the agent accepted the checkpoint and omitted the stored history. The live turn, state and pending requests still follow the normal attach rules. Without acceptance the client replaces its transcript as usual.

Wire 38 allows several interactive connections to a detached or terminal-hosted session. A `control` hello joins the shared command queue without displacing another client, even if it sets `take`. A new connection with the same nonempty client ID supersedes its previous interactive socket. `observe` remains available for watchers. Older agents may answer `Busy`; clients then join as observers without forcing a takeover.

A client hello with `snapshot: true` on wire 38 requests the newest transcript blocks, including the active turn. After `Role`, the agent pushes `session_snapshot` (`{blocks, earlier, preview?}`), then sends current state, pending requests and `CaughtUp` before live updates. Each block groups the events for one transcript item. When the newest page lacks conversation text, the optional `preview` string quotes the latest user or assistant message in the older snapshot blocks (up to 300 characters plus speaker and ellipsis). It is not a transcript block. A `snapshot:` cursor goes to `session_snapshot` (`{upto: cursor}`) on the same connection; stored history cursors go to `history_page`. Clients on earlier wires get the history requested in `history` instead.

Wire history: 37 adds the host calls `dependencies` (`()`, answers the list of optional programs and data on the host with their state), `dependency_plan` (`{id, action}`, answers the plan: its `plan` id, the facts the host will act on, `runnable` and guidance), `dependency_run` (`{plan}`, answers `()` once the run started) and `dependency_cancel` (`()`), and the pushed `dependency_step`. A client sends only an id and an action, then the plan id; it never sends a command, a URL or a path. The host runs exactly the plan it stored, plans again with fresh facts first and refuses with "the plan changed since it was shown: plan again" when they differ ("changed since shown"), and runs a plan once. External tools (Claude Code, Codex, Antigravity) are guidance only: their plan is not `runnable` and `dependency_run` refuses it. `dependency_step` pushes `{"Output": line}` for each line the fetch prints and `{"Done": {"Ok": summary}}` or `{"Done": {"Err": reason}}` at the end. An older agent answers these calls with an error.

36 adds optional `secret` (`{label, env, cwd, host}`) on `ApprovalRequest` and optional `secret` on `ApprovalDecision::Allow`, so a `bash` call can request a one-time masked credential from the UI and pass it only to that command's environment.

35 adds `Command::ReloadConfig` (`/reload`) so a client can ask a running agent to reload `config.toml` and `models.toml` from disk.

34 adds `session_move` on standalone `mu host --stdio` connections. Source calls are `export`, `read`, and `archive`; destination calls are `begin`, `write`, `install`, optional `start` (local), and `verify`. On startup failure `rollback` archives a stopped, unchanged destination copy. Chunks are base64. Disconnecting discards in-memory buffers, not an installed copy. Snapshot export requires matching mu versions.

33 adds acknowledged delivery on agent connections. A controller can send `{"message":{"id":N,"command":…}}` for `Prompt`, `FollowUp`, `Steer` or `Interrupt`. The agent answers that connection with `{"receipt":{"id":N,"accepted":true|false}}`. Other commands, request answers and host calls keep their existing forms.

The client uses a nonempty hello `client` ID unique to its message sequence, keeps it on reconnect, and sends new `u64` message IDs in increasing order. A retry uses the original ID and command. The running agent tracks the highest ID it enqueued for each client: an eligible message at or below that ID gets `accepted: true` without being enqueued again. An ineligible message (including one from a connection without control) or a new message that cannot be enqueued gets `accepted: false` and does not advance that ID. A receipt means enqueueing, not execution or completion; the remembered IDs do not survive an agent process restart.

The agent’s `hello.host.process_token` identifies the lifetime of the receipt ledger. The client retries automatically only when the new connection reports the same nonempty token. A resumed session can have the same session ID but a different process token.

Below negotiated wire 33, the client uses bare commands without receipts. `mu host --stdio` remains host-call only and ignores message lines, even at wire 33. Attach transports and tunnels carry message and receipt lines unchanged.

32 adds the `usage` host call for profile statistics (including unpriced replies) and cached subscription limits. Its arguments are `range` (`"24h"`, `"7d"`, `"30d"`, or `"90d"`) and optional `refresh_limits` (default `false`). Set `refresh_limits` to `true` to request fresh limits from the gateway and Antigravity.

31 adds optional `client_id` to connection records in `Role` events and live session rows.

30 adds `repo` (`{host, owner, name}` for the GitHub repository named by `origin`, or null) and `pr_links` (`[{host, owner, name, number, url, source, linked_at}]`) to the status snapshot.

29 adds `context` to `tail_read` replies: the latest assistant message's input tokens in the delta, including cache reads and writes but not output. The field is `null` when the delta has no assistant message and is reported even with `messages: false`. Older hosts may omit it.

28 adds `artifact` to the options of an ask (`{kind, target, blob, bytes, mime_type}`, in the `options` of the questions of `Ask`). `kind` is `image`, `document` (markdown or plain text) or `link`; `target` is the path on the agent's host or an `http(s)` URL; an image or document is kept as a blob in the agent's store, `blob` is its hash and `bytes` its size (at most 5 MiB for an image and 8 MiB for a document). A client on another machine asks for the blob with the `image_bytes` host call (`{blob}`, answering `{data_b64}`), as it does for a transcript image, and keeps it in its own blob store. A client that does not know the field shows the option without it. 27 adds the hello's `min_wire` and the negotiation above; a wire-26 peer that omits it speaks 26 only, and a wire-27 agent answers it at 26. 26 adds the command `ReloadContext` (read the context files again, in the session's directory), the host calls `context_trust` (`null` for the directories of the `@`-imports refused now, or a list of directories; answering `{dirs, refused}` after reloading the host's context), `context_untrust` (a directory; answering whether it was listed) and `context_list` (the trusted directories), and the field `refused_imports` (`[{importer, path, dir}]`) in the answers of `startup` and `set_cwd`. The host calls `review_diff` (`{cwd}`, answering `{scope, files: [{path, plus, minus, diff}], omitted}`: the working tree against the branch's base, or the uncommitted changes when the branch is the base; at most 200 files and 4,000 diff lines each) and `files_outline` (`{cwd, depth}`, answering `[{name, depth, dir}]`, folders first, hidden and build output left out, at most 400 lines) were added without a number change: an agent that predates them answers the call with an error, which the desktop app shows in the view. 25 adds the host call `history_page` (`{session, upto, budget}`, answering `{events, earlier}`) and changes the hello's `history` value `{"tail":n}` to `{"recent":bytes}`. `history_page` reads stored history by page: the events of the messages of a session file up to and including the session entry `upto` (the end of the file for `null`), reaching back about `budget` bytes of wire lines and on to the start of the turn it stopped in, with a `TurnMark` before each turn and the entry the earlier history ends at (`null` when the page starts the conversation). `recent` is the previous turn and up to that many bytes of the stored conversation before the turn in progress, whole turns only, and the catch-up begins with an `Earlier` event (`{"upto":entry}`) when there is more, for `history_page` to read. A client that wants the whole conversation says `all`. 24 adds the hello's `history` (`"all"`, the default; `"none"`; and, in 24 only, `{"tail":n}`). A connection that says `none` only follows the agent: its catch-up is the agent's state (the latest status, jobs, queue, todo, permission mode, thinking level and directory, a `TurnStart` when a turn runs, and every request still waiting, then `CaughtUp`), and after it the agent sends it the events that change that state (requests, `Answered`, `TurnStart`, `TurnEnd`, `TurnFailed`, status, jobs, queue, todo, `Woken`, errors, `Exit`) and nothing else: no prose, no tool output, no stored conversation. A connection that says `none` and does not `attend` does not count as a connection for `[agent] idle_stop`. `{"tail":n}` (24 only) was the last `n` stored messages and the turn in progress. 23 adds the hello's `host_only`. `mu host --stdio` is a host process: it speaks the same lines as an agent's socket, over its stdin and stdout, but answers only host calls (`Host` lines, replied with `HostReply`) and sends the values they produce as `Pushed`. Its hello answer is an agent's (`Hello`, with the host's facts) and no event follows it: no `Role`, no catch-up. A hello that does not say `host_only` is refused (`Error`), and an agent refuses one that does. The process serves one connection and exits when it ends (EOF on stdin or `Detach`), holding no session and leaving no owner record. 22 changes the host calls of the sign-ins and of MCP import, and adds the gateway sign-in's pushed steps. `gateway_login` (`Option<provider>`) answers once the program has started; its steps arrive as `gateway_login_step` pushes (`Url`, `Prompt {label, secret}`, `Notice`, `Done`). `gateway_login_input` (`{text}`, a secret) answers a prompt and `gateway_login_cancel` stops the program. `gateway_login_done` is gone: the host seals what the program wrote when it exits. `gateway_login` no longer returns a command (`LoginCommand`). `chatgpt_start` takes no argument and answers `{flow}`, the id the host minted; `mcp_login_start` takes `{name}` and answers `{flow}`. `mcp_servers` lists found servers as rows (`FoundRow`: tool, name, kind, target, a count of literal values) and the host keeps their entries for the listing; `mcp_add` takes a `NewEntry`, `Found(row)` or `Typed(entry)`. 21 adds the hello's `role` and `attend`, the `demoted` event (a connection lost control to another) and the `role` event (`control`, and the `controller` it watches). Several connections may attach to one agent; see docs/remote.md.

## A. Launcher (contract 2)

`[task] launcher = ["prog", "arg", …]` and `[task] launch = ["task", …]` in `config.toml`. `launch` names the agent kinds that use it (`task`, `scout`, a custom agent's name); `/review` and the subagents of a launched subagent stay local.

mu runs the launcher in the task's directory, in place of `mu --headless`, in a process group of its own. Its stdin and stdout carry the subagent stream exactly as a local child's do.

**stdin, first line: the task payload**, a JSON object:

| Field | Type | |
|---|---|---|
| `task` | string | what to do |
| `context` | string or null | shared background |
| `agent` | string | the agent kind (`task`, `scout`, a custom name) |
| `parentSession` | string or null | the parent's session file |
| `muVersion` | string | the parent's build; the worker's mu must match it exactly, or it refuses the task |
| `permissions` | object | the parent's permission mode and rules: `mode`, `session`, `searched`. A `yolo` parent sends `yolo` |
| `relay` | bool | the child has no credential: its model and search calls come back as `relay` lines |
| `relayModels` | array | the models a relayed child may ask for (with `relay`) |
| `relayTools` | array | tools the parent serves to a relayed child (with `relay`, when there are any) |
| `mirrorSession` | bool | send the child's session file as `entry` lines |
| `outputSchema` | object | typed output wanted (when set) |
| `model` | string | the model chosen for this task (when set) |
| `depth` | integer | this subagent's depth, 1 for a child of the main agent |

Later stdin lines are answers to the child's requests: `{"type":"approval","id":N,"decision":…}` and the relay's answers. A launcher that runs `mu --headless` itself passes the stream through unchanged; one that runs it elsewhere must carry every line both ways, and must number and keep the lines it sends in both directions if it reconnects, because to mu the stream is one pipe.

**stdout: the child's events**, one JSON object per line, with a `type`:

| `type` | Fields | |
|---|---|---|
| `tool` | `name`, `summary` | a tool call began (shown in the jobs panel) |
| `model` | `label` | the model in use |
| `entry` | `file`, `line` | one line of the child's session file (with `mirrorSession`) |
| `approve` | `id`, `request` | a tool call needs approval; mu answers with an `approval` line |
| `relay` | `id`, `call`, … | a model or search call of a relayed child; mu answers on stdin |
| `result` | `isError` (bool), `text` (string), `data` (any), `schemaOk` (bool) | the end |

A line mu cannot read is dropped (and quoted as the error text when no result comes). A `result` line does not end the stream: mu reads to end of file and then waits for the launcher to exit, up to 300 s, then kills its group. The launcher's exit code is ignored: a failure is the result's `isError`, or, with no result, the last 20 stderr lines.

**Environment** (on top of mu's own): `MU_TASK_CONTRACT=2`, `MU_TASK_DEPTH`, `MU_TASK_NAME` (the launch id: a slug of the task's name and 8 hex digits, a valid pod name and ref component), `MU_TASK_ROOT` (the git repository's root), `MU_TASK_CWD`, `MU_TASK_REF` (`refs/mu/task/<launch id>`), `MU_TASK_SESSION` (the parent's session file, when it has one), `MU_TASK_PARENT_PID`, `MU_TASK_MU_HOME`, `MU_TASK_PROFILE_HOME` and `MU_TASK_AGENT_DIR`.

- `MU_TASK_BUNDLE`: a git bundle holding exactly `MU_TASK_REF`, the commit of the working tree on top of `HEAD`, with its full history. The working tree includes untracked files that are not ignored. mu deletes the ref and the bundles when the run ends.
- `MU_TASK_RESULT_BUNDLE`: a path in the same private directory, an empty file to begin with. The launcher writes the result there as a bundle holding exactly `refs/mu/result/<launch id>` (the checkout's changes committed on top of the snapshot), or leaves it empty when nothing changed.
- stderr: `{"progress":"pulling image"}` lines go to the job's row in the jobs panel. Other lines are kept, the last twenty.
- **Security.** The launcher inherits mu's whole environment, which may hold API keys (`ANTHROPIC_API_KEY`, `MU_GATEWAY_*`); it must not forward it to a machine you do not control. A relayed child needs no credential.
- End: when the launcher exits, mu imports the result bundle (it must hold nothing but that ref, and the commit must descend from the snapshot; otherwise nothing is kept and the task says so). It then applies the changes when every file they touch is unchanged since the snapshot, and otherwise keeps the ref and says how to apply it. A task that failed or was cancelled leaves its changes unapplied.
- Cancel: mu sends `TERM` to the group and `KILL` thirty seconds later. The launcher stops its worker, writes whatever result it can, and exits.

## B. Agents (contract 1)

`mu agent list --json --watch` stays open. It prints a JSON line `{"reset":true,"upsert":[…],"removed":[]}` with the current agents, then `reset:false` lines with only new or changed rows and removed IDs. Send `refresh` on a line to reconcile even if nothing changed. The reply adds `"refresh":true` to the delta, including an empty delta if nothing changed. Initial and unsolicited deltas omit it and may arrive before the reply; they do not acknowledge the request. Wait for the marked reply before sending another `refresh`. Close stdin to stop. Local rows omit `kind`, `version`, `stale`, `wire` and `min_wire` from the one-shot format below, and add `modified` (Unix seconds) and, when untitled, `first_prompt` (string or null). `--watch --remote` instead omits `owner`, `repo`, `prs`, `wire` and `min_wire` from the one-shot format.

- `mu agent [--detach] [--resume ID | -c] [--model M] [--thinking T]` runs a session with no terminal. It prints `{"session":ID,"socket":PATH}` once it listens, or, with `--detach` (which leaves the terminal and logs to `<profile home>/logs/agent-<id>.log`), `{"id":ID}`. `--detached` (what `--detach` starts) is for mu's own use, and so is `mu --headless`, the local child that a launcher stands in for.
- `mu agent list --json` prints one JSON line per live agent here, oldest first: `id` (string), `kind` (`"agent"`), `cwd` (string), `started` (unix seconds), `title` (string or null), `client` (`{"host":…,"since":…}` or null: who is attached), `waiting` (bool: a request waits for a client), `locked` (bool: sealed state not yet unlocked). Optional additions, which keep contract 1: `clients` (every connection, `{"host":…,"since":…,"observer":true}` for one that only watches; `client` is the first interactive connection), `running` (bool: a turn runs), `repo` (`{"host","owner","name"}` or null: the GitHub repository the session's `origin` points at) and `prs` (the PRs the session is linked to, `[{"host","owner","name","number","url","source","linked_at"}]`, empty when none) and `owner` (string or null: who started the agent, `gui:<pid>` for the desktop app, set with `mu agent --owner`; the app adopts the agents of an owner whose pid is gone). A program ignores what it does not know. Further additions: `version` (string or null: the build, as the agent's `hello` says it), `wire` and `min_wire` (numbers or null: the wire range it speaks) and `stale` (bool: `version` differs from the `mu` that prints the list, or is unknown because the agent predates these fields). This `mu` always prints `clients`, `running`, `owner`, `version`, `wire`, `min_wire` and `stale`, and the desktop app requires every field above except `title`, `client` and `owner` of the local `mu`: a `mu` that prints fewer is refused with a message, not read as idle. `tests/golden/agent-list-row.json` is one row with every field, which the `mu` side's test produces and the app's test reads.
- `mu agent list --json --mobile` prints one object: `sources` (whether there are any session sources to run; none is run to find out) and `agents` (oldest first, including terminals with attach sockets). Each row has only `id`, `kind` (`agent` or `tui`), `title`, `cwd`, `started`, `controller` (host or empty) and `state` (`locked`, `waiting`, `running` or `idle`). Adding `--watch-states` returns only `agents` with `id`, `title`, `cwd` and `state`. Terminals accept `mu attach --stdio ID`, not agent lifecycle commands.
- `mu agent --detach --mobile` prints `{"id":ID,"cwd":PATH}`. With `--resume` and an absolute session path, it returns an existing agent or terminal serving that file instead of starting another agent.
- The phone app asks `mu host --stdio` for `mobile_recent` only for expanded or searched history. It asks `mu host --stdio --sources` for `mobile_gateway` with one operation: `destinations`, `overview`, `watch`, `attach`, `start` or `act`.
- `mu agent restart ID|--all|--stale [--stale] [--json] [--wait SECONDS]` replaces agents with ones started by the `mu` that runs the command (so run it after installing), on the same session and in the same directory (`mu agent --resume ID --detach`; options given when the agent started, such as `--model` and `--permissions`, are not kept). `ID` restarts one agent, `--all` every agent here, `--stale` (alone or with `--all`) the ones whose `stale` is true. An idle agent restarts at once. A busy agent (`running`) restarts when its turn ends, waiting up to `--wait` seconds (default 600) and failing after that. An agent that waits for an answer (`waiting`) is left running and unchanged. The old agent closes its connections without an `Exit` event, so an attached UI reconnects to the new agent. One line per agent; with `--json` `{"id":…,"status":"restarted"|"skipped_waiting"|"failed","reason":string or null}`. The exit code is 1 if any agent failed (a skipped one is not a failure) and for an `ID` no agent matches (message on stderr, nothing on stdout).
- `mu agent stop ID` ends a running agent here with SIGTERM, waits up to 15 s for it to go and exits 1 if it still runs. `mu agent cancel ID` cancels its current turn. `mu notify ID TEXT|-` leaves it a message (`-` reads the text from stdin). ID is a session id or a prefix of one.
- `mu attach --stdio [ID] [--socket PATH]` is a raw pipe between its stdin and stdout and the agent's Unix socket. With no ID it finds the one agent running in the current directory; `--socket` names a socket instead. The socket is private (mode 0600 in a 0700 directory): whoever can run this can already read the agent's memory and `auth.json`.

Connection objects in `client` and `clients` may include the attach hello's `client_id`. A reconnecting client can reuse that ID; `host` is a display name, not a connection identity.

## C. Attach client (contract 1)

`mu --attach COMMAND [--state-key PATH]` runs the usual terminal UI as the client of an agent over the pipe `COMMAND` gives. `COMMAND` runs under `/bin/sh -c`; its stdin and stdout are the stream, and each stderr line shows as a notice (before the first hello they are kept as the error text, so an adapter's diagnostics reach the user). mu waits 30 s for the agent's hello. When the command exits, mu says `connection lost; reconnecting` and runs it again immediately, then after 1 s, 2 s, 4 s … up to 30 s; the conversation is repainted from the agent's catch-up. `--state-key` is the SSH ed25519 private key that unlocks a sealed agent (`~/.ssh/id_ed25519` by default).

**The stream is plain JSON lines.** mu does not encrypt it, so it is as private as `COMMAND`'s transport: ssh or `kubectl exec` hides it from the network, but the API server of a cluster, a proxy or anything else in the path sees all of it, including a key saved with `/login`, a ChatGPT or MCP sign-in address pasted into the client, and the data key that unlocks a sealed agent. A transport that adds an encrypted channel and ends it next to the agent (as `mu-remote` does) protects those too.

## D. Session sources (contract 2)

With `MU_SOURCES_WATCH=1`, `mu-remote rows` can return a stream of lines `{"watch":1,"remote":"devbox","reset":true,"upsert":[…],"removed":[],"target":{…}}`. Each delta applies only to its named remote: replace its rows on reset, otherwise update by ID and remove the listed IDs. `target` is the capability line with `list_complete` or `list_failed`. A failure without reset leaves the previous rows for display only. A failure with reset withdraws the configuration; discard its rows and commands. Neither proves an agent stopped. With no trusted remotes the stream starts with `{"watch":1,"empty":true}` and waits for configuration changes. A source that returns ordinary rows and exits still works.

Send `refresh` on a line to request reconciliation. Each participating remote's reply adds `"refresh":true` to its delta, including an unchanged listing or a failed attempt. Only a marked successful reply supplies new evidence for that remote; unsolicited changes use its previous reconciliation. Replies can arrive independently. Once all requests have answered, failed or been withdrawn, the stream prints `{"watch":1,"refresh":true}` with no remote, including when there was nothing to query. Wait for this line before sending another `refresh`. Close stdin to stop.

A client can use an SSH host as a gateway by running `mu host --stdio --sources` there. Call `live_sessions` before `new_agent`, `remote_action` or `remote_maintain` **on the same stream**: the process remembers the commands advertised by that listing. Without `--sources`, the standalone host does not run session sources. A client must not treat a source row as a local agent on the gateway.

`[sessions] sources = [["prog", "arg", …], …]` in `config.toml`. Unset, mu uses `[["mu-remote", "rows"]]` when a `mu-remote` sits beside its own binary or on the `PATH`; a list of any length, `[]` included, replaces that. mu runs each command **as an argument vector, with no shell**, all at once, each with a 20 s limit, off the UI thread, whenever the Sessions tab refreshes. `MU_SOURCES_CONTRACT=2` is in its environment. A command that fails or is slow adds no rows. Each prints one JSON object per line (a line that is not one is skipped):

| Field | Type | |
|---|---|---|
| `id` | string | required |
| `cwd`, `started`, `title`, `client` (`{host, since}`), `waiting`, `locked`, `running` | | as in `mu agent list --json`; a row without `running` reads as idle, so a source that knows whether a turn runs says so |
| `clients` | array of `{host, since, observer}` | optional complete connection list, as in `mu agent list --json`; an empty array means no connections, while an absent or null field means unknown. Both `client` and `clients` entries may carry `client_id`. |
| `host` | string | the machine, shown in a column; the source's name when absent |
| `hint` | string | how to open the row, shown in the tab's status line when there is no `attach` |
| `attach` | array of strings, or string | what opens it: `Enter` hands the terminal to `mu --attach` with it, and comes back to the tab |
| `helper` | array of strings, or string | becomes `MU_ATTACH_HELPER` for that attach (contract E) |
| `state_key` | string | becomes `--state-key` for that attach |
| `stop` | array of strings | ends the agent there |
| `cancel` | array of strings | cancels the agent's current turn |
| `notify` | array of strings | leaves the agent a message: it arrives on stdin, one line |

`attach` and `helper` as an array are an argument vector: mu quotes each word for `sh` and joins them, so an agent id from a remote never reaches a shell unquoted. This is the preferred form. A string is a shell line run as written, and so is the source's responsibility to quote. An empty array or a blank string means none. A row is not a local session: it has no pid. `stop`, `cancel` and `notify` are argument vectors only (no string form); an empty array or a blank first word means none, and a field of any other shape is ignored without dropping the row. `S` (after a confirmation), `s` and `n` on a row run them where the source ran, with no shell and `MU_SOURCES_CONTRACT` set, with a 60 s limit; the first line of stdout is shown, or on failure the first line of stderr. Without them those keys do nothing on the row.

**Starting an agent.** A line with no `id`, a `remote` (a name, which `/remote` takes) and a `new` argument vector says that agents can be started there: `{"remote":"devbox","new":["prog","new","devbox"]}`. `/remote new NAME [ARGS…]` runs `new` with the words after the name appended (each as one argument, with no shell), in the session's directory, with `MU_SOURCES_CONTRACT` set and a 300 s limit. The desktop app also passes `--resume ID` (and `--dir PATH` when known) to `new` to restart an exited remote agent on the same session: if an agent already holds `ID`, the command returns its row rather than starting a second one. The first line it prints must be a row for the new agent, as above, with `attach` (and `helper`, `state_key`, `stop`, … when it has them): mu hands the terminal to `mu --attach` with it. Without `attach` mu shows the row's `hint`. On failure the first line of stderr is shown. A source should print the line only for a remote that answers and that it may start agents on; a name two sources both give goes to the later one.

**Updating a remote.** The same line may carry `update` and `status` argument vectors and `stale_agents`: `{"remote":"devbox","new":[…],"update":["prog","update","devbox"],"status":["prog","status","devbox","--json"],"stale_agents":2}`. `/remote update [NAME|--all] [FLAGS…]` runs `update` (for every remote that offers it with `--all`, or with no name) and `/remote status [NAME]` runs `status`, each with the words after the name appended, then `--json` unless it is there, with `MU_SOURCES_CONTRACT` set and a 30 minute limit. Each prints one JSON line (the first line of stdout is used, also when the command fails): `update` `{"remote","status":"updated"|"up_to_date"|"upstream"|"unsupported"|"skipped"|"failed","from","to","reason","restart":{"restarted","skipped_waiting","failed","agents"}|null}`, `status` the object `mu update --check --json` prints (`version`, `wire`, `min_wire`, `update`, `upstream`, `gateway`) plus `remote`, `agents` and `stale_agents`. `stale_agents` counts the remote's agents that run an older build than the `mu` installed there, from the agent list the line is made from (no network call). A row may carry `version` (the build its agent runs) and `stale`. A program that does not know the fields ignores them.

**Profile usage.** An id-less capability line may carry `host`, an argument vector or shell command that opens a `mu host --stdio` stream. If no `host` command is advertised, `/usage` can use a live agent's `attach` stream as a non-attending observer. Either stream must negotiate wire 32 or newer and report the same profile as the client.

**Complete agent listing.** `mu-remote rows` adds `"list_complete":true` to the `remote` capability line only after its adapter successfully lists that trusted remote. The marker covers all agent rows for that exact remote name in this poll, including a successful empty listing; it does not cover workers or client connections. mu recognizes only a literal JSON `true` on a line with a nonblank string `remote` and no `id`, from a source command that succeeds.

If a trusted remote fails to list, `mu-remote rows` emits `{"remote":"name","list_failed":true}` instead. This lets the desktop app keep the last rows visible without treating them as current evidence or advertising a start command. An untrusted remote emits neither marker.

If a nonblank line is neither a valid agent row nor a JSON object with `remote` and no `id`, mu discards all completeness markers from that command's output. This includes agent rows rejected for malformed fields such as `clients`. Valid agent rows and commands are still usable, and markers from other source commands are unaffected. A missing agent row means the agent is absent only when its host has a retained completeness marker. Without the marker, a missing row is unknown, even when the source reports other agents or start or maintenance commands for the same host. Older consumers ignore the optional field; the sources contract stays at 2.

**Connection evidence.** For rows that name the same host and agent, an exact `client_id` match in any `client` or `clients` entry establishes that the client was present. A client can be ruled out only if every such row carries a `clients` array, every reported connection has a nonempty ID, each array includes the row's controller if reported, and the sets of IDs agree. Otherwise a non-match is unknown.

**Trust.** A configured source is trusted as much as the launcher is: `Enter` runs what it prints, as you, and so does `/remote new`.

History: 2 added the argument-vector form of `attach`, and `helper`, `state_key`, `stop`, `cancel` and `notify`. (1 had `attach` as a shell line only.) The `remote`/`new` line was added to 2 later, without a new number: a source line that lacks an `id` was skipped before. So were `update`, `status` and `stale_agents` on that line and `version`, `stale` and `clients` on a row, and the host call `remote_maintain` (`{verb: "update"|"status", remote: name|null, args}`, answering `[{remote, ok, text}]`) that runs them.

## E. Attach helper (contract 1)

`MU_ATTACH_HELPER` in the environment of the `mu --attach` client: a shell command line, set by whatever started the client (or by a session source's `helper`). mu runs `sh -c '<helper> "$@"' mu-attach-helper VERB ARGS…` and passes the arguments as separate words, so the helper may take arguments of its own (the `$EDITOR` pattern). `MU_ATTACH_HELPER_CONTRACT=1` is in its environment. Paths are on the agent's machine.

| Verb | stdin | stdout | | stdout limit | time limit |
|---|---|---|---|---|---|
| `forward PORT` | - | one JSON line `{"local":N}` | Make `127.0.0.1:N` on this machine reach `localhost:PORT` on the agent's machine, then return and leave it open | 4 KiB | 30 s |
| `unforward PORT LOCAL` | - | - | Remove that forward | 4 KiB | 30 s (5 s in all when mu quits) |
| `read PATH` | - | the file's bytes | Read a regular file | 512 MiB | 10 min |
| `write PATH` | the bytes | - | Create PATH (and parent directories), mode 0600; fail if it exists | 1 MiB | 10 min |

- Failure is a non-zero exit; the first line of stderr is the error text shown. Exit code **64** means "not supported here": mu then falls back to `read_bytes` and `write_bytes` host calls over the attach stream (32 MiB at most) for files, and reports that this remote cannot forward ports.
- Past its stdout limit or its time limit, mu kills the helper's process group. Children a helper leaves holding its output open are given 0.5 s after it exits.
- `read_bytes` and `write_bytes` are host calls like the others, available with or without a helper: `read_bytes {path, max}` answers `{size, data_b64}`, and `write_bytes {path, data_b64}` creates a file that must not exist. Neither has a list of allowed paths, and it does not need one: a client that can attach is already as trusted as the agent's socket owner.

## Minimal examples

A session source that lists one agent on `devbox`, opened over ssh (`sources = [["sh", "/path/to/source.sh"]]`):

```sh
#!/bin/sh
[ "${MU_SOURCES_CONTRACT:-2}" = 2 ] || exit 1
printf '%s\n' '{"id":"3f2a","host":"devbox","attach":["ssh","devbox","mu","attach","--stdio","3f2a"]}'
```

A helper that supports nothing, so mu uses the attach stream for files and says ports cannot be forwarded:

```sh
#!/bin/sh
exit 64
```
