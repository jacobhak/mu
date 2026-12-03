# Desktop app: wireframes

Structure and states only: no colour, type or exact sizes, which the GPUI sketch app settles later. These are drafts to react to: a section is marked **agreed** once decided. Decisions behind them are in [gui.md](gui.md), and the survey they draw on is in [gui-references.md](gui-references.md).

Conventions:

- `▸` marks a collapsed block and `▾` an expanded one.
- `[Enter]` and the like are key hints shown in the UI.
- `┃` marks the focused tile's edge.

## 1. Window shell (agreed)

### The model

- **Tabs** run along the top. Each tab holds its own arrangement of tiles, and named layouts save and recall those arrangements.
- **Tiles.** The main area of a tab is tiled like a tiling window manager:
  - A tile shows one view.
  - Splitting the focused tile divides it, alternating direction (the "spiral" or "dwindle" scheme of bspwm or Hyprland).
  - Tiles are resized, swapped and closed by key, and one can be zoomed to fill the tab and zoomed back.
- **Bars.** The left bar and the right bar are docked at the window's edges, outside the tiling.
  - Each is optional, and you choose what it holds. Several views in one bar are stacked or tabbed inside it.
  - A key toggles each bar, and another focuses it.
- **Views:** session, agent list, review, jobs, plan, files.
  - Any view can go in a tile or in a bar.
  - A review, jobs, plan or files view follows the most recently focused session. Pinning it locks it to one session, which its header then names.
- **Moving between tiles and bars:** keys move focus by direction (left, right, up, down), and the bars count as the outermost columns. The focused tile has an accent edge (`┃`), and the headers of the other tiles are dimmed.
- **Requests from other agents** show only as `⚑` in the agent list and on tab titles. There is no attention strip. A key jumps to the oldest request waiting on you; see section 3.
- **The status bar** at the bottom covers the whole app: profile, totals, and whether each remote host is connected.

### 1a. A default layout: agent list on the left, two tiles

```
┌────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ ⚑ Design · 2 │ ● Release │ +                                                                 ⌘P │
├─────────────────────────┬────────────────────────────────────────┬─────────────────────────────────┤
│ ⌕ Find agent…           │┃ Desktop app design       local    ⋯  │ Fix flaky attach test  devbox ⋯ │
│                         │┃                                      │                                 │
│ NEEDS YOU               │┃  ┌──────────────────────────────────┐│  (transcript)                   │
│ ⚑ Deploy pod adapter    │┃  │ let's work through the design    ││                                 │
│   test-cluster · 4m     │┃  └──────────────────────────────────┘│                                 │
│ ⚑ Fix flaky attach test │┃                                      │                                 │
│   devbox · 12m          │┃  ⌕ Read  docs/remote-contracts.md    │                                 │
│                         │┃  ⌕ Grep  `Busy` in crates/           │                                 │
│ MU                      │┃                                      │                                 │
│ ● Desktop app design    │┃  Prose of the reply, proportional,   │                                 │
│   local · gui-design    │┃  wrapped to the tile's width.        ├─────────────────────────────────┤
│   2m              $3.10 │┃                                      │ Review · Desktop app design  📌 │
│ ○ Bump omp to 0.46      │┃  ✎ Edit  docs/design/gui.md  +180    │ Branch since main  +245 −13     │
│   local · maint · 3h    │┃   ┌ diff in full ───────────────────┐│ ▾ docs/design/gui.md      +180  │
│ ✓ Release notes         │┃   │ + # Desktop app: design         ││   + # Desktop app: design       │
│   local · 1d      $0.08 │┃   └─────────────────────────────────┘│   + …                           │
│                         │┃  ⠋ Thinking · 14s                    │ ▸ docs/README.md        +1 −1   │
│ BREWERY                 │┃──────────────────────────────────────│                                 │
│ ○ Formula audit         │┃  Message mu — / for commands         │                                 │
│   build-pod-3 · 2d      │┃                                      │                                 │
│                         │┃  opus-5 · high · edits  41%  $3.10 ■ │                                 │
├─────────────────────────┴────────────────────────────────────────┴─────────────────────────────────┤
│ μ private   3 running · 2 need you · today $4.79                         test-cluster ✓  devbox ✓  │
└────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

- **Left bar: the agent list.** Rows are grouped by project, with a pinned "Needs you" group at the top.
  - A row shows a state icon (`⚑` needs you, `●` running, `○` idle, `✓` finished and unseen, `✗` failed), the title and a meta line: host, branch, age, cost.
  - The rows themselves are drawn in section 5.
- **Tiles.** The focused session fills the left tile. The right column is split in two: another session above, and below it a review pinned to the first session (`📌`).
- **Session tile.** A header (title, host, menu), the transcript as a column, then the composer with the session bar under it: model, thinking level, permission mode, context share, cost, stop.
- **Tab titles** carry the most urgent state of the sessions in the tab (`⚑ Design · 2` means two of them need you).

### 1b. No bars: tiles only

```
┌────────────────────────────────────────────────────────────────────────────────────────────────────┐
│ ⚑ Design · 2 │ ● Release │ +                                                                 ⌘P │
├──────────────────────────────────────────────────┬─────────────────────────────────────────────────┤
│┃ Desktop app design                     local ⋯  │ Deploy pod adapter              test-cluster ⋯ │
│┃ (transcript)                                     │ (transcript)                                    │
│┃                                                  │                                                 │
│┃ (composer, session bar)                          │ (composer, session bar)                         │
├──────────────────────────────────────────────────┴─────────────────────────────────────────────────┤
│ μ private   3 running · 2 need you · today $4.79                         test-cluster ✓  devbox ✓  │
└────────────────────────────────────────────────────────────────────────────────────────────────────┘
```

- **Without the agent list**, you navigate by:
  - tabs;
  - Ctrl+Tab through recent sessions;
  - the palette's agent search (section 6);
  - opening the agent list as a tile or bar for a moment.

### Open in this section

- **Default keys for splitting, resizing, swapping, zooming and moving between tiles.** These are new actions in a new key context; they are settled with the palette in section 6.
- **What a new window shows the first time:** a starting named layout.

## 2. Transcript (agreed)

What a turn contains, from the agent's events (`crates/mu-base/src/events.rs`, `AgentEvent`):

- the user's prompt, with images and skill calls;
- a "woken" mark for a turn that no prompt started (a finished job or a `mu notify` message);
- prose;
- thinking;
- tool calls: the arguments stream in, the call runs with its output streaming, and the call ends (a skipped call is not shown, as in the TUI: the owner's decision);
- the todo list as it changes;
- retries and notices;
- errors;
- compaction;
- results of background jobs handed back to the model;
- a parked plan;
- the end of the turn: normal or aborted (a failed turn is not shown, as in the TUI: the owner's decision).

### 2a. One turn, at rest

```
│┃  ┌──────────────────────────────────────────────────────────────┐   │
│┃  │ make attach reconnect without asking when the client id is   │   │
│┃  │ the same, and add a test                          [image 1]  │   │
│┃  └──────────────────────────────────────────────────────────────┘   │
│┃                                                                     │
│┃  ▸ Thought for 14s                                                  │
│┃  ⌕ Read   src/run/serve.rs  L340-400                                │
│┃  ⌕ Read   src/run/attach.rs                                         │
│┃  ⌕ Grep   `reconnect` in src/ · 6 matches                           │
│┃                                                                     │
│┃  The agent already ignores `reconnect` (it matches the hello with  │
│┃  `..`). I'll make a hello with the same client id take over        │
│┃  without `Busy`, and test it with two connections.                 │
│┃                                                                     │
│┃  ✎ Edit   src/run/serve.rs  +6 −2                                   │
│┃  ┌────────────────────────────────────────────────────────────────┐ │
│┃  │ 370   if let Some(old) = &self.client {                        │ │
│┃  │ 371 −     if old.who == hello.client && !hello.client.is_empty│ │
│┃  │ 371 +     let same = !hello.client.is_empty() && old.who == …  │ │
│┃  │ …                                                              │ │
│┃  └────────────────────────────────────────────────────────────────┘ │
│┃  $ cargo test -p mu --test agent reconnect          ✓ 0 · 41s      │
│┃    test result: ok. 2 passed; 0 failed                   (2 lines) │
│┃                                                                     │
│┃  ◆ Subagents  2 done                                                │
│┃    ✓ ReviewDiff      scout   1m 12s   "No issues; one nit on …"    │
│┃    ✓ CheckMacOS      task    3m 40s   "Builds and passes on …"     │
│┃                                                                     │
│┃  Done: a hello with the same client id now takes over silently,    │
│┃  and `tests/agent.rs` covers it.                                    │
```

- **The user's prompt** is a bordered box in monospace, as Zed does, so it reads as the user's own words, apart from the model's prose.
- **The same defaults as the TUI.** The cut-off lengths and summaries below are the TUI's (`crates/mu-tui/src/chat/blocks.rs`). They move into the shared crate with the semantic blocks, so the two UIs cannot drift apart.
- **Tool calls are one muted line each:** an icon, a verb, the target, and short facts (a range, a match count, `+N −M`, an exit code, the duration).
  - They are never folded together: five reads in a row are five lines.
- **Reads and searches show a summary only,** as in the TUI: "N lines", "N matches", "N files". Expanding one shows its output.
- **Diffs are shown in full** (with line numbers and whole-line added/removed backgrounds), never collapsed by default.
  - A diff past the TUI's cut-off shows that much and "N more lines".
  - It expands in place, or opens in a review tile.
- **Bash shows its last 10 lines,** as in the TUI.
  - The command is a header with its exit code and duration, and a failure has a red edge.
  - An error result shows its first 10 lines.
- **Thinking is one line** ("Thought for 14s") that expands. While it streams, see 2b.
- **Subagents are a group:** one row per job, with its kind, duration and the first line of its result. Opening a row shows that subagent's own transcript in a tile.
- **Nothing marks the end of a turn.** Duration, cost and context share live in the session bar.

### 2b. A turn in progress

```
│┃  ⠋ Thinking · 6s                                                    │
│┃    The reconnect flag is sent but serve.rs never reads it, so the  │
│┃    fix belongs in join(); check whether take() …                   │
│┃  ⌕ Read   src/run/serve.rs  …                                       │
│┃  $ cargo test -p mu --test agent reconnect                ⠋ 12s    │
│┃    Compiling mu v0.1.0                                              │
│┃    Compiling mu-tui v0.1.0                                          │
│┃                                                                     │
│┃  ↻ Retrying in 8s (2/5): overloaded                                 │
```

- **The live block streams at the bottom.** Thinking shows its last lines, dimmed, while it streams, then folds to one line.
- **A call whose arguments are still streaming** shows what has arrived so far (`…`).
- **A running command shows its live tail and a timer.**
- **Retries, compaction and notices** are one-line rows with their own icons.
- **An error** is a row with a red edge and the message.
- **The view stays at the bottom while you are there.** Once you scroll up it holds still, and shows "↓ new output" until you return.

### 2c. Keyboard in the transcript

The transcript behaves like a read-only document with a cursor that goes anywhere in it, as Delta's does, and nothing in it needs the mouse.

- **The cursor is the TUI's reply picker** (context `reply` in `docs/keys.md`), extended from the model's replies to the whole transcript, with the same keys:
  - units, words and pages, with counts (`3j`);
  - `{`/`}` between blocks and `[`/`]` between replies;
  - selections, and marks with `space`;
  - Enter quotes the marks and the selection into the composer.
- **Entering and leaving it work as in the TUI:** Ctrl+R from the composer, and Esc or `q` back. Focusing the transcript tile by direction also enters it.
- **What the app adds, as new actions in the `reply` context that the TUI gets too:**
  - a fold action, to expand or fold the block under the cursor. The TUI only has the global Ctrl+O (tool output) and Ctrl+T (thinking);
  - copying the selection or the block to the clipboard.
- **What only the app has:** opening the block under the cursor in a tile (a diff in review, a subagent's transcript, a tool's full output).

### Open in this section

- Keys for the new actions; settled with the palette in section 6.
- Whether a quote can be anchored to its place in the transcript (Delta's comments) rather than copied into the composer as text.

## 3. Requests that need you (agreed)

**Where the TUI already has an interaction, the app does the same thing.** It is drawn better, but has the same steps, the same keys (the `select`, `overlay` and `review` contexts in `docs/keys.md`) and the same results. The app departs from the TUI only for a reason that comes from being a GUI.

What the agent can ask for:

- **An approval** (`ApprovalRequest`, `crates/mu-base/src/permissions.rs`):
  - the request: a title (`tool: summary`), why it needs approval, the body (command, content or arguments), the subagent it was forwarded from, and the grant "don't ask again" would remember;
  - the choices: a model to run the call on instead;
  - the answer: allow once, for the session, the project or everywhere (with patterns picked from the wider levels), or deny, with an optional note.
- **Questions** (`AskQuestion`): a header and context, then options with descriptions and previews. A question can take several answers, have a recommended option, be a yes/no, or be skipped; any answer can carry a note, or be typed freely.
- **A document review** (`ReviewRequest`): a plan or another mode's document, or a `/review` report.
  - The document is markdown, with the actions the mode defines (execute, keep, compact, refine with text, park, …).
  - Some actions continue with a chosen model.
- **Web search setup** (its wizard opens in a floating panel, section 7a), and an interactive `bash`, which the app runs in its embedded terminal (gui.md, Interactive `bash`).

### 3a. Where a request sits

```
│┃  $ cargo test -p mu --test agent reconnect          ✓ 0 · 41s      │
│┃  (the transcript scrolls freely above the dock)                     │
│┃━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━│
│┃  bash: git push origin HEAD:refs/heads/fix/attach-reconnect          │
│┃  from CheckMacOS                                                     │
│┃  not covered by your rules (mode: ask)                               │
│┃  ┌────────────────────────────────────────────────────────────────┐ │
│┃  │ git push origin HEAD:refs/heads/fix/attach-reconnect           │ │
│┃  └────────────────────────────────────────────────────────────────┘ │
│┃ ▸ 1  Yes, just this once                                            │
│┃   2  For what it asked for      git push origin HEAD:refs/heads/…   │
│┃   3  For git push               git push *                          │
│┃   4  No                                                             │
│┃  y yes · n no · 1–4 pick · e type a pattern · Enter choose ·        │
│┃  Tab/→ note · Esc cancel                                            │
│┃━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━│
│┃  Message mu — the agent waits for your answer above                 │
│┃  opus-5 · high · ask    41%  $3.10                                ■ │
```

- **A request is docked between the transcript and the composer** until it is answered. The transcript scrolls freely above it.
- **It takes the keyboard when its session's tile is focused,** as the TUI's dialog does.
- **The TUI's steps, rows and hints** (`ApproveState`, `crates/mu-tui/src/widgets/overlay.rs`):
  1. **How much to allow:** yes this once, each model choice, each width the grant offers ("what it asked for", then wider ones), or no. `e` types a pattern instead.
  2. **Where to remember a width:** this session, this project, everywhere, or no.
- **Choices are picked by the TUI's row shortcuts** (`y`, `n`, digits), or by arrows and Enter. The shortcuts are not rebindable, as in the TUI.
- **Any change to labels or steps** (the survey's case for verb labels, for instance) is made in the shared dialog model, so both UIs get it.
- **Once answered,** the dock closes and the answer becomes one line in the transcript, saying who answered from where: "✓ Ran once · answered on devbox". If another connection answered first, the dock closes the same way.
- **Several requests are queued, as in the TUI:** the dock shows one at a time.

### 3b. Questions

```
│┃━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━│
│┃  Desktop app · question 2 of 3                                      │
│┃  The agent accepts one client today; a cockpit needs more.          │
│┃  How does a connection become an observer?                          │
│┃                                                                     │
│┃ ▸ 1  Role in hello  (recommended)       ┌ preview ────────────────┐ │
│┃      Explicit; old semantics kept       │ {"hello":{"role":       │ │
│┃   2  Observer by default                │   "observe", …}}        │ │
│┃      Busy disappears                    └─────────────────────────┘ │
│┃   3  Something else…                                                │
│┃━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━│
```

- **The same steps as the TUI's ask dialog:** one question after another, then a final review, with `back` to the previous step. It also has the same note, skip and free-text rows.
- **Context reads first, dimmed, and the question is the strongest line.**
- **An option with a preview** shows it beside the list while it is highlighted.

### 3c. Document review (a plan)

- **The same dialog as the TUI's review**, in the same dock: the document above, then the actions and the "continue with" model slider.
  - The keys are the TUI's `review` context: Tab between the document and the actions, `c` to copy, Ctrl+G to edit, `n` for a note.
  - The dock grows to hold the document, up to most of the tile's height. The transcript keeps at least a few lines above it.
- **What a GUI adds:** the document renders as real markdown in proportional type, and `o` opens it in a tile of its own when you want more room. Deciding still happens in the dock.

### 3d. A request from an agent you are not looking at

- **It shows only as `⚑`** on the agent's row in the list, and on the title of its tab if one shows it. The OS notification follows the `[notify]` rules.
- **A key jumps to the oldest request waiting on you,** in any session; pressed again, it goes to the next.
  - The session opens in a floating panel over the layout: its transcript, with the request docked at the bottom. The tiles underneath do not change.
  - Once you have answered, Esc closes the panel; it also closes by itself when nothing else waits in that session. `o` instead puts the session in the focused tile.
- **If a tile already shows that session,** the panel still opens, so the jump always behaves the same. That tile shows the answered request as soon as you answer.

## 4. Composer (agreed)

The TUI's composer (contexts `chat` and `editor` in `docs/keys.md`, `crates/mu-tui/src/chat/composer.rs`) with the same keys and behaviour. What it does there:

- **Sending:**
  - Enter sends. While a turn runs, Enter steers (delivered after the current tool call) and Ctrl+Q queues a follow-up.
  - Esc aborts the turn, and queued text returns to the composer.
  - Shift+↑ takes the last queued message back to edit it.
- **Above the composer, the queue:** one row per queued message (`↳ steer: …`, `↳ after turn: …`), the newest with "shift+↑ edit".
- **Completion:**
  - ghost text predicted from history, taken with Tab or → at the end of the line;
  - a `/` menu of commands and their arguments.
  - There is no `@` file completion.
- **Editing:**
  - ↑/↓ walk the prompt history from the first or last line, and Ctrl+G edits the prompt in `$EDITOR`;
  - Shift+Enter, Alt+Enter, Ctrl+Enter and Ctrl+J insert a newline;
  - the editor keys are emacs-style.
- **Attaching an image:** Ctrl+V pastes one from the clipboard, a pasted image path attaches it, and `/image <path>` does the same. Each one is an `[Image #n]` marker in the text.
- **Other keys:**
  - Shift+Tab cycles the thinking level, and Alt+M opens the model roles editor (`/model`), not the session model picker, which is `/switch` (`crates/mu-tui/src/app/keys.rs:316`, `crates/mu-tui/src/app/slash.rs:74-88`);
  - Ctrl+T shows or hides thinking, and Ctrl+O expands tool output;
  - Ctrl+R opens the reply picker, and Alt+J the jobs panel.

### 4a. The composer in its tile

```
│┃  (transcript)                                                       │
│┃                                                                     │
│┃  ↳ steer: also check that the macOS job is green                    │
│┃  ↳ after turn: then open a PR                       shift+↑ edit    │
│┃──────────────────────────────────────────────────────────────────── │
│┃  ┌────┐ ┌────┐                                                     │
│┃  │ ▨  │ │ ▨ ×│                                                     │
│┃  └────┘ └────┘                                                     │
│┃  run the attach tests again▌ on both platforms and push            │
│┃                                                                     │
│┃  opus-5 · high · ask · gui-design    ctx 41%   $3.10   ⠋ 1m 12s  ■ │
```

```
│┃  ┌ / ────────────────────────────────────────┐                       │
│┃  │ /model       switch model                 │                       │
│┃  │ /mcp         MCP servers                  │                       │
│┃  │ /memory      memory history               │                       │
│┃  └───────────────────────────────────────────┘                       │
│┃──────────────────────────────────────────────────────────────────── │
│┃  /m▌                                                                │
```

- **Ghost text is dimmed after the cursor** (`on both platforms and push` above).
- **An attached image is a thumbnail tile above the text** (the text holds no `[Image #n]` marker, as the TUI's does). The tile shows a × on hover that takes the picture off the message, and a click opens the picture in the Quick Look panel. Backspace at the very start of the field takes the last one off. Sending delivers the pictures in the order they were attached.
- **The `/` menu opens above the composer,** with the TUI's entries and keys.
- **The session bar under the composer** shows the TUI status line's segments: model, thinking level, permission mode, branch, context share, cost, and the turn's spinner and timer.
  - No segment opens a picker in the TUI: the model is changed with `/switch`, thinking is cycled with Shift+Tab, and the permission mode is set with `/permissions <mode>` (`crates/mu-tui/src/chat/composer.rs:579-580`, `crates/mu-tui/src/app/slash.rs:160-176`). In the app, the model, thinking and mode chips open pickers (section 7a). The TUI does not get them: this is only a different way to show the text-based choices it already has, `/switch`, `/thinking` and `/permissions`. A chip's picker is anchored to the chip, as a macOS pop-up button (the owner's decision).
  - ■ stops the turn (Esc).

### What being a GUI changes

- **Shift+Enter always inserts a newline.** The TUI needs the kitty keyboard protocol for that.
- **Images come from the native clipboard,** and can also be dropped onto the composer. There is no `wl-paste`/`xclip`, and no OSC 5522.
- **The text field is `gpui-component`'s Input** (decided in gui.md), so IME and selection are native. The editor keys are bound around it.

- **Ctrl+G grows the composer to fill its tile,** for a long prompt, and pressing it again shrinks it back. A second action, unbound by default, edits the prompt in an external GUI editor (the OS default app or a GUI `$VISUAL`, or a configured command) and waits for it to exit, as git does; the app shows no terminal for it (the owner's decision). Meanwhile the composer says "editing in …".
- **The session bar draws the TUI's default segments as chips.** The TUI's segment list is fixed in code (`crates/mu-tui/src/status.rs:13-14, 264-276`); its only settings are the `[status]` levels `warn_percent`, `err_percent`, `warn_tokens`, `err_tokens` and `wrap` (`crates/mu-base/src/config/mu.rs:146-163`).
- **A dropped file that is not an image inserts its path,** quoted where needed, as pasting a path does in the TUI.

## 5. Agent list and jobs (agreed)

These are the TUI's jobs panel, as two views: the agent list is its Sessions tab, and the jobs view is its Jobs tab (`docs/background-jobs.md`). Each has the same rows, actions and keys (contexts `jobs`, `jobs_view`, `jobs_input`, `jobs_confirm`).

### 5a. Agent list

What a Sessions row has in the TUI:

- kind (`tui`, `print`, `subagent`, `acp`, `agent` with the agent's name), pid, cost, run time, directory and first prompt;
- for rows from `[sessions] sources`: the host, who is attached, and whether it waits for you;
- subagents, listed under the session that spawned them.

Following T3 Code's default sidebar, the list is one flat list of cards, newest activity first. Each card is two lines: the project's folder name and a status slot, then the title. Narrow, in a bar:

```
┌─────────────────────────────┐
│ ⌕ Find…                     │
│                             │
│ ▭ private/mu      ◌ Working │
│ Desktop app design          │
│ ▭ mu devbox      Needs you  │
│ Fix flaky attach test       │
│ ▭ pod-adapter    Needs you  │
│ Deploy pod adapter          │
│ ▭ private/mu    3h · $0.20  │
│ Bump omp to 0.46            │
│ ▭ work/mu       5h · $1.84  │
│ Review the billing export   │
│ ▭ brewery               2d  │
│ Read-only audit of the bre… │
│ ▭ private/mu            3d  │
│ Attach reconnect fix        │
└─────────────────────────────┘
```

With `[gui] agent_group = "project"` the cards sit under folder lines and leave the project name out:

```
┌─────────────────────────────┐
│ ▭ private/mu              ⌄ │
│                   ◌ Working │
│ Desktop app design          │
│ devbox          Needs you   │
│ Fix flaky attach test       │
│                  3h · $0.20 │
│ Bump omp to 0.46            │
│ ▭ brewery              1  › │
└─────────────────────────────┘
```

Wide, as a tile: the same rows as a table (a Project column unless grouped):

```
┌──────────────────────────────────────────────────────────────────────────────────────────────┐
│ ⌕ Find…                                                                         12 agents │
├──────────────────────────────────────────────────────────────────────────────────────────────┤
│    TITLE                    PROJECT      HOST          ATTACHED     ACTIVE   COST            │
│ ◌  Desktop app design       private/mu   here          —            2m       $3.10           │
│ ⚑  Fix flaky attach test    private/mu   devbox        laptop       12m      $1.20           │
│    Bump omp to 0.46         private/mu   here          —            3h       $0.20           │
│    Attach reconnect fix     private/mu   here          —            3d                       │
├──────────────────────────────────────────────────────────────────────────────────────────────┤
│ Enter open · n message · s stop · S terminate · t take · / find                              │
└──────────────────────────────────────────────────────────────────────────────────────────────┘
```

- **One flat list, newest activity first.** No "Needs you" group and no "Recent" group: live agents and ended sessions are the same card, ordered by last activity (an ended session's file write; a live agent's session-file write, else its start). Ties keep a fixed order, so a poll does not shuffle rows. The ended sessions are the newest 100 session files; there is no age window and no per-project cap.
- **The card's first line** is the project's folder name in muted small text (it truncates first; two projects of the same name show their parent too: `private/mu`, `work/mu`), then, for a remote row, its host, then at the end the status: a spinner and "Working" while a turn runs, "Needs you" in the warning colour while a request waits, else age and cost (`2d · $0.41`, no cost when unknown). Nothing leads the card, so live and ended cards align. Ended cards are not greyed.
- **The title** is the session's title, else its first prompt with markdown stripped and whitespace collapsed to one line, else "New session". It is one name everywhere (tab, header, palette, notifications).
- **The selection** is a subtle rounded fill, not the accent block; the pointer over a row paints a fainter one.
- **Grouping is optional** (`[gui] agent_group`, default `none`). Folder lines are one line: folder icon, folder name, the row count only while folded, a chevron. A folder after the first is spaced from the group above. Folding and `project_rows`'s "Show more" apply to this mode only.
- **The branch** is a new field. Each agent publishes its working directory's branch in its owner record, and a session source's rows may carry it. The TUI's Sessions tab shows it too. Not built.
- **Subagents** stay under their parent. Not built.
- **The TUI's keys:** `n` sends a message, `s` stops the turn, `S` terminates after `y`, `t` takes a `-p` run over. Search with `/` is new.
- **Enter opens the session in the focused tile, as an observer,** local or remote alike. Typing a prompt asks to take control, as decided for observers. In the TUI, Enter on a local row only peeks at its transcript. Once observers exist, the TUI's Enter opens a session the same way.
- **A jump from a request** (section 3d) opens the session in a floating panel instead.

### 5b. Jobs view

- **The TUI's Jobs tab:** one row per subagent or `async` bash job, with state, name, agent, tool count, elapsed time, cost and last activity. The selected job's details sit below.
- **Its keys:** `x` cancels a job, `X` cancels all after `y`, `d`/`a` show or apply a finished job's result, `o` forwards a job's ports, Enter opens a job.
- **What the app changes:** Enter opens the job's transcript or output in a tile, as the TUI's `jobs_view` with its keys. The job rows above the composer (`Alt+↓` marks one, `k`/`x` cancels it) stay as in the TUI.

## 6. Palette and keys (agreed)

### What exists

- **Keys:** the TUI's contexts (`app`, `chat`, `editor`, `jobs`, `reply`, `select`, `overlay`, `review`, …) and their defaults in `docs/keys.md`. The app uses them unchanged, generated into GPUI bindings, with `[keys]` overrides honoured.
- **Commands:** the TUI's slash commands, prompt templates and skills, reached through the `/` menu in the composer.
- **Keys the defaults already take** in the composer, where `app`, `chat` and `editor` all see every key:
  - with Ctrl: `a b c d e f g h j k n o p q r t u v w y`;
  - with Alt: `b d f j k m`, Alt+↑/↓, Alt+Enter, Alt+Backspace;
  - with Shift: Shift+Tab, Shift+↑, Shift+Enter;
  - plain: Tab, Esc, ↑/↓, →.

  A window-management key that lands on one of these steals it from the composer.

### New actions

They live in new contexts: `window` (tabs, tiles, bars, layouts) and `palette`.

| Group | Actions |
|---|---|
| Palette | open the palette; find an agent; jump to the next request waiting on you; cycle recent sessions |
| Tabs | new, close, next, previous, go to tab 1–9, rename |
| Tiles | split (spiral), split right or down, close, focus left/right/up/down, swap by direction, grow or shrink, zoom |
| Bars | toggle left, toggle right, focus left, focus right |
| Views | open a view (agent list, review, jobs, plan, files) in the focused tile; pin or unpin to its session |
| Layouts | save the layout, switch to a named layout |

### 6a. The palette

```
┌──────────────────────────────────────────────────────────────────┐
│ ›  tile spl▌                                                     │
├──────────────────────────────────────────────────────────────────┤
│ ▸ Tile: split right                                   ⌘⇧\  ···   │
│   Tile: split down                                    ⌘⇧-        │
│   Tile: split (spiral)                                ⌘\         │
│   /compact   compact the conversation                            │
│   Agent: Deploy pod adapter       test-cluster · ⚑ needs you     │
├──────────────────────────────────────────────────────────────────┤
│ actions · /commands · agents · layouts         Enter run · Esc   │
└──────────────────────────────────────────────────────────────────┘
```

- **One palette, two ways in:**
  - the agent palette opens narrowed to agents and sessions (local, remote and recent), sorted by most recent use, so its key then Enter returns to the previous session. This replaces a Ctrl+Tab switcher;
  - the full palette searches everything: every action with its current binding, the slash commands for the focused session, agents, named layouts and views.
- **Each result shows its key,** so the palette teaches the bindings. That covers the survey's warning about shortcuts only a separate dialog reveals.
- **A slash command runs in the focused session,** as if typed in its composer.

### 6b. Default keys for the new actions

Two tiers, all of them rebindable in `[keys.window]` and `[keys.palette]`:

- **Frequent actions on a platform modifier:** Cmd on macOS, Ctrl+Shift on Linux. The TUI never receives these chords, so they cannot clash with it.
- **Everything else after the leader key, Ctrl+X** (as in Emacs), then one key. Ctrl+X is free in the composer.

| Action | macOS | Linux |
|---|---|---|
| Agent palette | Cmd+P | Ctrl+Shift+P |
| Full palette | Cmd+K | Ctrl+Shift+K |
| New tab | Cmd+T | Ctrl+Shift+T |
| Go to tab 1–9 | Cmd+1…9 | Ctrl+Shift+1…9 |
| Next / previous tab | Cmd+Shift+] / [ | Ctrl+PageDown / PageUp |
| Focus left/down/up/right | Cmd+Opt+←↓↑→ | Ctrl+Shift+H/J/K/L |
| Close tile | Cmd+W | Ctrl+Shift+W |
| Toggle left bar | Cmd+B | Ctrl+Shift+B |

The leader sequences follow Emacs where Emacs has the action, so `C-x` finger memory carries over (changed after trying the sketch):

| After Ctrl+X | Action | Emacs |
|---|---|---|
| `o` / `O` | Focus the next / previous tile, wrapping (bars are reached by direction) | `other-window` |
| `b` | Agent palette (switch session) | `switch-to-buffer` |
| `2` / `3` | Split down / right | `split-window-below/right` |
| `0` | Close the tile | `delete-window` |
| `1` | Zoom the tile, or zoom back | `delete-other-windows` |
| `←` `↓` `↑` `→` | Focus by direction (Shift+arrow is the composer's) | windmove |
| Shift+`←↓↑→` | Swap the tile in that direction | |
| Enter | Split (spiral) | |
| `^` `-` `{` `}` | Taller, shorter, narrower, wider | `enlarge-window`, … |
| `[` / `]` | Toggle the left / right bar | |
| `v` | Open a view in the tile (picker) | |
| `p` | Pin or unpin the view to its session | |
| `a` | Jump to the next request waiting on you (section 3d) | |
| `t 2` / `t 0` | New / close tab | tab-bar prefix |
| `t o` / `t O` | Next / previous tab | |
| `t r` | Rename the tab | |
| `t 1`, `t 3`…`t 9` | Go to tab (tab 2 is Cmd+2 / Ctrl+Shift+2) | |
| `r w` / `r j` | Save the layout / switch layout | window configuration registers |
| `C-c` | Quit | |

- **`M-x` opens the full palette** and `C-g` cancels any palette, as in Emacs. Cmd+K and Cmd+P stay on the platform tier.

- **The defaults are a starting point.** The GPUI sketch app is where they get tried.

## 7. Configuration and setup (draft)

Every setup flow the TUI has, and where its state goes in the app. Each flow keeps the TUI's steps, keys and results (section 3). Short paths such as `app/keys.rs` are under `crates/mu-tui/src/`; other paths are written in full.

### 7a. Where the flows open

- **Same doors as the TUI.** Each flow is a slash command (`app/commands.rs:156-217`), reached from the `/` menu and from the palette, which lists slash commands for the focused session (section 6). The app adds two routes: the Settings window (7f), which holds the same flows, and the session bar's chips (section 4), which open the model, thinking and mode pickers.
- **Where the app draws them.** The TUI shows each picker as an overlay (`app/pickers.rs:73`). The app opens every setup picker and wizard in a floating panel over the layout, as in section 3d, and the panel's header names the host the flow acts on. Flows opened from the Settings window open in the same kind of panel, over that window.
- **First milestone.** No setup flow is in the first milestone (gui.md, First milestone). Until they arrive, keys and models are set up with the TUI or the CLI.

| Flow | Commands | Opens in the TUI |
|---|---|---|
| Log in | `/login`, `/login <id>`, `/login chatgpt`, `/login custom [<id>]` | picker `Overlay::Login`, then a key flow, ChatGPT or the panel |
| Log out | `/logout [<id>]` | picker `Overlay::Logout` |
| Web search | `/web`; a `web_search` call with no backend (the agent asks) | wizard `Overlay::Web`, or a request answered by the client |
| Model roles | `/model`, `/model @role`, Alt+M | roles editor `Overlay::ModelRoles` |
| Session model | `/switch [model or @role]` | picker `Overlay::Model` |
| Model sets | `/modelset [name \| new \| delete \| rename \| import]` | picker `Overlay::ModelSet` |
| Theme | `/theme [name]` | picker `Overlay::Theme`, previewed live |
| Thinking, permissions | `/thinking <level>`, `/permissions <mode>`, Shift+Tab | none: arguments and the key only |
| MCP servers | `/mcp [list \| add \| import \| remove \| enable \| disable \| reload \| reconnect \| test \| login \| trust \| untrust]` | picker `Overlay::Mcp` and the add wizard |
| Memory | `/memory` | picker `Overlay::Memory`, then `Overlay::MemoryLog` |
| State key | none: at attach, before the UI | a terminal prompt (`src/run/unlock.rs`) |
| Startup offers | none: at start | `Overlay::ModelImport`, `Overlay::McpTrust` |

- **Busy rule.** `/login`, `/logout`, `/model`, `/switch`, `/modelset`, `/web`, `/mcp` and `/memory` refuse while a turn runs ("busy — Esc to abort first", `app/slash.rs:74-77, 119-127`). `/thinking`, `/permissions` and `/theme` stay available (`app/commands.rs:163-179`). The app keeps the rule.
- **Which host.** A flow acts on the focused session's host; with no session focused, on the local host. The stored things it reads and writes (keys, models, MCP servers, memory, providers) live on that host, not on the client. Theme is the exception (7c, Theme). The panel's header names that host. The Settings window picks its host itself (7f).

### 7b. Secrets

- **Masked: a pasted key, and nothing else.** The API key paste and the custom endpoint's key paste are masked, in the TUI and in the app. A masked composer is drawn as bullets, and nothing typed leaves it: no history, prediction, completion, external editor, clipboard or image paste (`chat/composer.rs:306-307`, `app/keys.rs:625-627`, `app/custom_providers.rs:103`).
- **Not masked: `!command` keys, redirect URLs, MCP env, header and token answers, and the custom panel's fields.** They are shown as typed. They stay out of history and prediction only: the composer is `private`, and `closed` for commands, which also turns off the editor and clipboard keys (`app/keys.rs:636-638`, `app/chatgpt.rs:99-100`, `app/mcp_login.rs:54-55`, `app/mcp.rs:291`, `app/custom_providers.rs:79-80`, `chat/composer.rs:287-304`).
- **Never echoed.** A typed key is registered for redaction once a check runs (`app/custom_providers.rs:278-279`). The MCP summary shows env and header values as `•••`, except `${VAR}` references (`mcp/mcp_wizard.rs:378-405`). A `!command` is shown by its program name only (`mu-provider` `auth/store.rs:117-121`, `cmd_label`).
- **Stays on the host.** ChatGPT tokens (`host/chatgpt.rs:1-3`), MCP OAuth tokens (`host/mcp_login.rs:1-2`) and a stored key: `custom_get` puts `KEY_MARKER` in its place (`host/custom.rs:19-21, 76-87`). `$VAR` and `!command` references are read on the host (`host/keys.rs:198-206`, `host/custom.rs:143-146`). The client only checks their syntax (`app/keys.rs:645`, `custom/panel.rs:550-561`).
- **Crosses the wire.** A typed literal key, inside `(id, Entry)` for `CHECK_KEY` and `SAVE_KEY` (`app/keys.rs:692-693`, `host/keys.rs:198-199`), and in the custom panel's `Probe` and `Saved` (`custom/panel.rs:28-45`). A pasted redirect URL (`host/chatgpt.rs:57-61`). The state unlock sends the data key as base64 (`host/state.rs:1-4`). The passphrase never leaves the client (`src/run/unlock.rs:99-148`).
- **Discovered MCP servers cross with their literal values.** `Found.entry` keeps env and header values as read from other tools (`crates/mu-tools/src/mcp/discover.rs:25-26`), and the wizard says so when one is copied (`mcp/mcp_wizard.rs:243-249`). The app keeps this, as the TUI does when attached.

### 7c. Flows

Keys are the TUI's: `select` for pickers, `wizards` `cancel` (Esc) and `editor` `submit` (Enter) for typed steps (`docs/keys.md`).

#### Log in: API keys

- **Opens.** `/login` lists ChatGPT first, then the gateway's sign-ins (7c, Gateway), one row per API key and search service, one edit row per custom endpoint, and "+ Add a custom endpoint…" (`app/keys.rs:514-554`, `api_key_items` 65-82). `/login <id>` starts that key's flow (`app/keys.rs:558-576`). `/login chatgpt` starts the ChatGPT sign-in at once (`app/keys.rs:363-366`).
- **Steps.**
  1. A stored key for anthropic or openai opens a menu: chat use (Yes or No, the stored one marked), Replace the key, Cancel (`app/keys.rs:558-576`, `chat_rows` 85-99).
  2. Otherwise the flow says where to get a key (`key_url`) and offers Paste a key, Use `$VAR` (only when the variable is set on the host), and Use a command (`app/keys.rs:580-609`).
  3. Paste: masked composer, Enter submits (`app/keys.rs:625-634`, `finish_typing` 412-430). Command: `private` and `closed`, and the text is taken as `!command` (`app/keys.rs:635-644`, 419-421).
  4. Check (`check_key`, `app/keys.rs:687-696`): valid, then step 5. No free check: saved with a notice. Rejected: nothing saved, an error, back to `/login`. No answer: "Save anyway" or Cancel (`app/keys.rs:698-738`).
  5. For anthropic and openai with no answer yet: "Use this key for chat models?" (`app/keys.rs:746-757`). Search-only keys do not ask (`app/keys.rs:764`).
  6. Save: a notice, then `RefreshModel` (`app/keys.rs:759-798`).
- **Keys.** Enter submits; Esc cancels with "cancelled; no key was saved" (`app/keys.rs:484-491`).
- **Secrets.** §7b. The typed key never reaches history (`app/keys.rs:1-4`).
- **Runs.** Client: the picker, the composer and the chat question. Host: `KEY_ROWS` (the store, and which variables are set on the host: `host/keys.rs:149-182`), `KEY_TARGET` (185-194), `CHECK_KEY` (198-206), `SAVE_KEY` (217-219), `SET_CHAT` (222-224). The key store and `providers.toml` are on the host.
- **Moves.** `KeyFlow`, `Typing`, `KeyThen` (`app/keys.rs:22-51`), `LoginTarget`, `KeyOption` and `Overlay::Login` and `KeyChoice` (`widgets/overlay.rs:24-59, 107-124`) → mu-front. `Check` (`mu-provider` `auth/check.rs:11-21`) and `Entry` with `literal`, `reference` and `now` (`auth/store.rs:37-76, 140`) → mu-base, as pure data and parsing; `check_target` stays host. `KeyInfo`, `KeyFacts`, `CustomRow`, `TargetKind` (`host/keys.rs:23-136`) → mu-base wire types, with `KeyState` and `AuthMode` (`mu-provider` `provider/custom/mod.rs:85, 646`) → mu-base. The static key table (`api_key_defs`, `SEARCH_KEYS`, `native_def`, `saved_notice`, `mu-provider` `provider/providers.rs:95, 212`) → mu-base, as data.

#### Log out

- **Opens.** `/logout` lists the stored keys and the ChatGPT sign-in ("sign out and revoke"). `/logout <id>` removes that key (`app/keys.rs:801-829`).
- **Steps.** A picked row runs the same removal as `/logout <id>` (`app/pickers.rs:550`, `app/keys.rs:831-841`). The key is removed at once, with no confirmation step, and a notice says so; chat keys and custom endpoints also refresh the models (`app/keys.rs:843-871`). The ChatGPT row signs out (7c, ChatGPT sign-in).
- **Runs.** Host: `LOGOUT_LIST` (`host/keys.rs:231-256`), `REMOVE_KEY` (227-229). A keyless endpoint is told to use `mu providers rm` (`app/keys.rs:845-848`).
- **Moves.** `LogoutRow`, `LogoutList` (`host/keys.rs:124-136`) → mu-base. `Overlay::Logout` → mu-front.

#### ChatGPT sign-in

- **Opens.** The `/login` row "Continue with ChatGPT", whose detail shows the account (`app/chatgpt.rs:28-35`), or `/login chatgpt`. A saved account opens its menu: Sign in (Sign in again when signed in), Sign out (signed in only), Use a different ChatGPT account, Cancel (`app/chatgpt.rs:39-62`, `chatgpt_row` 238-247).
- **Steps.**
  1. Start: the host binds the callback on `127.0.0.1:1455` and pushes the authorization link (`host/chatgpt.rs:114-144`, `mu-provider` `auth/chatgpt/oauth.rs:60, 86`, `oauth/callback.rs:42-50`). The flow is live before the host answers, so the link may arrive first (`app/chatgpt.rs:97-98`).
  2. The client shows the link, with how to finish by hand, and opens it when it is on `auth.openai.com` (`app/chatgpt.rs:114-161`, `auth_url_openable` 66-73).
  3. Finish: the callback reaches the host. If the browser cannot reach it, paste the final redirect URL in the composer and press Enter (`app/chatgpt.rs:164-192`, `host/chatgpt.rs:147-156`).
  4. Done: the host saves by the rules of `mu auth login`. Without plan usage it is an error (`app/chatgpt.rs:202-235`, `host/chatgpt.rs:169-177`).
  5. Esc cancels, and a late result is ignored (`app/chatgpt.rs:195-200`).
  - Sign out drops the tokens and revokes them in the background (`app/chatgpt.rs:260-282`). Forget drops the registration, so the next sign-in may use another account (`app/chatgpt.rs:286-300`).
- **Keys.** Enter submits the redirect URL; Esc cancels.
- **Secrets.** The redirect URL is shown as typed (§7b). Tokens never leave the host (`host/chatgpt.rs:1-3`).
- **Runs.** The browser opens on the client (`mu-provider` `auth/chatgpt/browser.rs:7-20`, called at `app/chatgpt.rs:120`). The listener, token exchange and store are on the host. For a remote agent the browser is on the client but the listener is on the agent's `127.0.0.1`, so the redirect reaches the host only when the client can reach that port; otherwise the paste is the route. This is read from the bind address, not tested.
- **Moves.** `ChatgptFlow`, `chatgpt_menu`, `login_item`, `auth_url_openable` (`app/chatgpt.rs:17-73`) → mu-front. `PROVIDER_ID`, `LABEL`, `AUTH_BASE`, `USAGE_URL` (`mu-provider` `auth/chatgpt/mod.rs:17-26`) and `open_browser` (std only, `browser.rs`) → mu-base. The wire types `Flow`, `Url`, `Notice`, `Done`, `Paste`, `Saved`, `Gone`, `Revoke` (`host/chatgpt.rs:33-81`) and `ChatgptLabel` (`host/keys.rs:94-109`) → mu-base. `Account` and the tokens stay host.

#### Custom endpoint panel

- **Opens.** `/login custom`, or the "+ Add a custom endpoint…" row (`app/keys.rs:541-543`, `app/custom_providers.rs:42-53`). `/login custom <id>`, or an "Edit custom endpoint" row, opens the endpoint as saved, with its models and reasoning (`app/custom_providers.rs:57-71`).
- **Steps.** One panel of fields that reads like `providers.toml` (`custom/panel.rs:1-7`). Its screens (`custom/panel.rs:152-162`) are the form (id, label, base URL, how the key is taken, models, Save, Cancel), the auth choice, the models (the `/models` listing or a typed id), limits, reasoning, costs, and a field's text. Esc goes back one screen, and from the first it writes nothing. Save writes the definition, then the key, then caches the listing (`host/custom.rs:158-185`). The panel knows the taken ids (`app/custom_providers.rs:46-49`).
- **Keys.** The screens are `select` with the panel's hints (`custom/panel.rs:886-898`). Left, Shift+Tab or Esc goes back (`docs/keys.md`, wizards).
- **Secrets.** The key step is masked (`app/custom_providers.rs:103`); the fields are shown as typed (§7b). A draft key is registered for redaction when a check runs (`app/custom_providers.rs:278-279`).
- **Runs.** Client: the panel state, the composer, the notes. Host: `CUSTOM_OPEN` (the taken ids and the two file paths), `CUSTOM_GET` (`KEY_MARKER`), `CUSTOM_ENV` (whether a variable is set on the host), `CUSTOM_FETCH` (the `/models` read, `host/custom.rs:95-155`), `CUSTOM_SAVE` (writes `providers.toml` and the key store, `host/custom.rs:158-185`). A stored key is sent only to its saved base URL (`host/custom.rs:113-136`).
- **Moves.** `Panel` and its types (`custom/panel.rs`, pure) → mu-front. Its imports change: `Entry` and `cmd_label` (`auth/store.rs`) → mu-base; `CustomRow` (`mu-provider` `model/discovery.rs`) → mu-base; `AuthMode`, `Cost`, `CustomModel`, `CustomProvider`, `Reasoning`, `EFFORT_LADDER`, `DEFAULT_CONTEXT`, `DEFAULT_OUTPUT` (`provider/custom/mod.rs`) → mu-base as data and constants, while `save`, `update` and `validated` stay in `mu-provider`. `CustomFlow` (`app/custom_providers.rs:17-24`) and `Overlay::Custom` (`widgets/overlay.rs:138-141`) → mu-front. `Open`, `Edit`, `Outcome` (`host/custom.rs:23-50`) → mu-base.

#### Gateway sign-in

- **Opens.** Two `/login` rows, "<provider> (omp)" and "Another provider (omp)", added for every host (`app/keys.rs:544-552`, `app/gateway_login.rs:13-20`).
- **Steps.** The gateway plugin names the program and its environment (`host/gateway_login.rs:49-57`). Neither UI shows a terminal, and gateway sign-in uses the ChatGPT sign-in's screen and steps in both (the owner's decisions): the provider's name, the sign-in link opened in the browser, a waiting state, the paste field for the code or redirect URL as the fallback, then done or the error. "Another provider" opens a native picker of the gateway's providers. The agent's host runs the program in a hidden pty, recognises omp's prompts and pushes the steps to the client that asked (the owner's decision), for every provider:

  | omp prints (v19.1.1) | The screen shows |
  |---|---|
  | `Select a provider:`, `  N. <name>` lines, `Enter number (1-N): ` (`packages/coding-agent/src/cli/oauth-terminal.ts:103-135`) | The "Another provider" picker; the chosen row's number is written back |
  | `Open this URL in your browser:` and the URL, maybe `Local shortcut (this machine only): …` and the provider's instructions (`oauth-terminal.ts:163-179`) | The sign-in link, opened in the browser, with the instructions; then the waiting state |
  | Any other line, e.g. `Waiting for device authorization...` (`packages/ai/src/registry/engine/device-code.ts:74`) | The waiting state's status line |
  | `Paste the authorization code (or full redirect URL): ` (`oauth-terminal.ts:189`) | The paste field |
  | `Type "yes" to accept the risk and continue (yes): ` (`packages/ai/src/auth/oauth.ts:87`) | The warning with Continue and Cancel |
  | Another prompt ending in `: ` (`oauth-terminal.ts:183-185`), e.g. an API-key provider's key | A text field titled with the prompt, masked: in omp's login such a prompt asks for an API key (`packages/ai/src/registry/engine/api-key.ts:69-98`) |
  | `Logged in to <name>`, `Credentials saved to …`; `No credentials were stored for <name>.`; `Login failed: …` (`packages/coding-agent/src/cli/login-cli.ts:44-58`) | Done, nothing stored, or the error |

  Paths in the table are in omp's source at the pinned tag. omp echoes typed keys on its terminal (`oauth-terminal.ts:183-185`); nobody sees the pty's output, so a typed key appears only as the masked field's bullets. A line the table does not match goes to the status line, so an omp change degrades the screen rather than breaking it; each omp bump checks these strings (the maintenance bot's triage). On exit the host seals what the program wrote and drops its model cache (`host/gateway_login.rs:60-69`) and pushes the result. The models are read again, and the notice says `/switch` lists them (`app/gateway_login.rs:38-62`). Works against a remote host too.
- **Keys.** As ChatGPT sign-in, in both UIs: Enter submits a pasted code or URL; Esc cancels.
- **Secrets.** The program's own; mu sends only its argv and environment. A pasted code or redirect URL is treated as in ChatGPT sign-in (§7b).
- **Runs.** The program runs in a hidden pty on the agent's host, with the recogniser there; the client gets steps and sends answers and cancel as host calls. The `/login` rows show for every host, remote or not (the `is_remote()` refusals go).
- **Moves.** `LoginRow` (`host/gateway_login.rs:13-25`) → mu-base. `LoginCommand` goes. The prompt table is in mu-front (`host/gateway_login.rs`); the screen is the ChatGPT one.

#### Web search setup

- **Opens.** `/web` (`app/commands.rs:162`, `app/web.rs:15-26`). The agent can also ask: a `web_search` call with no backend sends `AgentEvent::WebSetup` (`mu-tools` `tools/web_gate.rs:28`), which the client takes as a request and answers with `WebSetupDone` (`mu-base` `wire.rs:76, 241, 315-316`). The call waits for the answer (`app/agent_view.rs:422-424, 687`). In the app the wizard opens in a floating panel (7a), whether `/web` or the agent asked.
- **Steps.** A picker of seven rows, in fixed order, with the note "Nothing is contacted until you choose" and no recommendation (`web/wizard.rs:37-48, 92-111`). Parallel or Exa without a key: Approve, Back or Cancel (`web/wizard.rs:78-86, 131-133`). A keyed backend with a stored key: done. Without one: the key flow of Log in, with chat set to No, then done (`web/wizard.rs:121-130`, `app/web.rs:36-42`, `app/keys.rs:580`). Off: done. Done writes the choice on the host (`app/web.rs:64-92`). Esc cancels, and the waiting call is told the search is not set up (`app/web.rs:64-72`).
- **Keys.** `select`; Esc cancels.
- **Secrets.** A key is entered as in Log in.
- **Runs.** Client: the wizard, and the approval time, which is the client's clock (`web/wizard.rs:131`). Host: `WEB_STATE` and `SET_WEB` (`host/web.rs:25-34`).
- **Moves.** `WebSearch`, `SearchBackend`, `label`, `about`, `key_id` (`mu-provider` `auth/web.rs`) and `now` (`auth/store.rs:140`) → mu-base. `Wizard`, `Step`, `Answer`, `PickItem` (`web/wizard.rs`) → mu-front. `WebState` (`host/web.rs:12-18`) → mu-base.

#### Model roles, session model and model sets

- **Opens.** `/model` and `/model @role` open the roles editor, and Alt+M opens the same editor (`app/slash.rs:74-88`, `app/keys.rs:316`). `/switch` opens the session picker: `@role` rows first, then the models, under "Session-only model switch" (`app/pickers.rs:202-245`). `/modelset` opens the set picker (`app/model_sets.rs:13-45`).
- **Steps.**
  - Roles editor: pick a role of the active set and edit its model (chosen from the listing, read on request), thinking, fallbacks and description. A custom role has its own settings. Save, Delete, Clear or Cancel (`panels/model_roles.rs:10-52`, `widgets/overlay.rs:1028-1038`).
  - Session picker: Enter sets this session's model with `Command::SetModel` (`app/slash.rs:152-158`).
  - Model sets: Enter makes the set active and moves the session to its model, or to `@default` (`app/model_sets.rs:90-107`). The usage line lists `new`, `delete`, `rename` and `import [omp|pi]` (`app/model_sets.rs:10-45`).
- **Keys.** `select` for all three (`docs/keys.md`; the roles editor reads through `select`).
- **Secrets.** None typed here.
- **Runs.** Host, for everything stored: `ROLE_TABLE`, `MODEL_ROWS`, `EDIT_ROLE`, `EDIT_CUSTOM_ROLE`, `SET_TABLE`, `SWITCH_SET`, `NEW_SET`, `DELETE_SET`, `RENAME_SET`, `IMPORT_MODELS`, `IMPORT_OFFERS` (`host/models.rs:24-31, 125-140`). The session's model changes through the agent.
- **Moves.** `RoleEditor` and `RoleEditorAction` (`panels/model_roles.rs:10-64`) → mu-front, with their `KeyEvent` input (`panels/model_roles.rs:3`) moved to the neutral key type. `ModelRows`, `ModelRow`, `ModelKind`, `RoleTable`, `SetTable`, `SetRow`, `Switched`, `Imported`, `Rename` (`host/models.rs:33-118`) → mu-base. `ModelKind` carries `KeyState` (`host/models.rs:37`). `RoleView`, `RoleMeta`, `valid_set_name` and `Thinking` are already in mu-base (`panels/model_roles.rs:4-6`). `Overlay::Model`, `ModelRoles`, `ModelSet`, `ModelImport` (`widgets/overlay.rs:107-150`) → mu-front.

#### Thinking and permissions

- **Opens.** Shift+Tab cycles the thinking level (`chat/composer.rs:579-580`, `app/keys.rs:310`). `/thinking <level>` and `/permissions <mode>` take arguments only (`app/slash.rs:160-176`). There is no picker in the TUI; in the app, the thinking and mode chips open one (section 4). `/permissions` with no argument shows the current mode.
- **Steps.** Cycle, or set. A bad value prints the usage line.
- **Keys.** Shift+Tab, in the composer.
- **Runs.** Agent: `Command::CycleThinking`, `SetThinking`, `SetPermissionMode` (`app/keys.rs:310`, `app/slash.rs:160-176`). The status comes back in the agent's snapshot.
- **Moves.** `Thinking` and `PermissionMode` are already in mu-base (`app/slash.rs:11-12`). Nothing moves.

#### Theme

- **Opens.** `/theme` opens the picker, and `/theme <name>` applies one (`app/slash.rs:178-186`). It stays available during a turn (`app/commands.rs:177-178`). In the app, the Settings window's Appearance pane lists the same choice (7f).
- **Steps.** Each row shows its origin (bundled, `~/.mu/themes`, the terminal's colours, omarchy) and tone, with the current one marked (`panels/theme_picker.rs:23-66`). In the app the `terminal` and omarchy origins are not listed, and `/theme` does not take them. Moving the highlight previews the theme. Enter applies and saves it. Esc puts the old theme back (`panels/theme_picker.rs:68-103`). `/theme terminal` takes effect at the next start in the TUI (`app/slash.rs:188-204`).
- **Keys.** `select`. The picker's own hint is "↑↓ preview · Enter apply and save · Esc cancel" (`panels/theme_picker.rs:59`).
- **Secrets.** None.
- **Runs.** Client only. The palettes and `theme::switch` (`crates/mu-tui/src/theme.rs:449`) run in the client, and the choice is written to the client's `config.toml` by `save_theme_source` (`app/slash.rs:196`, `crates/mu-base/src/config/mod.rs:234`). The agent never sees it.
- **Moves.** `theme.rs` and `crates/mu-tui/src/palettes/` → mu-front, as the shared theme (gui.md, Theme). `ThemePicker` (`panels/theme_picker.rs`) → mu-front. `save_theme_source` is already in mu-base. The `terminal` and omarchy origins stay in mu-tui, since the app does not show them.

#### MCP servers

- **Opens.** `/mcp` lists the servers, then "+ Add a server…" and, when something is found, "↓ Import from other tools…" (`app/mcp.rs:15-40, 61-90`). `/mcp <subcommand>` runs one action directly. A server row opens its actions (`app/mcp.rs:92-121`).
- **Steps.**
  - Server actions: Enable, when the server is off. When it is on: Log in (OAuth, see MCP login, when it needs one), Test (reconnect and list tools), Reconnect, Disable. Remove… always, with a Remove or Keep confirmation (`app/mcp.rs:102-150`).
  - Add wizard (`mcp/mcp_wizard.rs:18-28, 106-166`): the source (discovered, a popular preset, a custom command, a custom url); a preset's parameters in order; for a command, its line and then `K=V` environment; for a url, the url and then headers as quoted words; save to the user or the project file; the name, defaulting from the preset or the host; then "Add and connect" or Cancel. Then `MCP_ADD` and `MCP_APPLY` (`app/mcp.rs:181-187, 212-223`).
  - Import: the same wizard, starting at the discovered servers. With none, it says so (`app/mcp.rs:274-282`).
  - Trust: `/mcp trust` trusts the project's current servers and `/mcp untrust` turns them off (`app/mcp.rs:235-249`). The startup offer is in its own section below.
- **Keys.** `select` for pickers. Text steps: Enter submits, and an empty Enter takes the default (`app/mcp.rs:341-345`); Esc cancels (`app/mcp.rs:336-339`).
- **Secrets.** Env, header and token answers go into a private composer, not a masked one (`app/mcp.rs:291`). The summary masks them (`mcp/mcp_wizard.rs:378-405`). A secret parameter warns that the token is written to the file as typed (`mcp/mcp_wizard.rs:293-298`).
- **Runs.** Client: the wizard's state and its text. Host: discovery (`discover::scan`, `host/mcp.rs:146-157`), environment presence (`MCP_ENV_SET`, `app/mcp.rs:283-284`), the config files (`MCP_ADD`, `MCP_REMOVE`, `MCP_SET_ENABLED`, `MCP_TRUST`) and reconnects (`MCP_RECONNECT`, `host/mcp.rs:19-39`). Found servers carry their literal values to the client (§7b).
- **Moves.** `Found` (`mu-tools` `mcp/discover.rs:19-31`), `Level` and `check_name` (`mu-tools` `mcp/store.rs:12, 27`) → mu-base, as plain data and validation. `Draft`, the parsers and entry builders in `mcp/mcp_cmd.rs` (`parse`, `parse_env`, `parse_header`, `split_words`, `check_url`, `stdio_entry`, `http_entry`), `mcp/mcp_presets.rs` and `mcp/mcp_wizard.rs` → mu-front. `mcp_cmd.rs:3` imports `Level` and `check_name` from `mu_tools`; those become the mu-base ones. `McpServers`, `ServerRow`, `Applied`, `Reconnected` (`host/mcp.rs:41-78`) → mu-base. `Overlay::Mcp`, `McpPick`, `McpRow`, `McpAction` (`widgets/overlay.rs:61-97, 130-133`) → mu-front. `config::Entry`, `Kind`, `discover::scan` and `trust` stay host.

#### MCP login (OAuth)

- **Opens.** `/mcp login <name>`, or the "Log in" action on a server row (`app/mcp.rs:111-112, 169`).
- **Steps.** The server must be loaded (`MCP_NAMES`, `app/mcp_login.rs:29-39`). The bridge starts and pushes the link; the client shows it with the paste fallback, and opens it when it is https (`app/mcp_login.rs:41-112`). Enter sends a pasted redirect URL; Esc cancels (`app/mcp_login.rs:114-151`). On success the server restarts on the new credential and lists its tools (`MCP_AFTER_LOGIN`, `app/mcp_login.rs:164-179`).
- **Keys.** As MCP servers.
- **Secrets.** Tokens stay on the host (`host/mcp_login.rs:1-2`). The redirect URL is shown as typed (§7b).
- **Runs.** Host: the `mu-mcp-http` bridge and its tokens (`host/mcp_login.rs:81-130`, `mu-tools` `plugin::McpLoginEvent`). Client: the browser and the composer.
- **Moves.** `Start`, `Flow`, `Url`, `Notice`, `Done`, `Paste` (`host/mcp_login.rs:26-60`) → mu-base. `McpLoginFlow` (`app/mcp_login.rs:11-15`) → mu-front. `openable` (`app/mcp_login.rs:19-21`) → mu-front, with its rule unchanged: MCP OAuth and ChatGPT keep their two link checks.

#### Memory

- **Opens.** `/memory` (`app/commands.rs:217`).
- **Steps.** A picker lists the entry files (user and this repository), the notes, and History, with the review state and queue count as context (`app/memory.rs:31-48, 131-152`). A file opens in `$VISUAL` or `$EDITOR` in the TUI. The app shows no terminal (the owner's decision): a file opens in an editor view in the app, and an action opens it in the OS default app or a GUI `$VISUAL` instead, then reads it back when the program exits. Without either, the TUI says the path (`app/memory.rs:73-79`). History lists the last 50 commits. Enter shows a commit's diff as a notice. `r` reverts it, and the list is read again (`app/memory.rs:17-18, 51-111`).
- **Keys.** `select`; the hints are in `app/memory.rs:17-18`.
- **Secrets.** None.
- **Runs.** Host: every request is a call to the `memory` plugin, and no other (`host/memory.rs:11-46`). File reads and writes go through `READ_FILE` and `WRITE_FILE` on the host (`app/child.rs:116-138, 140-167`). The editor runs in the client's terminal (`app/child.rs:170-176`); the app's editor view and the external editor run on the client and write back through `WRITE_FILE`.
- **Moves.** `MemoryPick` (`widgets/overlay.rs:99-105`), `memory_rows` and `memory_commits` (`app/memory.rs:133-172`) → mu-front. `PluginRequest`, `PLUGIN_REQUEST` (`host/memory.rs:11-22`) → mu-base. `edit_host_file` and `finish_host_edit` (`app/child.rs:116-167`) → mu-front; the editing step itself is each UI's (the TUI's terminal editor, the app's editor view or external editor).

#### State key: unlock and setup

- **Opens.** Before the UI, when the client attaches to an agent whose state is locked or has no key yet (`src/run/attach.rs:430-432`, `src/run/unlock.rs:47-68`). It is not a command and not in the composer. In the app it opens in a floating panel at attach (7a, 7d).
- **Steps.**
  - Locked with an SSH key from `--state-key`: read the key file, unwrap the data key locally, ask for the passphrase when the key is encrypted, three tries (`src/run/unlock.rs:70-148`, `TRIES` at 14-15), then send the data key (`STATE_UNLOCK`, 149-162).
  - Not yet set up: show the public key line and ask whether to encrypt the agent's credentials so only that key unlocks them (`src/run/unlock.rs:165-205`).
  - Locked by a key from the agent's own configuration: nothing can be done here (`src/run/unlock.rs:54-60`).
  - With the UI up, the TUI cannot ask: a notice says the state is locked (`src/run/attach.rs:369-388`). The app asks in its own dialog (gui.md, Several connections).
- **Keys.** The passphrase is typed without echo on the terminal (`src/run/attach.rs:392-426`). The app does the same: no echo, and no masked field, since only a pasted key is masked (7b); there is no bullet display either. Esc leaves the agent locked, as the TUI does when no passphrase is read (`src/run/unlock.rs:125-128`).
- **Secrets.** The passphrase and the key file never leave the client. The data key goes to the agent as base64 (`src/run/unlock.rs:99-162`, `host/state.rs:1-4`).
- **Runs.** Client: the key file, unwrapping (`mu_common::sealed`), the prompt. Host: `STATE_STATUS`, `STATE_WRAPPED` (only while locked with recipients), `STATE_UNLOCK`, `STATE_INIT` (`host/state.rs:113-181`). The host refuses after five wrong keys in a minute (`host/state.rs:28-30, 128-138`). The client stops after three passphrases (`src/run/unlock.rs:14-15`). `STATE_ADD_RECIPIENT` and `STATE_REMOVE_RECIPIENT` have no TUI flow (`host/state.rs:188-200`).
- **Moves.** `StateStatus`, `InitArgs`, `UnlockArgs`, `Recipient` and the `STATE_*` names (`host/state.rs:21-74`) → mu-base. `settle`, `unlock`, `init` and the `Calls` trait (`src/run/unlock.rs`) → mu-base, the unlock core; the root crate's import from `mu_tui::host::state` (`src/run/unlock.rs:9`) follows the move. The `Terminal` trait stays with each UI, since the TUI prompts on its terminal and the app in its panel. `mu_common::sealed` is used from mu-base.

#### Startup offers

- **Opens.** At start, when the host reports them (`host/startup.rs:73-115`). The TUI opens them as overlays (`app/mod.rs:465-480`), and if a session picker opens first, they become notices instead. The app shows each offer once per app start, for each host that reports it, in a floating panel (7a).
- **Steps.** Import: "Import from omp" and "Import from pi" copy the setup into `models.toml`, or "Not now" (asked again at the next start, `app/model_sets.rs:142-174`). Trust: "Trust" starts the project's MCP servers, and "Not now" leaves them off until `/mcp trust`. A changed file is asked again (`app/mcp.rs:125-141, 226-232`).
- **Keys.** `select`.
- **Secrets.** None typed.
- **Runs.** Host: reads omp's and pi's setup and the project's MCP file (`host/startup.rs:79-106`). Writes happen on request (`IMPORT_MODELS`, `MCP_TRUST`).
- **Moves.** `Startup`, `ImportOffer`, `UntrustedFile`, `UntrustedServer` (`host/startup.rs:25-54`) → mu-base. `ModelImport` and `McpTrust` → mu-front. `pi_import::resolve` stays host.

### 7d. Screens that are new to the app

The TUI draws these as overlays; the app draws them in floating panels (7a). The screens below show structure only.

The login picker, in the dock's place:

```
│┃━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━│
│┃  Log in                                                             │
│┃ ▸ Continue with ChatGPT          not signed in                      │
│┃   API key: Anthropic             key saved · chat                   │
│┃   API key: OpenAI                $OPENAI_API_KEY is set             │
│┃   API key: Exa (web search)      not set                            │
│┃   Edit custom endpoint: Lab      address, key, models, reasoning    │
│┃   + Add a custom endpoint…       guided: address, key, models       │
│┃  Enter choose · Esc cancel                                          │
│┃━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━│
```

A pasted key, masked. The notices are the TUI's; the field shows bullets only:

```
│┃  Anthropic API keys: create one at <key_url>                        │
│┃  paste the Anthropic key and press Enter (Esc cancels)              │
│┃  ••••••••••••••••••••••••••••••▌                                    │
```

The passphrase for a locked agent, in the dock's place. Nothing is echoed (7c, State key):

```
│┃  The agent's state is locked                                        │
│┃  passphrase for ~/.ssh/id_ed25519:                                  │
│┃  ▌                                                                  │
│┃  Enter unlock · Esc leaves it locked                                │
```

- **The custom endpoint's key step** is the panel's auth screen: a list of the ways the key is taken, with the note "Stored in <auth file> under this id, never in <providers file>" (`custom/panel.rs:889-898`). It has no screen of its own beyond that list.
- **The MCP add wizard** is a sequence of pickers and text lines, one step at a time, with the summary before the confirmation (`mcp/mcp_wizard.rs:359-385`). It needs no wireframe beyond the floating panel in 7a.

### 7e. Shared pieces the flows need

- **The composer's secret modes.** `masked`, `private` and `closed` (`chat/composer.rs:287-325`) decide what a typed value may do. They belong to the shared composer model, which gui.md lists only as submit, history, steer and completion.
- **Rows and pickers.** `Picker<T>` (`widgets/picker.rs`) and `Select` (`widgets/select/mod.rs`) take `crossterm::event::KeyEvent`, so their key handling moves to the neutral key type. Layout stays in the TUI (`widgets/select/layout.rs`, `preview.rs`).
- **Overlay data.** `widgets/overlay.rs` holds both the data of each dialog and its key handling and drawing. The data and key handling go to mu-front; drawing stays.
- **Host modules.** `mu agent` serves the `host/` modules of mu-tui (`src/run/serve.rs:22`, `src/run/mod.rs:488-491`), so the implementations stay where they are. Only their wire types move to mu-base; mu-front holds the client side and depends on mu-base alone.
- **Pure logic.** Provider and MCP parsing and validation move as pure functions. Anything that reads a file, a key store, a provider or a process stays a host call.

### 7f. Settings window

The HIG's settings window ([Settings, macOS](https://developer.apple.com/design/human-interface-guidelines/settings#macOS)), for settings that belong to no session (the owner's decision). It holds no flow of its own: every row opens a 7c flow, in a floating panel over the window (7a).

- **Opens** from the Settings item in the App menu, with Cmd+, (HIG: "Include a settings item in the App menu"), and from the palette. On Linux, with Ctrl+Shift+, (the owner's decision).
- **A host picker.** Each pane that stores its data on a host (Accounts, Models, Web search, MCP servers, Memory) shows which host it edits and lets you switch, starting on the local host (the owner's decision). The flows a row opens act on that host.
- **A noncustomizable toolbar of panes** that always shows the active one; the window's title is the pane's name; the window reopens on the last pane; minimize and maximize are dimmed (all HIG, Settings, macOS).
- **Panes:**

| Pane | Lists | A row opens |
|---|---|---|
| Accounts | ChatGPT, one row per API key and search service, custom endpoints, the gateway's sign-ins, "+ Add a custom endpoint…" (the `/login` rows) | Log in, ChatGPT sign-in, Custom endpoint panel, Gateway sign-in, Log out |
| Models | The active set's roles, the model sets, "Import from omp/pi" when offered | Roles editor, Model sets |
| Web search | The backend in use | Web search setup |
| MCP servers | The servers with their state, "+ Add a server…", "↓ Import from other tools…", the project's trust | MCP servers, MCP login, Trust |
| Memory | The entry files, the notes, History | Memory |
| Appearance | The themes (without the `terminal` and omarchy origins) | Theme |
| Transcript | The cut lengths, the fold default, the smooth reveal and the thinking default (owner: settings; keys in [gui-blocks.md](gui-blocks.md), section 6.3) | Edited in place |
| Notifications | The `[notify]` switches, one per event (gui.md, Notifications) | Edited in place |
| Keys | The actions per context with their bindings and the user's `[keys]` overrides (`docs/keys.md`) | A binding editor |
| Status levels | The `[status]` warn and error levels for the context share | Edited in place |

- **The session model, thinking and mode are not here.** They belong to a session, so they stay on the session bar's chips (section 4) and their commands (HIG: task-specific options stay "in the screens they affect").
- **The busy rule applies** as for the commands (7a): a flow that refuses during a turn refuses here too, for the turn of the host it acts on.

### Open in this section

Nothing is open.
