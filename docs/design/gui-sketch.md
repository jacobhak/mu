# Desktop app: sketch plan

Status: built (`sketch/gui/`), and its look is settled as it draws it at `b3da1ef` ([gui-decisions.md](gui-decisions.md)). It turns the wireframes ([gui-wireframes.md](gui-wireframes.md)) into a GPUI app with fake data, to settle what wireframes cannot: type, density, colour and theme roles, and how the keys feel. Much of the UI is not sketched yet, and all of it is sketched before implementation starts: see [Not sketched yet](#not-sketched-yet).

## Goals and non-goals

- **Goals:**
  - every agreed screen in real type and colour, on Linux and macOS;
  - the window keys from section 6 working, so the tiling and the leader key can be tried;
  - a list of theme roles and sizes for the real app.
- **Non-goals:**
  - no wire, no agent, no shared crate, no persistence;
  - no real text input: the composer shows fixed states;
  - no code reused as is. The sketch stays as a reference for the implementation (the owner's decision).

## Decided

- **GPUI from `gpui-unofficial`,** pinned exactly (`=1.30.2`, Zed's release of 2026-11-25), together with `gpui-platform-gpui-unofficial` at the same version.
  - No `gpui-component`: it tracks Zed's git GPUI, not this republish, and the sketch needs no real input.
- **It lives in `sketch/gui/` in this branch, with its own Cargo workspace and lockfile.** mu's `Cargo.lock`, `deny.toml` and `scripts/ci-checks.sh` are untouched, and the root `Cargo.toml` lists `sketch/gui` under `exclude`.
- **It runs on both platforms:** Linux first, then the Mac.

## Layout of the crate

| File | Holds |
|---|---|
| `main.rs` | App start, key bindings, window |
| `theme.rs` | A mu palette resolved to the TUI's roles, plus the GUI-only roles and type sizes |
| `data.rs` | Fake sessions, agents, jobs and requests, built from the screens list below |
| `shell.rs` | Tabs, tile tree, bars, status bar, focus, zoom, the overlays (palette, floating panel) |
| `views/transcript.rs` | Every block type, at rest and streaming |
| `views/request.rs` | The dock: approval (both steps), questions with a preview, document review |
| `views/composer.rs` | Queue rows, the composer's states, the `/` menu, the session bar |
| `views/agents.rs` | The agent list, narrow (bar) and wide (tile) |
| `views/jobs.rs` | The jobs view |
| `views/palette.rs` | The agent palette and the full palette |
| `assets/` | Four of mu's palettes |

- **Views get their data passed in.** Each view is a function from the theme, the data, its session and whether it has focus to an element, so the views can be written independently of the shell and of each other.

## Theme

- **The palette gives the hues and backgrounds; Apple's HIG gives the rest.** Text levels, fills, selection, sizes, spacing and radii follow the HIG and AppKit's defaults, as listed in [gui-sketch-audit.md](gui-sketch-audit.md#derived-from-apple). None of it is the owner's decision until [gui-decisions.md](gui-decisions.md) says so.
- **Fonts:** the system UI font and a system monospace, nothing bundled.
- **Four palettes,** two dark and two light (catppuccin, tokyo-night, catppuccin-latte, flexoki-light). A key cycles them, to check that every role holds up in each.
- **Sizes are constants in one place,** so a review can adjust them in a single edit.

## Screens and states

Each wireframe section becomes states the fake data puts on screen. A tab per scenario makes them reachable by key.

| Tab | Shows | Wireframe |
|---|---|---|
| Cockpit | Agent list in the left bar; two sessions split; a review tile pinned to one; the status bar | 1a, 5a |
| Tiles only | No bars, two sessions | 1b |
| Turn at rest | Prompt with an image, a folded thinking line, read/grep rows, prose with headings, lists and inline code, a diff in full, a passing and a failing bash, a subagent group | 2a |
| Turn streaming | Thinking streaming, a call with arguments streaming, a running bash with its tail and timer, a retry row, an error row, "↓ new output" | 2b |
| Approval | The dock at step 1 (widths and model choices) and at step 2 (scope), with an answered one-liner above | 3a |
| Questions | A batch of three, with a preview beside the highlighted option, and the final review step | 3b |
| Plan review | The dock grown to hold a markdown document, with the actions and the model slider | 3c |
| Composer | Queue rows, ghost text, an image chip, the `/` menu open, the session bar while running | 4 |
| Agents wide | The agent list as a table: groups, needs-you, subagents, recent | 5a |
| Jobs | The jobs view with running and finished jobs and the details of one | 5b |

These overlays open on top of any tab:

- the agent palette;
- the full palette, with key hints;
- the floating panel for the next request (3d).

## Keys in the sketch

- **What works,** with the section 6 defaults on both platforms:
  - focus by direction;
  - split (spiral, right, down), close, zoom, swap, resize;
  - bars and tabs;
  - both palettes;
  - the jump to the next request, and Esc to close overlays.
  - Leader sequences use GPUI's multi-keystroke bindings (`ctrl-x h`).
- **Also bound:** cycling the palette (`C-x c`).
- **Not wired up:** the TUI's own contexts (composer, reply picker, dialogs). Their keys appear only as hints in the screens.

## Building and running

- **Linux:** `offload run --arch amd64 --fetch sketch/gui/target/release/mu-gui-sketch -- cargo build --release --manifest-path sketch/gui/Cargo.toml`, then run the fetched binary here. The offload image must have the GPUI Linux libraries (wayland, xkbcommon, vulkan and fontconfig headers); if it lacks them, that is the first finding, and adding them is a change to the image.
- **macOS:** build on the self-hosted Mac with plain `cargo build`, since offload runs no macOS nodes, and run it there.

## Reviewing it

1. **Screenshots:** one per tab per palette, on each platform. You take them, or the sketch saves them if GPUI's screen capture proves easy. The first review from them is [gui-sketch-audit.md](gui-sketch-audit.md).
2. **For each tab, look at:**
   - readability of prose next to monospace;
   - density (lines per screen against the TUI);
   - whether each role is distinct in every palette (added/removed, muted/faint, accent/focus);
   - whether the focused tile is obvious;
   - whether the dock crowds the transcript.
3. **Try the keys** for a while: are the leader and the platform tier right, and what collides with the window manager or the OS.
4. **Write the findings into the design docs:**
   - the final role list and type scale, in `gui.md`;
   - key changes, in the wireframes, section 6;
   - anything that changes a wireframe.

   `sketch/` stays as a reference for the implementation (the owner's decision).

## How the work splits

1. **First, one person:** the crate skeleton, `theme.rs`, `data.rs` (types and fake content) and `shell.rs`, with views as placeholders. Done once it builds on offload and the tiling keys work.
2. **Then four slices in parallel,** each in its own files against the data types from step 1. They write without building, and one integration build fixes them up:
   - transcript;
   - request dock and composer;
   - agent list and jobs;
   - palettes and the floating panel.
3. **Last:** run it on Linux, then the Mac, and review it with you.

## Not sketched yet

The owner's rule: every piece of UI is sketched before implementation starts. This list is what the sketch does not show yet, as of `061b535`. A later session picks items from it, sketches them and strikes them here.

**How to work on it.**
- The owner decides every visual question; Apple's HIG is the reference; the TUI is the reference for behaviour only. Ask with options, never with lists of numbers. Record only what the owner said or chose in [gui-decisions.md](gui-decisions.md), which wins over every other doc.
- Reuse what the sketch already has (the dock, the floating panel, cards, rows, buttons, chips, the palette, `theme::ty` and `theme::metrics`) before adding anything; a new size or colour is the owner's call.
- A new screen is a new tab in `build_tabs` (`sketch/gui/src/shell.rs`) with fake data in `data.rs`. `MU_SKETCH_TAB` and `MU_SKETCH_PALETTE` pick the tab and palette at start. On macOS, `cargo build --release` in `sketch/gui`, run `target/release/mu-gui-sketch`, and capture with `screencapture -x`; switch tabs with Cmd+1…9 sent through `osascript` (System Events `keystroke … using command down`).
- "Designed" below means the behaviour is written down; "not designed" means it needs design with the owner before it can be sketched.

### Setup and settings (designed: [wireframes, section 7](gui-wireframes.md#7-configuration-and-setup-draft))

- **The floating setup panel** (7a), with its header naming the host, as the frame for every flow below.
- **Log in:** the login picker; the API key flow (where to get a key, paste masked, `$VAR`, command; checking; rejected, no answer with "Save anyway"; "Use this key for chat models?"; replace); log out.
- **The sign-in screen** shared by ChatGPT, MCP OAuth and gateway sign-in: the link and instructions, waiting with a status line, the paste fallback, the risk warning, done, nothing stored, error; the ChatGPT account menu; the "Another provider" picker.
- **The custom endpoint panel:** the form, the auth choice, models (listing or typed), limits, reasoning, costs, a field's text, save.
- **Web search setup,** from `/web` and as the agent's request.
- **Models:** the roles editor (model, thinking, fallbacks, description, custom roles), model sets, the omp/pi import offer.
- **Theme** picker with live preview.
- **MCP:** the server list and a server's actions with the remove confirmation; the add wizard (source, presets, parameters, env, headers, user or project file, name, summary, confirm); import; project trust.
- **Memory:** the picker, history with a commit's diff and revert, the in-app editor view (in a tile), and "open in external editor" with its waiting state.
- **State key:** the passphrase panel at attach (tries left, the host's refusal, Esc leaves it locked) and the set-up offer.
- **Startup offers:** import and trust, once per app start per host.
- **The Settings window** (7f): the toolbar of panes, the host picker, and each pane: Accounts, Models, Web search, MCP servers, Memory, Appearance, Transcript (cut lengths, fold default, smooth reveal, thinking default), Notifications, Keys (a binding editor, the largest new screen), Status levels.
- **The session bar's chip pickers** for model, thinking and mode, anchored to the chip.

### Transcript (designed: [gui-blocks.md](gui-blocks.md), wireframes 2)

- **Per-block folding:** what a folded and an unfolded block of each kind looks like, the fold control, and Ctrl+O and Ctrl+T refolding every block.
- **The transcript cursor** (2c): the cursor, selections, marks, quoting into the composer, copy, and opening the block under the cursor in a tile.
- **The embedded terminal** as a `Pty` block: running, focused and taking keys, unfocused, finished.
- **Images:** an image a tool read, after the call's result. Prompt images are sketched as chips. gui-blocks.md 1.4 draws every image as a chip; whether the app shows the picture itself is not decided.
- **States not in the fake data:** a call's arguments streaming for each typed tool kind (3.1), compaction running, a subagent row waiting for its cost, a background bash job's start and its result, a parked plan, and an aborted turn.
- **Subagent rows grouped under their parent call** (1.3), with the first line of each result.

### Requests (designed: wireframes 3)

- **Approval:** typing a pattern (`e`), a note (Tab), the model choices, and an approval forwarded from a subagent.
- **Questions:** several answers, yes/no, skip, a typed free answer, and a note on an answer.
- **Document review:** "Open in Tile" with the document in a tile, and a `/review` report as the document.
- **Several queued requests** in one session.

### Shell, views and composer (designed: wireframes 1, 4, 5, 6)

- **The plan and files views** (only session, agent list, jobs and review exist): the plan view shows the current plan document; the files view, the touched and mentioned files over an outline of the working directory.
- **A bar holding several views,** stacked or tabbed, set per bar.
- **Tab rename, saving a layout and switching layouts,** and the "open a view" picker (`C-x v`).
- **The agent list's actions:** sending a message (`n`), terminate with its confirmation (`S`), take (`t`), and search (`/`).
- **The jobs view's actions:** cancel and cancel all with confirmation, showing and applying a result, forwarding ports.
- **The composer:** grown to fill its tile (Ctrl+G), "editing in …" while an external editor has the prompt, a masked field, the reply picker's quote arriving, and a dropped file's path.

### App and sessions (designed: [gui-decisions.md](gui-decisions.md), "App, windows and quitting" and "Sessions")

- **The macOS menu bar:** App, File, Edit, View, Session, Window, Help, every action in a menu; on Linux, a menu button in the tab bar with the same menus.
- **No tray.** Quit (Cmd+Q) ends the app; the quit alert (Cancel, Leave Running, Stop Agents and Quit) when an agent to be stopped is busy; closing the last window keeps the app on macOS and quits on Linux.
- **OS notifications,** session first: title the session, subtitle the host, body the event.
- **Taking control,** asked in the dock; the observer mark in the tile header and the composer's placeholder.
- **The session tile's `⋯` menu:** Rename…, Fork, Detach and Close Tile, Stop Agent….
- **The first window:** the agent list in the left bar and one new session tile.
- **Empty states** show nothing; **waiting and failure states** (attaching and catching up, disconnected or reconnecting, exited, detached, `Busy`, locked) sit in the dock's place.
- **Pickers and outputs:** `/resume`, `/plans`, `/rewind`, `/copy` and `/open` in the palette; `/hotkeys` opens Settings → Keys; bare `/agents` and `/remote` focus the agent list; `/fork` switches the tile to the copy; bare `/upload` opens the file chooser. `/session`, `/skills`, `/plugins`, `/schedule` and `/cd` print notices, as in the TUI.

### Engineering defaults for the rest (accepted by the owner)

1. Text fields are the HIG rounded field: `fill`, control height and radius, the focus ring while typing; a masked one shows bullets.
2. Multi-answer options get checkboxes, and Settings toggles are switches, both at AppKit's regular size read on the Mac (checkbox 16, `NSSwitch` 54 × 24).
3. The `⋯` menu, the chip pickers and the Linux menu button use the `/` menu's popover, with a checkmark on the current item and shortcuts trailing.
4. Alerts are GPUI's native prompt (an `NSAlert` on macOS).
5. The macOS menu bar is real (GPUI's `set_menus`).
6. Notifications are drawn as mock banners in the sketch, worded "Approve <tool>: <summary>", "Question: …", "Plan ready for review", "Finished in 4m 12s · $0.41", "Failed: <first error line>", "Job <name> finished", "State locked: unlock to continue".
7. The cursor's tint is AppKit's `selectedTextBackgroundColor` (the accent's hue at AppKit's saturation and lightness: 100 % / 85 % light, 38 % / 40 % dark, read on the Mac), and marks use its unemphasized form (the existing `selection_unfocused` step); the mark bar is the accent at the focus ring's width.
8. Thumbnails fit a 64-pt box.
9. Dock-place states and taking control use the dock card: icon, one line, buttons.
10. A request queue shows "1 of 3" trailing in the dock's top line.
11. The approval's pattern (`e`), notes (Tab) and free answers are text fields in the dock, in place of or under the rows.
12. Settings is a real second window (Cmd+,): a HIG toolbar of icon and label panes (Lucide `user-round`, `cpu`, `globe`, `plug`, `notebook-pen`, `palette`, `scroll-text`, `bell`, `keyboard`, `gauge`), and the host picker a pop-up button at the top of the panes that store data on a host.
13. The Keys pane is a searchable table (Action, Context, Binding); editing a binding records keys, with Reset to Default.
14. The `Pty` block is the bash card with the terminal's screen as its body, the ring on the card while it has the keys.
15. The plan view and the memory editor have a header like the review view's; the files view is the recent list (read, edited, mentioned icons) over an outline of the working directory.
16. Tab rename edits the tab in place; saving a layout, switching layouts and opening a view use the palette.
17. The grown composer fills its tile; "Editing in TextEdit…" shows with a spinner and Cancel.

## Open

- **Whether the offload image already carries GPUI's Linux build dependencies.** This is unknown until the first build.
- **The look of everything in [Not sketched yet](#not-sketched-yet).** What is sketched is settled; anything new is decided by the owner as it is sketched; see [gui-decisions.md](gui-decisions.md).
