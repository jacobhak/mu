# Desktop app

`mu-gui` is mu's desktop app: tabs of tiles, each tile a session with the transcript and composer, drawn natively. It is a separate program from `mu` and uses the same agents, config and profile home. It does not run a model itself: every session is a [`mu agent`](remote.md) the app starts or attaches to. The app has been built and tested headless (scenes, logic tests); parts of it have not yet been run on a screen, and the end of this page lists what is not built.

## Install

There is no release download of the app yet: build it from a source checkout.

```sh
scripts/install.sh --from-source <dir> --gui
```

installs `mu` as usual, then packages and installs the app:

- **macOS:** `/Applications/mu.app`. The bundle holds `mu-gui` and its own `mu` (`Contents/MacOS/`), bundle id `dev.mu.app`.
- **Linux (x86_64):** `$MU_HOME/bin/mu-gui` (beside the installed `mu`) and `~/.local/share/applications/mu-gui.desktop`.

`scripts/package-gui.sh` alone packages an existing `target/release` build of `mu-gui` and `mu` (`cargo build --release -p mu-gui -p mu` first): `dist/mu.app` and `dist/mu-gui-darwin-arm64.tar.gz` on macOS, `dist/mu-gui-linux-x64.tar.gz` on Linux. An icon is used when `assets/mu.icns` (macOS) or `assets/mu.png` (Linux) exists; the repository has none yet.

The bundle is signed ad hoc (`codesign -s -`): it carries no Developer ID and is not notarised. Gatekeeper may ask you to approve it on first launch. Building on Linux needs the system libraries GPUI links against (see `.github/runner/Dockerfile`).

The app starts agents with the `mu` next to `mu-gui`, and with `mu` on `PATH` when there is none.

## How it starts, attaches and quits agents

On launch the app opens one window with one tab: the agent list in the left bar and one session tile. The tile's agent is new: the app runs `mu agent --detach` in its working directory (`$HOME` when launched from the Dock or a launcher, which start in `/`) and attaches to the id it prints. Before attaching it records the id in `<profile home>/gui/started.json` (`~/.mu/gui/started.json` for the default profile). While a tile attaches, its composer says "attaching to <host>…" and the transcript appears once the history is read; Esc gives up (the agent keeps running). Problems found in the config (key clashes, bad values) show as one alert at start.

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

A window holds tabs; a tab holds a tree of tiles. Split, close, move focus, swap, resize and zoom tiles, switch tabs, and toggle the left and right bars from the keyboard or the menus. Every key is in [keys.md](keys.md#window-the-desktop-apps-tabs-tiles-bars-and-palettes), under `window`, `palette` and the others the app reads; rebind them in `[keys.window]`. Defaults use `cmd` on macOS and `ctrl+shift` on Linux, plus a `ctrl+x` leader as in Emacs.

- **Tiles** show a session or a view: the agent list, review, jobs, plan, files, a subagent's transcript, a tool's full output, a memory file, or an `$EDITOR` terminal. `open_view` picks a view for the focused tile; `pin_view` ties it to its session.
- **Layouts**: `save_layout` and `switch_layout` store a tab's tiles by name in `<profile home>/gui/layouts.toml`.
- **The palette**: `agent_palette` lists agents and sessions to attach to in the focused tile; `full_palette` adds actions, slash commands, layouts and views. Rows are chosen with the keyboard (palette rows are not clickable yet). The narrowed lists `/resume`, `/plans`, `/rewind`, `/copy` and `/open` run there.
- **A request on an agent you are not looking at** shows `⚑` on its tab. `next_request` jumps to the oldest waiting one; one with no tile opens in a floating panel.
- **Menus**: every item does something; an item that has a key shows it. An action nothing handles is not in a menu, the palette or the `/` menu (a test holds each to a handler).

The composer is the same editor as the terminal's (the `editor` and `chat` keys in [keys.md](keys.md)). A program that needs a terminal (`$EDITOR`) runs in a terminal tile; a GUI `$VISUAL` is launched and waited for.

## Agent list, observers and remote agents

The agent list lists `mu agent list --json` (refreshed every 2 s and when the window is activated) and the agents of every [`[sessions] sources`](config.md) entry (for example `mu-remote`; see [remote-contracts.md](remote-contracts.md#d-session-sources-contract-2)). Rows group by project and show state, who is attached and, for local agents, whether a turn runs and what it cost.

The app keeps an **observer** connection to each listed local agent that no tile shows, so the list can show running, waiting and cost, and so notifications fire for agents in no tile. An observer sees the transcript, not what you would approve. In the list: Enter opens the row in the focused tile (as an observer), `n` writes a message that goes unsent into that session's composer, `s` stops its turn, `S` then `y` ends the agent, `t` takes it over, `/` filters. Rows from a source get no observer: their state is what the source reports, with no running state or cost. A failed listing keeps the last rows.

Opening a remote row runs that row's `attach` command, with the source's attach helper when it has one. Everything in [remote.md](remote.md) applies; the app is one more attach client.

### Several connections to one agent

An agent accepts any number of connections. Each has a role: **control** or **observe**. One connection controls; the others watch the transcript. The app joins as control when it starts or takes an agent, and as an observer otherwise. When an observer sends a prompt, a steer or a follow-up, the app asks "Take control from *host*?"; yes reconnects with take-over, and the previous controller stays attached as an observer, told that another connection controls. Any connection may answer a pending question or approval: the first answer counts. Plan reviews and `Decided` come from the controller only. Pushed results (a sign-in, for example) go to the connection that asked.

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

These run in a panel over the session and use the same host calls as the terminal, so they work against a remote agent too: they change the agent's host, not yours. Slash commands open them (busy sessions refuse, as in the terminal):

- `/login`: ChatGPT sign-in, API keys, custom endpoints, and the gateway plugin's sign-ins (steps drawn natively; against a remote agent the OAuth redirect is pasted into the panel). `/logout` signs out.
- `/mcp`: the servers with their state, "Add a server…", "Import from other tools…", and per server Enable, Log in, Test, Reconnect, Disable, Remove.
- `/web`: the web search setup.
- `/model` and `/modelset`: the model roles (model, thinking level, fallbacks) and model sets; changes apply on Save.
- `/memory`: memory files, notes and history, with revert; a file opens in an editor tile.
- `/theme`: picks a palette, previewing as the highlight moves; Enter keeps it and writes `[theme] source`.

Not available in the app: subcommands typed after these (`/mcp enable NAME`, `/theme NAME`, `/logout PROVIDER`, `/model @role`), and `/switch`.

## Settings window

Cmd+, (Ctrl+Shift+, on Linux) or the App menu's Settings opens a second window; it reopens on the pane it last showed and comes forward when already open. Panes: Accounts, Models, Web Search, MCP, Memory, Appearance, Transcript, Notifications, Keys and Status.

- Accounts, Models, Web Search, MCP and Memory show the **agent host's** data. The host picker lists the hosts of the open sessions, local first; with no session open these panes say no agent is connected.
- Appearance, Transcript, Notifications and Status edit the client's `config.toml` (`[theme]`, `[display]`, `[notify]`, `[status]`): a switch toggles on a click; a number becomes a field (Enter writes, Esc cancels, a refused value stays with the reason).
- Keys is a searchable table of every action. Enter or a click records a chord for the highlighted row (Esc cancels); Reset to Default drops your entry. Writes go to `[keys.<context>]`, and key clashes are listed under the table.

Every write edits `config.toml` in place and atomically, one key group at a time, keeping comments and keys the app does not know; under a [profile](usage.md#profile-home) it writes the profile's file. **Changes apply at the app's next start**: the window does not rebind keys or re-theme live. (`/theme` in a session does re-theme at once.) The app has four bundled palettes; `[theme] source` names outside them (your own `~/.mu/themes`, `terminal`, `omarchy`) fall back to the first, in the app only.

## Remote use

The app reaches a remote agent as any attach client does: through a row from a `[sessions] sources` program, which supplies the attach command (and the helper, for uploads and ports). Sign-ins, the model roles, MCP and memory edited from the app change the agent's host. Several people or devices can attach to one agent with the roles above; "take over" moves control.

## Not built yet

- Release downloads of the app; a signed or notarised bundle; an icon.
- Slash commands the app does not run (`/compact`, `/fork`, `/rename`, `/switch`, `/open`, `/jobs`, `/image`, `/upload` and the other built-ins outside the list above) are not offered and say "not available in the desktop app" when typed. Skills and user commands are expanded by the host and run. The model picker, the jobs panel from the composer, opening a block in a tile, pasting an image, ghost text and the web search setup when an agent asks for it mid-turn do nothing yet; so do the `⋯` menu, the chips, the stop control and the Linux menu button, which are not drawn until they work.
- Settings rows that open a flow (ChatGPT, API keys, Log out, roles, sets, web backend, MCP, memory) start that flow's first screen on a session of the selected host, not on the row's own item; with no idle session on that host the window says so. Import from omp and project trust are not offered. Gateway sign-ins are not listed there.
- Menu items for About, Upload Files, Find, Compact, Fork, Rewind, Rename and Stop Agent are not in the menus until they are built.
- Review's branch diff and the files view's outline have no data source and show their empty states. The plan view shows only the last parked plan.
- Agent list: no Recent group, no subagent rows, no branch column, no finished state.
- A state passphrase is asked in the dock, not a panel; the take-over question is a request dialog rather than the dock.
- Notifications: no action buttons, no job names, nothing for `locked`, no unread mark.
- Settings changes do not apply live.
- Parts have been checked by tests only and not run on a screen: the Settings window, notification delivery, the quit alert and the quit path, window close on both platforms, and terminal tiles.
