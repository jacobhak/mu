# Desktop app: the mu-front refactor

Status: implemented on `docs/gui-design` (phases 0–10, one commit per step; not yet merged). Remaining process-wide state in mu-tui: the theme and `HYPERLINKS` (the TUI's own, per the rule above), and on the host side `WANTED`, `FAILURES` and a test seam. It turns [Shared crate](gui.md#shared-crate) into ordered steps that move code from mu-tui into mu-front without changing what the TUI does: the client side of the wire, the reducer, the dialogs, semantic blocks with style roles, the keymap, the composer's actions, the flows that own input, and the terminal model. What the app and the first milestone build on top of it is in [gui-milestone.md](gui-milestone.md).

## Rules for every step

- **The TUI moves onto the extracted code in the same step.** There is never a second copy. A moved item leaves a `pub use mu_front::…` at its old path until the last caller is updated, so a step does not have to touch every call site.
- **No visible change in the TUI,** except one that the decision on credentials forces: 9e shows a stored `!command` by its program name. Each step passes `scripts/ci-checks.sh` on its own and is shipped on its own. Where a step could change what the TUI draws, a pinning test from phase 0 must be in place first.
- **No wire change, except where the dependency rule forces one.** Three steps change host-call payloads, because the types they carry today live in mu-provider: 9d, 9e and 9k. Each raises `WIRE` (`crates/mu-base/src/wire.rs`, with a line in its comment) and the wire row of `docs/remote-contracts.md`.
- **mu-front's dependency rule is enforced, not remembered.** Of mu's crates it depends only on `mu-base` and `mu-common`. Of the outside crates it may not use crossterm, ratatui or terminput. A check in `scripts/ci-checks.sh` runs `cargo tree -p mu-front -e normal` and fails on any of them. Plain crates (serde, tokio, unicode-*, jiff, pulldown-cmark, zeroize) are allowed, as are the tree-sitter grammars behind the `syntax` feature (5a) and vt100 for the terminal model (10a).
- **Types that mu-tools, mu-provider or mu-session own and the client needs move down to mu-base,** and the old crate re-exports them. mu-front never imports from those crates, and they never import from mu-front. Credential-carrying types are the exception: they get wire types of their own (9d, 9e).
- **No new process-wide globals.** The ones that exist today (the theme, the keymap, `FACTS`, `SOURCES`, the plan hand-out list, `HYPERLINKS`) become values passed in, step by step. Until the TUI's own global is removed, it lives in mu-tui and wraps the mu-front value.
- **Tests move with their code.** mu-front tests use a neutral key helper, not `mu-testutil`'s crossterm events; the gateway login tests' `Fake` host (`app/gateway_login.rs`) is the template for testing a flow without `LocalHost`. Tests that run under `MU_WIRE_LOOPBACK=1` today keep running that way: the line in `ci-checks.sh` gains `-p mu-front`.

## Phase 0: the crate and the safety net

- **0a (S). The crate.** Add `crates/mu-front` to the workspace with an empty lib, depending on mu-base and mu-common, plus the dependency check above.
- **0b (M). Pinning tests,** written against today's code before anything moves:
  - **Transcript golden:** a scripted `AgentEvent` sequence (a prompt, prose with markdown, thinking, read/grep/edit/bash calls, a failing bash, a todo, a subagent group, a retry, an error), with the committed lines as text plus styles at widths 40 and 80. Phases 4 and 5 must leave it unchanged. This is the most important gap.
  - **Palettes:** a snapshot of every role resolved for every bundled palette, in truecolor and 256 colours.
  - **Keys:** crossterm to key conversion over every default chord, including Shift+Tab, Ctrl+Enter from modifyOtherKeys and Alt+]; a `cmd`/`super` chord; the `conflicts` warnings; a repeat event matching a bind.
  - **Composer:** the order in which `Composer::on_key` tries things (menu, then complete, then accept ghost, then editing), and history only on the first and last lines.
  - **Attach:** `connect`'s refusals (Busy, Failed, wire mismatch, no answer, stderr notices), `drive`'s backoff and reconnect notice, `session`'s Replay/CaughtUp bracket and `Detached`, and `HostCalls` reply matching. Today only `tests/agent.rs` covers them.
  - **`RemoteHost`:** push order, `pushed()` taken once, tunnel lines and closing, `disconnect` closing tunnels.
  - **Dialogs:** `WireEvent::Pending` closing an open approval through the wire.
  - **Flows:**
    - a typed key appears in the `CHECK_KEY` and `SAVE_KEY` arguments and nowhere else (transcript, history, overlays, `Debug`, a second copy);
    - a pasted ChatGPT redirect is cleared from the composer before its host call and never printed;
    - starting a flow releases a waiting `/web` setup with `false`, and displacing the custom endpoints panel unlocks the composer;
    - late replies are dropped: `MCP_SERVERS` and `MCP_ENV_SET` after another flow started, an old sign-in's `URL` and `DONE`;
    - the `/mcp add` wizard: Esc clears the composer and says nothing was added, an empty Enter takes the default, the composer is private while it runs;
    - the custom endpoints panel: an edit keeps a model's `name`, `images`, `compat` and `extra_body`; keeping a stored command reference keeps it; the typed key is redacted by the host alone;
    - `auth_url_openable` for MCP sign-in, as ChatGPT's has.
  - **Terminal:** a pty call's screen, cursor, bracketed paste and Esc-kills (`panels/ptyview.rs` has some); what each `ChildThen` does after its program exits.

## Phase 1: types down to mu-base

Each is small (S) and ships alone. The old path re-exports.

- `todo::{Status, Task, Phase}` from mu-tools.
- The chart spec (`Kind`, `Series`, `Chart`, `Args`, `parse`, `resolve`, `time_of`) and `tools::summary` from mu-tools. `schema`, `description` and `run` stay there.
- `KeyState` from mu-provider.
- `LiveSession` and `ClientInfo` from mu-session.

The types the flows need move in 9b.

## Phase 2: the client side of the wire

`ClientAdapter` is already in mu-base and stays there.

- **2a (M). Payload types.** Move the data half of each `host/*` module into `mu_front::host`: `widgets/complete.rs` whole, `doc_review::Tier`, `ImportOffer` and the untrusted-file types, the `state` arguments and `STATE_*` names, the `files`, `plans`, `cwd`, `memory`, `web` and `gateway_login` types, then `models` and `sessions` (`Exists`, `LiveArgs`, `LiveRow`, `AttachTarget`). The handlers stay with `LocalHost`. The sign-in, key, MCP and custom endpoint types move in phase 9, with their flows.
- **2b (M). Command metadata.** `host/completion.rs` reads the builtin command table in `app/commands.rs`, whose entries carry `run: fn(&mut App, &str)`. Split the table: names, descriptions and flags go to mu-front; `run` stays in the app, keyed by name. Then `Completions`, `Expanded`, `SkillRow` and `PluginRow` move.
- **2c (M). The `Host` trait.** Move `Host`, `Answer`, `Pushed`, `HostInfo`, `Tunnel`, `Deferred` and the line encoding from `host/mod.rs`. No method is local-only, so the trait moves whole. `LocalHost`, `Local` and `Registry` stay.
- **2d (M). No `FACTS`.** `host_home`, `host_tmp` and `host_profile` take a `&HostInfo`. Callers: `chat/blocks.rs`, `status.rs`, `app/mod.rs`.
- **2e (M). `RemoteHost`,** with its tests, unchanged. It stays `!Send`.
- **2f (M). Unlock.** Move `src/run/unlock.rs`, with its `Terminal` trait made async so a UI can answer from a dialog. The binary's `PlainTerminal` and `NoticeTerminal` implement it unchanged. The tests that reach agent-side state (`set_wanted`, `SERIAL`) stay behind.
- **2g (L). The attach driver.** Move the protocol half of `src/run/attach.rs` (`Link`, `Who`, `Join`, `Refused`, `connect`, `session`, `HostCalls`, `drive`, `ask_take_over`, `since_text`) into `mu_front::attach`. The version it sends becomes a parameter (today `env!("MU_VERSION")`). The binary keeps the terminal half (`read_line`, `read_key`, `ask_key`, `run`), and the first connect stays where it is.
- **2h (M). Tunnels.** The line bridge between a tunnel and a local socket (`bridge` in `app/child.rs`), used to take over a `-p` run, moves into `mu_front::attach`. `Host::tunnel` moved with the trait in 2c. The TUI runs its nested client on that socket as today.

## Phase 3: keys

- **3a (M). A neutral key type.** `mu_front::keys`: `Key { code, mods }`, with named keys, F1–F24 and `Super` for Cmd (`chord.rs` already parses `cmd` and `win`). The TUI converts at one place, `term/input.rs`, with `key_of(&KeyEvent) -> Option<Key>`. Repeats arrive as presses and releases are dropped there. The one use of a bare modifier press (`app/keys.rs`, `KeyCode::Modifier`) stays on the crossterm event.
- **3b (M). The keymap moves.** `keymap/*` (the binds, `Bind`, `Keymap`, `build`, `conflicts`) and `chord.rs` move with their tests, including the `docs/keys.md` check. mu-tui keeps a thin `keymap` module that holds today's global and an extension trait, so `KEY.hit(&event)` call sites do not change yet.
- **3c (L, mechanical). The keymap becomes a value.** `Keymap` is passed through `App` to the composer, editor, panels, `Select` and the flows, and the `OnceLock` and the test `thread_local` go. Of all the global removals, this one touches the most code.

## Phase 4: styles and the palette

- **4a (M). Neutral spans.** Add `Role`, `Attrs` (bold, dim, italic, underline, reverse, strike) and a neutral `Span`/`Line` with optional fg and bg roles and a link, plus the width-free text helpers from `text/line.rs`. `Role` starts with today's names (`theme::Role`), and new names are added only when a block needs one. The TUI keeps its `ContentStyle` span and gets one converter, `to_content(&Span, &Theme)`, which is the only place a role becomes a crossterm colour.
- **4b (M). The palette moves.** `PALETTES` and the `palettes/*.toml` files, `DEFS`, `SLOTS`, `Palette` and the colour helpers, and `probe::{Rgb, Answers}` move. `Theme::build` returns a neutral `Paint` (RGB, an ANSI slot or none, with a dim flag), which the TUI maps to crossterm. `load_palette` takes a probe function, so its file, omarchy and bundled branches move too. The statics and `get`, `init`, `switch` and `restore` stay in the TUI.

## Phase 5: semantic transcript blocks

- **5a (M). Markdown, diffs and highlighting emit roles.** `text/markdown.rs` (with `stable_prefix`), `text/diffview.rs` and `text/highlight.rs` move, and call no `theme::get()`. `render(md, width)` becomes `render(md, &LayoutCx)`. The tree-sitter grammars move into mu-front behind a `syntax` feature, on in mu-tui, so a UI on mu-front highlights as the TUI does; the highlighter's config cache becomes a value instead of a thread-local.
- **5b (S). Pure block helpers.** Skill envelopes, `end_quotes`, `tilde` (with the home directory as a parameter), the fact rows, exit and timeout parts, answer blocks, run times and the todo rows' data.
- **5c (M). The block type.** A width-free `Block` (user prompt, prose, thinking, notice, tool, job, terminal), as below, built from the reducer's data. It can be serialised, so a test can check that a block lays out to the same lines as today. Prose and thinking carry their markdown source and a neutral document parsed once at commit (pulldown-cmark), so a reflow never re-parses and `stable_prefix` still has the source.
- **5d (L). Block layout.** The `chat/blocks.rs` layout functions move and take `LayoutCx { width, expanded, filled_cards, home, spin, chart }`. Charts are a hook only the TUI fills (ratatui). The TUI's `chat/blocks.rs` becomes a small adapter from blocks to its lines. The cut-offs and summaries (10-line bash tail, `N more lines`) move with it. `focused_job`'s fixed key string becomes a hint list (see 7c).
- **5e (M). The stream.** The transcript's stream state (the `stable_prefix` commit, link references, the thinking accumulator, the smooth reveal) moves and emits `Block::Prose` and `Block::Thinking`. The TUI keeps `pending`, its live cache keyed by width and `live_lines`. Committed lines are still never re-wrapped in the TUI.
- **5f (S). Notices are blocks.** `notice_lines` and `error_lines` in `app/agent_view.rs` and their call sites emit `Block::Notice`. The replayed transcript (`panels/session_view.rs`) keeps its own mapping: moving it onto the same builder changes its thinking label, which is milestone work.

The block set, from what `chat/blocks.rs` draws today:

```rust
pub enum Block {
    UserPrompt { text: String },
    Prose { md: Markdown, linked: bool },
    Thinking { md: Markdown, secs: Option<u64> },
    Notice { text: String, tone: Tone },
    Tool(ToolBlock),
    Job(JobBlock),
    Terminal { id: String },               // a live pty, drawn from the terminal model (10a)
}
pub enum ToolBlock {
    Header { name: String, args: Value, meta: Option<ToolMeta> },
    Bash { command: String, output: Vec<String>, tone: Tone, facts: Vec<Fact>, timeout: Option<f64> },
    BashBackground { id: String },
    Diff { path: String, lang: String, diff: String, kind: DiffKind },
    Plan { lines: usize }, Read { lines: usize }, Image { mime: String, bytes: u64 },
    Count { what: &'static str, n: usize },
    Review { md: String, needs_fixes: bool },
    Ask { questions: Vec<AskQ>, answers: Vec<Option<String>> },
    Chart(Chart), Todo { phases: Vec<Phase> },
    Text { text: String, heading: bool }, Error { text: String },
    Live { name: String, args: Value, partial: Partial },
}
pub enum JobBlock { BashResult { .. }, Row { .. }, Details { .. } }
```

## Phase 6: the reducer

- **6a (S). Pure helpers move:** `WokenBell` (`term/bell.rs`, pure state despite where it lives), `Partial` (`chat/partial_json.rs`), `note_recent` and `note_mentioned` (`app/open.rs`), `ago` (`app/pickers.rs`).
- **6b (S). The plan hand-out list** (`host/plans.rs`) moves, held per connection rather than in a thread-local.
- **6c (S-M). Effects say what happened, not what to do to a terminal.** `Effect::Ring` becomes `Attention` and `ClearScreen` becomes `Restarted`; the TUI maps them to the bell and a clear. `mu_session`'s `Child` gives way to a neutral `SubagentRef` built in the host layer.
- **6d (M, after 10a). The pty in the reducer is the terminal model.** `AgentView.pty` holds 10a's model instead of the TUI's `PtyView`. The size it answers `PtyOpen` with comes from a terminal size the UI sets on resize, not from the `size` argument.
- **6e (M, after 5e, 5f and 6d). No width.** The reducer commits blocks, not lines, so the `size` argument of `on_event` goes.
- **6f (S). The move.** `AgentView`, `Effect`, `SpendRead`, `RunningTool`, `StreamingCall` and `on_event` move with their reducer tests. The TUI keeps `impl App` (`on_agent`, `on_cwd`, `poll_spend`, `apply`) and the todo HUD and live-line rendering as its own functions.

## Phase 7: dialogs

- **7a (M). `Editor`'s data and keys.** `widgets/editor.rs` without `wrap`, `view` and `view_line`, which stay in the TUI as functions over `&Editor`.
- **7b (L). `Select`'s state and keys.** `widgets/select/mod.rs` up to its key handling; `layout.rs` and `preview.rs` stay. `on_key` takes a `Key` and the keymap.
- **7c (M). Ask and approval.** `AskState`, `ApproveState`, their steps and helpers, and the reply-handle logic (`request_gone`, `reply_closed`, `into_pending`) move from `widgets/overlay.rs`. Hints become a list of (action, label) pairs instead of a finished string, resolved to keys by the UI through its keymap; the TUI resolves them to the same text as today. The same goes for `Select`'s hints and `focused_job`'s. `Overlay::Ask` and `Overlay::Approve` wrap them; drawing stays in the TUI.
- **7d (S-M). The queue.** `open_overlay`, `start_approve`, `close_stale_dialogs`, `open_next_dialog` and `set_aside_approval` (`app/pickers.rs`) and the `overlay`, `parked` and `approvals` fields of `App` become a `Dialogs<T>`, generic over the UI's dialog type.
- **7e (M). Plan review.** `panels/doc_review.rs` mixes state and drawing; it splits as `Select` does, and its state, keys and answers (approve, revise, the model tier) move. The markdown it shows is already a block (5a).

## Phase 8: the composer's actions

- **8a (S). Drawing out.** `Composer::render` becomes a TUI function over accessors.
- **8b (M). Resolve and apply.** `on_key` splits into `resolve(key, cursor, state) -> Action`, which is pure and moves, and `apply`, which edits the text. It takes a `Key`.
- **8c (M). The state moves:** history, the `/` menu, ghost text, pastes and images, `restore`, `append_quotes`, the locks (private, closed, masked) and `Action`. The composer takes the text and cursor from whatever edits them and pushes text back, rather than owning an `Editor`: in the TUI that is its `Editor`, in the app gpui-component's Input, which owns the text there.
- **8d (S). Submit routing.** The pure part of `app/slash.rs`'s `submit` and `send_prompt` (`/`, `!`, `!!`, and prompt, steer or follow-up from whether a turn is running) becomes a `Route` the UI runs.

## Phase 9: the flows that own input

The flows held in `Active` (`app/mod.rs`):

| Flow | Code | Size | Driven by |
|---|---|---|---|
| `/web` setup | `web/wizard.rs`, `app/web.rs`, `host/web.rs` | ~400 | picker answers, the key flow's result; started by `/web` or by `WebSetup` from a `web_search` call, which waits on it |
| ChatGPT sign-in | `app/chatgpt.rs`, `host/chatgpt.rs` | ~470 | pushed `URL`, `NOTICE`, `DONE`; a pasted redirect |
| MCP sign-in | `app/mcp_login.rs`, `host/mcp_login.rs` | ~330 | the same pushes and paste |
| `/mcp add` and `/mcp import` | `mcp/` (`mcp_wizard.rs`, `mcp_cmd.rs`, `mcp_presets.rs`), `app/mcp.rs`, `host/mcp.rs` | ~2,900 | picker answers, composer lines |
| API keys | the key flow in `app/keys.rs`, `host/keys.rs` | ~800 | picker answers, a masked composer line, check replies |
| Custom endpoints | `custom/panel.rs`, `app/custom_providers.rs`, `host/custom.rs` | ~2,100 without tests | panel picks, a masked key line, env, fetch and save replies |

Every flow's state machine is already free of drawing: what ties it to the TUI is `KeyEvent` and the keymap global (gone after 3c), the overlay it opens, closures passed to `host_call`, composer locks, and a few mu-provider and mu-tools imports. Gateway login is not one of these flows; it runs a program on the terminal (10b).

- **9a (M, after 7d and 8c). The flow slot.** `Active` becomes mu-front's `FlowSlot`: a closed enum of flow states, each returning effects (`HostCall { tag, name, args }`, `Notice`, `Error`, `OpenUrl`, `Screen`, `Lock`, `Unlock`, `RestoreDraft`, `WebSetupDone(bool)`). Host replies come back to the slot tagged with the flow's id and step, instead of closures. `FlowSlot::begin` owns displacement: it returns the displaced flow's effects (unlock the composer, release a waiting `/web` setup with `false`), so the eight `leave_custom_wizard()` call sites go. Each flow lands in the slot in its own step below; until then it sits in the slot as a TUI-side variant.
- **9b (M). Pure types down to mu-base,** with re-exports:
  - MCP: `discover::Found`, `store::Level`, `store::check_name` (from mu-tools);
  - web search: `SearchBackend`, `WebSearch`, `label`, `about`, `key_id`, `parse_backend`, `default_model` (from mu-provider);
  - keys: `auth::check::Check`, and the ChatGPT constants (`AUTH_BASE`, `LABEL`, `PROVIDER_ID`, `USAGE_URL`);
  - custom endpoints: `cmd_label`, `CustomRow`, `AuthMode`, `Reasoning`, `Cost` (as `Rates`: mu-base already has a `Cost`), `env_hint`, the validators the panel runs (`check_id` with the built-in id list, `check_base_url`, `validate_url`, `check_extra`, `RESERVED_BODY_KEYS`, the switch parsers, the defaults and `EFFORT_LADDER`, `REASONING_FIELDS`), and `labels::cost_summary`;
  - `auth::store::now` to mu-common.
- **9c (M). `Secret`.** A zeroizing string with a redacted `Debug`, in mu-common. The composer's masked reads (`secret_text`, `take_secret`) return it and the masked buffer is zeroized when cleared; the key flow's pending entry and the custom panel's typed key hold it. 9d needs it: it is the only form a typed key takes in mu-front.
- **9d (M, forced wire bump). Keys travel only in requests.** The key flow and the custom panel send mu-provider's `Entry` today. A write-only `KeyChoice { Stored, Literal(Secret), Env(String), Command(String) }` replaces it in the arguments of `CHECK_KEY`, `SAVE_KEY`, `SET_CHAT`, the custom endpoint probe and `CUSTOM_SAVE`. The host converts it to `Entry` (setting `added` and pinning the base URL). No reply type has a field that can hold a key; a test walks every reply type to keep it so. The key flow's header comment, which says a typed key never reaches the agent, is corrected: it reaches the agent's store, and nothing else.
- **9e (M, forced wire bump). Custom endpoint read types.** `CUSTOM_GET` sends mu-provider's `CustomProvider` and `Entry` today. It returns an `EndpointDef` (label, base URL, keyless, discover, models) instead, with `ModelDef`s whose fields the panel does not edit (`name`, `images`, `compat`, `extra_body`) round-tripped in an opaque map, and a `KeyStatus { None, Stored, Env(String), Command { label } }`. A stored `!command` crosses as its program name only, and keeping it on save leaves the stored reference untouched; the panel shows the program name where it showed the command, the one change a user sees. `KEY_MARKER` goes. The panel's client-side `register_stored` call goes; the host already redacts the key.
- **9f (S). Opening a browser is an effect.** `OpenUrl` from the ChatGPT and MCP sign-ins, which the TUI runs with `open_browser` as today, so the flows drop their mu-provider import. `openable` becomes one function for both.
- **9g (M). `/web` setup into the slot.** `web/wizard.rs` moves as it is; `app/web.rs`'s glue becomes the flow's effects, and the waiting `web_search` gets `WebSetupDone`.
- **9h (M). ChatGPT sign-in into the slot.** The flow (`ChatgptFlow`, pushes, paste, cancel, save); account management (sign out, forget, revoke) is plain host calls and moves with it.
- **9i (S-M). MCP sign-in into the slot.**
- **9j (M). `/mcp add` and `/mcp import` into the slot.** `mcp_cmd.rs`, `mcp_presets.rs` and `mcp_wizard.rs` move whole (the wizard uses the parser's helpers), with the `host/mcp.rs` and `host/mcp_login.rs` payload types. The `/mcp` picker and the start-up trust offer (`Overlay::Mcp`, `Overlay::McpTrust`) become dialogs in the queue (7d).
- **9k (L). The API key flow into the slot.** The flow builds its rows and the saved notice from mu-provider's provider catalogue (`providers::api_key_defs`, `native_def`, `saved_notice`). Forced wire bump: `KEY_ROWS` returns the rows and the saved notice, so mu-front holds no catalogue (and a remote agent's providers, which can differ from the client's, are the ones shown). `sync_key_flow`'s check that its picker is still open becomes a dialog-queue check.
- **9l (L, in two). The custom endpoints panel.**
  - **9l-1.** `Panel` describes its screen neutrally (title, context, hints as (action, label) pairs, rows, and whether it wants a pick, free text or a key) and the TUI maps that to `Select`. The panel's tests read rows from the description instead of rendered `Select` lines.
  - **9l-2.** `Panel` and `CustomFlow` move into the slot. `Panel::new` takes the taken ids as a list instead of a closure.

## Phase 10: the terminal model

- **10a (M). The model.** `panels/ptyview.rs` moves: the vt100 parser, size, input sender, waiting flag, bracketed paste and key encoding (`encode_key` over the neutral `Key`). The screen is exposed as styled cells (colours as `Paint`, mapped through the palette's ANSI slots) plus the cursor; the TUI draws rows from it as `pty_live` does today. Esc kills the program through the keymap (`TERMINAL_KILL`), as today.
- **10b (M). Programs the UI runs.** `ChildThen` (`app/child.rs`) and what happens after each program exits move: the composer edit reads its file back, a plan or memory edit writes the host file back, an `/open` copy is removed, gateway login tells the host it finished. They become a `RunChild { argv, env, cwd, then }` effect and a `child_done(then, status)` that returns effects. The TUI runs the program by handing over its terminal (`start_child`), as today.

## Order

Every step needs phase 0 and phase 1 before it. Beyond that:

| Step | Needs |
|---|---|
| 2a–2e | — |
| 2f | 2a (the state types) |
| 2g | 2e, 2f |
| 2h | 2c, 2g |
| 3a → 3b → 3c | in that order |
| 4a → 4b | in that order |
| 5a | 4a |
| 5b–5f | 5a, in order |
| 6a–6c | — |
| 6d | 10a |
| 6e | 5f, 6d |
| 6f | 6a–6e, 2c |
| 7a → 7b → 7c → 7d → 7e | 3c, in that order |
| 8a–8d | 7a, in order |
| 9a | 7d, 8c |
| 9b, 9c | — |
| 9d | 9b, 9c |
| 9e | 9d |
| 9f | 9b |
| 9g–9l | 9a and what their flow uses (9g: 9b; 9h, 9i: 9f; 9j: 9b; 9k: 9d; 9l: 9e) |
| 10a | 3a, 4b |
| 10b | 10a |

- Wire client, keys, and styles with blocks are independent tracks after phase 1; the terminal model joins the keys and styles tracks (10a needs 3a and 4b). 9b–9f change only types and host calls and can land early.
- Phase 0's pinning tests are written first and in one go; each later step names the test that guards it.
- The milestone's app work ([gui-milestone.md](gui-milestone.md)) can start once 2g, 3c and 6f are in.

## Not part of the refactor

- A single span type in the TUI (making every TUI panel build neutral spans, about 15 files).
- Drawing charts outside the TUI.

## Decided

- **Highlighting (5a):** the tree-sitter grammars move into mu-front behind a `syntax` feature, so both UIs highlight the same way.
- **Markdown in blocks (5c):** the source and a neutral document parsed once at commit.
- **The composer's text (8c):** whatever edits it owns it (the TUI's `Editor`, the app's Input); the composer takes text and cursor.
- **`RemoteHost` (2e):** moved unchanged and `!Send`.
- **The keymap (3c):** it becomes a value before the app starts.
- **Hints (7c):** (action, label) lists, resolved by each UI.
- **Unlock's terminal (2f):** async, so a UI can answer from a dialog.
- **Flows (9a):** a closed enum in a `FlowSlot` that owns displacement, returning effects.
- **Typed keys (9c, 9d):** only in request payloads, as a zeroizing `Secret`; no reply type can hold a key.
- **Custom endpoints on the wire (9e):** wire-only types; a stored `!command` crosses as its program name only.
- **The terminal model (10a):** one model in mu-front, on vt100.
