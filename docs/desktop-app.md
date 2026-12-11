# Desktop app

`mu-gui` is mu's desktop app: tabs of tiles, each tile a session with the transcript and composer, drawn natively. It is a separate program from `mu` and uses the same agents, config and profile home. It does not run a model itself: every session is a [`mu agent`](remote.md) the app starts or attaches to. The app is checked by logic tests, scene renders and end-to-end tests that drive the real `mu` behind a headless window (`scripts/gui-checks.sh`). Those tests do not see pixels: how the app looks and feels on a screen is checked by hand, and the end of this page lists what is not built.

## Install

Releases carry the app (`mu-gui-<platform>.tar.gz`, checked against `SHA256SUMS` like `mu`'s).

```sh
scripts/install.sh --gui
```

installs `mu` as usual from the latest release, then the app; `--from-source <dir> --gui` builds both from a checkout instead. Once the app is installed, every later run of `install.sh` (so `mu update`) keeps it current. The app goes to:

- **macOS:** `/Applications/mu.app`. The bundle holds `mu-gui`, `mu`, and all first-party plugin binaries (`mu-gateway`, `mu-web`, `mu-mcp-http`, `mu-predict`, `mu-memory`, `mu-remote`) in `Contents/MacOS/`, bundle id `dev.mu.app`.
- **Linux (x86_64):** `$MU_HOME/bin/mu-gui` (beside the installed `mu` and plugin binaries) and `~/.local/share/applications/mu-gui.desktop`.

`scripts/package-gui.sh` alone packages an existing `target/release` build (`cargo build --release --workspace --locked && scripts/build-mcp-http.sh build` first): `dist/mu.app` and `dist/mu-gui-darwin-arm64.tar.gz` on macOS, `dist/mu-gui-linux-x64.tar.gz` on Linux. An icon is used when `assets/mu.icns` (macOS) or `assets/mu.png` (Linux) exists; the repository has none yet.

The bundle is signed ad hoc (`codesign -s -`): it carries no Developer ID and is not notarised. Gatekeeper may ask you to approve it on first launch. Building on Linux needs the system libraries GPUI links against (see `.github/runner/Dockerfile`). Running the app on Linux needs `libxkbcommon-x11-0 libvulkan1 mesa-vulkan-drivers libwayland-client0 libfontconfig1 libxcb1`.

The app starts agents with the `mu` next to `mu-gui`, and with `mu` on `PATH` when there is none.

Started with no terminal (the Dock, a launcher), the app first runs `$SHELL -l -i -c` once, for at most 5 seconds, and takes from it what a launcher does not give: `PATH` is replaced by the shell's, and any other variable (`MU_PROFILE`, `MU_HOME`, API keys) is set when the app does not have it. The agents it starts inherit these, so `mu-gateway`, `mu-remote`, `agy` and `git` are found where a terminal finds them, and the shell's profile and config apply. If the shell fails or is slow, the app keeps the launcher's environment. Started from a terminal, the app uses that terminal's environment as it is.

## How it starts, attaches and quits agents

On launch the app opens one window with one tab: the agent list in the left sidebar and one **draft** tile. A new tab, a split and `new_tab` make drafts too. A draft has **no agent and no connection**: its composer and its chips (model, thinking, permission mode) show what an agent would start with, from the config's `default` model role and permission mode, and the chips change those for the draft. The agent starts with the first message: the app runs `mu agent --detach` in the app's working directory (`$HOME` when launched from the Dock or a launcher, which start in `/`) with the draft's settings, records the id in `<profile home>/gui/started.json` (`~/.mu/gui/started.json` for the default profile), attaches the tile to it, and shows the message at once. If the start fails the tile says why and offers to try again; while it starts, the dock has a Cancel (Esc): the message goes back to the composer, the tile is a draft again and the agent the start makes is stopped. While a tile attaches, its composer says "attaching to <host>…" and stays usable, and the transcript appears once the history is read; Esc gives up (the agent keeps running) and the tile shows "Detached" with Attach and Close Tile. Attaching to an agent on another machine also shows a box in the tile ("Attaching to dev-vm" with Cancel), since it can take a while; attaching here shows none. A message that cannot be sent (the connection ended) goes back to the composer with a notice, and no turn is shown as running.

**Where a draft starts its agent.** A draft's header has two pop-up buttons: the folder on the left (where the title sits once it has a session; also `Cmd+O` / `Ctrl+Shift+O`, with Up/Down/Enter/Esc) and the host on the right (also `Cmd+Shift+O` / `Ctrl+Alt+O`, with the same keys). The host pop-up lists this machine and the remotes that can start agents (`[sessions] sources` entries with a `new` command, as the last poll found them), with a check on the current one. Choosing a remote moves the draft to the folder an agent last ran in there (else the remote's home); choosing this machine again brings back the folder it had. The folder pop-up lists the folders agents lately ran in on that host (up to eight, newest first) and a last row: "Choose Folder…" on this machine (the system's folder chooser) or "Other Folder…" on a remote, which opens a one-line field under the button (type or paste a path, Return takes it, Esc drops it). Esc or a click outside closes a pop-up. The first message starts the agent on that host, in that folder; the draft's thinking and permission mode reach a remote agent as commands sent before the message. Problems found in the config (key clashes, bad values) show as one alert at start.

**The host.** Setting up providers, reading Settings, the start-up offers and the review and files views need the agent's host, not an agent. For this machine the app starts `mu host --stdio` with the first tile and answers those calls from it, so they work in a draft, with no agent, and while a turn runs. For an agent on another machine they go through that agent's own connection, and a running turn on it keeps them busy ("busy — Esc to abort first"). The host holds no session and exits with the app.

**One I/O thread.** Every connection the app makes (a session, an observer, the host) is a task on one I/O thread, so the thread count does not grow with the number of agents listed.

**Memory.** A tile never holds a whole conversation. The limits are fixed (they are not settings, so they cannot be loosened by accident) and live in `crates/mu-front/src/limits.rs`:

| Limit | Value | Meaning |
|---|---|---|
| `CATCHUP_BYTES` | 256 KB | what an attach is sent beyond the turn in progress and the previous turn; the rest is read from disk as the reader scrolls back |
| `PAGE_BYTES` | 128 KB | one page of stored history read from the host (`history_page`), read from the session file by an index of its entries: a page costs the page, not the file |
| `WINDOW_CAP_BYTES` | 1 MB | the most raw block text a tile keeps as closed blocks; the oldest whole turns go first |
| `BROWSING_FACTOR` | 4 | while the reader is back in history the window may hold this many times the cap, and returns to the cap at the end |
| `OBSERVER_LINGER` | 60 s | how long an observer stays after its agent shows neither a running turn nor a waiting request |
| `LIST_POLL` | 2 s | how often `mu agent list` is read |

Observers are slim: they ask for no history and keep only the agent's state, never prose or tool output. The prompt history (`history.jsonl`) is read once for the whole app, off the UI thread, and every composer shares it. The frame loop runs only while text is being revealed (30 Hz) or a clock moves (1 Hz); a tile that is not on screen runs no timer.

Agents are ordinary `mu agent` processes. They keep running when the app lets go of them, and any `mu --attach` can join them (see [Remote use](remote.md)). Closing a tile detaches the app from its agent; it does not stop it.

**Quit** is Cmd+Q, the menu's Quit or `ctrl+x ctrl+c`. On Linux, closing the last window quits the same way. On macOS, closing the last window does not quit: the app stays in the Dock with its agents running, and notifications still arrive. Quit reads `mu agent list`, and:

- stops the agents listed in `started.json`, and no other: agents you started in a shell or that another app started are left running;
- asks first when one of those is busy (a turn running or a request waiting): **Stop Agents and Quit**, **Leave Running** (quits, keeps them going) or **Cancel**;
- waits up to 2 s, off the UI thread, for the stops to finish. An id leaves `started.json` only once its agent is gone (its `mu agent stop` exited 0), so an agent that ignores the stop stays listed and the next start stops it. `started.json` is written under `started.json.lock` and is never overwritten when it does not parse: the file is copied to `started.json.corrupt` and the ids that could be read are kept;
- forgets ids in `started.json` whose agent has already exited;
- stops and forgets nothing when the listing fails: an alert says so (**Quit Anyway** or **Cancel**).

An agent the app started carries `--owner gui:<pid>` in its owner record. If the app dies between starting an agent and recording it, the next start adopts every agent whose owner pid is gone, so quitting stops it. An agent whose tile cannot attach is stopped at once rather than left running.

An agent that has [`[agent] idle_stop`](config.md) set ends itself after that long with no turn, no waiting request and no connection. While the app watches an agent (see below) that agent has a connection, so it does not idle-stop.

## Windows, tiles, layouts and the palette

A window holds tabs; a tab holds a tree of tiles. Split, close, move focus, swap, resize and zoom tiles, switch tabs, and toggle the left and right sidebars from the keyboard or the menus. Every key is in [keys.md](keys.md#window-the-desktop-apps-tabs-tiles-bars-and-palettes), under `window`, `palette` and the others the app reads; rebind them in `[keys.window]`. Defaults use `cmd` on macOS and `ctrl+shift` on Linux, plus a `ctrl+x` leader as in Emacs. `ctrl+x o` and `ctrl+x O` cycle through the tiles only, never the sidebars; a sidebar takes the focus from Focus Left Sidebar, a click, or a directional move off the edge of the tiles.

- **Tiles** show a session or a view: the agent list, review (the changed files since the branch's base, each foldable to its diff), jobs, plan (the plan under review, else the last parked one), files (recent files and an outline of the directory), a subagent's transcript, a tool's full output, a memory file (reloaded when it changes on disk), or an `$EDITOR` terminal. `open_view` picks a view for the focused tile; `pin_view` ties it to its session. Dividers between tiles are dragged with the pointer.
- **A session has one name everywhere** (tab, header, agent list, palette, notifications): its title, else the name of its working directory; a draft is "New session".
- **Layouts**: `save_layout` and `switch_layout` store a tab's tiles by name in `<profile home>/gui/layouts.toml`.
- **The window is restored at launch** from `<profile home>/gui/workspace.json`, which the app writes as the window changes: the tabs (names, the active one), each tab's tiles and splits, the sidebars, the focus and zoom, the sessions in them, and the window's place and size (a window that no display shows enough of opens centered). A session whose agent still runs is attached; one whose agent has gone (quitting stops the agents the app started) gets a new agent resumed on its session file, so the tile shows its conversation again. A tile on an agent of a [`[sessions] sources`](config.md) program is saved with the attach command, the helper and the host, and attached again as an observer at launch; an agent that is gone shows the attach's failure in the tile and offers **Restart** when the remote supports `new --resume`. A tile with no agent (a draft) is not saved: a tab of drafts alone comes back as one. The file is not written once a quit has begun, so stopping the agents does not empty it.
- **The agent's todo list** is drawn over the top right of its tile, not in the transcript: its header (`Todo 5/6`) folds the checklist. The list is the agent's current one; the tool call's own result still shows in the transcript.
- **The palette**: the Agent Palette (`agent_palette`) lists agents and sessions to attach to in the focused tile; the Command Palette (`full_palette`) adds actions, slash commands, layouts and views. Rows are chosen with the keyboard or by clicking a row. `/open` lists the files the agent touched or mentioned; a file opens in `$EDITOR` (as a private copy, so the original is not touched) or, if it is not text, in the system's app. The narrowed lists `/resume`, `/plans`, `/deliver` (bare), `/rewind`, `/copy` and `/open` run there.
- **A request on an agent you are not looking at** shows `⚑` on its tab. `next_request` jumps to the oldest waiting one; one with no tile opens in a floating panel.
- **Menus**: every item does something; an item that has a key shows it. An action nothing handles is not in a menu, the palette or the `/` menu (a test holds each to a handler). Sidebar, Show Thinking and Expand Tool Output items show a check mark while on. Every `window` and `chat` key is in a menu, in the palette, or is the composer's own key (a test lists the palette-only ones with a reason). The Session menu has Rename Session… and Fork Session, which run `/rename` and `/fork` in the focused session.
- **Actions that cannot apply** say why in the status bar (or under the agent list or jobs view): Close Tab on the only tab, Close Tile, Split, Zoom, swap and resize with a sidebar focused, a focus move with nothing that way, `t`, `s`, `S` and `n` on an ended session, `x`, `d`, `a` and `o` on a job they do not fit. While a palette or a panel is open, a window key says to close it first. Close Tile never hides a sidebar: Toggle Sidebar does.

The composer is the same editor as the terminal's (the `editor` and `chat` keys in [keys.md](keys.md)); its text field is the app's own text engine, so the mouse, selection and the system's input methods work. A program that needs a terminal (`$EDITOR`) runs in a terminal tile; a GUI `$VISUAL` is launched and waited for.

### In a transcript

- **Bash commands.** A running command is shown in full above its live output. Expand a finished bash card to see its complete command and output; long command lines wrap.

- **Selecting and copying.** Dragging inside a text block selects characters (double-click selects a word, triple-click selects the paragraph or code line), and dragging across blocks selects whole blocks (tinted); the platform's copy key (Cmd+C) copies the selection. With nothing selected, Cmd+C is the composer's. There is no copy button.
- **The context menu** (right click on a block): Copy (the selection), Copy Block, Quote in Reply (the block goes into the composer as a quote) and Open Block in Tile (a command's whole output, a file, a diff beside the session). With the transcript cursor on (the `reply` keys), `y` copies, Enter quotes and `o` opens a block in a tile.
- **Images.** Cmd+V (Ctrl+V) with a picture on the clipboard attaches it, a file dropped on a tile attaches it, and `/image PATH` or `/upload` (the OS file chooser when bare) attach files. An attached picture is a thumbnail tile above the composer's text (the text holds no marker): a click opens it large, the × that shows on hover takes it off the message, and Backspace at the very start of the field takes the last one off. Sent, it is a thumbnail in the transcript; clicking a thumbnail opens it large (Esc closes). For an agent on another machine `/upload` and a dropped file are written to the session's `local://uploads/` through the host, and the `local://` name goes into the composer. Pictures are fetched when they are first drawn.
- **Buttons** in a tile's connection line (New Agent, Close Tile, Attach, Try Again, Retry, Update), the passphrase prompt, the setup panels and Settings: Tab and Shift+Tab move the active (accent-filled) button, as do ← and → outside a text field; Return (or Space outside a text field) presses it and Esc cancels. Questions, approvals and plan reviews keep their own keys.
- **Stopping** a turn: Esc; while a bash command runs, a native alert asks first (**Stop Command** or **Keep Running**). The tile's `⋯` menu has Rename…, Fork, Detach and Stop Agent (a draft has only Detach; an exited agent has Restart Agent, New Agent and Close Tile). When an agent exits—or after repeated reconnect failures showing it is gone—the tile offers **Restart** (Return) to resume its session in place (locally via `mu agent --detach --resume`, or on a remote via its `new --resume` command), **New Agent** (N) to replace it in place with a fresh draft in the same folder and host, or **Close Tile** (Esc). While reconnecting after an abrupt drop (such as a crash or kill), the dock updates its retry countdown and offers **Restart** (Return) alongside **Cancel** (Esc). `/rename`, `/fork`, `/compact`, `/retry`, `/review`, `/deliver`, `/cd`, `/refresh`, `/session`, `/skills` and `/plugins` work from the composer too, and a fork switches the tile to the copy. The chips in the composer's bar open the model, thinking and mode pickers; on a draft they set what the agent will start with. An open picker takes the keys: ↑/↓ (Ctrl+P/N) move, Home/End jump, Enter chooses, Esc closes; it opens on the current value and scrolls when long. The provider's quota windows (`5h 34% 3h43m`) are in the status bar at the bottom, for the focused session, not in the composer's bar.

### Questions with a picture, a document or a page

An option of the agent's `ask` can carry an artifact: an image, a markdown or plain-text document, or a web page (an `http(s)` URL, or a file the app cannot show, which becomes an **Open in Browser** card). While such a question is open, a slim decision strip in the tile's dock holds the question and its options side by side, and the artifact of the highlighted option is shown full size. [`[gui] ask_layout`](config.md) (Settings > Appearance > Questions) chooses where:

- `tile` (the default): the artifact fills the session's tile body, with the highlighted option's name and an A/B/C switcher in the tile header.
- `beside`: the artifact has its own pane beside the session tile and follows the highlight; its × closes it until the highlight moves.

← / → move the highlight (as does a click on the switcher), a digit picks an option, Tab adds a note, Space and Shift+Space page through a long document, and `o` (`overlay.open_artifact`) opens a page in the browser, or a file in the system's app: the file itself when the agent runs on this machine, and for an agent on another machine a copy of it, which the card's **Open a Copy** button makes too. A page is never opened by itself. A link in a document is clickable only when it is a web address. The app refuses to open a file whose extension, or the extension of the file a symlink resolves to, is `app`, `command`, `desktop`, `terminal`, `scpt`, `workflow`, `jar`, `dmg`, `pkg`, `exe`, `bat`, `cmd`, `com`, `msi`, `ps1`, `lnk`, `url`, `webloc`, `inetloc`, `sh`, `bash`, `zsh`, `fish`, `py`, `pl`, `rb`, `js`, `applescript`, `osascript`, `run`, `bin` or `appimage` (`NEVER_OPEN`); it opens any other file, so the system's app for that type decides what happens. A document is read from disk a page at a time (`ARTIFACT_PAGE_BYTES`, 64 KB); an image is at most 5 MB and a document at most 8 MB. For an agent on another machine the app fetches the image or document through the host (`image_bytes`) when the question arrives. The terminal shows no strip: the option's preview names the artifact, and `o` opens a web page or a file on the machine mu runs on; for a file of a remote agent the terminal only shows the path, and its hint does not offer `o`.

## Agent list, observers and remote agents

The agent list lists `mu agent list --json` (refreshed every 2 s and when the window is activated) and the agents of every [`[sessions] sources`](config.md) entry (for example `mu-remote`; see [remote-contracts.md](remote-contracts.md#d-session-sources-contract-2)). It is one list of cards, newest activity first, as in T3 Code's sidebar. Live agents and ended sessions are the same kind of card: the sessions no agent runs come from the newest 100 session files (read about every 30 s), and a live agent is placed by its session file's last write, else by when it started. A card's first line is the host as a pill that is never cut, the project's folder name (`private/mu` and `work/mu` when two projects share a name) and, at the end, its status: "Working" while a turn runs, "Needs you" while a request waits, else how long ago it was active and what it cost. The second line is the title: the session's title, else its first prompt as plain text, else (for an agent that has had no message yet) "Waiting for the first message" in the quiet colour, else "New session". A remote source cannot say whether an untitled agent has had a message, so a remote row reads "Waiting for the first message" only while a tile of the app is attached to it and has read an empty conversation; a tile that has a title (the agent's, else its first prompt) names the row meanwhile. Enter on an ended session resumes it in a new tile with a new agent (`mu agent --detach --resume`, in the directory the session worked in); `n`, `s`, `S` and `t` do nothing on it, as it has no agent.

**Opening a session.** A row that a tile already shows (in any tab) is focused there, and a zoom on another tile of that tab ends. Otherwise `[gui] open_session` places it, whether it comes from a click or Enter in the list, `Cmd+1…9`, the agent palette or the floating panel's Open in Tile (all of them open it the same way, and none replaces the sidebar):

- `fit` (default): a new column in the tab, with the top-level columns made equally wide, as long as each stays at least `min_tile_width` points (default 500) once the open sidebars' room is left out; stacks inside a column stay. When it would be narrower, a new tab opens instead and the current tab keeps its layout and zoom.
- `replace`: the focused tile takes it (the tile focused last, while a sidebar has the focus). If that tile is an unpinned review, plan, files or jobs view, the session tile it follows is replaced instead, so the view stays open and shows the new session. A draft with text is parked in the list; unsent composer text on a live session comes back when it is opened again.
- `split`: a split of the focused tile.
- `tab`: a new tab.

An untouched empty draft (no text, no attachments, nothing sent) is filled in place by `fit` and `split`, and by `tab` when it is its tab's only tile, rather than left beside the session; a draft with text is never overwritten. One-off overrides: Cmd-click (Ctrl-click on Linux) or `Cmd+Enter` / `Ctrl+Enter` opens in a new tab, Alt-click or `Alt+Enter` in a split, Shift-click or `Shift+Enter` in the focused tile (`jobs.open_tab`, `jobs.open_split`, `jobs.open_replace`). Both settings are in Settings under Appearance.

While the sidebar is unfocused, its selection highlight follows the active tab's focused session (no row is highlighted when that session is not listed). Focusing the sidebar starts the keyboard cursor on that same row.

The left sidebar belongs to the window: it is shown or hidden the same in every tab, a new tab shows it as the others do, and a focus on it stays on it when you switch tabs. The right sidebar is per tab. A `workspace.json` from an older version, which kept the left sidebar per tab, restores the active tab's.

`[gui] agent_group = "project"` groups the cards under one folder line per project (folder name, a chevron that folds it, and the row count while folded); the cards then leave the project name out, and `project_rows` cuts a folder at "Show more". As a tile the list is a table with a Project column (not when grouped).

The app keeps an **observer** connection to each listed local agent that no tile shows, so the list can show running, waiting and cost, and so notifications fire for agents in no tile. An observer sees the transcript, not what you would approve. In the list: Enter opens the row in the focused tile (as an observer), `n` writes a message that goes unsent into that session's composer, `s` stops its turn, `S` stops the agent, `t` takes it over, `/` filters. The list's scope (Tab, Live, Proj, All) and grouping are written to `[gui] agent_list` and `agent_group` when changed, so they are the same at the next start. Rows from a source get no observer: their state is what the source reports, with no running state or cost. A failed listing keeps the last rows.

Opening a remote row runs that row's `attach` command, with the source's attach helper when it has one. Everything in [remote.md](remote.md) applies; the app is one more attach client.

`/remote` works from any tile's composer: bare it shows the agent list; `new <remote> [folder]` opens a tab with a draft on that remote (its first message starts the agent); `stop <id>` stops the agent through the row's own `stop` action; `cancel <id>` runs the row's `cancel` action after a native alert (**Stop Turn**; a remote row does not say whether a turn runs, so cancel always asks); `notify <id> <text>` sends the text through the source's `notify` command and says what it answered in the tile; `attach <id>` opens the agent; `update [<remote>]` runs the remote's update (every remote that offers one with no name; see below). An id is the one the list shows for the remote's agent, `remote/id`, or the start of either when only one agent has it. `/agents` is not in the app.

### Updating remotes

A [session source](remote-contracts.md#d-session-sources-contract-2) may offer an `update` command for a remote and say how many of its agents run an older build than the `mu` installed there (`stale_agents`; no network call). When a remote that offers an update has stale agents, the agent list shows an **Updates** card above the rows: a header with **Update All** and a row per remote naming what is outdated ("2 agents on an older build") with its **Update** button. The buttons share one width, so they line up down the card. A click runs the remote's `update` command (the one `mu-remote update NAME` is) on a background thread, never the window's: its button reads "Updating…" meanwhile, the status bar says how it ended (or why it failed), and the list is read again, which drops the card once nothing there is stale. The card is made from the 2 s poll the list already makes; nothing asks a remote more often. The card has no key of its own; `/remote update` is the keyboard route.

### A wire mismatch

An agent and the app that share no wire (the ranges `min_wire..=wire` of the two do not overlap) cannot attach. The tile then shows a warning banner under its header, over the dimmed transcript, instead of a dock: "devbox is behind (wire 25; this mu speaks 26–27)" when the agent is older, or "This mu is behind devbox (wire 28–29; this mu speaks 26–27). Update this mu, then retry." when the app is. When the agent is the one behind and its remote offers an `update` command, the banner has **Update devbox** (Return) and **Retry** (`r`): Update runs the remote's update off the window's thread and attaches the tile again once it succeeded (else the tile says why it did not); Retry attaches again at once. Without an `update` command, or when this mu is behind, only Retry is offered. Both are buttons as well as keys.

### Several connections to one agent

An agent accepts any number of connections. Each has a role: **control** or **observe**. One connection controls; the others watch the transcript. The app joins as control when it starts or takes an agent, and as an observer otherwise. When an observer sends a prompt, a steer, a follow-up or any other command that changes the session (`/rename`, `/compact`, `/fork`, a model change…), the app asks "Take control from *host*?"; yes reconnects with take-over, and the previous controller stays attached as an observer, told that another connection controls. Any connection may answer a pending question or approval: the first answer counts. Plan reviews and `Decided` come from the controller only. Pushed results (a sign-in, for example) go to the connection that asked.

The agent's `[notify]` command (`notify_command`) runs only while no connection is attending; the app's own connections attend.

## Notifications

The app posts an OS notification for an event on a session you are not looking at. Which events is `[notify]` in [config.md](config.md); the switches are shared with the terminal and with the agent's `notify_command`:

| Switch | Default | Posts |
|---|---|---|
| `request` | on | a question, approval, plan review or web setup is waiting (text: what is asked) |
| `turn_end` | on | a turn you started ended (`Finished in 4m 12s`) |
| `turn_failed` | off | a turn ended in a fatal error (`Failed: first line`) |
| `job_done` | off | a background job or subagent finished |
| `locked` | off | listed for completeness: nothing sends it yet |

A notification posts when the switch is on, the view is not catching up on history, and not (the app has the focus and the session is shown in a tile or the floating panel). Title is the session's title, subtitle its host, body what happened. Clicking it brings the app forward and the session's tile with it, or opens the floating panel with the waiting request when no tile shows it; for an agent that only an observer watches, a click does nothing yet.

Platforms: on macOS the host is the subtitle and the system asks permission the first time; on Linux the host leads the body, through freedesktop notifications over D-Bus, and the click needs a notification server that supports actions. Do Not Disturb and permission prompts follow the OS. The `[bell]` table still sets `request` and `turn_end` when `[notify]` is absent.

## Setting up providers, tools and the theme

These run in a panel over the session and use the same host calls as the terminal, so they work against a remote agent too: they change the agent's host, not yours. Slash commands open them. On this machine they run through the host, so a turn does not keep them busy; on another machine's agent a running turn does ("busy — Esc to abort first"). A step that fails says what failed (the gateway's sign-ins that cannot be read, a session that closed meanwhile). An agent's web search call that needs setup opens `/web` and is answered when it closes. Esc does what the footer of the screen says: "Back" goes one step back (the ChatGPT account menu returns to the login list), "Close" ends the flow. A wait (a key being checked, a host call) shows a Cancel and Esc leaves it; a click outside a list or a wait is its Esc, and a field keeps what is typed.

- `/login`: ChatGPT sign-in, API keys, custom endpoints, and the gateway plugin's sign-ins (steps drawn natively; against a remote agent the OAuth redirect is pasted into the panel). `/login PROVIDER` opens a provider's flow. `/logout` picks a sign-in to remove; `/logout PROVIDER` selects it directly.
- `/mcp`: the servers with their state, "Add a server…", "Import from other tools…", and per server Enable, Log in, Test, Reconnect, Disable, Remove. Typed subcommands such as `/mcp enable NAME` and `/mcp login NAME` work too; `/mcp help` shows the syntax.
- `/web`: the web search setup.
- `/model` and `/modelset`: the model roles (model, thinking level, fallbacks) and model sets; changes apply on Save. `/model @role` opens a role directly. `/modelset NAME` switches sets; `new NAME`, `delete NAME`, `rename OLD NEW` and `import [omp|pi]` are also accepted. Use the model chip to change the session's model.
- `/memory`: memory files, notes and history, with revert (after an alert); a file opens in an editor tile.
- Removing a stored key, signing out of ChatGPT, removing an MCP server, stopping trust in a project's MCP servers, deleting a role and reverting memory each ask with a native alert first; so do cancelling a job (`k`, `X` for all) and applying its result (`a`) in the jobs view.
- `/theme`: picks a palette, previewing as the highlight moves; Enter keeps it and writes `[theme] source`. `/theme NAME` selects one directly.

When a context file's `@`-import was refused for lying outside the allowed directories, the app offers at start, once per host and after the other startup offers, **Allow imports from outside the project?** It lists each file and the import refused; **Trust** trusts every directory listed (one button for all of them) and has the agent read its context files again, **Not now** leaves the imports skipped until the next start. `/context` lists the trusted directories, `/context trust [DIR]` trusts `DIR` (without one, the directories of the imports refused now) and `/context untrust DIR` removes one, on the session's host and as in the terminal UI (see [usage](usage.md#trusted-import-directories)); the agent reads its context files again after a change.

### Scheduled prompts

`/schedule 10m <prompt>` sends a prompt after a positive duration in a connected session; combined units such as `1h30m` work too. `/schedule` or `/schedule list` lists pending prompts in deadline order, `/schedule cancel N` cancels the numbered entry, and `/schedule cancel` or `/schedule cancel all` cancels all of them. A prompt due during a turn waits until the turn ends rather than interrupting it. Its text is sent literally as a prompt, not interpreted as a slash or shell command. See [Scheduled prompts](schedule.md) for the duration syntax and delivery behaviour.

## Settings window

Cmd+, (Ctrl+Shift+, on Linux) or the App menu's Settings opens a second window; it reopens on the pane it last showed and comes forward when already open. Panes: Accounts, Models, Web Search, MCP, Memory, Appearance, Transcript, Notifications, Keys and Status.

- Accounts, Models, Web Search, MCP and Memory show the **agent host's** data. The host picker lists the hosts of the open sessions, local first; with no session open these panes say no agent is connected.
- Appearance, Transcript, Notifications and Status edit the client's `config.toml` (`[theme]`, `[gui]`, `[display]`, `[notify]`, `[status]`): a switch toggles on a click; a number becomes a field (Enter writes, Esc cancels, a refused value stays with the reason; the footer says so while it is open, and a click elsewhere keeps what was typed and says to press Enter or Esc). **Shortcut hints** (`[gui] shortcut_hints`, on by default) shows each interactive element's primary keyboard shortcut inline and in tooltips, plus an idle strip in the status bar, and applies at once when toggled. **Zoom** (`[gui] zoom`, Appearance > Size) scales everything in both windows, text, spacing and sidebars alike, from 50% to 300%; `Cmd+=` and `Cmd+-` (`Ctrl+Shift+=` and `Ctrl+Shift+-` on Linux), the View menu's Zoom In, Zoom Out and Actual Size, and the palette step it by 10% and save it.
- Keys is a searchable table of every action. Enter, or a click on the row that is already highlighted, records a chord for it (Esc cancels); a click on another row only highlights it. Reset to Default (or Backspace or Delete) drops the highlighted row's entry after an alert; with no entry to drop it is disabled and says so. Writes go to `[keys.<context>]`, and key clashes are listed under the table.

Every write edits `config.toml` in place and atomically, one key (or key group) at a time, keeping comments and keys the app does not know; it reads the file first, so another edit made meanwhile is kept, and a notification switch writes its own `[notify]` key (the first one writes all five, from what `[bell]` implies). Under a [profile](usage.md#profile-home) it writes the profile's file. **The theme and the keys apply at once**: the main window re-themes and rebinds its keys when a write succeeds, as `/theme` does. Other settings (the transcript's cut-offs, notifications, status levels) are read when the app starts or a new session begins. Reopening the window re-reads the config and each host's data, and so does a change made by a setup flow in the main window while Settings is open. A note appears under the row that caused it. The app has four bundled palettes; `[theme] source` names outside them (your own `~/.mu/themes`, `terminal`, `omarchy`) fall back to the first, in the app only.

A row for one item (an API key, a custom endpoint, a role, an MCP server, a memory file) opens that item in the flow, not the flow's first screen. Import from other tools and Trust this project's servers are rows of their own. With no idle session on the host the window says so.

## Remote use

The app reaches a remote agent as any attach client does: through a row from a `[sessions] sources` program, which supplies the attach command (and the helper, for uploads and ports). Sign-ins, the model roles, MCP and memory edited from the app change the agent's host. Several people or devices can attach to one agent with the roles above; "take over" moves control.

## Not built yet

- A signed or notarised bundle; an icon.
- Ghost text (the prediction after the cursor) is not in the app: its text engine draws nothing after the cursor, and the owner chose to leave it to the terminal.
- Where an agent runs is shown by the host pill on its list card and the host name in its tile's header; a tool-call card does not repeat it (every call in a tile runs on that tile's host).
- Slash commands the app does not run (`/switch`, `/jobs` as a command, and the other built-ins outside the lists above) are not offered and say "not available in the desktop app" when typed. Skills and user commands are expanded by the host and run.
- The Linux menu button is not drawn until its menu is built.
- Menu items for About and Find are not in the menus until they are built.
- Agent list: no subagent rows, no branch column, no finished state.
- A state passphrase is asked in the dock, not a panel; the take-over question is a request dialog rather than the dock.
- Notifications: no action buttons, no job names, nothing for `locked`, no unread mark.
- Gateway sign-ins are not listed in Settings' Accounts pane.
- The window of a transcript is bounded by bytes (above), not by the viewport's height; the terminal's resume still asks for the whole conversation.
- Parts have been checked by tests only and not run on a screen: the Settings window, notification delivery, the quit alert and the quit path, window close on both platforms, terminal tiles, selection and the context menu, pictures and Quick Look.
