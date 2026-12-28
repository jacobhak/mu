# Remote use: `mu agent`, `mu --attach`

The agent and its clients can run on different machines. `mu agent --detach` runs a session without keeping a terminal or SSH connection open; the agent's machine must stay on. `mu --attach 'COMMAND'` runs the terminal UI as a client over the command's input and output (`ssh host mu attach --stdio ID` is the simplest example).

`mu remote` keeps named remotes and reaches them over ssh (see [Named remotes](#named-remotes)). Any other transport is a program built on the contracts in [remote-contracts.md](remote-contracts.md): `mu --attach` takes any command that gives it a pipe.

## Continue the same session from another device

After your [first reply](usage.md#your-first-session), keep the session open. The next device must reach the **same host**, log in as the **same SSH account**, and select the **same mu profile**. For example, if the session used `mu --profile work`, use profile `work` on the next client. If you used the unnamed profile, leave the profile blank in iOS. Check the conversation title and checkout before sending a follow-up; don't start a new session.

| From the second device | Open the existing conversation |
|---|---|
| iPhone or iPad | [Connect directly to the host](../ios/README.md#connect), then open the row in **Agents**. You can open a detached agent or a live terminal session. |
| Desktop app | In a window on the matching profile, open a draft's host picker and choose [**Add Remote…**](desktop-app.md#how-it-starts-attaches-and-quits-agents) if the host isn't listed yet. Open the running detached agent in the sidebar. |
| Terminal | For a detached agent on a [named remote](#named-remotes), use `mu remote open devbox --resume ID`. To join a live terminal session, use `mu --attach 'ssh you@devbox mu attach --stdio ID'` (for profile `work`, put `--profile work` before `attach` inside the quotes). |

SSH connects the client to the agent; it does not copy your checkout, settings or conversation. Use [Move a session](#move-a-session) only to continue the work on a **different host**.

**Keep it available.** Plain `mu` hosts the live session only while the original terminal stays open. To keep the conversation running without that terminal, finish the turn, find the session ID with `mu session list` on the host and profile, exit plain `mu`, then run `mu agent --detach --resume ID` on that same host and profile. That's a restart of the saved conversation, not a transfer of live jobs. In an attached terminal, `/detach` disconnects only your client; `/quit` ends a detached agent. On iOS, detaching also leaves the agent running. In the desktop app, choose **Keep Running** if closing a tile asks. Quitting the whole app can stop idle agents it started, so leave the app open or run the agent independently if you need it to survive quitting the app.

### Check SSH and the host

From the connecting computer, substitute the same user and address you'll use in mu:

```sh
ssh you@devbox 'command -v mu && mu --version'
```

- **Timeout or authentication failure:** Check the address, port, network and SSH service, then make sure the right public key is authorized for that account. The desktop and terminal named-remote commands need non-interactive SSH authentication (no password prompt). For iOS, follow the [host setup guide](../ios/README.md#set-up-a-host-for-ssh) for the device's key and the independently verified server fingerprint.
- **SSH works but can't find mu:** Install on the host and make `~/.local/bin` available to the account's non-interactive shell; changing only the interactive terminal's PATH won't fix this check.
- **The host works but the session is missing:** Confirm host, account and profile, and check that the original terminal or detached agent is still running. On the host, `mu session list` shows saved sessions; `mu agent list` lists running detached agents. `mu remote check devbox` diagnoses a configured remote. For protocol errors, update the side named in the error; a running agent on an old build may also need a [restart](#start-an-agent).

## Start an agent

```sh
mu agent [--model M] [--thinking T] [--permissions P] [--resume SESSION | -c] [--detach]
mu agent list [--json]
mu agent stop ID
mu agent cancel ID
mu agent restart ID|--all|--stale [--json] [--wait SECONDS]
```

It prints one line, `{"session":"<id>","socket":"<path>"}`, and serves a client on that Unix socket: `<profile home>/run/<session id>.sock`, mode 0600 in a private directory, beside the session's owner record (kind `agent` in the [jobs panel](background-jobs.md#sessions-tab)). There is no network listener: who may connect is who may reach the socket, and reaching one on another machine is `ssh` or any command that pipes to the agent's machine (below). With no client, the agent goes on with what it was doing; a tool approval or a question waits for a client. A `-p` run holding the session you `--resume` is stopped after its current step first, as `mu take` does, without asking.

`--detach` starts the agent in the background, in a session of its own, with SIGHUP ignored, so closing the terminal or the ssh connection that started it does not end it. Its output goes to `<profile home>/logs/agent-<id>.log`. The command returns once the socket listens and prints one line, `{"id":"<id>"}`. `mu agent list` shows the agents and `mu agent list --json` prints one JSON object per line per live agent: `{"id","cwd","started" (unix seconds),"title" (or null),"client" ({"host","since"} or null),"waiting","locked"}`. `client`, `waiting` and `locked` come from the agent's owner record, so the Sessions tab shows them too (`waiting` is added to the agent's kind). The rows also carry `version`, `wire`, `min_wire` and `stale` (the agent runs another build than this `mu`).

After installing a new `mu`, `mu agent restart --stale` (or `ID`, or `--all`) swaps running agents for the new build on the same sessions: an idle agent at once, a busy one when its turn ends, and one that waits for an approval or an answer stays as it is (`skipped_waiting`). Attached clients reconnect by themselves. Options given when an agent started (`--model`, `--permissions`) are not carried over.

`/new`, `/resume` and `/fork` inside the session move the socket to the new session's id; the client stays connected. Set `--permissions` when starting the agent to override its profile mode for that run. If a tool needs approval while no one is attached, the agent waits for an answer (subject to any configured [timeout](#when-nobody-is-attached)).

The agent ends on `/quit` or Ctrl-D in a client, on `SIGTERM`, `SIGHUP` or `SIGINT` (it ends the session's jobs and plugins first; a second signal exits at once), and from the Sessions tab (`S`). It does not end when a client goes away. `mu agent stop ID` on its machine does the same as `S`, and `mu agent cancel ID` cancels its turn as `s` does; `mu notify ID TEXT` leaves it a message. A program that reaches other machines offers the same for remote rows (see [remote-contracts.md](remote-contracts.md#d-session-sources-contract-2)).

## Manage agents

`/agents` lists this machine's agents and those your session sources list; `/agents stop|cancel|notify|attach ID` acts on one (`HOST:ID` when two machines share a prefix). The CLI equivalents are `mu agent stop|cancel ID` and `mu notify ID TEXT` here, and `mu remote stop|cancel|notify NAME ID` for a remote.

`/remote` is the same for the agents on your remotes only, and starts one: `/remote new NAME [ARGS…]` runs the `new` command of the session source that offers remote `NAME`, with the words you typed appended (for `mu remote new`, `--model M`), in the session's directory, and attaches to the agent it starts when it comes up. `/remote` with no argument lists the agents (host, id, state, who is attached, age, directory, title) and the remotes that can start one; typing `/remote ` or `/agents ` asks the sources for the agents in the background (at most every 10 s), and the completion menu then offers their ids after `stop`, `cancel`, `notify` and `attach`, and the remote names after `new`, each with the same details; `stop`, `cancel`, `notify` and `attach` work as for `/agents`. `/remote update [NAME|--all] [--no-restart] [--upstream [omp|pi]]` brings `mu` on a remote (every remote, without a name) to the latest release and then restarts the agents there that still run the old build: an idle agent at once, a busy one when its turn ends, one that waits for an answer stays paused and is reported. `/remote status [NAME]` says which `mu` a remote runs and how many of its agents are behind. Both run the `update` and `status` commands of the source's remote line (`mu remote update` and `mu remote status` for `mu remote rows`; see [remote-contracts.md](remote-contracts.md#d-session-sources-contract-2)). A source offers `new` with a line of its own (see [remote-contracts.md](remote-contracts.md#d-session-sources-contract-2)); `mu remote rows` does for each remote that answers.

## Named remotes

`mu remote` reaches machines you list in the active profile's `config.toml`. Entries in the shared `~/.mu/config.toml` apply to every profile. Listing a host grants trust: mu runs agents there as you. Names may contain letters, digits, dots, underscores and hyphens, cannot start with a hyphen, and cannot be `local`.

The iOS app can list, add, edit, remove and check these entries on the host it is connected to (wire 47 or later); it edits the host's `config.toml` only and never connects through them.

Each host keeps its own checkouts, sign-ins and sessions. `mu remote` uses the active profile name on both sides when one is set. Subagents run on the same host as their parent. For builds and tests, run a tool such as `offload run -- cargo test` there; mu doesn't schedule compute or copy the checkout when it starts an agent.

```toml
[remote.devbox]
host = "devbox"                  # required: an ssh alias; ssh's own config does the rest
state_key = "~/.ssh/id_ed25519"  # optional: the SSH ed25519 private key that unlocks a sealed agent there (this is the default)
```

The transport is trusted SSH only: `ssh` (or the program in `MU_SSH_PROGRAM`) runs `mu attach --stdio ID` and `mu host --stdio` on the remote, so `mu` must be on its non-interactive `PATH`. Nothing else is installed there, and the stream is as private as the ssh connection ([Privacy of the stream](#attach)).

```sh
mu remote open devbox                 # a new agent there, your terminal attached
mu remote open devbox --resume ID     # join this agent, or resume its saved session
mu remote open devbox -c              # join the newest agent, else continue from the remote start directory
mu remote list                        # the remotes, and whether they answer
mu remote check devbox                # what fails, if something does
```

| Command | Does |
|---|---|
| `open NAME [--resume ID \| -c] [--model M]` | pick or start an agent on NAME and attach to it (`mu --attach`) |
| `list`, `check NAME` | the remotes; what fails on one |
| `new NAME [--model M] [--dir PATH]` | start an agent on NAME and print a session-source row for it (what `/remote new` runs) |
| `connect NAME ID`, `host NAME` | the attach stream to agent ID, and a profile host stream, for `mu --attach` and clients |
| `helper NAME ID VERB …` | the [attach helper](remote-contracts.md#e-attach-helper-contract-1) `open` sets: files and ports (not for typing) |
| `rows [NAME] [--watch]` | agents as JSON lines, for [`[sessions] sources`](remote-contracts.md#d-session-sources-contract-2); it is the default source |
| `agents [NAME] [--json]`, `status [NAME] [--json]` | the agents on every remote or on NAME; the `mu` on each remote and how many agents run an older build |
| `update [NAME] [--tag T] [--force] [--no-restart] [--upstream [omp\|pi]] [--wait S] [--json]` | `mu update` on every remote or on NAME, then restart the agents that run the old build |
| `restart NAME ID\|--all\|--stale [--wait S] [--json]` | gracefully restart agents on NAME (`mu agent restart` there) |
| `stop NAME ID`, `cancel NAME ID`, `notify NAME ID TEXT\|-` | end an agent, cancel its turn, leave it a message |

`open` starts `mu --attach` with `MU_ATTACH_HELPER` set to `mu remote helper NAME ID`, so files the agent mentions, uploads and a job's ports work as in [Open, upload and ports](#open-upload-and-ports).

### Migrating from `mu-remote`

`mu-remote` and its plugin are gone, and the installer no longer links it.

- `mu-remote NAME` is `mu remote open NAME`; `list`, `check`, `new`, `connect`, `host`, `helper`, `rows`, `agents`, `status`, `update`, `restart`, `stop`, `cancel` and `notify` keep their names and meaning under `mu remote`.
- Copy only SSH hosts you trust. From `~/.config/mu-remote/config.toml` or `~/.config/mu-remote/profiles/NAME/config.toml`, copy the `[remote.NAME]` heading and only `host` and optional `state_key` to the corresponding mu config. Do not copy worker entries.
- Pod, custom and `local` adapters, the encrypted channel, workers, task launching and `install-adapter` have no replacement. Remove `launcher`, `launch` and `max_cost` from `[task]` (per-task `maxCost` still works) and `sources = [["mu-remote", "rows"]]` (or leave `sources` unset, which lists the `[remote.NAME]` remotes). For a pod, `mu --attach 'kubectl exec -i POD -- mu attach --stdio ID'` still works by hand.
- The new commands do not read `~/.config/mu-remote` or `~/.local/state/mu-remote`. Keep them while using older clients.

## Move a session

Use `/move devbox` to move an idle session to a trusted named remote, or `/move local` to bring it back. The client can also relay a move between two named remotes. Both hosts must run the same mu version and profile, and the destination needs model access. Use a remote that advertises a host connection and, for destinations, agent startup (a `[remote.NAME]` over ssh). An arbitrary `--attach` command is not a named remote. The iOS app can move an idle session between two of its saved direct SSH connections: it opens a `mu host --stdio` stream to each and relays the same `session_move` calls, so the hosts never connect to each other.

For a closed session use the full id:

```sh
mu move SESSION_ID devbox --attach
mu move SESSION_ID local --from devbox --attach
```

Without `--attach`, the destination agent stays running and the CLI prints a command to join it. `--json` prints the destination session row instead. The CLI starts the transfer without prompting.

**Check what you're sending.** A move copies the transcript, session files, referenced attachments, Git history reachable from HEAD, and staged, unstaged, and non-ignored untracked files. It does not copy profile settings, sign-ins, Git remotes, other refs, or ignored untracked files. Finish jobs before moving; running processes do not transfer. Encrypted session state, shallow clones, and submodules are unsupported. The combined encoded snapshot must fit in 512 MiB.

Each move creates a checkout under the destination profile's `workspaces/` and leaves the old checkout alone. After the destination agent starts, mu archives the source session in `archived-sessions/` under its profile. If a move fails, check for both a running agent and a saved session at the destination before retrying. An installed copy can remain even if the agent did not start. Do not resume both copies.

## Attach

```sh
mu --attach 'ssh devbox mu attach --stdio 3f2a'                  # join agent 3f2a on devbox
mu --attach 'kubectl exec -i agent-0 -- mu attach --stdio 3f2a'   # …or in a pod
mu --attach 'mu attach --stdio' --state-key ~/.ssh/work_ed25519   # this machine's only agent, unlocking it with that key
```

`mu attach --stdio [SESSION]` runs on the agent's machine: a raw pipe that copies lines between its stdin and stdout and the agent's socket (with no session it finds the one agent running in the current directory, `--socket PATH` names a socket). `mu --attach COMMAND` runs `COMMAND` under `sh -c` and speaks the protocol over its stdin and stdout; the command's stderr lines show as notices. When the command ends the UI stays up and runs it again.

The client and agent negotiate the highest [wire version](remote-contracts.md) both speak. If their ranges don't overlap, the connection is refused with a message naming which side needs an update. Display settings (`theme`, `notify`, `bell`, `hide_thinking_block`, `smooth_streaming`, the `[status]` levels) and composer history come from the client's own config and profile home; everything about models, keys, MCP servers, sessions and plugins is the agent's.

A client sees what it missed when it attaches: the stored conversation up to the turn in progress, that turn's events (up to 20 000 events or 16 MB; past that the oldest blocks are dropped with a notice), the latest status, jobs, queue and todo, and every question, approval, plan review or terminal request still waiting. Nothing rings until it is caught up.

When a question or an approval is answered, the agent tells the client: the TUI prints `answered on <host>: <answer>` (`allow once`, `deny`, the options picked) for every answer, its own as well as one given on another client, and closes the dialog if another client answered first. A client that attaches during the turn sees the line too. A plan review's line names the choice taken (`refine`, say), and a web setup's says `ready` or `not ready`.

- **Several devices.** Open the conversation on another device to read or send messages. Both devices see the same conversation. Commands run through one queue in the order the agent receives them. Disconnecting one device leaves the others connected. If an older agent only lets one device send, you can follow along live. Restart the agent on an updated host to send from both.
- **Observers.** A connection opened for monitoring can follow the conversation but cannot send prompts or change the session. A shell with `pty: true` accepts input from one terminal at a time. On a detached agent the first interactive connection handles it; if that connection leaves, the next one gets the open terminal.
- **Answers.** The first answer to a request wins and closes the other dialogs.
- **Attending.** A connection that `attend`s (the default; the TUI and the app do) says it notifies its user itself. While no connection attends, a question, an approval, a review or a web setup sets the owner record's `waiting`, and `[agent] notify_command` runs for it (and for the other events `[notify]` switches on, see [config](config.md)). A request nobody answers in `approval_timeout` is answered as before.
- **Hosted sessions.** A terminal running a session listens on `<profile home>/run/<id>.sock` while the session is open. `mu attach` finds it by directory. Connected devices can send messages and answer requests just as on a detached agent. Interactive shells stay in the original terminal.
- **Idle stop.** A detached agent stops after 10 idle minutes by default. A running turn, pending request, active background job, scheduled work or attached client keeps it alive. Set `[agent] idle_stop` to another duration or `"off"` to keep idle agents running. The session resumes like any other.
- **`/detach`** closes the client and leaves the agent running. `/quit` ends a detached agent. If you're attached to a live terminal session, disconnecting doesn't exit its original terminal. A plain `mu` answers `/detach` with `not attached`.
- **A lost connection** keeps the UI up, says `connection lost; reconnecting`, and runs the command again immediately, then after 1 s, 2 s, 4 s … up to 30 s. A connection that lasts at least 10 s resets the delay. When it connects, the screen is cleared and the conversation repainted from the agent's catch-up. Each failed attempt is one notice with its reason and the next delay. `/reconnect` does not wait out the delay: it cuts a pause or a hung attempt short and connects again now, and on a connection that looks fine it drops the link and joins afresh (for one that has silently died). Ctrl-C (twice) while reconnecting quits at once, even in the middle of an attempt; the agent keeps running, as with `/detach`, which also works while disconnected.
- **Dialogs opened before the loss** stay on screen after a reconnect and are not opened a second time for the same request. The catch-up lists the requests the agent still waits for; a dialog for any other one was answered elsewhere and is closed.

**Privacy of the stream.** mu does not encrypt it. The stream is unencrypted (plain JSON lines, or deflate-compressed frames when negotiated), so it is exactly as private as the command that carries it: an ssh connection or a `kubectl exec` hides it from the network, but a proxy or anything else in the path of a hand-typed `--attach` command sees all of it. That includes the lines that carry secrets: an API key you save with `/login` or `mu auth` from the client (`save_key`), a ChatGPT sign-in address you paste (`chatgpt_paste`), an MCP sign-in address you paste (`mcp_login_paste`) and the data key that unlocks a sealed agent (`state_unlock`, below). Use a command whose transport you trust for those, such as ssh, which `mu remote` uses. The agent's socket is private (mode 0600 in a 0700 directory), so a bridge that runs as the same user on the agent's machine and reaches the socket loses nothing by the move: whoever can open the socket can already read the agent's memory and `auth.json`.

### When nobody is attached

A tool approval or a question that comes up with no client is kept by the agent. At once, it sets `waiting` in its owner record (the Sessions tab and `mu agent list` show it) and runs `[agent] notify_command`, if set, under `sh -c` with the session id as `$1` and a one-line summary as `$2`. With `[agent] approval_timeout = N` (seconds; off by default) an approval still waiting after `N` seconds is answered as unavailable, so the model is told no one could approve the call, a question is cancelled, and the agent notes it in its log. `waiting` clears when the request is answered or a client attaches.

### Encrypted state

With `[agent] state_key = "ssh"` (or a key source, below) the agent keeps its credentials sealed at rest (`auth.json` and plugin secrets, see [Where your data goes](#where-your-data-goes)) under a data key stored only wrapped, in `<profile home>/keys/state.key`, for the SSH ed25519 public keys that may unlock it. There is no passphrase source and RSA keys are not supported (`ssh-keygen -t ed25519`). State encryption is on for a profile exactly when `keys/state.key` exists.

- **First attach.** An agent with `state_key = "ssh"` and no state key tells the first client that attaches: `the agent has no state key yet, so its credentials are not encrypted`, shows the public key from `<private key>.pub` (`--state-key`, default `~/.ssh/id_ed25519`) and asks `[y/N]` before the screen is drawn. On `y` the agent makes the data key, wraps it for that key, seals what was stored in the clear and removes the plaintext. Older snapshots of the volume keep the plaintext on copy-on-write storage. A client that cannot ask (no terminal) only says so, and the agent stays as it is. More recipients (a second laptop, a backup key) are added from an unlocked agent with the `state_add_recipient` host call and removed with `state_remove_recipient` (no command for them yet); removing one does not take back a data key it already unwrapped.
- **After a restart** the agent is *locked*: the data key was never on the volume. It starts and listens, `mu agent list --json` shows `"locked":true`, the Sessions tab shows `locked`, `waiting` is set in the owner record and `[agent] notify_command` runs once with `locked: attach to unlock`. A turn that needs a credential fails with `locked: attach to unlock`, and so does any read or write of `auth.json`. The model chosen at start is applied once the agent is unlocked.
- **Attaching to a locked agent** unlocks it before the screen is drawn: the client takes the wrapped keys the agent offers, decrypts the entry for its key with the private key file named by `--state-key` (ssh-agent cannot decrypt, so the file is read directly), asking for its passphrase on the terminal without echo (three tries) when it is encrypted, and returns the data key in a `state_unlock` host call that the agent zeroes after use (a few wrong keys per minute are tried at most). That call crosses the attach stream, so the data key is as private as the stream (see [Privacy of the stream](#attach)). A key that is not a recipient is refused with `… is not one of the keys that unlock it: the agent accepts SHA256:…`. A client that cannot unlock (no key file, no terminal, a wrong passphrase three times) still attaches, and the agent stays locked and says so.
- **A reconnect** to an agent that is still unlocked asks nothing. To one that restarted locked, a client whose key has no passphrase unlocks it again; one that needs a passphrase cannot ask with the UI up, and says to attach again.
- **Local subagents** started by an unlocked agent receive the data key through a private pipe, not in the task text, command line or environment. Each child checks it against the profile before using credentials.
- **Unattended agents.** `[agent] state_key_file = "/path"` or `state_key_command = "cmd"` give a 32-byte key (raw bytes, or 64 hex characters) read from the file or printed by the command at start (the file wins). The agent then makes its state key from it on the first start (this turns state encryption on) and opens it on every later one, so it restarts without a client; a wrong key is a start error. The trust is the source's: a key from a Kubernetes Secret is as exposed as that Secret and its backups, so use it only when the Secret store is protected at least as well as the volume. The keys are of one kind per profile: a profile made for SSH recipients refuses a key source.

Sealing is general: it works for any agent, on a laptop or a server.

## Sign-ins and your editor

`/login`, an MCP server's OAuth sign-in and the ChatGPT sign-in run on the agent's machine, because that is where the credentials go. Each is a flow in the composer, not a program on a terminal: the sign-in URL opens in your browser, and where the browser cannot reach the agent's loopback callback (ChatGPT listens on `127.0.0.1:1455`; an MCP server's callback port is its own), you paste the address your browser ends up at into the composer. Esc cancels. `$EDITOR` runs on your machine, on a private copy of a plan or memory file, and the changed text is written back to the agent's machine when the editor exits successfully. [Open and upload](#open-upload-and-ports) cover other files, and the ports a job listens on.

## Open, upload and ports

`/open PATH` shows you a file of the agent's machine without leaving the client: it copies it here (into a private temp directory, removed when mu exits) and runs `$EDITOR` on the copy when it is text, with the notice `opened a copy; changes are not sent back`, or hands it to the system's opener otherwise, refusing the extensions that would run (`app`, `exe`, `command`, …). A trailing `:N` or `:N-M` is dropped, `~`, a relative path and `local://` resolve on the agent's machine, and `/open` with no path lists files the agent's tools touched or its replies mentioned, including replayed replies. Mentioned paths are detected heuristically without checking existence. `/upload PATH…` goes the other way: it sends files of the client's machine to `<session local dir>/uploads/<8 hex>-<basename>` on the agent's machine and puts `local://uploads/…` in the composer, for the agent's tools to resolve as usual. Pasting a path that names an existing file here only adds a hint about `/upload`; nothing is sent unless you ask.

The bytes move through [`MU_ATTACH_HELPER`](remote-contracts.md#e-attach-helper-contract-1) when the program that started the client set it, and otherwise over the attach stream (32 MiB at most). The ports a `bash` job listens on arrive with its job: `o` in the [jobs panel](background-jobs.md#jobs-panel) forwards them here through the helper and opens the lowest, and they are taken back when the job ends or mu exits. Without a helper, mu says it cannot forward and prints the `ssh -L` line to run instead.

Replies in an attached client carry clickable URLs: `[display] hyperlinks` ([config.md](config.md)) writes them as OSC 8 links, which kitty, iTerm2, wezterm, foot, Ghostty and most others open on click. Under tmux, tell it the terminal handles them, with `set -as terminal-features ',*:hyperlinks'` (the `hyperlinks` feature is documented as "supports OSC 8 hyperlinks"). A terminal that ignores them shows plain text.

## Taking over a `-p` run

`t` in the Sessions tab and `/resume` on a session a `mu -p` still has work as locally: the agent stops the run after its current step, starts a second agent on its session, and your terminal shows a nested client of that agent (`mu --attach`, through a tunnel on the first connection) until you leave it. Quitting the nested client ends the second agent; `/detach` leaves it running (`mu agent list` shows it).

## For extension authors

A program that reaches other machines uses four contracts and nothing else of mu: the agent commands, the attach client, session sources (`[sessions] sources`) and the attach helper (`MU_ATTACH_HELPER`). Each is versioned, and `mu contracts` prints the numbers. They are specified in [remote-contracts.md](remote-contracts.md).

## Where your data goes

What mu itself moves between machines when you use these entry points:

| Data | Where | Until |
|---|---|---|
| The image blob store | Your profile home (and the agent's, for an agent): blobs no session references are removed after 30 days | See [usage.md](usage.md) |
| The attach stream | The command's transport, unencrypted (see [Privacy of the stream](#attach)) | The transport's own retention |

**What state encryption protects, and against whom.** The threat it covers is at *storage time*: someone who reads the volume without being the running agent (a volume snapshot or backup, a stolen disk, another tenant or a storage administrator reading the volume, a StorageClass that turns out not to be encrypted). With [state encryption](#encrypted-state) on, `auth.json` and plugin secrets are sealed under a data key that is on the volume only wrapped, for the public keys you chose, so a copy of the volume holds no credential in the clear. It does not cover the operator or root of the node *while the agent runs*: the agent holds the data key in memory, and so can anyone who can read its memory. Sessions, memory, history and artifacts stay readable on the volume (they are omp's format, opened by omp and plugin processes, and they hold code and transcripts). So this is defence in depth for the credentials, not a replacement for an encrypted StorageClass.

**Plugin secrets with state encryption on.** mu runs no omp and holds none of its files. A native plugin that needs to keep a credential asks mu for it through `core/secrets` (see the plugin calls in [DESIGN.md](../DESIGN.md#plugin--core-calls)): a key-value store under `<profile home>/secrets/plugin-<name>/`, one namespace per plugin that the plugin cannot choose. With state encryption on each value is sealed like `auth.json` and an agent that is locked answers `locked: attach to unlock`; with it off the files are plain, mode 0600. A gateway plugin keeps its credentials there when it stores them (`mu-gateway` seals omp's `agent.db` and loopback tokens this way, and says how in its README). MCP OAuth tokens are kept the same way, in the `mcp-oauth` namespace through `core/mcpSecret`. Sealed copies of omp's credentials that an earlier mu kept as `keys/omp-*.sealed` are moved once, at the first unlock, into the `gateway` plugin's namespace (`plugin-gateway`) and the old files removed. A login made outside mu (for example `mu-gateway login` on the agent) is imported into the sealed store only when no sealed copy exists yet; otherwise the sealed copy wins.

## Limits

- Terminal (`pty`) tool calls wait up to a minute for a client to size the terminal, then run without one.
- A session id or `--socket` path has to fit a Unix socket address (104 bytes on macOS).
- One agent per session: a second `mu agent --resume` on a session an agent has fails as any second opener does.
