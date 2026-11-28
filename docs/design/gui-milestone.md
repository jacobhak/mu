# Desktop app: first milestone on top of mu-front

Status: folded into [gui.md's build order](gui.md#build-order). Nothing here is built yet. [gui-plan.md](gui-plan.md) moves the TUI's code into mu-front without changing what the TUI does. This file holds the rest of what the [first milestone](gui.md#first-milestone) needs outside the app's own views: the app's side of the wire, features both UIs gain, and the host-call and behaviour changes decided for the milestone. Step numbers like 2g refer to gui-plan.md.

Each item ships on its own. An item that changes a host call, `WireCommand` or `WireEvent` raises `WIRE` (`crates/mu-base/src/wire.rs`) and the wire row of `docs/remote-contracts.md` ("wire bump"). An item that changes what the TUI shows says so.

## The app's side of the wire

- **The bridge (M, after 2g).** `RemoteHost` and the attach driver stay `!Send`. A thread runs a current-thread runtime with a `LocalSet` and drives `drive`. It sends `AgentEvent`s out, takes commands in, and gives the app a `Send` `HostProxy` that forwards host calls over a channel. It is tested over the loopback, as the wire's tests are.
- **Unlock in a UI (M, after 2f).** A `Terminal` backed by the UI: `say` is a notice, `confirm` an ask, `secret` a masked prompt (the TUI's masked composer, as the API key flow uses it; a password dialog in the app). Either UI can then unlock a sealed agent whose key has a passphrase, which today's attached TUI cannot.
- **Busy and the first unlock in the UI (M, after the item above).** The first connect moves into `drive`, so a Busy agent is asked about in the take-over dialog, as a reconnect is today, instead of on the plain terminal before the TUI starts; `ask_key` and `read_key` go. The first unlock moves into the UI with it.
  - **TUI change:** the take-over question and the passphrase prompt appear in the TUI instead of on the plain terminal before it. `tests/agent.rs`'s busy-by-hand and unlock tests change with it.
- **Native attach (S, after 2h and the bridge).** A `-p` run taken over through a tunnel, and `mu take` or `mu --attach` from the jobs panel, open in a new tile attached through the bridge, not as a nested TUI. The TUI keeps running them as children.

## Keys

- **Key sequences (M, after 3c).** The app's `[keys.window]` bindings use a leader (`ctrl-x o`). `Chord` is a single keystroke, and the reply picker's `g g` is handled by hand. `Bind` gets sequences, parsed and checked for conflicts in mu-front. The app turns each bind into GPUI key bindings at start-up, and the reply picker's `g g` moves onto them.
- **Editing keys in the app's composer (S, after 8c).** The app binds every `editor` context action onto gpui-component's Input, so the TUI's Emacs editing keys work there too; Input's platform keys (Cmd+arrows, Cmd+Z) stay where they do not collide.

## Transcript

- **Replayed thinking (S, after 5f).** The replayed transcript (`panels/session_view.rs`) builds from the same blocks as the live one.
  - **TUI change:** replayed thinking shows `◇ Thought for Ns` as live thinking does, instead of `◇ thinking`; `Thought` alone when the record has no duration.

## Sign-in and tokens

- **MCP import by index (S, wire bump, after 9j).** `MCP_SERVERS` returns display rows (tool, name, kind, target, how many secrets) and the host keeps the found entries for that listing; importing names a row. Literal tokens from other tools' configs never reach the client. Secret values typed into a preset travel as `Secret`s in the request.
- **The host mints sign-in ids (S, wire bump, after 9h and 9i).** `CHATGPT_START` and `MCP_LOGIN_START` return the id the host keys its running sign-in by, so two connections to one agent cannot collide. The key flow's and the custom panel's counters, which only guard against late replies on the client, stay client-side, and the replies not guarded today (`CUSTOM_OPEN`, `CUSTOM_GET`, `CUSTOM_SAVE`, and `MCP_SERVERS` before the wizard begins) get the same guard.
- **Sign-in to a remote agent (S, after 9f).** The OAuth callback listens on the agent's host, so against a remote agent pasting the redirect is the route: both UIs already accept it while a sign-in waits. The app opens the browser with the OS opener.
  - **TUI change:** the sign-in notice says to paste the redirect when the host is remote.

## The terminal

- **Pty `bash` in the app (M, after 6f and 10a).** The app answers `PtyOpen` as the TUI does and shows the call as `Block::Terminal` in the transcript, drawing 10a's cell grid; the block takes keyboard focus. gui.md's v1 decline goes.
- **Programs the UI runs:** see [gui.md](gui.md#interactive-bash) (a GUI `$VISUAL` is launched and awaited, otherwise `$EDITOR` runs in a terminal tile).
- **Gateway login on the agent's host (M, wire bump, after 2c and 10a).** `GATEWAY_LOGIN` starts the gateway's login program in a hidden pty on the agent's host instead of returning a command for the client to run. A recogniser turns its output into native steps (the address, a prompt with or without echo, a notice, the result), pushed to the connection that asked; answers and cancel go back as host calls. When it exits, the host seals what it wrote (today's `GATEWAY_LOGIN_DONE`) and pushes the result, and the client refreshes the gateway's models. `LoginCommand`, with the environment it carried, no longer crosses the wire. The `/login` list offers the gateway's rows for a remote host too (the `is_remote` checks in `app/keys.rs` and `app/gateway_login.rs` go).
  - **TUI change:** gateway login shows native steps instead of taking over the whole terminal, and it works against a remote agent, where today it refuses.

## Decided

- **Threads:** `RemoteHost` stays on one thread with a `LocalSet`; the app gets a `Send` proxy.
- **Busy on attach:** the take-over dialog, for the first connect as for a reconnect; the first unlock moves into the UI with it.
- **Passphrases:** asked in the UI when needed.
- **Editing keys in the app:** mu's `editor` context on top of Input.
- **Thinking in replay:** `◇ Thought for Ns` in both views.
- **MCP import:** by index; other tools' tokens stay on the agent's host.
- **Sign-in ids:** minted by the host.
- **OAuth against a remote agent:** paste the redirect; no callback forwarding.
- **Pty `bash`:** accepted by the app, as a transcript block.
- **Take and attach in the app:** opened natively in a tile.
- **Gateway login:** runs in a hidden pty on the agent's host and shows native steps, so it works remotely, in both UIs.
