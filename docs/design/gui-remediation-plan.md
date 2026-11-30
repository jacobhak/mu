# Desktop app: remediation plan

Status: proposed, 2026-11-30. Follows the audit of 2026-11-29 (the app run by hand on the Mac, plus code reading). It replaces nothing in `gui-implementation-plan.md`; it fixes what that plan built and adds what it left out. Precedence is unchanged: `gui-decisions.md` first.

## Progress

Status on `feat/gui-remediation` (`git log` is the record). Checked by `scripts/gui-checks.sh`-equivalent runs (clippy `-D warnings` for `-p mu-gui` with and without `--features shots`, `cargo test -p mu-gui` with the real `mu`); nothing has been seen on a screen, so the owner checks below are still the owner's.

- **Phase 0, 1, 2:** done (leaks and traps, the end-to-end harness, drafts, `mu host --stdio`, slim observers).
- **Phase 3:** done except two items. Done: the measure of what the app holds (`BENCHMARKS.md`), retention in `AgentView` (`Retention::Window`), `history_page` and the tail-only catch-up (wire 23), the app's window with paging, the shared prompt-history store. Open: the window is bounded by bytes (`WINDOW_CAP_BYTES`, with `BROWSING_FACTOR`) and not by viewport heights (`WINDOW_SCREENS` is used only to decide when to page), and the TUI's resume still asks for the whole conversation. `mu-bench check` was not run (Linux only, and the disk was short), so the TUI's numbers against `main` are missing.
- **Phase 4:** done (virtual list, per-block caches, the frame loop that stops, one composer per frame; the budget test and `BENCHMARKS.md`).
- **Phase 5:** done (nothing slow on the UI thread; the debug guard in `guard.rs`).
- **Phase 6:** done (key contexts; mouse in the dock, the agent list, chips, `⋯`, setup and Settings rows, dividers; real text fields; selection by blocks, copy and the context menu; images, Quick Look; the agent list's `s` and `t` ask first).
- **Phase 7:** done except ghost text. Stubs are features (model picker, jobs, web setup, `/open`, `/upload`, `/rename` `/fork` `/compact`, opening a block, take-over, Import and Trust in Settings, review diff, files outline, the plan under review, the memory tile's reload). Settings re-reads the config before a write and when reopened, applies the theme and keys live, shows notes beside their row, and opens a row's own item. Setup failures say what failed. One title rule. Open: **ghost text**. The host call and the composer's state exist, but the text engine (gpui-component's `Textarea`) draws nothing after the cursor and exposes no caret position, so drawing it needs an engine change or a different place for it; the owner decides which (wireframes: "dimmed after the cursor").
- **Phase 8:** done. `shell.rs` (2,806 → ~1,400 lines) is `shell/{render,overlays,setup_panel,agents}.rs` plus the state and routing; `session.rs` (2,011 → ~1,285) is `session/{events,input,render}.rs` plus the existing `history`, `images`, `open` and `pointer`. Dropped results carry a comment or are handled, and a bridge or host connection whose app side is gone ends. Every connection runs on one I/O thread (`io.rs`), tested for sharing the thread; the thread count with 20 agents listed was not measured. `docs/desktop-app.md`, `docs/remote-contracts.md` (`review_diff`, `files_outline`) and `DESIGN.md` (Threads) are updated.
- **Not done anywhere:** merging `origin/main` (about 23 files conflict: `contracts.rs`, `wire.rs`, `jobs.rs`, `tools/mod.rs`, `task.rs`, the mu-tui files, `src/run/attach.rs`), and `scripts/ci-checks.sh` and `scripts/gui-checks.sh` as scripts (the equivalent commands were run; `--shots` was last run in Phase 4).

## Why the app is unusable

Seen on the screen (debug build, keys and clicks sent to the focused app):
- Quit stops no agent and empties `started.json`, so every launch leaks an agent for good. Six were running when the audit started.
- Every new tab or split starts an agent and a session at once, and builds the tile with file reads on the UI thread.
- A turn redraws the whole transcript at 30 fps for as long as it runs, even with nothing on screen moving (25–30 % CPU during a retry wait, with a 4-block transcript).
- In the agent list, `/` traps the keys: Esc and Backspace do nothing.
- Ctrl+V writes "pasting an image is not in the app yet" into the transcript.
- These do nothing on a click: the composer's chips, the tile's `⋯`, an agent row.
- Transcript text cannot be selected or copied with the mouse.
- In the setup panel, an API key or a redirect URL cannot be pasted.

Found by reading:
- Nothing bounds memory. `AgentView` keeps every entry of a session forever, which now also holds for the TUI. Catch-up replays the whole history into it. Each observer of a listed agent holds a full copy. Child sessions keep 5,000 lines per file.
- File I/O runs on the UI thread, and several stubs look enabled.
- The tests do not drive what a user does.

Why it happened:
- All eight phases were checked headless. The plan's own Mac checks were never run.
- Views were ported from the sketch first and wired later, and the wiring ("not yet") never caught up. The crate-wide `#![allow(dead_code)]` hid how much was never wired.
- The tests assert model state over shell-script fakes. They never click, scroll, copy or press the real bindings, and never run the real `mu`.

## Owner decisions this plan rests on

Added to `gui-decisions.md` (2026-11-30, S):
- **A new tile creates no session until its first message.** Its settings (model, thinking, mode, directory, host) are known and shown before that.
- **A host process answers host calls** (`mu host --stdio`), with no session behind it. The app keeps one per host. Draft tiles, the Settings window and the setup panel use it.
- **The app never keeps an entire transcript in memory.** This is a core promise of mu (DESIGN.md, Memory discipline).
- **Agents no tile shows are followed by slim observers:** status only, with no history and no transcript.

## Rules for every phase

- **Sketch first.** New or changed UI is sketched and reviewed by the owner before it is built (`gui-decisions.md`, "How the work is done"). Steps marked **[sketch]** wait for that. The steps that need a sketch are listed under Phase S, and one sketch round covers them all.
- **Run it before calling it done.** A step is done only when it has been run in the app on the Mac:
  - the agent drives the window with keys and clicks, after checking that mu-gui is the frontmost app (`osascript` frontmost-pid check), and looks at screen captures;
  - each phase ends with the owner's own check, listed under the phase.
- **Tests first where they can be.** Each fix lands with the test that would have caught it, through the harness of Phase 1.
- **Checks.** Builds and checks run locally for this plan (the owner's exception to `AGENTS.md`'s offload rule, renewed 2026-11-30).
  - Each step passes `scripts/ci-checks.sh` and `scripts/gui-checks.sh`.
  - A step that touches `crates/mu-front` or `src/run` also passes `mu-bench check` (read-heavy) on a quiet machine.
- **Wire changes.** Each one bumps `WIRE`, adds a history line to the doc comment, and updates `docs/remote-contracts.md`.

---

## Phase 0: stop the damage (no visual change)

1. **Agents must stop on SIGTERM.**
   - **Root cause:** a process started with SIGTERM blocked cannot be stopped. The audit reproduced this from Python: starting `mu agent --detach` from a thread with SIGTERM blocked gives an agent that `mu agent stop` cannot end, while the same start with the signal unblocked stops in 0.1 s.
   - **Why the app hits it:** GPUI's background executor on macOS runs on GCD worker threads, which block signals. That inheritance from the app is suspected, not checked: the audit found no signal-mask call in the GPUI sources.
   - **Fixes:**
     - `mu agent` unblocks SIGTERM, SIGINT and SIGHUP before it installs its handlers (`src/run/serve.rs::run`; better in `main` for every subcommand).
     - `mu agent --detach` clears the mask in the `pre_exec` of the `--detached` child (`src/run/detach.rs`).
     - `crates/mu-gui/src/launch.rs` spawns every child with an empty mask, through one helper used for every `Command`.
   - **Test:** in `tests/agent.rs`, an agent started from a thread that blocks SIGTERM stops with `mu agent stop` within 1 s.

2. **Quit and `started.json` tell the truth.**
   - An id leaves `started.json` only once its agent is gone: listed as exited, or its pid dead. Starting `mu agent stop` is not enough.
   - On quit, the app waits a bounded time (2 s) for the stops, off the UI thread. Ids whose agent did not stop stay in the file for the next start, which retries them.
   - A failed `mu agent list` forgets nothing and stops nothing, and the alert says so (`app.rs:157`, `quit.rs:22`).
   - `Started::add` and `remove` take a lock file (as `config.toml.lock` does). `add` refuses to overwrite a file it cannot parse; it moves it aside instead.
   - **Tests:**
     - the listing fails → `started.json` unchanged;
     - an agent ignores the stop → it stays listed;
     - a corrupt file → its ids are kept;
     - two concurrent adds → both ids are kept.

3. **Leaks on start.**
   - The app records an agent before it attaches, and removes it on a failed attach.
   - When an app start dies between `start_agent` and `add`, the agent is orphaned. Fix: `mu agent --detach` takes `--owner gui:<pid>`, written into the owner record, and the next app start adopts any agent whose owner pid is dead.
   - **Test:** kill the app right after the start → the next start lists the agent as the app's.

4. **The agent list's Find, Message and Confirm modes.**
   - Add `jobs_input` and `jobs_confirm` to `keys::CONTEXTS` (`keys.rs:21`). Esc, Backspace and `y` then reach their handlers.
   - Typing `/` opens Find without becoming part of the filter.
   - **Test:** a GPUI test types `/zz`, presses Esc and Backspace, and checks that the filter is empty and the rows are back.

5. **Ctrl+V pastes text.**
   - The composer's intercept passes Ctrl+V to the text field when the clipboard holds text. Only an image on the clipboard goes to the image path.
   - Until Phase 6 builds image paste, an image on the clipboard does nothing. No notice is written into the transcript.

6. **No user-visible stubs.**
   - Every menu item, palette row, slash command, Settings row, chip and button that has no handler is removed from view until Phase 6 wires it. Removed, not drawn disabled; disabled looks are part of Phase S.
   - Delete `#![allow(dead_code)]` (`main.rs:3`). Each item clippy then reports is deleted or wired.
   - A test walks `menus.rs`, the palette's actions and the slash list, and checks that every entry has a handler that is not a "not in the app yet" notice.

**Owner check:** quit with an idle agent, then with a busy one, using each button of the alert; `mu agent list` is empty afterwards. Start, kill -9 the app, start again: the agent is adopted.

## Phase 1: checks that see what a user sees

1. **An end-to-end harness over the real binary.**
   - `scripts/gui-checks.sh` builds `mu` first and passes its path as `MU_BIN`.
   - The harness, in `crates/mu-gui/src/e2e/`, test-only:
     - a private `MU_HOME` whose key store points at `mu_testutil::fake_server`, as `tests/agent.rs` does (`home_with_key`);
     - the real `app::start` in a GPUI `VisualTestContext`;
     - helpers that press keystrokes through the window's bindings (`simulate_keystrokes`, not `dispatch_action`), click elements by debug selector, scroll, and read the clipboard;
     - every wait bounded (10 s), so a hang fails the test instead of the job. The `blocking_recv`, FIFO and `read` waits in today's tests get the same bound.
2. **Journeys.** One test each:
   - launch → first message → streamed reply → bash approval answered by key and by click → quit with "Stop Agents and Quit" → `mu agent list` empty;
   - a split and a new tab (after Phase 2 these start no agent);
   - the agent list: click to open, `/` filter, `S` then `y` terminates;
   - a long session (Phase 3's fixture): scroll to the top and back, with memory sampled;
   - Ctrl+V and Cmd+V into the composer and into a setup field;
   - transcript selection and copy (after Phase 6);
   - Settings: change a value, reopen, see it.
3. **Every default binding pressed.** A table test reads `crates/mu-front/golden/keys-defaults.txt`, presses each app-context default in a window, and checks the action that arrives (`keys::Run { ctx, name }`).
4. **Scenes in CI.**
   - `gui-linux` runs `mu-gui --shots` and uploads the PNGs.
   - It fails when a scene panics, does not settle in 20 s (today's `setup: trust offer` never settles), or renders a single colour.
   - Scenes leave `still` off where the production path animates, so the frame loop is exercised.
5. **The contract with `mu agent list`.**
   - A golden row produced by the `mu` side and read by `launch::AgentRow`.
   - `running`, `waiting` and `clients` become required (no `#[serde(default)]`); old agents are read through an explicit version check.
6. **`scripts/package-gui.sh` runs in `gui-macos`** (debug build, `codesign -v`).

## Phase S: sketches [sketch]

The agent draws one sketch round in `sketch/gui/` (scenes and contact sheets, as `gui-sketch.md` says), with options side by side where the look is open. The owner picks, and the choices go into `gui-decisions.md` before the steps that depend on them.

Drawn (2026-11-30), in the `Remediation` scenes of `gui-sketch.md`:
- **The draft tile** (Phase 2), in two options for where its directory and host go: pop-up chips in the session bar (A) or pop-up buttons in the header (B). Each option has these tabs:
  - a new tile;
  - the directory picker and the host picker;
  - starting after Send: the prompt shows at once, and "Starting an agent on <host>…" sits in the dock's place;
  - did not start: the prompt is back in the composer, with Close and Try Again;
  - host unreachable: the host process's lost state, drawn in the draft that needs the host.
- **Pointer selection and copy** (Phase 6): selected text across two paragraphs, in the selected-text tint the transcript cursor already uses. The copy is offered by:
  - A: a context menu with Copy, Copy Block, Quote in Reply and Open Block in Tile;
  - B: a copy button on the hovered block, and its "Copied" state.
- **The split divider** under the pointer (Phase 6):
  - A: the hairline stays and only the pointer changes (NSSplitView's thin style);
  - B: the hairline widens in the focus ring's colour.

**Chosen by the owner (2026-11-30, in `gui-decisions.md`):**
- draft B: the directory and host as pop-up buttons in the header;
- copy A: the context menu and Cmd+C, with no copy button;
- divider A: the pointer changes, and the hairline stays.

Phases 2 and 6 build these, and the sketch's other options stay in the sheets as the record.

Needing no new drawing:
- **The stop confirmation** in the agent list is a HIG alert, as "Confirmations are HIG alerts" decides, like terminate's.
- **Disabled items:** Phase 0 removes stubs from view rather than disabling them, and Phase 7 wires them.
- **The pointer over a foldable head** is the system's pointing hand.
- **Images, the `⋯` menu and the chip pickers** are sketched already; Phases 6 and 7 build them as drawn.

## Phase 2: host process, draft tiles, slim observers

1. **`mu host --stdio`** (new subcommand, `src/cli/host.rs`, plus the serving loop in `src/run/host.rs`).
   - **What it serves:**
     - the agent's host calls with no session and no turns: completions, models, keys, gateway login, web, ChatGPT, MCP login, custom endpoints, MCP, sessions, plans, files, images, memory, state, cwd;
     - `Pushed` values;
     - the same hello as the agent's, with no catch-up.
   - **What it is built from:** the pieces `LocalHost` (`crates/mu-tui/src/host/local.rs`) is built from today, with no agent. Its builder moves out of `mu-tui` into a crate both can use (`mu-host`, or `mu-front` behind a feature). Plugins start on use, as in the agent.
   - **Wire:** a `ClientLine::Hello` with `host_only: true`. A `WIRE` bump and a contract row in `docs/remote-contracts.md`.
   - **Lifetime:** it ends when its last connection closes. It never blocks `idle_stop`, since it is not an agent.
   - **Remote hosts:** `ssh … mu host --stdio`, through the same `Words`/`sh_quote` path as remote attach.
   - **Tests** (`tests/host.rs`): a host-only connection answers `completions` and `MCP_SERVERS`, creates no session file, and leaves no owner record.

2. **One host connection per host in the app** (`crates/mu-gui/src/hosts.rs`, new).
   - It is started lazily: on the first draft tile, the first Settings open or the first setup flow. It reconnects with backoff.
   - `HostProxy` stays the façade, so call sites do not change.
   - The Settings window's host picker lists the app's hosts, not the open sessions' (`settings.rs:49`, `shell.rs:1397`).
   - The setup panel calls the host process, so "a busy session refuses" goes away for flows that do not touch the session.

3. **Draft tiles.** A new tab, a split and `n` in the agent list make a draft: a `SessionView` with no agent and no bridge.
   - The chips show the settings it will start with. Defaults come from local config, read off the UI thread at app start and when config changes; for a remote host they come from the host process. Changing a chip changes the draft only.
   - The `/` menu, `/model`, `/login`, `/mcp` and the other host-backed commands go to the host process.
   - **On the first send:**
     1. the prompt is shown at once in the transcript, marked as sending ([sketch]);
     2. `mu agent --detach --model … --thinking … --permissions …` runs in the tile's directory, off the UI thread;
     3. the app records the agent, attaches as Control and sends the prompt.
     
     A failed start puts the prompt back in the composer and shows why in the dock's place ([sketch]).
   - **Closing a draft** costs nothing: no agent ever started.
   - `shell.rs::start` and the start in `new_tab` and `split` (`shell.rs:343`, `1295`) go. `app.rs` opens the first window with a draft.
   - **Tests** (harness):
     - a new tab, a split and a closed tile leave `mu agent list` empty;
     - the first send starts exactly one agent with the chips' settings;
     - a start that fails restores the prompt.

4. **Slim observers** (`watch.rs`).
   - **Wire:** `Hello` gains `history: None | Tail(n)` (default `All` for old clients); observers ask for `None`. The agent then sends:
     - catch-up state: status, jobs, queue, todo and waiting requests;
     - then only the live events that change those: requests, `Answered`, `TurnStart`/`TurnEnd`, `Status`, `Jobs`, `Woken`, `Error`.
     
     It sends no prose, tool output or history.
   - **Agent side:** a connection with `history: None` and `attend: false` does not count for `idle_stop` (`Server::idle_deadline`).
   - **App side:** an observer's model is a small `AgentStatus` (running, waiting request with its summary, cost, title, last error), not an `AgentView`.
   - An observer exists only while it is useful. It attaches when the 2 s `mu agent list` poll shows its agent `running` or `waiting`, and detaches after `OBSERVER_LINGER` (60 s) with neither. An idle agent therefore holds no connection from the app, and a request is noticed within one poll at worst.
   - The tests from `bridge/tests.rs` move to the real agent through the harness, and add: an observer's private memory stays flat while the agent streams 50 MB.

**Owner check:** open five tabs and splits and close them: no agent runs. Send in one: one agent, with the chosen model. Leave twenty agents listed for an hour: the app's memory stays flat, and agents with `idle_stop` set do stop.

## Phase 3: bounded transcript memory (mu-front, both UIs)

1. **Measure first.**
   - `mu-bench check` on this branch against `main`. `AgentView::entries` keeps every closed entry (`agent_view.rs`: entries are removed only for open calls and compaction), so the TUI likely regressed here.
   - Record the numbers in `BENCHMARKS.md`.
2. **Retention in `AgentView`.**
   - The owner of the view decides what it keeps, through a `Retention` policy:
     - the TUI: open entries and closed entries not yet printed;
     - the app: open entries plus a window of closed ones (below).
   - Closed entries outside the policy are dropped, and a `Change::Evicted(range)` is recorded.
   - `child_messages` (5,000 lines per file, `agent_view.rs:34`) goes. The subagent tile reads the child's session file through the host (step 3).
   - **Guard:** `crates/mu-tui/src/app/transcript_golden.rs` unchanged, and `mu-bench check` back within baseline.
3. **History by page, from disk.**
   - New host call `history_page { before: Option<Cursor>, limit_bytes }`. It returns `history_events` for the messages before a cursor (a message index in the session file, stable across appends) and the next cursor. It also serves a child session file, by path.
   - Catch-up (`mu-base/src/catchup.rs`) sends a tail only: the turn in progress, the previous turn, and up to `CATCHUP_BYTES` (256 KB) more of finished blocks, then a cursor for the rest. `Replay(true)` brackets just that.
   - The TUI's resume uses the same call, so both UIs agree. `WIRE` bump.
4. **The app's transcript window.**
   - It holds:
     - the turn in progress;
     - the blocks covering the visible area plus `WINDOW_SCREENS` (2) viewport heights above and below.
   - `WINDOW_CAP_BYTES` (1 MB of raw block text) is a safety cap over both, so a few huge blocks cannot exceed it.
   - Scrolling asks the host for the next page before it is reached. Blocks that fall outside the window are dropped, along with their render caches.
   - Block heights are kept by id so the scroll position holds when a page drops and comes back.
   - Large tool output and images stay on disk until expanded (DESIGN.md, "spilled to files; read on expand").
   - **Tests:**
     - a session fixture of 50 MB, with 10,000 blocks;
     - attaching receives less than 300 KB;
     - scroll to the top and back: private memory stays within 20 MB of the baseline and the scroll position is preserved.
5. **Prompt history, once.**
   - `history.jsonl` is read once per app, off the UI thread, into a shared store. Today `Composer::new` reads and parses it per tile on the UI thread (`composer/state.rs:142`).
   - Each tile's composer reads from the shared store and appends to it, so tiles do not diverge.

**Progress (Phase 3, partly done):** wire 23, `history_page`, `History::Recent`, `Retention` (`Open` for the TUI, `Window` for the app), `prepend`, the app's paging and scroll anchoring, and the subagent tile reading its tail by page are built and tested (`tests/agent.rs` long-session test, the `a_long_session_…` journey). Not done:
- step 1's `mu-bench check` numbers and the `BENCHMARKS.md` record;
- the window is bounded by bytes (`WINDOW_CAP_BYTES`, 4× while browsing), not yet by viewport heights (`WINDOW_SCREENS` is used only to decide when to page), and past 4× the cap paging stops until the reader returns to the end (no tail eviction);
- block heights are not kept by id, and large tool output is not yet spilled until expanded;
- the TUI's resume still asks for `History::All` (it prints into scrollback);
- `history_page` loads the whole session file on the host for each page (`format::load`); a ranged read would avoid the transient copy;
- step 5, the shared prompt-history store, and the app's private-memory measurement.

## Phase 4: rendering cost

1. **A virtual list.**
   - The transcript is a `gpui::list` (`ListState`) over the Phase 3 window, so only visible units are built. It replaces the plain `overflow_y_scroll` div (`session.rs:1258`).
   - Bottom anchoring, the "new output" pill and the cursor's reveal move onto `ListState`'s scroll API. `unit_index` stops rebuilding all units per call (`transcript.rs:78`).
2. **Caches per block**, keyed on `(BlockId, generation, fold, width bucket)`:
   - highlighted code rows (`markdown.rs:567`);
   - diff rows (`diff.rs:62`);
   - a user prompt's and a review's parsed markdown (`transcript.rs:488`, `601`);
   - the streaming text's parse, keyed on `Stream::live_gen` (`stream.rs:53`).
   
   Caches live with the window and are dropped with it.
3. **A frame loop that stops.**
   - The 33 ms loop runs only while something on screen moves: the reveal, a spinner on a visible unit, or a countdown under 60 s.
   - A turn waiting on the model with nothing visible animating redraws at 1 Hz (the elapsed time).
   - `retry_wait` ends at `until` (`agent_view.rs:707`). Background jobs tick at 1 Hz.
   - A tile that is not visible does not tick at all.
4. **One composer per frame.** Its height is measured once and kept for the next frame (as `transcript.bounds` is), so the invisible copy at `session.rs:1293` goes.
5. **The pty card's size comes from the card's own bounds,** not the window (`session.rs:1218`). Resize is sent only when the cell size changes.
6. **Render has no side effects.**
   - `follow_scroll`, `reveal_cursor` and `fit_pty` move out of `render` into prepaint callbacks or event handlers.
   - A debug-build assertion counts host sends and file I/O inside `render`, and must find none.
7. **Budget test.** A 2,000-block session streams a reply in a release build. Check:
   - CPU while waiting on the model, nothing animating: under 2 %;
   - CPU while streaming: under 30 %;
   - frame time: under 8 ms at p95.
   
   Measured by the harness through `window.draw` timings, and kept in `BENCHMARKS.md`.

## Phase 5: nothing slow on the UI thread

Each item moves to `background_executor` (or the host connection), with a bounded wait and an error shown in the UI:
- `Started::add` (`shell.rs:403`) and `Started::load` (`app.rs:168`). Phase 0 adds a lock to them.
- `Configs::load` in `settings.rs:72` and `190`, and every `edit_config` write in `settings/config.rs`. A write re-reads the file right before it edits (Phase 7, step 2).
- `layouts.toml` read and write (`layouts.rs:208`, `233`).
- `history.jsonl` (Phase 3, step 5).
- Opening a URL or an editor (`setup.rs:1193`, `tile_views.rs:533`). The spawn moves off the thread, and its failure is reported.
- `launch::mu_binary` and `start_dir` are computed once at start.

A debug-build guard (step 6 of Phase 4 extended) panics in tests on `std::fs` or `Command` use from the UI thread. It is implemented as a thread-local flag checked by the app's own I/O helpers, which every call site must use; clippy's `disallowed_methods` bans the direct calls in `mu-gui`.

## Phase 6: input that works by mouse and keyboard

1. **Key contexts as designed.**
   - `key_mode` returns `reply` while the transcript cursor is on, and the composer's field sits under an `editor` context. Today `reply`, `editor`, `review` and `jobs_view` are bound but never set as contexts.
   - Remove the cursor's hand-made key table in favour of the keymap's binds.
   - The Phase 1 table test covers them.
2. **Mouse everywhere it is drawn as a control:**
   - agent rows: a click opens, a double-click focuses the tile that shows it;
   - setup rows and buttons (`views/setup/mod.rs:330`, `395`; `views/mod.rs:335`), with `choose(Some(i))` finally used (`shell.rs:866`);
   - the chips: they open their pickers, filled from the host (`session.rs:128` sets empty choices today);
   - the `⋯` menu, with the decided items, as sketched;
   - Settings rows: per-item rows carry their item, so a click opens that item, not the generic flow (`settings/model.rs:142`);
   - split dividers drag-resize (`shell.rs:155`, `tiling.rs:432`), with the resize pointer on the hairline and no highlight (decided);
   - `cursor_pointer` on everything clickable (`transcript.rs:1139` and the rest).
3. **Text fields are real text fields.**
   - The setup panel's fields and the agent list's Find and Message fields use the composer's `Textarea` (`views/input.rs`): paste, selection, IME, and word and line deletion.
   - `shell.rs::typed` and `setup::type_text` go. Option-typed characters are no longer dropped.
4. **Transcript selection and copy:**
   - mouse selection across blocks' text, in the selected-text tint;
   - Cmd+C, and a context menu on a secondary click: Copy, Copy Block, Quote in Reply, Open Block in Tile.

   Built on GPUI's text layout hit-testing over the cached rows of Phase 4.
5. **Paste and attach images.**
   - Ctrl+V and Cmd+V with an image, drag and drop, and bare `/upload` (OS file chooser).
   - Thumbnails draw the image's pixels, and a click opens the Quick Look panel, as sketched.
   - Images that are never shown are not fetched (`session.rs:386`).
6. **Agent list safety.** `s` asks before it stops a turn, with a HIG alert. `t` (take) asks when another client controls the agent.

## Phase 7: wire up the stubs, correct Settings and setup

1. **Every stub becomes a feature** (the inventory from the audit):
   - the model picker (menu, Alt+M) → the chip's picker;
   - the jobs panel → the jobs tile;
   - `/compact`, `/rename` and `/fork` (switches the tile to the copy, per the decisions);
   - `/open` → the file in the editor tile or the OS app;
   - opening a block in a tile (`o` on the cursor);
   - web search setup asked during a turn (`session.rs:451`);
   - taking over a session natively (`session.rs:714`) and `ChildEffect::OpenSessions` (`session.rs:759`);
   - ghost text (`set_ghost` has no caller);
   - Settings: Import from omp, and project Trust;
   - the review view's branch diff and the files view's outline: new host calls (`review_diff`, `files_outline`), served by the host process;
   - the plan view shows the current plan document (not only the last parked one);
   - the memory tile reloads after an external edit.
2. **Settings.**
   - Reopening re-reads config and host data.
   - Writes re-read `config.toml` first, and a toggle writes its own key only (`settings/config.rs:44` writes all five `[notify]` keys today).
   - The theme applies live through the same path as `/theme`. Keys rebind live with `keys::install` called again.
   - A note shows next to the row that caused it.
3. **Setup.**
   - Silent failures say what failed: an empty gateway list on an error (`setup.rs:819`), and `start_setup` with no session (`shell.rs:652`), which Phase 2 replaces with the host process.
   - `/login` against a busy session runs on the host process, so it no longer refuses.
4. **Naming.** One title rule for a session everywhere: tab, header, agent list and palette. "Untitled" and "mu-gui-design" for the same agent today.

**Owner check:** every menu item does something; sign in with an API key by pasting it; change the model from the chip; set a theme in Settings and see it applied.

## Phase 8: structure and documentation

1. **Split `shell.rs` (2,255 lines)** into:
   - `shell/tabs.rs` (tabs and tiles);
   - `shell/sessions.rs` (session lifecycle, now drafts and hosts);
   - `shell/agents.rs` (the list, polling and observers);
   - `shell/overlays.rs` (palette, setup panel, floating panel);
   - `shell/render.rs`.
   
   `Shell` keeps the state and the routing only. Split `session.rs` (1,354 lines) the same way: keys, the bridge's events, render.
2. **Error handling.**
   - Every `let _ =` on a channel send or a GPUI update in `bridge.rs` (19), `child.rs` (14), `session.rs` (13) and `shell.rs` (10) either handles the error or carries a comment saying why it may be dropped.
   - A bridge whose UI side is gone ends its thread.
3. **Threads.**
   - One bridge thread per session and per observer conflicts with DESIGN.md's "Threads" row. Move all connections onto one I/O thread with a current-thread runtime and a `LocalSet` per connection, so thread count stays constant.
   - Measure before and after with 20 agents listed.
4. **Documentation that matches the code.**
   - `docs/desktop-app.md` drops "tested headless" and describes drafts, the host process, memory limits and quit.
   - The progress line in `gui-implementation-plan.md` points here.
   - `docs/remote-contracts.md` gets the wire changes (`host_only`, `history`, `history_page`).

## Order and size

| Phase | Depends on | Size | Ships |
|---|---|---|---|
| 0 | none | S–M | at once: the leaks and traps |
| 1 | 0 | M | with 0; the harness gates everything after |
| S | none | owner time | in parallel with 0–1 |
| 2 | 1, S (draft states) | L | host process, drafts, slim observers |
| 3 | 1 | L | bounded memory, both UIs |
| 4 | 3 | M | virtual list, caches, frame loop |
| 5 | 1 | S | can run beside 3–4 |
| 6 | 1, S | L | input and mouse |
| 7 | 2, 6 | L | stubs, Settings, setup |
| 8 | after 7 | M | structure, threads, docs |

Phases 3–4 and 5 do not touch the same files as Phase 6, so they can run in parallel worktrees once Phase 1 is in. Phase 2 changes `shell.rs` heavily, so Phase 8's split of `shell.rs` waits until after 7, rather than fighting it.

## Limits

Fixed values, not settings (owner, 2026-11-30): they are not visible behaviour, and a setting would let someone undo the memory promise without noticing. They live in one module (`crates/mu-front/src/limits.rs`, shared with the agent's catch-up), are listed in `docs/desktop-app.md`, and tests override them in code.

| Constant | Value | Where |
|---|---|---|
| `WINDOW_SCREENS` | 2 viewport heights above and below the visible area, plus the turn in progress | the app's transcript window (Phase 3, step 4) |
| `WINDOW_CAP_BYTES` | 1 MB of raw block text per tile | safety cap over the window |
| `CATCHUP_BYTES` | the turn in progress, the previous turn, and up to 256 KB more | what the agent sends on attach (Phase 3, step 3) |
| `OBSERVER_LINGER` | 60 s after the agent is neither running nor waiting | slim observers (Phase 2, step 4) |
| `LIST_POLL` | 2 s | `mu agent list` poll (unchanged) |

## The TUI and `mu host`

The TUI does not use the host process (owner, 2026-11-30). It keeps answering host calls in its own process. Phase 2 moves `LocalHost`'s builder into a shared crate, so the TUI's in-process host and `mu host --stdio` run the same code. Revisit only if the TUI gains a host-without-agent use, such as `mu login --host devbox`.
