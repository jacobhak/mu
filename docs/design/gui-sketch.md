# Desktop app: sketch plan

Status: built (`sketch/gui/`), and its look is settled as it draws it at `b3da1ef` ([gui-decisions.md](gui-decisions.md)). It turns the wireframes ([gui-wireframes.md](gui-wireframes.md)) into a GPUI app with fake data, to settle what wireframes cannot: type, density, colour and theme roles, and how the keys feel. The UI that was not sketched then is now drawn in scenes that wait for the owner's review: see [Not sketched yet](#not-sketched-yet).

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
  - The app (not the sketch) uses gpui-component 0.11 on gpui-pre (Phase 2 spike); the sketch keeps its pins.
  - **Spike result so far** (`crates/mu-gui`: `gpui-pre =0.3.14`, `gpui-component =0.11.0`, `gpui-pre-platform =0.3.14`). The sketch's `theme.rs` is in `crates/mu-gui`, and with its `views/mod.rs` helpers and fake `data.rs` it compiled unchanged against `gpui-pre`, since the package is renamed to `gpui` (the latter two were dropped again: Phase 3 ports the views onto mu-front's state, not onto fake data). `cargo deny` passes over the whole tree. A window with a `gpui_component` `Textarea` builds and opens, with only the Command Line Tools on macOS: `gpui-pre-platform` has the same `runtime_shaders` and `font-kit` features, and the app needs both. gpui-pre has no platform of its own: `gpui_platform::application()` supplies it. **Not yet checked, and the owner's to check on the Mac** (`cargo run -p mu-gui`): Japanese IME composition in the Textarea, an Emacs key bound through an action (`ctrl-a`), and Shift+Enter inserting a newline. If one fails, the plan's fallback is `gpui-unofficial =1.30.2` with our own input field.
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
| `views/palette.rs` | The agent palette, the full palette, and the palette narrowed to one list (`picker`) |
| `views/…` | Later views: plan, files, document, pty, reply (the transcript cursor), notify (mock banners), setup and settings |
| `menus.rs` | The menu bar's contents: the macOS menus and the Linux menu button |
| `scenes/` | The scenes past the core tabs, one module per area |
| `assets/` | Four of mu's palettes, the Lucide icons, sample pictures |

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

The owner's rule: every piece of UI is sketched before implementation starts. Everything this section listed at `061b535` is now drawn in a scene (below). Its look is not settled: the owner reviews it, and only what the owner says goes into [gui-decisions.md](gui-decisions.md), which wins over every other doc.

**How to work on it.**
- The owner decides every visual question; Apple's HIG is the reference; the TUI is the reference for behaviour only. Ask with options, never with lists of numbers.
- Reuse what the sketch already has (the dock, the floating panel, cards, rows, buttons, the controls in `views/mod.rs`, the palette's `picker`, `theme::ty` and `theme::metrics`) before adding anything; a new size or colour is the owner's call.
- A new scenario is a tab of a `Scene` in a module under `sketch/gui/src/scenes/` (one per area, each with its own range of session ids): tiles of views, `View::custom` for anything new, and an optional overlay per tab. A scene groups the states of one thing (a flow's steps, a view's modes); add a state as a tab of its scene rather than a new scene. `C-x .` and `C-x ,` step through the scenes, Cmd+Shift+] and [ through a scene's tabs; `MU_SKETCH_SCENE` (a name or an index), `MU_SKETCH_TAB` and `MU_SKETCH_PALETTE` pick what it opens on; `MU_SKETCH_LIST=1` prints every scene and tab; `MU_SKETCH_SETTINGS=<pane>` opens the Settings window alone (with `MU_SKETCH_SETTINGS_FLOW=<step>` for a setup step over it, by its tab title).
- Screenshots: `cargo build --release --features shots` in `sketch/gui`, then `target/release/mu-gui-sketch --shots <dir>` (a build without the feature refuses `--shots` rather than opening a window). It renders every tab headless (GPUI's offscreen renderer: no window opens, nothing takes focus) in about ten seconds, into one set of sheets per area. Each tab is cropped to what it is about: a floating panel or palette to the panel, a tab of one tile to the tile, anything else is the window. Each item is captioned with its scene and tab and drawn in the dark palette, with the empty top of a transcript cut short; each area adds a `-light` sheet of its scenes' first tabs to check contrast. About 20 sheets in all.

### Scenes

| Area | Scenes |
|---|---|
| Transcript | `Transcript: folding` (folded, expanded; the leading chevron on the hovered row), `turn states` (streaming arguments of each tool kind, background job start and result, parked plan, aborted turn, compacting), `cursor` (a sentence, a selection, marks, a quote, a copy), `block beside the session` (a subagent's transcript, a tool's full output in a tile), `images` (thumbnails, the open picture), `terminal` (running, taking keys, finished) |
| Requests | `Requests: approval` (typed pattern, note, model choices, forwarded from a subagent, a queue of three), `questions` (several answers, yes/no, skip, typed answer, note), `document review` (document in a tile, a `/review` report), `connection` (attaching, reconnecting, exited, detached, `Busy`, locked, take control) |
| Shell, views, composer | `Plan and files`, `Bars and tabs` (stacked, tabbed, tab rename), `Layout pickers` (view, save, switch), `Agent list and jobs actions` (`n` field, `/` find, a result's diff, ports), `Composer` (grown, editing in an external editor, masked, a quote, a dropped file, the model, thinking and mode pickers), `Menu` (the Linux menu button) |
| Setup | `Setup: log in` (the API key flow, log out), `sign-in` (its states, the ChatGPT account menu, another provider), `custom endpoint`, `web search` (both doors), `models and theme`, `MCP servers` (actions and the add wizard), `memory` (picker, history, diff, editor tile, external editor), `state key and offers`; and the Settings window's ten panes |
| App and sessions | `App: first window` (with the empty agent list), `sessions` (observer mark, tile menu, mock OS notification banners, quit while busy), `pickers` (resume, plans, rewind, copy, open), `commands` (`/agents`, `/fork`, `/upload`, notices) |
| Remediation (Phase S of [gui-remediation-plan.md](gui-remediation-plan.md)) | `Remediation: draft A` and `draft B` (a tile with no session yet, its directory and host in the session bar or in the header: new tile, directory picker, host picker, starting after Send, did not start, host unreachable), `pointer selection` (selected text, A: context menu, B: copy button on hover, B: copied), `split divider` (at rest, A: pointer only, B: highlighted) |

Native pieces are bound to keys rather than drawn: the macOS menu bar (always on), the quit alert (Cmd+Q in `App: sessions`, Quit while busy), the terminate and cancel-all alerts (`S`, `X`), the MCP remove alert (`C-x m` in its step), the upload file chooser (`C-x u`), and Settings (Cmd+, or Ctrl+Shift+,).

### Not verified yet

- **The native alerts, the menu bar and the file chooser** are not in the sheets (they are the OS's) and were not pressed, and the Settings window does not follow `C-x c`.
- **Linux:** not compiled (`offload` is not installed on the Mac this was built on).

### Open visual questions (for the owner)

What the sketch draws past `b3da1ef` where no decision or accepted default fixed the look:

- **The session bar's model, thinking and mode segments** are now drawn as pop-up buttons (a `fill` box and a chevron), which changes the settled session bar.
- **The Settings window's size** reuses the jump panel's (820 × 620), with its panes in a palette-wide column; the selected toolbar pane sits on `fill` with an accent icon.
- **The setup panel's header:** the flow's title in Headline, the host trailing with a server icon.
- **Field labels** in small type above each text field in setup flows.
- **Primary button labels** of the setup dialogs (Continue, Next, Save, Done, Unlock, Encrypt, Add and Connect, Try Again, Revert, Leave Locked, Leave Unencrypted).
- **The Keys pane's column widths.**
- **Key hints at the top of the transcript** while its cursor is active.
- **Links in setup flows** in the accent colour.
- **The mock notification banners' look** (they stand in for the OS's).
- **The passphrase field:** wireframes 7c says no echo, 7d draws bullets; the sketch follows 7c.
- **The passphrase lockout** ("too many wrong keys"): the field empties and loses focus, but Unlock stays primary; the sketch has no disabled button style.
- **The composer while the terminal takes the keys** stays at full strength; the decision recedes it only for a waiting request.
- **Tab flags for connection states:** only Busy and Locked count as needing you; reconnecting, exited, detached and take control show no flag.
- **The observer mark's place** in the header, between the title and the host.
- **A retried turn's error** ("provider: 529") shows in the transcript while the retry runs; the decision keeps a failed turn out of it.
- **Saving a layout under an existing name:** the picker filters by the typed name; what Enter does on a match is not decided.
- **Tool facts in the transcript** ("3 matches", "Thought for 14s", subagent counts) stay in tertiary; the owner's decision moved key hints and ages to secondary.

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
- **The look of the scenes in [Not sketched yet](#not-sketched-yet),** and its open visual questions. What `b3da1ef` draws is settled; the rest is decided by the owner on review; see [gui-decisions.md](gui-decisions.md).
