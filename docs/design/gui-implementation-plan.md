# Desktop app v1: implementation plan

**Progress.** The first build (below) was audited on 2026-11-29 and found unusable; what was fixed since, and what is left, is tracked in [gui-remediation-plan.md](gui-remediation-plan.md) (its "Progress" section), and `docs/desktop-app.md` describes the app as it now is. The notes below are the history of the first build: where one says "not yet", the remediation plan says whether it has been done. First build (update with each step's commit; `git log` on `docs/gui-design` is the record): Phase 0 done. Phase 1: steps 1–17 done, so Phase 1 is done (step 8: asks and approvals only; see the note under it). Phase 2: steps 2–4 done, step 1 done except the owner's three manual checks on the spike (see `gui-sketch.md`). Phase 3: steps 1 (the bridge) and 2 (busy and unlock, for the app; the TUI part is deferred, see the note under step 2) done. Phase 3 steps 1–9 are done for the single-session app: built, and checked headless (`scripts/gui-checks.sh`, the scenes, the tests). The manual checks on the Mac (Phase 3 "manual" list) are not run yet, and nothing has been seen on a screen. Phase 4 steps 1–6 are built and wired into the shell (headless checks only; see the notes at the end of Phase 4 for the gaps). Phase 5 step 3 (`[notify]`) is done (see its note). Phase 5 steps 1, 2 and 4–6 (roles, attending, the owner record, `idle_stop`, hosted sessions; WIRE 19) are built and checked headless (`scripts/ci-checks.sh`, `scripts/gui-checks.sh`); step 7's docs are written. Phase 6 step 3 (OS notifications) is built and checked headless; its OS delivery is not (see its note under Phase 6). Phase 6 steps 1, 2 and 4 (the agent list, the observers, remote attach, quit) are built and checked headless (`scripts/gui-checks.sh`, the `Agents` scenes; see their notes under Phase 6). Phase 6 is done. Phase 7 steps 1–3 and 6 (gateway sign-in on the agent's host, host-minted sign-in ids, MCP import by index; WIRE 20) are built and checked headless; step 4 (the app setup panel) is built and checked headless (see its note under Phase 7). Phase 7 step 5 (the Settings window) is built and checked headless (`scripts/gui-checks.sh`, the `Settings` scenes; see its note under Phase 7); its flow rows start the setup panel's first screen (Import from omp and Trust still do nothing). Phase 7 is done. Phase 8: `scripts/package-gui.sh`, `install.sh --gui` (from source only) and `docs/desktop-app.md` are written; `dist/mu.app` was built from debug binaries and passed `codesign -v`, a release build and launch from Finder are the owner's check. No app icon exists (the owner decides it); the release workflow does not publish the app.

## Context

The owner asked for an implementation plan for the GUI. They do not want an inconsistent "milestone 1" slice: most of the UI is sketched and the mu-front refactor is built. So this plan covers the whole v1 desktop app (`mu-gui`) as the design docs describe it, in ordered phases. Each phase ships on its own and passes the checks.

Sources, in order of precedence:
1. `docs/design/gui-decisions.md`, plus the owner decisions recorded under Assumptions.
2. `gui-blocks.md`, `gui-wireframes.md`, `gui.md`, `gui-sketch.md` (and its "Engineering defaults for the rest").
3. `gui-plan.md` and `gui-milestone.md` (pushed).
4. The code.

The look comes from the sketch (`sketch/gui/`), which is kept as the visual reference and is never deleted.

**Branch state at planning time.** `docs/gui-design` has diverged from base `5a42602`:
- `origin/docs/gui-design` (`3b5fac3`, 56 commits): the mu-front refactor, plus `gui-plan.md` and `gui-milestone.md`.
- The worktree `/Users/jacobhakansson/code/private/mu-gui-design` (`e30288c`, 36 commits, not pushed): `gui-blocks.md`, `gui-sketch-audit.md`, the owner's decisions, wireframes §7 and the reworked sketch.

All code paths below are at `3b5fac3`. Line numbers are hints only.

## Approach

Rules for every phase:
- Work in the worktree `/Users/jacobhakansson/code/private/mu-gui-design`.
- Builds and checks run locally for this plan (the owner's exception to AGENTS.md's offload rule): plain `scripts/ci-checks.sh`, `scripts/gui-checks.sh` and `cargo`.
- Each step is one commit and passes `scripts/ci-checks.sh`. From Phase 2 on, it also passes `scripts/gui-checks.sh`.
- The TUI's output must not change, except where a step is marked **[TUI change]**.
- Every `WireCommand`/`WireEvent`/`AgentEvent` shape change bumps `WIRE` in `crates/mu-base/src/wire.rs`, adds a line to its doc comment, and updates the wire row of `docs/remote-contracts.md`.

### Phase 0: one branch, consistent docs

1. **Merge.** In the worktree: `git fetch origin && git merge origin/docs/gui-design`.
   - The one textual conflict is `docs/design/gui.md`. Resolve it with the merged text below, then apply step 2.
   - `git merge-tree --write-tree docs/gui-design origin/docs/gui-design` showed only that file in conflict. If the merge reports more files, keep both sides' content for docs; for code, take the origin side.
   - Push.
2. **Fix the design docs so they agree** (docs only, one commit):
   - **`gui.md`:**
     - "Process model": no tray. Cmd+Q ends the app and stops the agents it started, with the Cancel / Leave Running / Stop Agents and Quit alert. Closing the last window keeps the app on macOS and quits it on Linux.
     - "Shared crate": keep origin's mu-base + mu-common dependency text.
     - "Interactive `bash`":
       - the terminal is in v1;
       - one vt100 model in mu-front for both UIs (drop "alacritty_terminal");
       - setup never shows a terminal;
       - gateway sign-in runs `omp login` in a hidden pty **on the agent's host** and shows native steps in both UIs;
       - programs the UI runs follow Phase 4 step 6 (GUI `$VISUAL` launched and awaited, else `$EDITOR` in a terminal tile);
       - `mu take`/`mu --attach` from the jobs view open a native tile.
     - Replace "First milestone" and "Order after that" with one line pointing at this plan's phase order, copied into a new section `## Build order` (the phase titles below).
     - "Open questions": drop the block-set bullet. gui-blocks.md is reconciled in step 3.
   - **`gui-milestone.md`:**
     - delete the "Gateway login on the agent's host" terminal-block text and replace it with the native-steps version above;
     - delete the "Programs in an app terminal tile" item and point to gui.md;
     - set the status line to "folded into gui.md's build order".
   - **`gui-blocks.md`:**
     - Replace §8 "Migration" with a pointer to Phase 1 of this plan's order (copy the step titles).
     - Replace stale pre-refactor `file:line` references with `path::symbol` at the new homes: `crates/mu-front/src/agent_view.rs`, `stream.rs`, `block/{mod,layout,parts}.rs`, `text/{markdown,doc,diffview,highlight}.rs`, `palette.rs`, `bell.rs`, `recent.rs`, `terminal.rs`.
     - §1.2 `Pty` notes and §5.4 `Pty`: the screen state is mu-front's `terminal::Terminal` for both UIs.
     - §1.2 `Todo` notes: the TUI keeps printing the todo card to scrollback and the HUD, as today (`crates/mu-tui/src/chat/blocks.rs:586` on main).
     - Add the decision "the TUI prints one `image N (mime, size)` line per prompt image".
   - **`gui-wireframes.md`:**
     - §7c "Gateway" "Runs" and "Steps": the hidden pty runs on the agent's host and the steps are pushed to the client.
     - §7d: drop the passphrase bullets. The passphrase has no echo, as §7c says.
   - **`gui-sketch.md`:** the `gpui-component` line under "Decided" now reads "gpui-component 0.11 on gpui-pre (Phase 2 spike)".
   - **`gui-decisions.md`:** add only the owner decisions under Assumptions, items 1–4, tagged (S). Nothing else.

### Phase 1: the transcript model in mu-front (TUI output unchanged unless marked)

The built model is an output stream (`AgentView::take_commits() -> Vec<Commit>`). The app needs retained, identified, foldable blocks. Each step keeps `take_commits()` for the TUI until step 1.4, and lists the existing tests that must stay green.

1. **Retained entries and ids.** In `crates/mu-front/src/block/mod.rs`, add:
   - `pub struct BlockId(pub u64)` (serde);
   - `pub enum Origin { Agent, Client }`;
   - `pub enum State { Open, Closed }`;
   - `pub enum Key { Call(String), Job(String), Request(u64) }`;
   - `pub struct Entry { pub id: BlockId, pub origin: Origin, pub state: State, pub key: Option<Key>, pub fold: Fold, pub block: Block, pub generation: u64 }`.

   In `agent_view.rs`, add:
   - `entries: Vec<Entry>` (closed entries stay);
   - `next_id` (reset by `Replay(true)`);
   - `changes: Vec<Change>` with `pub enum Change { Opened(BlockId), Changed(BlockId), Closed(BlockId), Reset, Requests, Session }`;
   - `pub fn take_changes(&mut self) -> Vec<Change>`;
   - `pub fn entries(&self) -> &[Entry]`.

   Every place that pushes a `Commit::Block`/`Tool`/`Job` also records the entry and a `Closed` change.

   New tests: `a_closed_block_is_retained_and_ids_restart_on_replay`, `changes_come_in_commit_order`.
2. **Spacing leaves the reducer.**
   - First add a test that pins the `Commit::Blank`/`Gap`/`ThinkingGap` sequence for the golden event script (`crates/mu-front/src/golden.rs`).
   - Then remove those pushes from the `agent_view.rs` UserPrompt arm and `commit_tool_result`, and from `stream.rs` (`commit_text`, `end_block`, `finish_thinking`).
   - `crates/mu-tui/src/app/agent.rs::lay_out` inserts the same blank rows by kind.
   - Guard: `crates/mu-tui/src/app/transcript_golden.rs` unchanged.
3. **Per-block fold.**
   - Add `pub enum Fold { Folded, Expanded }` and `AgentView.default_fold: Fold`, replacing `expanded: bool`.
   - Add `pub fn set_default_fold(&mut self, f: Fold)`: sets the default and refolds every entry. The TUI only re-lays-out entries not yet printed.
   - Add `pub fn set_fold(&mut self, id: BlockId, f: Fold)`, which emits `Changed`.
   - `Commit::Tool{expanded}` and `Commit::Job{expanded}` take their fold from the entry. Thinking visibility (`Stream::toggle_thinking`) becomes `set_thinking_default(bool)`, which refolds the `Thinking` entries.
   - `crates/mu-tui/src/app/keys.rs`: Ctrl+O calls `set_default_fold`, Ctrl+T calls `set_thinking_default`.
   - Guards: `block/layout.rs::a_bash_card_keeps_the_last_ten_lines_unless_expanded`, `chat/blocks.rs::bash_box_tails_and_footer`.
4. **Open call blocks with whole live output.**
   - Replace `AgentView.tools`/`calls` with entries keyed `Key::Call(id)` in state Open. Their block is `Block::Tool(ToolBlock::Streaming|Running|Pty)`.
   - Live output goes in `LiveOutput { lines: VecDeque<String>, partial: String }`, capped at `LIVE_CAP: usize = 2000` lines in mu-front.
   - `ToolEnd` replaces the block with the result blocks and closes it.
   - The TUI's `live_lines` lays out open entries and keeps showing the last `TAIL_MAX` lines. The TUI switches from `take_commits()` to `take_changes()` + `entries()` here, and `take_commits` is deleted.
   - Guards: `agent_view.rs::a_tool_runs_from_start_through_output_to_end`, `a_streaming_call_is_dropped_when_its_tool_starts`, and the `app/agent.rs` live-line tests.
5. **Typed tools.**
   - `crates/mu-base/src/events.rs`: `builtin: bool` (`#[serde(default)]`) on `ToolCallStart` and `ToolStart`. Set it where mu-agent emits them, from mu-tools' built-in table (`grep -rn "ToolCallStart {" crates/mu-agent` finds the sites). WIRE bump.
   - New `crates/mu-front/src/block/kind.rs`:
     - `pub enum ToolKind { Read{path, lines, image}, Write{path, plan, lines, diff}, Edit{path, diff, adds, dels}, Bash{command, output, exit, wall, background}, Grep{pattern, n}, Glob{pattern, n}, Todo{phases}, Ask{questions, answers}, Chart(Chart), Review{body, needs_fixes}, Task{text}, Other{name, text, target} }`;
     - `ToolKind::from_call(name, builtin, &args)` and `from_result(self, &ToolOutput)`.
     - `ToolBlock::result` becomes a wrapper over it.
   - Migrate one tool per commit in this order: bash, write+edit, read, grep+glob, todo, ask, chart, review, task, Other.
   - Guards: `block/mod.rs::what_a_tool_shows_under_its_header`, `an_answered_ask_pairs_each_question_with_its_answer`, `chat/blocks.rs::todo_result_is_a_checklist`, `chart_result_is_a_card_drawn_at_the_width_and_capped`.
6. **`ToolMeta` facts.**
   - `crates/mu-base/src/tool.rs::ToolMeta` gains `Read{lines, image: Option<ImageMeta{mime, bytes}>}`, `Search{what, n}`, `Review{needs_fixes}`, `Ask{answers}`. The matching mu-tools tools set them.
   - `ToolKind::from_result` prefers meta and falls back to today's text parses (`image_of`, `ask_of`, `answer_blocks`) for old sessions.
   - New test: `an_old_text_only_result_still_classifies`.
7. **Images end to end.**
   - **7a:**
     - `AgentEvent::UserPrompt{text, images: Vec<Image>, command: Option<String>}` (serde defaults).
     - Remove `#[serde(skip)]` from `ToolOutput.images`.
     - `wire.rs::event_inputs` inlines images on `UserPrompt` and `ToolEnd`, and `keep()`s them on receipt.
     - `message.rs::history_events` emits images and `command`; `ToolOutput::from_stored` reads stored images.
     - Catch-up sends the running turn's images in full and older ones as metadata (`Image` with an empty `data` and `mime` and `bytes` set).
     - WIRE bump.
     - Extend `wire.rs::an_image_attached_on_one_side_is_readable_on_the_other`.
   - **7b:**
     - `Block::UserPrompt{text, images: Vec<ImageRef>, command}`, with `ImageRef{mime, bytes: u64, data: String}` where `data` is a blob ref or empty.
     - `ToolBlock::Read` and `Image` carry `images`.
     - `Effect::ImageBytes{block: BlockId, index: usize}`; the UI answers by calling host call `image_bytes`, added in `crates/mu-front/src/host/` and served by `LocalHost` from `mu_base::image::resolve`. The result comes back through `AgentView::local_image(block, index, data)`.
     - **[TUI change]:** one `image N (mime, size)` line per prompt image.
     - New test: `an_image_is_one_line_per_image`.
8. **Answered.**
   - `WireEvent::Answered{id: u64, approval: bool, summary: String, host: String, answer: String}` and `AgentEvent::Answered{..}` (the in-process mirror).
   - Emit it in `src/run/serve.rs::Server::on_line` when a `WireCommand` (Answer, Approval, Decided, WebSetupDone) resolves a parked id. Take `summary` and `approval` from `Catchup::waiting()`, and `host` from the answering connection's hello. Also emit it in-process when the local TUI answers.
   - `catchup.rs` logs it in the turn log.
   - Add `Block::Answered`. **[TUI change]:** both UIs print the wireframes-3a line `answered on <host>: <answer>` for every answer.
   - WIRE bump.
   - Guards: `wire.rs::each_reply_reaches_the_parked_handle`, `catchup.rs::a_client_that_attaches_mid_turn…` (extended); assert the line in `app/agent.rs::an_approval_opens_and_y_enter_allows_once`.
   - **As built:**
     - `AgentEvent::Answered` has no `id` (the id only matters on the wire, where `ClientAdapter` closes the dialog on it).
     - The line is emitted for `Answer` and `Approval` only: `Catchup::waiting()` tracks those two, and `Review`/`WebSetup` have no summary. Phase 5 step 2 makes Review and WebSetup count as waiting, and can add them then.
     - The server takes the answer text from `mu_base::events::{decision_line, answers_line}`, and the local TUI uses the same functions, through `ApproveState::key`/`AskState::key` returning what they said.
     - The in-process emit is skipped when `Host::is_remote()`: an attached TUI gets the line from the agent.
     - `mu_common::host::name()` replaces `src/run/attach.rs::hostname`.

9. **Structured notices.**
   - **9a:**
     - `AgentEvent::Woken{jobs: bool, notify: bool}` (WIRE bump).
     - New blocks: `Block::Woken` (empty TUI layout), `Block::Retry{attempt, max, reason, delay, until}`, `Block::Compaction(Running|Done{before, after})`, `Block::ParkedPlan{id, path}`, `Block::Error{text}`.
     - TUI layouts reproduce today's text.
     - Guards: `agent_view.rs::errors_and_retries_are_printed`, `compaction_is_reported_and_ends`, `delivered_jobs_are_announced`, `a_woken_turn_does_not_ring_when_it_ends`.
     - **As built:** `Woken{jobs, notify}` is wire 16. `Key::Compaction` and a `Compaction::Running` open entry that `Compacted` closes as `Done` (a turn that ends first removes it). `Block::Retry` keeps `until` out of serde. `AgentView::error` is gone; `Block::Error` is made from `AgentEvent::Error`.
   - **9b:** `AgentView::local(block)` makes `Origin::Client` entries, and `Replay(true)` drops them. `crates/mu-tui/src/app/mod.rs::notice/error` route through it, with signatures unchanged. Guard: `app/agent.rs::a_replay_start_drops_what_was_committed_before`.
     - **As built:** the TUI's notices are `Block::Notice` and its errors `Block::Error`, laid out when they arrive and in order with the agent's blocks. `notice_lines`/`error_lines` are gone.
10. **Jobs.**
    - `SubagentStatus` gains `call: Option<String>` and `result_line: Option<String>` (WIRE bump).
    - `JobBlock::Row` gains `key`, `call`, and `cost: CostState` (`Pending | Known(f64) | Unknown`).
    - The job end time is stored when the finish is seen (agent `ended` or `Instant`), not at `SystemTime::now()` during layout.
    - The TUI still prints a subagent row once, after its cost.
    - Guards: `a_finished_subagent_with_a_session_waits_for_its_cost_before_it_is_printed`, `a_finished_bash_job_is_printed_as_its_output_and_run_time`.
    - **As built:** wire 17.
      - `call` is set where the job starts: `task` (background) and `bash` (background, and the foreground call whose command ran on). Jobs the agent runs for itself (review) have none.
      - `result_line` is the first non-empty line of a subagent's result.
      - A job's entry carries `Key::Job(name)`, so `JobBlock::Row` has no `key` of its own.
      - A finished subagent with a session opens a `Pending` row at the finish (run time fixed then) and `AgentView::subagent_cost` closes it as `Known` or `Unknown`; a cost that arrives after a replay is ignored.
11. **Todo block.** A singleton entry `Block::Todo{phases}`, opened at the first todo call or `Todo` event and updated in place (`Changed`). The TUI keeps its card and HUD unchanged.
    - **As built:** the entry opens on the first non-empty `Todo` event (not at the todo call, which has no list yet), has `Key::Todo`, and stays open: the TUI never prints it. An empty list updates it in place; an unchanged list makes no change.
12. **Time-paced reveal.** Add `Stream::tick(now: Instant)` (one step per 33 ms since the last tick) and `AgentView::tick(now)`. The TUI frame loop calls it. Guard: `stream.rs::smooth_reveal_paces_text_and_flush_shows_everything`.
    - **As built:** `tick` replaces `advance_reveal`. A backlog starts with a step at once, then one step is due per 33 ms, and a late frame makes up at most 8 steps.
13. **`[display]` settings.** `crates/mu-base/src/config/mu.rs::MuDisplay` gains:
    - `smooth_streaming: Option<bool>` (unset follows omp's);
    - `fold: Option<String>` (`"folded"` | `"expanded"`, default folded);
    - `bash_tail`, `stream_tail`, `text_cut`, `error_lines`, `job_tail`, `diff_cut`: `Option<usize>`, with defaults equal to today's constants.

    Thread them into `LayoutCx`. Document them in `docs/config.md` `[display]`.

    **As built:**
    - `fold` is an enum in config (`DisplayFold`), read leniently: anything but `"folded"`/`"expanded"` reads as unset.
    - The cut-offs are `mu_front::layout::Limits` (`Limits::of(&MuDisplay)`), carried by `LayoutCx::limits`.
    - The TUI sets them once at start (`chat::blocks::set_limits`).
    - `TAIL_MAX` and `JOB_TAIL` are gone: a running call's tail and a job's output tail use `bash_tail` and `job_tail`. `JobBlock::details` and `Call::live_block` take the count.
    - `AgentView::with_fold` sets the starting fold and the one a replay returns to.
    - `Configs::smooth_streaming()` replaces reading omp's value directly.
14. **Roles.**
    - `style.rs::Role` gains `Command, Code, Link, Heading, Marker, Cost, Added, Removed, AddedSpan, RemovedSpan, Border`.
    - Map them in `palette.rs::DEFS` to today's colours so the TUI is unchanged: Command→Accent, Code→Strong, Link and Marker→Literal, Heading→Tool, Cost→SynType, Added→Ok, Removed→Err, spans the same, Border→Line.
    - Switch the uses listed in gui-blocks §6.1.
    - Guard: `palette.rs::every_bundled_palette_loads_and_resolves_every_role`.
    - **As built:**
      - A new test pins that each new role paints as the role it stands in for, in every bundled palette and both tiers.
      - `golden/palettes.txt` only gains the new rows.
      - Switched: bash command, card border (success), diff rows, cost, inline code, links, headings, list markers.
      - `AddedSpan` and `RemovedSpan` are defined and mapped but unused: the terminal reverses the changed span instead.
15. **Prose ingest.** Sanitise once in `Stream::ingest_text` and `Markdown::new`. Keep reference definitions out of `Block::Prose.md.src` by passing `md_refs` to rendering. Guards: `markdown.rs::reference_definitions_survive_commits`, `a_stored_document_lays_out_like_the_source`.
    - **As built:** `Markdown` gains `refs` (not serialised when empty) beside `src`; `Markdown::with_refs` and `Block::prose_after` take it. Layout still sanitises, for the callers that lay out a plain string. `/copy` keeps the model's unsanitised text.
16. **Stored history** (gui-blocks 5.5). **[TUI change]** on resume.
    - Injected job messages replay as `JobsDelivered`, and `<mu-notify>` messages as their `Notice`.
    - A stored thinking block records `secs`.
    - `tool.rs::STORED_DIFF_MAX` is removed.
    - **As built:** wire 18.
      - Job and notify messages: `message.rs::injected_events` reads the ids, match lines and notify envelopes back. Cross-crate tests in `mu-tools/src/jobs.rs` and `mu-session/src/session/inbox.rs` pin that the real notice formats replay as what the live session showed.
      - Thinking time: `Block::Thinking` (the stored message block) gains `secs`, written by `stream_reply` from the time the stream spent thinking, and `AgentEvent::Thought{secs}` carries it to a replaying view. A reply whose thinking timings do not line up with its thinking blocks stays untimed.
      - Session files now hold `secs` on thinking blocks, and diffs of any size. omp opens the same files, so check that it ignores an unknown key on a thinking block.
17. **Subagent session view.** **[TUI change]**
    - `crates/mu-tui/src/panels/session_view.rs` becomes an `AgentView` fed by `history_events` and live `ChildEntry` events (routed by `file`).
    - Thinking reads `◇ Thought for Ns`.
    - **As built:**
      - `session_view::lines` calls `app::history_lines`: a throwaway `Agent` fed `history_events`, its closed blocks, then `live_lines` for a call with no result yet.
      - `AgentView` keeps the lines of `ChildEntry` events by file (5000 per file) and reads them back with `child_messages(file)`.
      - The jobs panel still tails the session file for its messages. Phase 4 step 4 (the subagent transcript in a tile) is what reads `child_messages` for a worker whose file is not here.

Docs: step 13 updates `docs/config.md`. Steps 5, 7, 8, 9a and 10 update `docs/remote-contracts.md` (the wire row).

### Phase 2: the `mu-gui` crate, toolchain and CI

1. **Spike.** This decides the GPUI source.
   - Create `crates/mu-gui` (bin `mu-gui`) on `gpui-pre = "=0.3.14"` and `gpui-component = "=0.11.0"`.
   - Port `sketch/gui/src/theme.rs` and `views/mod.rs` unchanged, apart from renaming the crate import. On macOS, use the platform features the sketch needs (`runtime_shaders`, `font-kit`), using whatever names gpui-pre exposes.
   - Open one window with a `gpui_component` Textarea, and check by hand on the Mac:
     - Japanese IME composition;
     - an Emacs key bound through an action (`ctrl-a`);
     - Shift+Enter inserts a newline.
   - **Pass:** keep the stack. **Fail** (the build, IME or the theme port does not work): switch to `gpui-unofficial =1.30.2` and `gpui-platform-gpui-unofficial =1.30.2` (the sketch's pins). The composer is then our own multi-line field, implementing GPUI's `EntityInputHandler` (modelled on GPUI's `examples/input.rs`), in `crates/mu-gui/src/input.rs`.
   - Either way, record the outcome in `gui-sketch.md` "Decided".
2. **Workspace and checks.**
   - Add `"crates/mu-gui"` to `members` in the root `Cargo.toml`.
   - `scripts/ci-checks.sh`: pass `--exclude mu-gui` to the clippy and test lines. cargo-deny keeps covering the GUI tree. If `cargo deny` fails on a GPUI crate's licence or source, add the licence to `deny.toml` only if it is permissive (MIT/Apache/BSD/ISC/Zlib family); otherwise stop and ask the owner.
   - New `scripts/gui-checks.sh`: `cargo clippy -p mu-gui --all-targets --locked -- -D warnings` and `cargo test -p mu-gui --locked`.
   - `.github/workflows/ci.yml`: new jobs `gui-linux` (on `arc-mu`) and `gui-macos` (on `mu-ci`) that run `scripts/gui-checks.sh`. Nothing gates on them.
   - Linux libraries go in `.github/runner/Dockerfile`: libfontconfig-dev, libwayland-dev, libxkbcommon-dev, libxkbcommon-x11-dev, libvulkan-dev, libx11-xcb-dev, libxcb1-dev, libxcb-xkb-dev (from `sketch/gui/build.sh:10-11`, without libssl/libasound). `unverified — confirm first` that the offload base is built from this Dockerfile (`scripts/publish-offload-base.sh`). If not, add the same packages to the image that script publishes.
   - `AGENTS.md`: one paragraph on `scripts/gui-checks.sh` and the GUI jobs.
3. **Key sequences.**
   - `crates/mu-front/src/keymap/mod.rs::Bind.keys` entries may be sequences (`"ctrl-x o"`). Add `pub struct Seq(Vec<Chord>)` with `parse` and `label`. `Keymap::build` checks sequence/prefix conflicts within a conflict group and warns.
   - `Keymap::hit` stays single-chord. Add `Keymap::seqs(&Bind) -> Vec<Seq>` for GUIs.
   - The reply picker's hand-made `g g` (`crates/mu-front/src/keymap/reply.rs`) becomes a sequence bind.
   - New contexts `window` and `palette` in new files `keymap/window.rs` and `keymap/palette.rs`, with the actions and defaults of wireframes §6b. Linux defaults use Ctrl+Shift. Change "focus up" on Linux from Ctrl+Shift+K to Ctrl+Shift+Up, to remove the collision with the full palette (`sketch/gui/FINDINGS.md:27`).
   - New `reply` actions: `fold` (`tab`), `copy` (`y`), `copy_block` (`Y`), `open_in_tile` (`o`). Also check them for conflicts.
   - `docs/keys.md` lists every new bind; its include test enforces this.
   - **As built:**
     - Sequences are chords separated by spaces (`ctrl+x o`), in the chord syntax the config already has (the plan's dash form would not parse next to `ctrl+t`).
     - `Keymap::chords` returns the single chords only, `seqs` every binding, and `label` the first one as written. `Keymap::build` also warns when a sequence begins with another binding in its group.
     - The reply picker's `g g` stays two presses of `goto_prefix`, which the app can read the same way. Making `top` a `g g` sequence would leave the terminal, which reads single chords, without it.
     - `fold` is `z`, not `tab`: `tab` is the reply picker's `next_reply`, and the app's cursor reads the same context. Plan step 3.8 and the Phase 3 manual check say `z`.
     - A symbol with Ctrl, Alt or Super held keeps its Shift (`ctrl+shift+1`, `cmd+shift+]`); labels show a capital with a modifier as `Ctrl+Shift+H`.
     - `window` has the actions of wireframes §6b with both platforms' defaults listed, plus `quit` (`cmd+q`, `ctrl+x ctrl+c`). A test pins that no window default is a composer key and that window, palette and reply defaults do not clash.
4. **GPUI key bridge** in `crates/mu-gui/src/keys.rs`:
   - turn GPUI `Keystroke` into mu-front `Key`;
   - at start-up, turn every `Bind` (with `[keys.<ctx>]` overrides from `Keymap::build(&cfg.keys)`) into `gpui::KeyBinding`s, with the context names `app`, `chat`, `editor`, `jobs`, `reply`, `review`, `select`, `window`, `palette`;
   - one generated GPUI action per `(ctx, name)`;
   - show config warnings as an alert at start-up.
   - **As built:** `keys::install` binds everything and returns the warnings; showing them as an alert waits for the window (Phase 3).
     - One action type, `keys::Run { ctx, name }`, serves every bind (a data-carrying GPUI action with `no_json`), so a `[keys]` rebinding needs no new type.
     - `keys::plan` is the pure part: each sequence of each bind in the app's nine contexts, in GPUI's syntax (a capital is `shift-` plus the letter; `cmd+alt+up` is `alt-cmd-up`). Tests pin that every default round-trips through GPUI's own parser back to the same chords.
     - `key_of` reads the typed character for Shift with a symbol and nothing else held, so Shift+/ is `?`.

### Phase 3: one session, end to end

1. **Bridge** (`crates/mu-gui/src/bridge.rs`). There is no equivalent today: `src/run/attach.rs::run` drives the same pieces on the TUI's thread.
   - One OS thread per session runs `mu_base::runtime::current_thread_runtime()` with a `tokio::task::LocalSet`. It owns `RemoteHost`, `Wires` and `drive`, as `src/run/attach.rs::run` does.
   - The app talks to it through `Send` channels:
     - `SessionIn { Command(Command), HostCall{tag, name, args}, Reply(...) }`;
     - `SessionOut { Event(AgentEvent), Notice(String), HostReply{tag, result}, Pushed(Pushed), Ended(End) }`.
   - The GPUI side spawns a foreground task that drains `SessionOut` into the session entity (`cx.spawn`).
   - `HostProxy` implements a `Send` façade over host calls. Reply handles (`oneshot::Sender`) inside `AgentEvent::Ask/Approve/Review/WebSetup/PtyOpen` are `Send` and cross as they are.
   - Test it over a loopback agent (`tests/` pattern from `tests/agent.rs`), in `crates/mu-gui/tests/bridge.rs`.
   - **As built** (`crates/mu-gui/src/bridge.rs`, tests in `bridge/tests.rs`):
     - `Session::start(link)` starts the thread, which connects at once; `Session::send(Command)`, `Session::host() -> HostProxy` and `Session::output` (a tokio receiver, which a GPUI foreground task can await) are the app's end. Dropping the session closes the commands, which ends `drive` and the link.
     - A host call carries its own `oneshot::Sender` (`SessionIn::HostCall { name, args, reply }`), and the session's thread completes it, so there is no `tag` and no `SessionOut::HostReply`. `HostProxy::call` is an async fn that works from any thread.
     - There is no `SessionIn::Reply`: the reply handles of an Ask, approval, review, web setup or pty cross inside the `AgentEvent`, and `ClientAdapter`'s tasks send the answer on.
     - `SessionOut::Connected(HostInfo)` is new: the app needs the host's `cwd` and may make host calls only from then on. `Ended` is `Over`, `Busy { host, since }` or `Failed(why)`; Busy is reported as an end until step 2 moves the question into `drive`. A locked state is only noticed (`NoticeTerminal`) until step 2.
     - The tests are unit tests, not `tests/bridge.rs`: `mu-gui` has only a bin target, which an integration test cannot import. The agent is a shell script on the other end of the `Link` (as `mu_front::attach`'s tests do), not the `mu` binary, which `cargo test -p mu-gui` does not build.
2. **Busy and unlock in the UI.**
   - Move the first connect's `Busy` handling into `crates/mu-front/src/attach.rs::drive`: the first connect is the same loop as a reconnect, and `ask_take_over` is asked as an `AgentEvent::Ask`.
   - Make the first unlock run inside `drive` through a `Terminal` given by the UI. Add `pub struct UiTerminal` in mu-front, backed by channels:
     - `say` becomes a notice;
     - `confirm` becomes an Ask;
     - `secret` becomes `Effect`-style `AskSecret{prompt, reply}`.

     The TUI answers `secret` with its masked composer; the app answers with a passphrase field in the dock (no echo, wireframes §7c).
   - Delete `src/run/attach.rs::{ask_key, read_key, PlainTerminal}` and their pre-UI calls. **[TUI change]:** the take-over question and passphrase prompt appear inside the TUI.
   - Update `tests/agent.rs`'s busy-by-hand and unlock tests.
   - **As built** (for the app; the TUI is unchanged):
     - `mu_front::attach::open(link, who, notices, events, secrets, commands)` is the first connect for a UI that is up already: a `Busy` agent is asked about by the same `ask_take_over` a reconnect uses (now taking the event sender and command receiver instead of `Wires`), then `settle_state` runs through `UiTerminal`. It returns `Opened::{Ready(conn, info), Declined, Failed}`. The bridge runs it before it builds `RemoteHost`, forwarding events, secrets and notices to the app meanwhile; `Ended::Busy` is gone.
     - `UiTerminal { notices, events, secrets }` (mu-front): `say` is a notice, `confirm` an `AgentEvent::Ask` with Yes/No (the terminal's `[y/N]` is cut off the text), `secret` a `SecretAsk { prompt, reply }`, which the bridge hands out as `SessionOut::Secret`. It is a separate channel, not a new `AgentEvent`, so the wire enum and its adapters are untouched. A question nobody answers is declined.
     - `Wires.secrets: Option<UnboundedSender<SecretAsk>>`: `drive` settles a reconnect through `UiTerminal` when it is `Some` (the bridge), and through `NoticeTerminal` when `None` (the TUI).
     - **Deferred, the TUI part:** `src/run/attach.rs::{ask_key, read_key, PlainTerminal}` stay, and so do `tests/agent.rs`'s busy-by-hand and unlock tests. Moving the TUI's first connect into `drive` means the TUI must start before it is connected, and `App` reads `host.info()` (home, cwd, profile) while it is built and asks the host for start-up facts at once. That start-up reordering is its own change with its own risk to the TUI; it is not needed for the app. Do it when the owner wants the TUI to ask in-UI.
     - The bridge's push channel is drained before `Ended`, so a value pushed just before an exit is not lost.
3. **Starting and choosing a session.**
   - Without an agent list, the first window opens one session tile running a new agent: `mu agent --detach` in the app's cwd (`$HOME` when launched from the Dock). Use the `mu` binary next to `mu-gui`, or on `PATH`.
   - Parse `{"id":ID}` and attach through `Link::new(format!("{mu} attach --stdio {ID}"), None)`.
   - Append the id to `<profile home>/gui/started.json` (`{"ids": [..]}`, written atomically).
   - The agent palette (Cmd+P / Ctrl+Shift+P / `C-x b`) lists `mu agent list --json` rows and attaches to the chosen one in the focused tile.
   - **As built** (`crates/mu-gui/src/launch.rs`, blocking calls to run off the UI thread): `mu_binary`, `start_dir` (the cwd, or `$HOME` when it is `/`), `start_agent(mu, cwd) -> id`, `list_agents(mu) -> Vec<AgentRow>`, `stop_agent`, `link_to(mu, id)` (quotes the binary's path) and `Started` (`started.json`: `add` and `remove` re-read the file first and write atomically). Tested against a fake `mu` shell script. Wired into the first window by `app.rs` (step 9). The agent palette (choosing among listed agents) is Phase 4 step 3.
4. **Session tile views.** Port these from the sketch, swapping fake `data.rs` types for mu-front state:
   - `sketch/gui/src/views/session.rs`, `transcript.rs`, `markdown.rs`, `diff.rs`, `reply.rs`, `request.rs`, `composer.rs`, `pty.rs`.

   They read `AgentView::entries()` and lay out natively (no mu-front span layout):
   - prose from `Markdown.doc` (`text/doc.rs` events);
   - diffs from `text/diffview::parse` rows;
   - highlighting from `text/highlight` (feature `syntax` on);
   - colours from `palette::load_palette` mapped to `theme.rs` roles, as the sketch does (`sketch/gui/src/theme.rs:294-338`).

   Reflow is free: layout is per frame from width-free blocks. Per-block fold uses `set_fold`, with the leading chevron on hover or cursor. Images are 64-pt thumbnails, and a click opens the Quick-Look-style panel. Older images request `Effect::ImageBytes`.
   - **As built:** `session.rs` is the tile's entity (state, the bridge's output drained by a GPUI task, the keys, the frame); `views/session.rs` draws the header (the `⋯` control closed). The transcript (`views/transcript.rs::content`) sits in a scroll view that bottom-anchors, with the "new output" pill and each unit's bounds recorded for the cursor's reveal.
   - Not yet: images draw as the placeholder (their bytes are fetched and stored, `ImageBytes` to `local_image`, but no picture is drawn); the `⋯` menu; the Quick-Look panel.
5. **Composer.**
   - Implement `mu_front::composer::state::Field` for the Textarea (or `input.rs`).
   - Run `Composer::on_key` for every key the `chat`/`editor` contexts bind. `Route` (`composer/route.rs`) decides between prompt, steer, follow-up, `/` and `!`.
   - The `/` menu is a popover. Ghost text, paste tokens, image attach (Ctrl+V, drop, `/image`), history, the queue rows, Ctrl+G grow, and the session bar with model/thinking/mode pop-up buttons (opening the existing pickers' data, anchored to the chip).
   - **As built:** `ComposerView` is used as it is: its key intercept takes the keys while its field has the focus, and emits `ComposerEvent::{Submitted, Abort, CycleThinking, PopQueue, Key}`. Enter sends (steer or follow-up while a turn runs). The `/` menu's entries come from the `completions` host call on connect and on a directory change. Not yet: the chips open nothing (`ModelPicker` says "not in the app yet"); no ghost text (the host's `ghost` is not asked for); Ctrl+V, the external editor and `/image` say "not in the app yet"; slash commands say so when run (their handlers are Phase 4).
6. **Dock.**
   - `mu_front::dialogs::Dialogs<Dock>` with the `Dialog` trait, where `Dock` holds `AskState` (`ask.rs`), `ApproveState` (`approve.rs`), plan review (`review.rs`), and connection states.
   - Connection states: attaching, catching up, reconnecting, exited, detached, Busy, locked, and the passphrase field.
   - "1 of N" sits in the top line. Hints come from (action, label) lists resolved through the keymap.
   - The composer recedes while a request waits.
   - **As built:** the request keys answer through mu-front's states, and the answer line is the agent's own `Answered` echo (the host is remote), so the app adds none. The request's key hints are drawn as one line under its body (`request::dock`, read through the keymap). The connection states come from the events: attaching (and catching up), reconnecting (from the `connection lost; reconnecting in Ns` notice), exited and detached. Not yet: the connection dock's buttons (Cancel, Close Tile, Reconnect Now, Resume, Attach, Take Control, Unlock) draw but do nothing (Phases 4, 5 and 7); the review's model slider (no tiers are fetched); "wrong passphrase" (the dock always says first); the plan review's Edit (says so).
7. **Terminal block.** A `pty: true` bash call is the Pty card (A14), drawing `terminal::Terminal::screen()` cells. It takes keys when focused: `Terminal::key`, with paste through `paste`. Its size is set from the card's width (`Terminal::resize`).
   - **As built:** `AgentView` opens the pty as the TUI does, sized from the window (the tile gives `set_size` in cells, from the code font's approximate metrics). While it is open the tile sends the keys to it, and Esc goes to the program. The card is drawn by the existing transcript code and is not yet seen on a screen.
8. **Transcript cursor.**
   - Reply-picker semantics over all entries: `crates/mu-front/src/keymap/reply.rs` binds, units, `{}`/`[]`, marks, selection, quote to the composer (`Composer::append_quotes`).
   - Plus the Phase 2 actions `fold`, `copy`, `copy_block` (clipboard through GPUI) and `open_in_tile` (wired in Phase 4).
   - **As built:** the keys are `cursor.rs` (pure, tested): count, `j`/`k`, `{`/`}` (blocks), `[`/`]` (replies), `g g`, `G`, PgUp/PgDn, `space` mark, `c` clear, `enter` quote, `y`/`Y` copy, `z` fold, `o` (not yet), `esc` (clears the marks, then leaves) and `q`. The units are whole blocks: `units.rs` is number formatting, not a unit model. Not yet: `shift` selection, word units inside a block, and a drawn mark.
   - Ctrl+R enters; Esc or `q` leaves.
9. **Menus and Quit for the single-session app.**
   - Port `sketch/gui/src/menus.rs` (`set_menus`). Each item fires its generated action.
   - Quit: for every attached agent whose id is in `started.json`, stop it with `mu agent stop ID` and remove the id. If any of them is busy (a turn running or a request waiting, from its `AgentView.running` and `dialogs`), show the native alert Cancel / Leave Running / Stop Agents and Quit (GPUI `prompt`).
   - Closing the last window: macOS keeps the app in the Dock; Linux quits through the same path.
   - **As built:** `app.rs` opens the window (the sketch's title bar), starts the agent on the background executor, records its id in `started.json` before attaching, and shows the start-up warnings (`keys::install` and the config) as one alert. `request_quit` reads each window's tile for its agent and busy state, runs `quit::plan`, asks with `quit::ask` when one is busy, and stops the app's agents on the background executor before `cx.quit()`. Linux's last-window close defers the same quit. Not run on a screen: the alert, the close and the quit path are checked only by their logic.

### Phase 4: window shell and the other views

1. **Tiles, tabs, bars, focus.** Port `sketch/gui/src/shell.rs`: `Node` tile tree, `Bar` (stacked/tabbed), tabs, directional focus, dimming of unfocused tiles, no ring on tiles or bars. Drop the scene plumbing (`Scene`, `Data`). Bind the window actions from Phase 2.
2. **Named layouts.** `<profile home>/gui/layouts.toml` maps a name to a serialised tile tree of view kinds and session ids. Save and switch go through the palette. Saving under an existing name replaces it.
3. **Palette.** Port `sketch/gui/src/views/palette.rs`:
   - the agent palette and the full palette (actions with bindings, slash commands of the focused session from `host/completion.rs`, agents, layouts, views);
   - narrowed pickers for `/resume`, `/plans`, `/rewind`, `/copy`, `/open`.
4. **Views:**
   - review (`views/review.rs`, data from the existing review host calls);
   - plan (current plan document, from `host/plans.rs`);
   - files (recent list from `AgentView.recent_files`, over a directory outline from `host/files.rs`);
   - jobs (`views/jobs.rs`, from `AgentView.jobs`, with its keys);
   - the subagent transcript in a tile (an `AgentView` fed by the Phase 1.17 path);
   - a tool's full output in a tile;
   - the memory editor tile (Textarea over the memory host calls, with an action to open externally).
5. **Floating request panel** for agents not in view (wireframes §3d): `⚑` on tab and tile, `C-x a` jumps to the oldest, `o` puts it in the focused tile.
6. **Programs the UI runs.** Handle `mu_front::child::RunChild` in `crates/mu-gui/src/child.rs`:
   - if `$VISUAL` is set, spawn it with the file and wait. The dock shows "Editing in <program>…" with Cancel, which kills it;
   - else if `$EDITOR` is set, run it in a pty (`mu_base::pty`) shown in a terminal tile drawn with `terminal::Terminal`;
   - else, on macOS run `open -W -n -t <file>`; on Linux run `xdg-open <file>` and show a dock line "Editing in the default app" with a Done button that completes it.

   On exit, call `child::child_done(then, status)` and apply its effects. `ChildThen::Take`/`Attach` open a native session tile through the bridge instead of a child.

**As built (Phase 4)** (`shell.rs` + `shell/`, `layouts.rs`, `palette.rs`, `tile_views.rs`, `child.rs`, `views/{palette,review,document,plan,files,jobs,subagent,output,memory,floating}.rs`; scenes `Shell`, `Palette`, `Views`, `Floating`):
- Tiles, tabs, bars, focus, dimming and the window actions are in `Shell`; one `SessionView` per session tile; `ViewKind` is the one place that knows tile kinds (`render_tile`). Layouts are `<profile home>/gui/layouts.toml`, saved and switched through the palette.
- The palette (agent, full, narrowed) filters through mu-front's matcher; its `Outcome`s are run by the shell. Narrowed pickers run: `/resume`, `/plans`, `/rewind`, `/copy`, `/open` (bare). Others say "not in the app yet".
- Floating request panel: `window/next_request` jumps to the oldest waiting session; the panel closes by itself when the request is answered; `⚑` on tabs. `RunChild` runs through `child.rs` (`$VISUAL`, `$EDITOR` in a terminal tile, the OS default); `Take`/`Attach` open a native tile (only `Attach` has an event path).
- A fix on the way: `SessionView`'s `Run` listener propagates, so window bindings reach the shell while a session has focus.
- **Gaps (decisions or data sources missing):** the review view has no branch-diff host call and the files view no outline call, so both show their empty states; the plan view shows only the last parked plan; the memory tile opens the first memory file and does not reload after an external edit; no Cancelled job state; the kill-all alert's wording ("Cancel N running jobs?" / "Cancel Jobs" / "Keep Running") is mine and needs the owner; open-port is localhost only; `o` in the floating panel is not bound (the composer takes the letter), only its button; palette rows are not clickable; the agent palette is not ordered by recent use; closing a tile detaches its agent, so a session in no tab shows no requests (Phase 6's observers fix that); `/resume` skips the live-`-p` check; tests drive the window's `Run` actions directly because GPUI's test dispatch does not resolve the bindings.

### Phase 5: several connections per agent (agent side and wire, one WIRE bump)

1. **Hello and roles.**
   - `ClientLine::Hello` gains `role: Role` (`Observe | Control`, default `Control`) and `attend: bool` (default true).
   - `src/run/serve.rs::Server`:
     - `client: Option<Client>` becomes `conns: Vec<Conn>`, each with id, who, host, since, role, attend and writer;
     - `join`: `observe` always joins; `control` gets `Busy` while another controls, unless `take`, which demotes the old controller to observer and sends it `WireEvent::Demoted` (new);
     - `on_line`: only the controller's `Command`, `Dropped`, `PtySize`, `PtyInput`, `Decided` act. Any connection may answer an `Answer`/`Approval`; the first wins, and the others get `Pending`/`Answered` live.
   - Host calls are allowed from every connection, with replies routed by connection id (as `replies` already is). `Pushed` goes only to the connection that started the call. `PtyOpen` goes only to the controller, and catch-up does not replay it to observers.
   - Every connection gets catch-up.
   - **Client side:**
     - mu-front `Join` gains `role` and `attend`;
     - the app joins as `Control` when it starts or takes the agent, otherwise `Observe`;
     - an observer starting a prompt or steer is asked in the dock, "Take control from <host>?" (Cancel / Take Control). On yes, reconnect with `take`.
   - **TUI:** joins `Control`, `attend: true`. On `Demoted` it stays attached as an observer, its composer placeholder says another connection controls, and the same take question appears in the TUI. **[TUI change]**
   - Tests in `tests/agent.rs`: two clients (observe and control), take/demote, first-answer-wins, observer `Dropped` ignored.
   - **As built** (wire 19):
     - `Conn` per connection in `serve.rs`. `join` demotes the controller on `take` (and on a same-client reconnect) with `WireEvent::Demoted{host, since}`; an observer is never refused. The agent sends `AgentEvent::Role{control, controller}` after the greeting, and mu-front's `session()` keeps the connection's role and the controller's host.
     - An observer's prompt, steer or follow-up asks `Take control from <host>?` (Cancel, Take Control) through the UI's `Ask` (`attach::ask_pick`); on yes `session()` returns `End::Take`, and `drive` reconnects as controller with `take` (no question when nobody controls) and sends that command. Other commands from an observer get a notice.
     - Deviations: `Decided` (a plan review) acts from the controller only, as the plan lists it; `WebSetupDone` is an answer, so any connection may send it. Pushed values go to the connections with a host call in flight, else to the controller. Tunnels are the controller's. A `PtyOpen` is not sent to an observer, and a catch-up lists no pending terminal for one.
     - The TUI's composer shows `another connection controls this session` while `AgentView.observing` is set.
     - The app joins as Control when it starts or takes an agent (`Session::start_as`), else Observe. Its take question is a request dialog, not the dock tile: the dock placement is not built.
2. **Attending and notify.**
   - `serve.rs::attend`: `waiting` and `notify_command` run when no connection has `attend: true`.
   - `catchup.rs`: Review and WebSetup count as waiting, as Approve and Ask do. PtyOpen does not.
   - `notify_command` fires for the events whose `[notify]` switch is on.
   - **As built:** `Catchup`'s `Waiting` carries a `Wait {Question, Approval, Review, WebSetup}` (it replaces `approval: bool`). Only questions and approvals time out (`approval_timeout`); a review or a web setup waits as long as it takes. `notify_command` runs only while no connection attends, for `request` (waiting), `turn_end`, `turn_failed`, `job_done` (`Woken{jobs}`) and `locked`.
     - Deviation: `[notify] locked` defaults to off (step 3), so an agent locked on start no longer runs `notify_command` unless `locked = true`. The SSH-unlock tests in `tests/agent.rs` and `plugins/remote/tests/attach.rs` now set it. The owner should say whether the default is right.
3. **`[notify]` config.**
   - `crates/mu-base/src/config/mu.rs`: `MuNotify { request: bool = true, turn_end: bool = true, turn_failed: bool = false, job_done: bool = false, locked: bool = false }`.
   - `[bell]` maps `attention` to `request` and `turn_end` to `turn_end` when `[notify]` is absent. `[notify]` wins when both are set.
   - The policy lives in `crates/mu-front/src/bell.rs`. `WokenBell` grows `job_done` and `turn_failed` events: `Effect::Attention` becomes `Effect::Notify(NotifyKind)`, with `NotifyKind { Request, TurnEnd, TurnFailed, JobDone, Locked }`.
   - The TUI rings for every kind; the app posts OS notifications (Phase 6).
   - **As built:**
     - `NotifyKind` and `MuNotify` live in mu-base (`config/mu.rs`), so `MuNotify::wants` can serve the server too. `MuConfig.notify` is resolved by `load_mu` (`notify_switches`): `[notify]` when it is set (then `[bell]` is ignored, with a warning), else `MuNotify::from_bell`.
     - A failed turn is `TurnFailed` only when its switch is on; otherwise it rings as a turn end, so the defaults are unchanged. A failure counts as a turn end for the woken rule: a turn mu started itself does not notify when it ends, failed or not (an assumption; the owner may want failures from woken turns).
     - `job_done` fires when a finished job is first seen (`AgentView` `Jobs`), once per job, and never while catching up. `locked` has a policy (`bell::gate`) and no producer: no event says an agent is locked, so its trigger is wired in Phase 6.
     - `bell::gate` is the one switch check: the reducer emits `Effect::Notify(kind)` only for a kind whose switch is on and not while catching up. The TUI rings for every `Notify`, and mu-gui ignores it until Phase 6.
4. **Owner record.**
   - `crates/mu-session/src/session/owner.rs`: optional `clients: Vec<ClientInfo>` (keep `client` as the controller), and `running: bool`, set on `TurnStart`/`TurnEnd`.
   - `mu agent list --json` emits both.
   - `docs/remote-contracts.md` contract B lists them as optional additions (no contract bump).
   - **As built:** `Attention` and `LiveSession` carry `clients` and `running` (serde defaults); `ClientInfo` gains `observer` (omitted when false). `mu agent list --json` rows gain `clients` and `running`.
5. **`[agent] idle_stop`.** `MuAgent.idle_stop: Option<String>`, parsed with `mu_base::config::retry::parse_duration`. In `serve.rs::run`'s `select!` deadline (the `next_expiry` pattern), send `Command::Exit` when no turn runs (`Catchup::turn_base().is_none()`), nothing is parked (`Catchup::parked()` is empty) and `conns` is empty for that long.
   - **As built:** `MuAgent.idle_stop` (one field in `config/mu.rs`), read in `Server::new`; an unparseable value is warned about on stderr and the agent does not stop. `Server::idle` keeps the clock after each loop turn, and the select arm sends `Command::Exit`. A TUI-hosted session never idle-stops.
6. **TUI-hosted sessions listen.**
   - Move `serve::socket_path` and `Server::bind` (`src/run/serve.rs:140-177` on main) into `crates/mu-session/src/session/listen.rs`.
   - The TUI host path (`src/run/mod.rs`, `Armed::Tui`) tees agent events into a serve loop that accepts `observe` connections on `<profile home>/run/<id>.sock` (0600 in a 0700 dir). The owner record kind stays `tui`.
   - `src/cli/attach.rs` accepts `kind == "tui"` sockets for observers.
   - A TUI-hosted session refuses `control` with `Busy`, so the TUI stays controller.
   - **As built:** `listen.rs` holds `socket_path` and `bind` (the caller removes the socket it replaces). `serve::observe` is the hosted loop, fed by `serve::tee`, which gives the TUI each event and a copy of the non-request ones (`serve::copy`, a JSON round trip). Observers see the transcript and the answers, not the dialogs (those stay with the terminal). `cli/attach.rs` finds a `tui` session by directory too. The socket goes when the event stream ends; a TUI that is killed leaves a stale socket until the next bind of that id.
7. **Docs:**
   - `docs/remote.md`: roles, take, attending, hosted sockets, idle stop.
   - `docs/remote-contracts.md`: the wire row and contract B fields.
   - `docs/detached-runs.md`: owner record fields.
   - `docs/config.md`: `[notify]`, the `[bell]` alias, `[agent] idle_stop`.

### Phase 6: cockpit

1. **Agent list view.** Port `sketch/gui/src/views/agents.rs` (narrow bar and wide tile).
   - Rows come from:
     - `mu agent list --json`, polled every 2 s and on focus;
     - plus remote rows from `[sessions] sources` (contract D). Move `SourceRow`, `Words`, `remote_rows` and `run_action` from `crates/mu-tui/src/host/sessions.rs` to `crates/mu-front/src/host/sessions.rs`, with the TUI re-exporting them.
   - The app keeps an `observe` connection to every listed local agent, and to remote agents with a tile or an "unseen" mark, so it can show running/needs-you/cost.
   - Keys per wireframes §5a: Enter opens as observer; `n` opens the field under the row; `s`, `S` (after `y`), `t`; `/` finds.
   - The first window is the agent list in the left bar plus one new session tile.
   - **As built:** `views/agents.rs` (the rows, `Listing`, `state_of`, the keys, the view), `watch.rs` (the observers, `Roster`, `rows`), `tile_views.rs` (the list is a `TileView` whose keys are the `jobs`, `jobs_input` and `jobs_confirm` contexts), `shell.rs` (the polls, `open_agent`, `agent_command`). The list is polled every 2 s and on window activation, off the UI thread, and no poll starts while one runs.
   - Keys: Enter opens the row as an observer in the focused tile (or focuses the tile that shows it); `n` opens the message field under the row, and Enter puts the text in that session's composer, unsent (sending it asks to take control); `s` stops the turn; `S` then `y` terminates; `t` takes over; `/` filters. `find` is a new `jobs` bind (`docs/keys.md`), which the TUI does not read yet.
   - `[sessions] sources` rows are polled with the local ones; a failed `mu agent list` keeps the last rows.
   - Gaps: no Recent group and no subagent rows under their session; no Branch column (the rows carry no branch); no `Finished`/unseen state (`state_of` can say finished, but nothing records an exit); no "group: project" control (projects always group).
   - Deviation: the brief said `n` opens a new-session field; the wireframe, the decisions and the sketch say a message to the row, which is what is built.
2. **Remote attach.** A row's `attach` argv is quoted with `mu_common::text::sh_quote` into `Link::new(line, row.state_key)`. One bridge thread per watched agent.
   - **As built:** a row's `attach` is the line `Words::line` makes (argv quoted with `sh_quote`, a line as it is); with a `helper` the command is prefixed `MU_ATTACH_HELPER='…'` (`shell.rs::remote_link`). `remote_rows`, `run_action` and `SourceRow` are in `mu_front::host::sessions`, and the TUI re-exports them.
   - `watch.rs`: `Watch` is an entity with one observer (`Session::start_as(_, Role::Observe)`) per listed local agent that no tile shows. An observer's events go through an `AgentView` (running, cost and the `[notify]` effects are its); a request waits from its `Ask`, `Approve`, `Review` or `WebSetup` until `Answered` or the turn ends. An observer is dropped when its agent leaves the list or a tile shows it (the tile's session then observes). An observer that ends keeps its last facts until the agent leaves the list.
   - Notifications: `WatchEvent::Notify` goes to the notifier as `Notifier::handle`, under one key per agent. No tile shows such an agent, so a click on its notification does nothing yet (`focus_session` needs a session entity).
   - Remote rows get no observer: their state is the source's (waiting, locked), with no running state and no cost.
   - Costs: an observer keeps its agent's transcript in memory, and an agent with an observer does not idle-stop (`[agent] idle_stop` waits for no connection).
   - Tests: `watch::plan` (the lifecycle's pure part), `watch` rows (a tile wins over an observer), the observer connection in `bridge/tests.rs` (hello as `observe`, events, the exit), and the list's open logic in `shell/tests.rs`. There is no GPUI test of a live watcher.
3. **OS notifications.** `crates/mu-gui/src/notify.rs` with `notify-rust` (default `z` feature, Linux D-Bus actions; macOS `mac-notification-sys`).
   - Post on `Effect::Notify(kind)` when the `[notify]` switch is on, the app is not focused or the session is not visible, and the view is not catching up.
   - Title: the session title. Subtitle: the host (on Linux, in the body). Body: the sketch's A6 wording.
   - Clicking focuses the session and opens the waiting dialog.
   - Badges go on tabs and agent rows.
   - **As built:**
     - `notify.rs`: `describe` (the session's title, the host as subtitle, the sketch's wording per kind), `wanted` (the `[notify]` switch, not catching up, and not "focused and the session visible"), `badge`, `Poster` (`Os` is `notify-rust` 4.19 with its default features; `Quiet` for scenes and tests) and `Notifier::handle(session, &Event, Seen) -> bool`, the one entry point for watchers. A click sends the session to `Shell::listen`'s channel, and `Shell::focus_session` brings it forward: its tile and tab when a tile shows it, else the floating panel (the waiting dialog when a request waits).
     - Linux: the host leads the body and the `default` action is the click. macOS: subtitle, and the click comes back through `wait_for_action` (mac-notification-sys delivers there, on a thread of its own).
     - `SessionEvent::Notify { kind, detail }` is emitted from the reducer's `Effect::Notify`. Details: a request's text (`Approve <tool>: <summary>`, `Question: …`, `Plan ready for review`), the turn's run time, the latest error's first line. A job's name and the `locked` trigger are not available (no effect carries them), so they say "A background job finished" and nothing posts for `locked`.
     - `AgentOptions.notify` takes `[notify]`, so the agent views gate with the same switches as the notifier.
     - Badges: the existing `⚑` on tabs (`tab_label`) and on the floating panel is unchanged. `Shell::badge` gives `Waiting` or `Unread` for the agent list (the other slice's rows call it). `Unread` (a session with an event the window did not show, cleared when it is shown) is tracked but not drawn: the sketch has no unread mark.
     - Deviations: no approve or reply action buttons (the plan only asks for the click); no cost in the turn-end text.
     - Not checked here: OS delivery, the permission prompt, the click focusing the window, Do Not Disturb. `scripts/gui-checks.sh` covers the rules, the wording, the click message and the shell's focus and unread (`shell/tests.rs`), with a fake poster.
4. **Quit stops the app's agents:** Phase 3 step 9 extended to every agent in `started.json`, using `running` and `waiting` from the owner record.
   - **As built:** `quit::plan(started, live)` takes `mu agent list`'s rows: it stops the listed agents the app started, counts as busy those with `running` or `waiting`, and forgets the started ids that are no longer listed. The listing runs on the background executor; when it fails, nothing is stopped and stderr says so. `Shell::attached` and `quit::Attached` are gone.
   - `AgentRow.client` is now `ClientInfo` (the listing prints an object; the old `String` could not read it), and `AgentRow` gains `clients` and `running`.

### Phase 7: setup flows and the Settings window

1. **Gateway login on the agent's host.**
   - Host call `GATEWAY_LOGIN` starts the plugin's login program in a pty on the agent's host (`mu_base::pty`) instead of returning `LoginCommand`.
   - A recogniser in `crates/mu-front/src/host/gateway_login.rs` (the prompt table of wireframes §7c "Steps") turns its output into `GatewayStep { Url(String), Prompt{label, secret: bool}, Notice(String), Done(Result<(), String>) }`, pushed as `Pushed` to the asking connection. Answers go back as host call `GATEWAY_LOGIN_INPUT { text: Secret }`. Cancel is `GATEWAY_LOGIN_CANCEL`.
   - Add `FlowSlot::Gateway(gateway::Flow)` in `crates/mu-front/src/flow/gateway.rs`, drawn with the ChatGPT sign-in screen in both UIs.
   - Delete `LoginCommand`, `ChildThen::GatewayLogin` and `RunChild::gateway_login`. Remove the `is_remote` refusals in `crates/mu-tui/src/app/keys.rs` and `app/gateway_login.rs`. WIRE bump. **[TUI change]**
2. **Host-minted sign-in ids.** `CHATGPT_START` and `MCP_LOGIN_START` return the id. `FlowSlot::begin_chatgpt`/`begin_mcp_login` take it from the reply. WIRE bump.
3. **MCP import by index.** `MCP_SERVERS` returns display rows, the host keeps the found entries, and import names a row index. WIRE bump.
   - **As built** (steps 1–3, WIRE 20):
     - Step 1: `host/gateway_login.rs` has `Recognizer` (the prompt table; a prompt is the open line ending in `:`, a complete line is a notice, the echo of an answer is dropped) and `drive` (a hidden `mu_base::pty`, answers written with CR, cancel sends SIGKILL to the group). `mu-tui/src/host/gateway_login.rs` runs it on the local set, seals with `gateway_login_done`, drops the model cache and pushes `Done`. `GATEWAY_LOGIN` answers once the program has started; one sign-in runs at a time. `flow/gateway.rs` is `FlowSlot::Gateway`, drawn with the ChatGPT screen: `Url` opens the link, `Prompt` locks the composer (masked when `secret`), `Done(Ok)` releases it and reads the gateway's models again. `LoginCommand`, `ChildThen::GatewayLogin` and `RunChild::gateway_login` are gone (the GUI's `child.rs` arm too); the `is_remote` refusals are gone. Deviations: the "Select a provider" list is notices and its number a plain prompt (the step enum has no choice step, so no native picker); the risk warning is a plain prompt; pushes reach the controller connection, as every push does.
     - Step 2: `CHATGPT_START` takes `()` and `MCP_LOGIN_START` `{name}`; both answer `{flow}`, the id the host minted. The client's own counter stays in the flow's tags, and `flow::Minted` holds the pushes that beat the answer (a cancel before the answer goes out when it does). Guards: the TUI drops a custom panel's `OPEN`/`GET` answer when a newer one was requested (`custom::start_flow`), and the `/mcp` picker's listing when a wizard began after it. `CUSTOM_SAVE` is not guarded: its reply carries no flow id, and a late one only adds notices.
     - Step 3: `MCP_SERVERS` returns `FoundRow`s (tool, name, kind, target, a count of literal values); the host keeps the entries of the last listing (`mu-tui/src/host/mcp.rs`, `Held`); `MCP_ADD` takes `NewEntry::Found(row)` or `Typed(entry)`. Deviation: a typed preset's secret values travel as plain JSON inside `Typed`, not as `Secret` leaves.
     - Shared: `Pty::partial` in `mu-base/src/pty.rs` (the recogniser reads the open line).
4. **App setup panel.** Port `sketch/gui/src/views/setup/*` into a floating panel that renders `flow::Screen` and the custom panel's `View`. It drives `FlowSlot` and runs its `flow::Effect`s: HostCall through the bridge, `OpenUrl` with the OS opener, and Lock/Mask on the composer. Startup offers show once per app start per host.
   - **As built:** the driver (`crates/mu-gui/src/setup.rs`, its tests in `setup/tests.rs`) owns one `FlowSlot`. It returns `Act`s (a host call, a line for the transcript, the browser, the composer's bullets, the agent's refreshes) that the shell carries out on the focused session's bridge; replies and pushed values come back through `reply` and `pushed`, and the flows' own guards drop late ones. The panel is `views/setup/` (one module per sketch area; the sample data of the scenes is in `scenes/setup.rs`). It opens from `/login` (the picker: ChatGPT, API keys, custom endpoints), `/login chatgpt`, `/web`, `/mcp add` and `/mcp import`; a busy session refuses, as the TUI does. While open it takes the keys (the `select` context), and typed text is the panel's own zeroized buffer, not the composer's: the composer only gets `set_masked`. Startup offers (import, trust) are asked once per host and start and queued by the shell. Lock only masks the composer, so the composer itself is not locked. The gateway's sign-ins (WIRE 20) are rows after ChatGPT in the picker (`gateway_logins` is read after the key facts); the flow shows as a field per prompt (masked for a secret, the link in its notes) or a wait, Esc stops the program. Also driven (the TUI's calls and lines, each with driver tests over the fake host in `setup/tests_*.rs`): `/mcp` (`setup/mcp_panel.rs`: the server list with kind, level and state per row and "Add a server…" and "Import from other tools…" when other tools have servers; a server's actions Enable, Log in, Test, Reconnect, Disable and Remove…; the removal is the platform alert, `Act::Confirm` and `Setup::confirmed`, and dismissing it leaves the actions; the OAuth sign-in is a link panel with the host-minted id, `OpenUrl`, the redirect pasted into the panel's field and sent under that id, Esc cancels, and a push for another id is dropped); `/logout` (`setup/logout_theme.rs`: a picked row is removed at once, the sign-in signed out); `/theme` (the same file: a no-scrim picker that applies the highlighted palette as the highlight moves, `Act::Theme`, Enter keeps and saves `[theme] source`, Esc restores; the app has the four bundled palettes only, no `~/.mu/themes`, `terminal` or `omarchy`; the shell re-themes the shell, sessions, views and the text engine); `/model` and `/modelset` (`setup/models_panel.rs`: the roles list, the role's grouped form with its model, thinking level, a custom role's fallbacks, description and delegation, Clear assignment, Delete role… through the alert, and Save/Cancel as drafts that only Save writes; the model listing; the sets with the switch and "New set…"); `/memory` (`setup/memory_panel.rs`: the files, notes and History from `memory/files`, `memory/log`, `memory/show` (the diff panel) and `memory/revert`, `r` reverts the highlighted or shown commit, as the TUI's History does; a file opens in the memory editor tile beside the session, `ViewKind::Memory` now carries its file; the editor's Save is the tile's button; the TUI edits through `$EDITOR`, so it has no Save key to copy, and the binding stays the owner's open question); and the custom endpoint's form as the sketch's grouped form (`Panel::Form`: its stops are the fields, then Cancel and Save, and the highlight is the list rows' accent, which the sketch does not draw because it has no keyboard). Not built: the state passphrase and the state key offer stay in the dock and the request dock (see the open question: wireframes 7a/7c say a floating panel at attach, 7d says the dock; moving it would delete the dock's passphrase states and their scenes); typed subcommands (`/mcp enable <name>`, `/theme <name>`, `/logout <provider>`, `/model @role`, `/modelset new|delete|rename`) and the session model picker `/switch`; the role model listing is not refreshed from the providers (the TUI's `REFRESH_SOURCES`); the role form shows no "used by" lines; the external editor's wait panel (the dock shows the program); the custom endpoint's limits, reasoning and costs screens still draw as list rows. Checked headless: driver tests over a fake host (effects in order, the key only in its check and never in `Debug`, late replies and pushes dropped, an alert dismissed or answered with none asked), `scripts/gui-checks.sh`, and the `Setup` scenes.
5. **Settings window** (Cmd+, / Ctrl+Shift+,). Port `sketch/gui/src/views/settings/*`: the ten panes of wireframes §7f, the host picker for host-data panes, and the Keys pane (searchable table; recording writes `[keys.<ctx>]`). The Transcript pane edits the Phase 1.13 keys, Notifications edits `[notify]`, and Status levels edits `[status]`.
   - **As built** (headless only: the window has not been run on a screen): `settings.rs` (the window, its state, the host reads and the config writes), `settings/{model,keys,config}.rs` (plain data, the Keys table, the `config.toml` writes and validators), `views/settings/{mod,panes}.rs` and `scenes/settings.rs` (14 scenes, 2 light). Writes go through mu-base's `edit_config` (`config/edit.rs`, toml_edit: comments and unknown keys stay, and a removal drops the table it empties). Cmd+, / Ctrl+Shift+, and the App menu open the window through `window/settings`; it reopens on its last pane and comes forward when already open.
   - The host picker lists the hosts of the open sessions, local first (`Shell::session_hosts`). With no session open, the host-data panes say no agent is connected. The host-data panes read keys, roles, model sets, web search, MCP servers (with the found rows) and the memory files.
   - Editing in place: a switch toggles on a click; a number becomes a field on a click (Enter writes it, Esc cancels, and a refused value keeps the field with the validator's message); a theme applies on a click. Keys: Enter or a click records a chord for the highlighted action (Esc cancels), typing searches, and Reset to Default drops that row's own entry. The keymap's warnings (clashes) show under the table. Values written here take effect at the app's next start: the window does not rebind keys or re-theme live.
   - Deviations from the sketch: "Fold tool output by default" is on for the default config (folded, which is the config's default) where the sketch draws it off. The custom endpoint wording ("key saved · not for chat", "no key needed") is the window's own. The Keys pane shows the action's name with underscores as spaces, not a human label, since the keymap has none.
   - The rows that open a flow start it in the setup panel on a session of the selected host (`settings/model.rs`: `Row::start` maps each row to a `setup::Start`, `open_row` runs it; tests in `settings/tests.rs`). `app.rs` gives the window a `Launch` closure that calls `Shell::setup_on_host`: it focuses the focused session when it is on that host and idle, else the first idle one (`pick_on_host`), brings its tile forward and runs `start_setup`. The mapping: ChatGPT → `/login chatgpt`; API key, custom endpoint, Add a custom endpoint and Log In → the `/login` picker; Log Out → `/logout`; role rows → `/model`; Sets → `/modelset`; Backend → `/web`; MCP server rows → the `/mcp` list; Add a server → `/mcp add`; Import from other tools → `/mcp import`; memory file and History rows → `/memory`. A row opens its flow's first screen, not the row's own item (the picker shows every key, role, server or file). With no session on the host, or only a busy one, the window's note says so ("Open a session on <host> first.", "…is busy: Esc to abort first.").
   - Not done here: Import from omp and the project Trust button (the setup panel has startup offers for them but no start for them) show the note "This is not in the app yet." Gateway sign-in rows are not listed.
   - Shared-file hunks: `app.rs` (the `window/settings` handler after the window opens), `menus.rs` (the item's target), `shell.rs` (`session_hosts`), `palette.rs` (the action's label, which a test requires), `main.rs`, `views/mod.rs` and `scenes/mod.rs` (module lines), `mu-front` `keymap/window.rs` (`WINDOW_SETTINGS`, with `docs/keys.md`).
6. **Docs:** `docs/providers.md` (gateway login works remotely), `docs/mcp.md` (import), `docs/remote-contracts.md`.
   - **As built:** the three docs are updated; `docs/remote-contracts.md` has the wire 20 history line and the changed host calls. The `contracts` strings (`mu-base/src/contracts.rs`, `tests/agent.rs`) read wire 20.

### Phase 8: packaging and user docs

1. `scripts/package-gui.sh`:
   - macOS: `dist/mu.app` with `Contents/MacOS/{mu-gui,mu}`, an `Info.plist` (bundle id `dev.mu.app`) and an icon, signed with `codesign --force --deep -s -`;
   - Linux: `dist/mu-gui-linux-x64.tar.gz` with `mu-gui`, `mu` and `mu-gui.desktop`.

   `scripts/install.sh --gui` installs them: `/Applications/mu.app` on macOS, `$MU_HOME/bin` plus `~/.local/share/applications/mu-gui.desktop` on Linux.
2. New `docs/desktop-app.md` covers:
   - install;
   - how the app starts, attaches and quits agents;
   - windows, tiles and keys (link `docs/keys.md`);
   - notifications;
   - settings.

   Link it from `docs/README.md`.

## Critical files & anchors

- `crates/mu-front/src/agent_view.rs`: `AgentView`, `on_event`, `Effect`. Phase 1 turns it into a retained model with `entries()`/`take_changes()`.
- `crates/mu-front/src/attach.rs`: `connect`, `drive`, `Join`, `ask_take_over`. The app's bridge drives these, and Phase 3.2 and 5.1 change them.
- `src/run/serve.rs`: `Server`, `join`, `on_line`, `attend`. Phase 5 replaces the single client.
- `crates/mu-front/src/composer/state.rs`: the `Field` trait and `Composer::on_key`. The app's text widget implements `Field`.
- `sketch/gui/src/{theme.rs,shell.rs,views/*}` (worktree): the visual source to port. `data.rs`, `scenes/*`, `shots.rs` and `views/notify.rs` are not ported.

## Verification

All commands run from `/Users/jacobhakansson/code/private/mu-gui-design`.

- **Every step:** `scripts/ci-checks.sh`. From Phase 2 on, also `scripts/gui-checks.sh`. Both run locally.
- **Phase 0:**
  - `git log --oneline origin/docs/gui-design..HEAD` shows only the merge and the docs commit;
  - `git status` is clean;
  - grep `docs/design/gui.md` and confirm "tray" occurs only as "no tray".
- **Phase 1:** the transcript golden (`crates/mu-tui/src/app/transcript_golden.rs`) is unchanged through steps 1–6 and 9–15. New behaviour checks:
  - an event script of prompt → bash call → text gives `take_changes()` = `[Opened(0), Closed(0), Opened(1), Changed(1)…, Closed(1), …]`, and the ids restart after `Replay(true)`;
  - `set_fold(id, Expanded)` on a closed bash entry gives `Changed(id)`;
  - an approval answered by the client prints `answered on <host>: allow once` in the TUI test;
  - a prompt with one PNG shows `image 1 (image/png, 1.2 KB)` (format per `crates/mu-front/src/units.rs`).
- **Phase 2:** the spike's three manual checks on the Mac (IME, `ctrl-a`, Shift+Enter) are recorded in `gui-sketch.md`. `cargo deny` passes inside `ci-checks.sh`.
- **Phase 3, manual on the Mac** (`cargo run -p mu-gui --release`):
  1. Launch; a new agent starts and its id is in `~/.mu/gui/started.json` (profile home).
  2. Send "run `ls` with bash, then ask me a yes/no question". The bash card streams, an approval dock appears, and answering it prints `answered on <host>` in the app.
  3. `mu --attach` in a terminal shows the same session and the Answered line.
  4. Resizing the window reflows prose.
  5. Ctrl+O refolds every card, and `z` on the cursor folds one (Tab is the reply picker's "next reply").
  6. Ask for `bash` with `pty: true` running `vim`. The terminal card takes keys, and Esc kills it.
  7. Cmd+Q while a turn runs shows the three-button alert. "Stop Agents and Quit" leaves no `mu agent list` row.
- **Phase 5** (`tests/agent.rs` new tests): two clients attach, one observing and one controlling. The observer's `Dropped` leaves the request parked. Both see `Answered` after the controller answers. `take` turns the old controller into an observer that is still connected.
- **Phase 6, manual:**
  - two agents in the list;
  - one asks for approval while the app is in the background, and an OS notification with the session title appears;
  - clicking it focuses the tile with the dock open;
  - a remote agent from `mu-remote` sources attaches (needs a configured remote: `unverified — confirm first`).
- **Phase 7:** against a remote agent, `/login` → gateway provider shows native steps (URL, then prompt) in the app and in the TUI. No terminal appears. The provider's models refresh afterwards.
- **Phase 8:** `scripts/package-gui.sh` on the Mac gives `dist/mu.app`; `codesign -v dist/mu.app` passes and the app launches from Finder.

## Assumptions & contingencies

1. **Owner decisions of 2026-11-28** (go into gui-decisions.md in Phase 0):
   - gateway sign-in uses native steps, with the hidden pty on the agent's host;
   - programs the UI runs: a GUI editor when `$VISUAL` is set, otherwise a terminal tile;
   - the transcript implements gui-blocks.md's model (folding, images, Todo, Answered, grouping);
   - plan review is included, and attaching uses the palette's agent search;
   - no milestone split: the whole v1 in phases;
   - the engineering defaults in Phase 2 and Phase 4.6 and the vt100 terminal.
2. **No separate visual review gate** (the owner said no). Where gui-sketch.md lists an open visual question, implement what the sketch draws at `e30288c`. Tool facts use secondary text, per the decision on functional small print. UI with no sketch maps onto existing pieces:
   - the Todo block is the TUI's todo card drawn as a sketch card with rows and Lucide checks;
   - the Woken block is a notice row "woken by finished jobs" / "woken by mu notify";
   - the `$EDITOR` terminal tile is the Pty card filling a tile;
   - scroll-back is GPUI scrolling with the sketched "↓ new output" pill.

   The owner reviews these in the running app; any change they make replaces the drawn value.
3. If the Phase 2 spike fails on both GPUI stacks (no IME on either), stop and ask the owner. The composer cannot ship without IME.
4. Linux GUI checks run in the `gui-linux` CI job, because the Mac cannot build the Linux target locally. If that job fails on missing system libraries, fix `.github/runner/Dockerfile` (Phase 2 step 2).
