# mu — design

A terminal coding agent with pi's pluggability and omp's capabilities, where the memory it holds is the
user's content plus what the user is using right now. A Rust core does the agent work; every other
feature is a plugin that loads on use.

Status: early and experimental, changing quickly; no stable version (see README, Status). All decisions so far are recorded in place.

## Principles

1. **Resident memory = content + active capability.** Content (conversation, tool output, images) may use
   whatever it needs. Anything incidental — runtimes, eager initialization, idle processes, caches nobody
   reads, allocator retention — must go to zero.
2. **Load on use.** Nothing starts, parses or allocates until the user or the model needs it.
3. **omp-compatible files.** Context files, skills, rules, MCP config and sessions work unchanged.
4. **Reuse before rewrite.** omp's MIT-licensed Rust crates for tools; gateways for OAuth and other providers are plugins (`mu-gateway`, in this repo, wraps omp's); native clients only for API keys and the ChatGPT sign-in.

## Why

Measured 2026-10-23 on this machine (method in the appendix), except the mu row (2026-11-25). [`BENCHMARKS.md`](BENCHMARKS.md) has the current comparison on a scripted task.

| Agent | Private RAM per idle session | Notes |
|---|---|---|
| omp 18.12.6 | 165 MB (133 MB with extensions, LSP, skills, rules off) | Disabled features stay resident; plus machine-wide helpers of 97 + 23 + 23 MB |
| pi 1.4.0 | 72 MB | Node runtime floor |
| Codex CLI (Rust) | 27 MB | 308 MB binary; everything bundled |
| mu | 3.4 MB (24 MB total with the binary's shared pages) | Without its gateway pair, which is shared by all sessions and only needed for providers without an API key in mu: 199 MB private, 275 MB total idle |
| Rust floor (HTTPS + TLS + async runtime) | 0.6 MB | 6.2 MB binary |

## Architecture

```mermaid
flowchart LR
  subgraph core["mu core (one binary)"]
    loop[agent loop] --- prov[provider client]
    loop --- sess[sessions]
    loop --- tui[terminal UI]
    loop --- tools[built-in tools]
    loop --- host[plugin host]
  end
  host <-->|JSON-RPC over stdio, started on use| gw[gateway provider plugin]
  host <-->|JSON-RPC| web[web]
  host <-->|JSON-RPC| mem[memory]
  host <-->|MCP| mcp[any MCP server]
  loop -->|spawns mu --headless| sub[subagent]
```

## Core

| Component | Responsibility | Reuse |
|---|---|---|
| Agent loop | Turns, tool execution, model roles, thinking levels, compaction, modes (built-in plan mode and user-defined modes, `docs/modes.md`). Within one assistant message, up to 8 calls run concurrently on the loop's thread. Reads wait for earlier execs; execs (foreground bash in independent shells) can overlap reads and other execs. Writes, interactive calls and approvals run alone in order. Hooks and start events run call by call in message order, results are appended in call order | — |
| Provider client | Streaming requests, retries, thinking mapping and usage, over three wire formats (Anthropic Messages, OpenAI Responses, Chat Completions) to a provider's own API with the user's key or ChatGPT sign-in, or Anthropic Messages to a gateway provider plugin's endpoint | — |
| Sessions | omp v3 JSONL tree (`id`/`parentId`), resume; a running `-p` run can be stopped at a tool boundary and taken over (`mu take`); owners are recorded in `<profile home>/run/` (pid, kind, agent, cwd, parent; the jobs panel's Sessions tab lists the live ones); a per-session inbox in `<profile home>/inbox/<id>/` that `mu notify` fills and an interactive owner drains (`SIGUSR2` wakes it); the file format is unchanged. Branching (`/fork`) and checkpoint/rewind (`/rewind`) are implemented | — |
| Context | AGENTS.md / CLAUDE.md discovery, skills, `RULES.md`, prompt templates, slash commands | — |
| Stream rules | Regex rules checked against the model stream; on match: abort, inject the rule, retry | — |
| Built-in tools | read, write, edit (hash-anchored), bash, grep, glob, todo, ask | `omp-edit`, `omp-shell`, `omp-xfs`, `stencil-diff`, `omp-vcs` |
| Output spill | Tool output above a threshold goes to `artifact://` files, not the heap. Images are stored once as content-addressed blob files (`<profile home>/blobs/<sha256>`) and messages keep only omp's `blob:sha256:<hash>` reference; the bytes are read back when a request is built. mu also reads blobs from omp's own store, so omp sessions with images load; omp does not read mu's store | — |
| Subagents | Spawn `mu --headless` with a task; receive a schema-validated result. A `task` item may carry `outputSchema` (omp's name); the child then gets omp's `yield` tool (`{data}` or `{error}`; `data` is checked against the schema and a mismatch comes back as a tool error to retry). The `result` NDJSON line gains `data` and `schemaOk`; `text` and `isError` stay. A schema task with no valid `yield` fails (one nudge turn first). Validation is a small in-tree validator (no `$ref`), not a crate. | — |
| Plugin host | Manifests, lazy start, lifetimes, hooks, MCP client | — |
| Terminal UI | Inline rendering into the terminal's scrollback; streaming markdown, diffs, status line | — |

Stream rules stay in the core because they run on every streamed token; a process hop there buys nothing.

## Crates and layers

The core is a workspace of crates. Each depends only on the ones above it in this table, and the compiler rejects a cycle; a new edge is a `Cargo.toml` change that shows up in review. `mu-common` is shared with the plugins; `mu-testutil` is a dev-dependency, and an optional dependency of `mu-agent` and `mu-provider` behind their `test-support` feature, which only test builds enable.

| Crate | Holds | Depends on |
|---|---|---|
| `mu-common` | paths, fs, rpc, time | — |
| `mu-base` | protocol and foundation: messages, the agent event protocol, the tool contract (`tool`), text helpers, process and pty handling, `jsoncache`, schema validation, secrets redaction, config, model types and roles, git, `mem` | mu-common |
| `mu-provider` | provider client and wire formats, model catalog, discovery and pricing, the API-key store, the ChatGPT sign-in (`auth/chatgpt`), the gateway source, quota and prices | mu-base |
| `mu-session` | session files, tail reader, the notify inbox and sender, run control (stop, terminate, live-run check) | mu-base |
| `mu-tools` | built-in tools (`tools/`, with the shell), background jobs, the plugin host, the MCP data layer, context discovery | mu-base, mu-provider, mu-session |
| `mu-agent` | the agent loop, compaction, the system prompt, plans, review core, `AgentHandle` and `build_agent` | mu-base, mu-provider, mu-session, mu-tools |
| `mu-tui` | the terminal UI, themes, tree-sitter syntax highlighting | mu-base, mu-provider, mu-session, mu-tools |
| `mu` (root) | `main.rs`, `cli/`, `run/` (modes, setup, signals, headless, ACP), `workflow/` (deliver, plan and review commands, notify, take), `update.rs` | everything |

The tools-to-provider edge exists because the plugin host serves `core/complete` through the provider client. Nothing depends on `mu-tui` or `mu`. Test-only hooks sit behind a `test-support` feature of the crate that owns them, enabled from `[dev-dependencies]` so release builds never contain them.

### Errors

Inside a crate, errors are `anyhow`. Where a caller branches on the kind (a session lookup that is ambiguous, a stop request that found the run gone, a missing model), the function returns a typed enum with a `Display` impl, and callers match on the variant, never on message text. `String` is for display and RPC boundaries only: a tool result, a status line, a JSON-RPC message. A JSON-RPC error that a peer may branch on carries a machine-readable `kind` next to its `message` (`mu_common::rpc::kind`; today only `no_model`).

## Plugins

### Protocol

- **Transport:** JSON-RPC 2.0, newline-delimited over stdio — MCP's stdio framing. An MCP server is a plugin
  that only provides tools.
- **Manifest:** each plugin ships a static `plugin.toml`. The core reads manifests at startup (small files)
  and advertises their tools to the model **without starting the plugin process**.

  ```toml
  name = "web"
  command = ["mu-web"]
  lifetime = "idle:10m"           # session | idle:<duration> | call
  hooks = []                      # e.g. ["tool_result:write"]
  required_hooks = []             # subset of hooks; see Hooks
  timeout = "300s"                # native tool calls; default 300s

  [[tools]]
  name = "fetch"
  description = "Fetch a URL and return it as markdown"
  schema = "schemas/fetch.json"
  tier = "read"                   # read | exec (default): a read tool needs no approval in any mode
  ```

- **Activation:** a plugin process starts on the first call to one of its tools or commands, or the first
  occurrence of a hook it subscribes to. A plugin subscribed to a per-turn hook therefore starts on the first
  turn — that is use, not waste.
- **MCP servers:** each server in `mcp.json` is a plugin slot with no `plugin.toml` that only provides tools. A
  stdio server's process is the server itself; an http server's process is the `mcp-http` bridge. The core speaks
  MCP (`initialize`, `tools/list`, `tools/call`, `notifications/cancelled`; answers `ping` and `roots/list`)
  instead of the plugin protocol, and everything else — spawn, lifetimes, `/plugins` — is the plugin host's.
  The tool list is cached on disk (`<profile home>/mcp/tools/<hash>.json`), keyed by a hash of the server's config,
  and checked again whenever the server actually starts. Nothing starts at launch; the first session after a
  config change starts the server once, when the first turn builds its tool list, and a server started only to
  list tools exits after 60 s unless it is used. A server that fails to list is left out of that session. Esc and
  signals interrupt the listing, and connecting and listing are bounded (30 s, or 60 s when the server's `timeout`
  is 0). MCP results above 50 KB keep their head and spill the full text to `artifact://`; native plugins size
  their own output.
- **Lifetimes:** `session` (until the session ends), `idle:<duration>` (exit after inactivity), `call` (exit
  after each call).

### Hooks

| Hook | Fires | Plugin may | Used by |
|---|---|---|---|
| `session_start` | Session opens or resumes | Return context to inject | — |
| `prompt_submit` | User sends a prompt | Return context to inject | memory (snapshot on the first prompt; starts queued reviews) |
| `tool_call` | Before a tool runs | Block, rewrite arguments | approval-style plugins |
| `tool_result:<tool>` | After a tool runs | Append context to the result | result-annotating plugins |
| `turn_end` | Assistant turn completes | Observe the turn | advisor |
| `pre_compaction` | Before compaction | Return context to preserve | memory (starts a background review) |
| `session_end` | Session closes | Flush state | memory (queues a review) |

Hooks other than `tool_call` run concurrently under one deadline (30 s; 10 s for `session_end`). `tool_call` hooks run one at a time in plugin-name order, each on the arguments the previous one returned, so rewrites compose and never race; a block stops the chain. A hook that fails or times out is skipped with a notice (a timeout also skips that plugin's hooks for 5 minutes): the call goes ahead. A plugin that lists `tool_call` in `required_hooks` (it must also be in `hooks`) is fail-closed instead: its failure or timeout blocks the call, and it is never skipped.

### Plugin ↔ core calls

| Direction | Call | Purpose |
|---|---|---|
| plugin → core | `core/complete` | One-off model call through the configured providers (memory summaries, advisor, commit messages). An error with no model for the role carries `kind: "no_model"` |
| plugin → core | `core/tool` | Invoke a built-in tool. *Not yet implemented; add it when a plugin needs it.* |
| plugin → core | `ui/notify`, `ui/confirm`, `ui/select`, `ui/input` | User interaction (the subset pi's RPC extension UI proves workable). Only `ui/notify` is implemented; `ui/confirm`, `ui/select` and `ui/input` are *not yet implemented* — add them when a plugin needs them. |
| plugin → core | `core/secrets` | Native plugins: a sealed key-value store. Params `{op: "get"\|"put"\|"delete"\|"info", name?, value?}` with base64 values; `get` returns `{value}` (null when absent), `put` `{}`, `delete` `{deleted}`, `info` `{sealed, unlocked}`. The namespace is always the calling plugin's (`<profile home>/secrets/plugin-<name>/<name>`), never chosen by the plugin. With [state encryption](docs/remote.md#encrypted-state) on, values are sealed and a locked agent answers `locked: attach to unlock` |
| plugin → core | `core/mcpSecret` | Only from an MCP http bridge: `{op: "get"\|"put"\|"delete", value?}` on the OAuth blob (a JSON string) for its server, kept in the secret store under the server's OAuth key (the http URL, or a stdio server's `auth.resource`). A `get` of nothing marks the server as needing `/mcp login <name>` |
| plugin → core | `core/webSearch` | Web plugin only (other plugins get an error): the chosen search backend and the one key it needs, for a `web_search` call |
| core → plugin | `tool/call`, `hook/<name>` | Dispatch |

Tool results carry `content` for the model and optional `display` for the user, as in pi.

### First-party plugins

All omp features outside the core become first-party plugins that load on use.

| Plugin | Day one | Implementation |
|---|---|---|
| gateway | optional | Any plugin whose manifest says `provider = "gateway"` and serves `provider/endpoint` and `provider/prices`. It serves every provider without a native API key in mu, subscription logins, account pools and quota. Two ship with mu, both from the `mu-gateway` binary: `gateway` (`plugins/gateway`) wraps omp's auth broker and gateway and is the only code that runs the omp CLI; `gateway-pi` (`plugins/gateway-pi`, `--backend pi`) runs a proxy extension inside `pi --mode rpc` over pi's model registry and is the only code that runs pi. `[gateway] plugin` picks one. See Providers. |
| mcp-http | yes | Rust (`rmcp`); a raw relay between a server's NDJSON on stdin/stdout and a remote Streamable HTTP MCP endpoint, started once per http server. It also does MCP OAuth (`login` and `token` modes, tokens kept through `core/mcpSecret`). It is a separate Cargo project outside the workspace so that the core does not build `rmcp`; it installs its own rustls crypto provider. It answers any other `core/*` request a server sends with -32601. |
| web | yes | Rust; fetch. Search goes only through the backend the user chose (`/web`, see `docs/web.md`): Parallel or Exa, keyless or with a key, or Anthropic's or OpenAI's own search tool with that provider's key. Until a backend is chosen, no search contacts anything. |
| memory | yes | Rust; curated markdown memory per repository plus a user file, versioned in git, reviewed in the background by the `memory` role, with FTS5 search over past sessions. See docs/memory.md. |
| prediction | yes | Rust; word n-gram by default, optional SmolLM2-135M. See Prediction below. |
| debugger, eval, github, browser, ssh | later | — |
| advisor, commit messages, export/share, usage display | later | Need `core/complete` / `turn_end` |
| voice | later | — |
| agent hub, agent messaging, collab, live streaming | later | Need a session API beyond the hooks above |
| vibe, autoresearch, autolearn, auto-thinking, compress, marketplace | later | — |

### Prediction

- `mu-predict` (`plugins/predict`) answers `predict/complete` for each composer keystroke (the host waits 300 ms) and takes `predict/observe` for each submitted prompt. `shutdown` saves SmolLM's recent prompts. It exits after 10 idle minutes.
- Word engine: the n-gram by default, rebuilt at start from the omp, Claude Code and mu prompt histories. `[predict] engine = "smollm"` selects SmolLM2-135M instead (opt-in). `State::complete` order: whole-prompt repeat, word ghost at or above `threshold`, identifiers from the last reply.
- Weights are never bundled. `mu predict setup smollm` downloads three pinned files into `<mu_home>/models/SmolLM2-135M/` through curl, into `.part` files, and checks SHA-256 before the rename. Startup checks sizes only. Missing or mis-sized weights leave the n-gram in place and send one `ui/notify` notice.
- Loading runs on its own thread, so `initialize` returns at once. Requests made before the load finishes use the n-gram. `threads` narrows SmolLM's CPU pool by setting the affinity mask of the loading thread (Linux only).
- Latest wins: one worker thread runs the engines in arrival order. A ghost request overtaken while it waits in the queue gets an empty ghost without being computed; the one already running finishes.

## Providers

- **Native providers:** Anthropic, OpenAI and Baseten are called directly with an API key the user adds in mu
  (`auth.json` per profile, `mu auth`, `/login`; see `docs/providers.md`). Routing is explicit: a provider is
  native only when mu's key store has an entry for it, so an environment variable alone never moves
  `anthropic/*` from a subscription to per-token billing. Three wire formats sit behind one seam
  (`provider::wire`): Anthropic Messages, OpenAI Responses and Chat Completions (Baseten is a preset of the
  generic client). Model limits, prices, reasoning ladders and Chat Completions quirks come from a snapshot of
  omp's catalog regenerated on every bump (`crates/mu-provider/src/model/catalog.json`), plus live discovery for Baseten. A
  session that uses only native providers starts no gateway.
- **ChatGPT plan:** `openai-chatgpt/*` models are called directly with the user's ChatGPT sign-in: OAuth against `auth.openai.com` with a dynamically registered client, then the Responses API with a Bearer access token. The sign-in never goes through the gateway. Its state is the `chatgpt` section of `auth.json` (store version 3). Plan models have the same ids as `openai/*`; the model picker chooses between key and plan, with no precedence rule.
- **Gateway:** every other model, and every provider without a key or sign-in in mu, is served through a
  gateway provider plugin (`provider = "gateway"`). The contract is `provider/endpoint {clientPid, start}`
  (returns `{baseUrl, token}`, or `null` when `start` is false and nothing runs), `provider/prices {}` (the
  price list), and a base URL that serves Anthropic Messages at `/v1/messages`, `/v1/models` and `/v1/usage`
  (see `docs/providers.md`). The core speaks one wire protocol, Anthropic Messages, to it and holds no
  credentials for those providers. The core never runs omp or pi by name. For `/login` the plugin
  optionally serves `provider/logins`, `provider/login` and `provider/login_done`: it names the sign-in program
  (and the environment it needs), the core runs whatever that is on its terminal, and the plugin seals what it
  wrote afterwards. The omp-wrapping implementation (`plugins/gateway`), its lifecycle, state
  layout, idle memory (about 275 MB total, 199 MB private; `BENCHMARKS.md`) and the open risk of sharing
  omp's credential store with running omp sessions are in that plugin's README. The pi backend has no quota
  windows (`/v1/usage` is empty), signs in with `pi auth login`, keeps its credentials in pi's own files
  (outside mu's state encryption), and has no omp catalog row for models only pi knows.

## Compatibility

Reads omp's files in place. Agent dir: `~/.omp/agent`, or `~/.omp/profiles/<name>/agent` for a profile;
`PI_CODING_AGENT_DIR` overrides.

| Artifact | omp location | mu |
|---|---|---|
| Context files | `<agent>/AGENTS.md`, nearest non-empty `.omp/AGENTS.md`, `AGENTS.md` / `CLAUDE.md` conventions | Read |
| Sticky rules | `<agent>/RULES.md`, `.omp/RULES.md` | Read; carried on every request |
| Stream rules | omp rule files | Read |
| Skills | `<root>/skills/<name>/SKILL.md`, one level deep | Read |
| MCP servers | `<agent>/mcp.json`, `.omp/mcp.json` (also `.omp/.mcp.json`, `<agent>/.mcp.json`, `./mcp.json`, `./.mcp.json`) | Read: stdio and Streamable HTTP servers, merged and named like omp's (`mcp__<server>_<tool>`). Legacy SSE servers are skipped with a warning. Project files (in the working directory) need trust: their servers start only after `/mcp trust` (or **Trust** in the startup dialog), and again when the file's servers change. Unlike omp, which does not gate them. Agent-dir files are always trusted. `/mcp` is the one writer: add, remove and `disabledServers` / `enabledServers` edits to these files (nothing else in a file changes; an unparseable file is left alone) and a live sync of the running servers. OAuth is mu's own (the `mu-mcp-http` bridge, `/login mcp:<name>`); logins made in omp are not reused |
| Sessions | `<agent>/sessions/<encoded-cwd>/<ts>_<id>.jsonl`, v3 tree; blobs `<agent>/blobs/<sha256>` | Written in omp's v3 format to mu's own directory; omp opens them with `--resume <path>` or `--session-dir` |

pi (`~/.pi/agent`, or `PI_CODING_AGENT_DIR`; read once when it is omp's dir too; project `.pi/`) is read next to omp, after it on a clash:

| Artifact | pi location | mu |
|---|---|---|
| Context files | `<agent>/AGENTS.md` (also `AGENTS.override.md`, `CLAUDE.md`); `AGENTS.override.md` replaces the others in a directory | Read (the override rule applies to every directory) |
| Appended instructions | `<agent>/APPEND_SYSTEM.md`, `.pi/APPEND_SYSTEM.md` | Read as sticky rules. `SYSTEM.md` (replaces pi's prompt) is not |
| Skills | `<agent>/skills`, `.pi/skills`, searched recursively | Read, recursively here (omp's roots stay one level) |
| Prompt templates | `<agent>/prompts`, `.pi/prompts` | Read as slash commands with pi's argument syntax |
| MCP servers | `<agent>/mcp.json`, `.pi/mcp.json` | Read; `timeout` is seconds; `!command` values are not run (the server is skipped); never edited by mu; the project file needs trust |
| Sessions | `<agent>/sessions/--<path>--/<ts>_<id>.jsonl`, v3 tree | Open by path with `--resume <file>`; pi's `system` messages are skipped and its `model_change` read. Not listed in the picker |

These pi items (`~/.pi/agent`, or `PI_CODING_AGENT_DIR`) are copied once into mu's own files and pi's files are never written: `mu models import --from pi`, the startup row and `/modelset import pi` (see `docs/model-roles.md`).

| Artifact | pi location | mu |
|---|---|---|
| Default model, thinking level | `settings.json` `defaultProvider`, `defaultModel`, `defaultThinkingLevel` | Role `default` of set `main`, with the level as `:level` |
| Compaction | `settings.json` `compaction.modelOverrides.<provider/model>.reserveTokens` | `[compaction.thresholds]` `fN` (window minus reserve), only for a `models.json` model; `keepRecentTokens` has no equivalent |
| Custom endpoints | `models.json` `providers.<id>` with `api: "openai-completions"` | Custom endpoints in `providers.toml`, never over an existing one; other `api` values are skipped |
| API keys | `auth.json` `api_key` entries (and `apiKey` of `models.json`) | Key store for anthropic, openai, baseten and the endpoints: literal as stored key, `$NAME` as env, `!command` as command. OAuth logins are never copied; `gateway-pi` serves them |
| Theme, display | `settings.json` `theme`, `hideThinkingBlock` | `[theme] source` (`dark` `tokyo-night`, `light` `catppuccin-latte`, `system` `terminal`), `[display] hide_thinking_block` |

Non-goal: running pi or omp TypeScript extensions.

## Memory discipline

| Incidental source | Rule |
|---|---|
| Runtime heap | Native code; unused code paths are never paged in |
| Eager initialization | Data built into the binary or loaded on first use; nothing parsed at startup |
| Allocator retention | Each request body is built as a JSON tree, serialised to one string and the tree dropped before the send; the string is held until the response returns. It is not streamed to the socket. Release memory after each turn (allocator choice measured) |
| Background processes | None in the core; plugins start on use and follow their lifetime |
| Threads | Single-threaded runtime; worker threads only for the duration of parallel work. The in-process shell is the exception: its builtins do blocking I/O, so it runs on a two-thread runtime of its own, started by the first `bash` call, and a stuck shell is abandoned instead of freezing the UI. The desktop app runs every connection (a session, an observer, a host process) as a task on one I/O thread of its own, so its thread count does not grow with the agents it lists |
| Disk reads on the UI thread | No file I/O on the draw path or in the ACP request loop when it takes more than ~10 ms. Measured (release build, warm page cache): `session_cost` of a finished subagent, 48 MB session file: 30-40 ms (capped at 16 passes of 1 MB), so it runs in `spawn_blocking` and the row is printed when the cost arrives; context loading (`Context::load_all`): 1-3 ms for this repo, 10-22 ms for a 4,400-directory tree with 200 nested `AGENTS.md`, 50 skills and 50 commands, 80 ms for `~/code`, so ACP's `setup` reads (config, context, plugin manifests, MCP config) run in `spawn_blocking` and only the `Rc` state is built on the thread. Left on the thread: `/mcp` config load (6 files, 0.13 ms), `find_id` for ACP `session/delete` (5,000 sessions plus 10,000 files in other projects, 2.5 ms). Startup before the UI exists reads synchronously |
| Terminal UI copies | Finished output lives in the terminal's scrollback; resize redraws from the session file |
| Inactive session parts | Old branches and compacted history stay on disk |
| Large tool output, images | Spilled to files; read on expand |
| Highlighting | No bulk-loaded syntax sets (`syntect` defaults measured at +6.5 MB); per-language, lazily |

**Check:** `incidental = private RAM − bytes of content held`. `mu-bench check` enforces it by hand, on a quiet machine (neither CI nor the release runs it: the baseline is calibrated to one machine): each row of the read-heavy scenario must stay within 20% plus 1 MB of its committed baseline (`crates/mu-bench/baselines/read-heavy.json`).
`mu-bench` (`crates/mu-bench`) runs scripted sessions against a fake model and reports private memory after
each turn, split by region, and compares other harnesses; `check` is its pass/fail gate (`crates/mu-bench/README.md`).

## Client interfaces

- Give each action one home at the scope it affects: host, session or item. A shortcut or a second entry point should lead to the same action, not a second set of controls to maintain.
- Protect space for the conversation and draft. Keep routine metadata beside the content it describes. Prefer an indicator with an accessible name to a second line announcing progress. Keep failures and recovery actions explicit.
- Start with the controls needed for the current task. Put details and occasional actions one step away. Before adding a persistent control, check whether one can go away.
- Share layout and interaction rules within each client. Preserve the behaviour across clients, not the arrangement of widgets. Narrow windows, large text and the on-screen keyboard must leave the primary action reachable.

## Desktop app

- A separate binary, `mu-gui` (GPUI with gpui-component): a `.app` on macOS, a binary and a `.desktop` file on Linux. `mu` stays free of the GUI stack. Builds are ad-hoc signed until a Developer ID exists.
- Both UIs are first-class. Where the TUI has an interaction, the app does the same thing, drawn natively. Parity comes from shared code in `mu-front`, which depends only on `mu-base` and `mu-common`.
- Shared model, laid out by each UI: width-free semantic blocks, prose parsed once into a tree, tool calls typed per tool, styles as theme roles, one reveal pacer, one keymap with the same defaults.
- Every session is an ordinary `mu agent`, attached over the wire like a remote one. A renderer crash takes no agent down; the app and its agents are the same release.
- A new tile creates no session until its first message, and starting one is asynchronous. A host process (`mu host --stdio`, one per host) answers host calls for tiles without a session; the TUI shares that code, not the process.
- Agents no tile shows are followed by slim observers: status only, no transcript.
- The app never holds a whole transcript. The limits are constants in `crates/mu-front/src/limits.rs`, not settings.
- Nothing slow on the UI thread. Every connection runs on one I/O thread, and the frame loop runs only while something on screen moves.
- An agent has several connections: one controls, the others observe. Any may answer a request and the first answer wins. Only when no connection attends does the agent run `notify_command`.
- Quit stops only the agents the app started, asking first when one is busy.
- Keyboard-first: everything is reachable without the mouse, and everything is in a menu.
- Look: Apple's HIG is the visual reference and the TUI the reference for behaviour only. Surfaces are layered, so a box never shares its container's background. Confirmations are HIG alerts, forms are grouped forms, and empty states show nothing.
- Visual decisions are the owner's; the app as it draws today is the decided look.

## Technology

| Need | Choice | Reason |
|---|---|---|
| Async | `tokio`, current-thread runtime | Measured floor 0.6 MB private |
| HTTP / TLS | `reqwest` + `rustls` (ring) | Same measurement; in the core since native providers (+2 MB binary, +0.2 MB private, `BENCHMARKS.md`) |
| Terminal | `crossterm` | Inline rendering, no alternate screen |
| Markdown | `pulldown-cmark` | Streaming-friendly, no global state |
| Highlighting | tree-sitter grammars, loaded per language on first use | Avoids the `syntect` bulk load |
| omp crates | git dependency on `can1357/oh-my-pi` at a pinned revision | MIT; no Node-API dependency |

## Appendix: measurement method

- Metric: `Pss_Anon` (private) and `Pss` (total, shared pages divided) from `/proc/<pid>/smaps_rollup`.
- Idle sessions: each agent started in a pseudo-terminal in an empty directory, measured 10 s after launch.
  pi and Codex ran with an empty `HOME`; Codex likely sat at its login screen.
- omp gateway: first measured with `omp auth-gateway stdio`, 6 s after start (161 MB). mu uses `serve`, which with
  the broker was measured later in an empty `HOME` with no traffic, 8 s after start (`BENCHMARKS.md`).
- Rust floor: single-threaded `tokio` + `reqwest`/`rustls` binary that sends one HTTPS request to
  `api.anthropic.com` (401), holds a synthetic conversation, then idles.

| Rust floor variant | Total (MB) | Private (MB) |
|---|---|---|
| Empty conversation | 4.1 | 0.6 |
| 200k-token conversation | 5.9 | 2.4 |
| 1M-token conversation | 12.8 | 9.1 |
| `syntect` defaults, empty conversation | 11.5 | 6.5 |
| `syntect` defaults, 200k tokens | 13.0 | 8.1 |
