# Using mu

## Your first session

1. [Install mu](../README.md#get-started) on the machine with the checkout. Run `mu` from the checkout in a terminal, or select the folder in the [desktop app](desktop-app.md#how-it-starts-attaches-and-quits-agents).
2. A new profile on that host asks what tools may do before the first task. Start with **Ask first** (`ask`) for approval before edits and commands that aren't classified as read-only. **Allow edits** (`edits`) allows ordinary project file edits but still asks for those commands. **Unrestricted** (`yolo`) is for trusted work where you don't want routine approvals. The explicit choice is saved for the profile; a `--permissions` flag still wins for this run. [Rules and limits](permissions.md) apply in every mode.
3. [Connect a provider](providers.md#connect-a-provider) if needed (`/login` in the terminal) and choose a model (`/model`). mu starts from an explicit selector or your saved default, not whichever provider you signed in to. In setup, choose a model for **this session only** or **save as default**. You can [preview imports](model-roles.md#import-settings-from-another-tool) from other tools or skip them. [MCP servers](mcp.md) are an optional, separate choice.
4. Send a short task: “Read README.md and tell me in two sentences what this project does. Don't change files or run commands.” If setup intervenes, finish it and send the draft once it's back in the composer. After the reply, you can [open the same session from another device](remote.md#continue-the-same-session-from-another-device).

Full first-run setup is for new profiles. An existing profile keeps its settings and gets help with a missing or unusable model rather than being asked to set up from scratch. Setup checks the selected route without sending a model prompt; the first real reply is what confirms it works. Scripts do not run the setup flow: for `mu -p` configure a default or pass `--model` explicitly.

### If setup gets stuck

- **`mu` not found or the wrong version starts:** Run `command -v mu` and `mu --version`. With the standard install, `export PATH="$HOME/.local/bin:$PATH"` puts the installed CLI first in this shell. Add it to the startup file your shell actually reads for a lasting fix. [Check non-interactive SSH separately](remote.md#check-ssh-and-the-host).
- **No model can be sent to:** Check `/login` and pick a listed model with `/model`. Check the account and model on the **agent's host and profile**, not just on the device you're typing on. `mu doctor` reports config, gateway and dependency problems on the host. A missing default is fine for a session-only choice, but to start new sessions on the same model, save it in setup or set `@default` with `/roles @default`.
- **Imported a model but cannot use it:** Imports don't copy OAuth or CLI logins. For Claude Code, Codex or Antigravity, install and sign in to that runtime on the host, or choose another model. For pi's imported Anthropic and OpenAI keys, check [chat routing](providers.md#importing-pis-endpoints-and-keys) before enabling paid API use. Use `/dependencies` for [optional tools](dependencies.md); no gateway is needed for native ChatGPT sign-in or a supported native API key.
- **Paused terminal setup:** Press Enter on an empty composer to resume. After setup, review the returned draft and press Enter to send it.

## Command-line reference

```
mu [--model SEL] [--thinking off|low|medium|high|xhigh|max|persistent] [--profile NAME] [--theme NAME] [--permissions ask|edits|yolo] [--context-limit max|reset] [-c] [--resume [ID|PATH]]
mu -p PROMPT [--agent NAME] [--max-cost USD] [--no-tools] [--output-schema JSON|PATH [--output-schema-mode strict|permissive]]
mu --acp
mu render-system [--print] [--model SEL] [--system-prompt-template FILE]
mu take <session|id>
mu session list [QUERY] [--archived|--all] [--json]
mu session open ID
mu session archive ID [--when-finished|--cancel]
mu session unarchive ID
mu session handoff ID --local
mu review [--base REF] [--plan FILE] [--focus TEXT] [--out FILE] [--markdown]
mu update [--check [--json]] [--tag TAG] [--force]
mu update --upstream [omp|pi]
mu migrate-profile NAME [--dry-run]
```

`SEL` is `provider/model[:level]` or `@role`. `-c` resumes the latest session for the directory; `--resume` takes a session id or path, or opens a picker. `--profile` picks a profile (sets `MU_PROFILE`; mu also reads `OMP_PROFILE`, then `PI_PROFILE`, when `MU_PROFILE` is not set, and the same name picks omp's profile directory under `~/.omp/profiles`); `--theme` overrides `[theme] source` for one run. Sessions are omp v3 JSONL under `<profile home>/sessions/` and open in omp.

## Git views (`git://`)

The agent's `read` tool shows the session's repository through read-only URLs:

- `git://status`: staged, unstaged, unmerged and untracked paths, plus ahead/behind counts if the branch has an upstream (`?untracked=no|normal|all`, `?path=`).
- `git://log[/<rev>|<a..b>]`: commits, 30 by default (`?limit=` up to 200, `?path=`, `?grep=` over messages).
- `git://diff[/staged|/unstaged|/<base>|/<a..b>|/<a...b>]`: per-file counts and the patch; `?stat=1` omits the patch, and repeated `?path=` parameters narrow the diff. Plain `git://diff` compares HEAD with the working tree, excluding untracked files. `/<base>` compares the merge base of `<base>` and HEAD with HEAD. Above 64 KiB, mu tries to save the patch to an `artifact://` file. Above 64 MiB, it omits the patch.
- `git://show/<rev>:<path>`: a file or directory at a commit (given by a branch, tag or commit ID), with the path from the repository root (`git://show/<rev>:` lists the root). Percent-encode `?` and `%` in paths.

Line selectors apply, as on a file. [Read permission rules](permissions.md#rules) apply to Git views, including directory listings and reports.

## Inspect the system prompt

`mu render-system` prints the system prompt mu assembles for a fresh interactive session in the current directory. Use `-p` or `--print` for the one-shot `mu -p` version, and `--model SEL` to select a model instead of the configured default. No session is saved or request sent to the model. The command can start configured plugins and MCP servers to gather their instructions; first-prompt hooks receive empty user text and no session file. For a CLI-backed model, the output shows mu's contribution, not the backend's own instructions.

- `--system-prompt-template FILE` replaces the bundled base template for this preview. It accepts mu's placeholders such as `{model}` and `{cwd}`; discovered context and mu's conditional sections are still added.
- `--no-project` omits context files and the nested-directory list. `--no-skills` omits the skills listing. `--no-rules` omits the separate rules from `RULES.md` and `APPEND_SYSTEM.md`.
- `--tool-prompts` shows the descriptions and parameter schemas of the tools mu offers, instead of the system prompt. Repeat `--tool NAME` to show only those tools. A name not offered in this run is an error.
- `--tokens` prints an approximate token count to stderr, leaving stdout unchanged.

If the [tool experiment](tool-experiment.md) assigns arms at random, each invocation previews one fresh assignment.

## Archiving sessions

A session is Active or Archived. Archiving files it away: it stops no process and deletes nothing. `mu session list` shows the Active sessions of every directory, newest first (`--archived` or `--all` for the others), each with its id, state (`needs you`, `idle`, `working`, `working (archive when finished)`, `archived` or `unavailable`), directory and title; `QUERY` keeps those whose id, title or directory contain every word; `--json` prints one row object per line. The first time a profile uses this, history that no process holds counts as Archived.

`ID` is a session id or a unique prefix of one. `mu session archive ID` is refused while the session works or waits for an answer. `--when-finished` archives a working session once its current work succeeds (an idle one is refused), and `--cancel` takes that back; a new message, a question or approval prompt, or a failed or stopped turn also drops it. `mu session unarchive ID` makes it Active again without starting an agent. These exit 0 when done, or when there is nothing to do because the session already is in that state, and 1 when refused, including `--cancel` with nothing pending. `archive` and `unarchive` are refused when run from an agent's tool call. `mu session open ID` opens it in the terminal UI without changing its state.

In the terminal UI, `/resume` and `mu session open` show a conversation that no process holds for reading only: nothing is locked or started, and `/archive` and `/unarchive` act on it. The first message takes the session and sends itself; if that fails, it comes back to the composer. Commands that need the running agent, and `!cmd`, ask for that message first. A session held by another process or a `-p` run is taken or refused as `mu --resume` does, and `mu --resume` itself, like a UI attached to a remote agent, takes the session at once.

## Handoff

In an idle session with a recorded request, `/handoff --local` starts a new session in the same directory and puts a brief in the composer for you to check, edit and send. It does not call a model. The brief clips long requests and keeps the first and the most recent requests that fit. It also lists tool outcome counts and file paths from tool arguments, but omits assistant replies, thinking, tool output, shell commands from tool calls, and image data. Reattach any needed images and check the files: a named write path does not mean the write succeeded. You can resume the original conversation, or print its brief without opening it with `mu session handoff ID --local`.

## Context limit

`/context limit max` uses the provider's maximum window for the active model, if known. If mu doesn't know the maximum, it reports that and keeps the existing window. In either case, `max` uses the default compaction reserve instead of the profile's [compaction thresholds](model-roles.md#models-toml). Longer inputs may cost more.

`/context limit reset` restores the usual window and compaction threshold. Both commands report the effective window and threshold. The choice is saved per model in the session and survives resuming it. New sessions and forks don't inherit it.

`--context-limit max|reset` applies the setting when opening a session in the terminal UI, `-p`, `mu agent` or `--acp`. With `--resume` and no ID, it applies to the session you pick. It makes `mu session open` resume immediately instead of opening a read-only view. For `--attach`, use `/context limit` after attaching.

## Stalled model requests

For an active HTTP model request (direct or through a gateway), F5 or Alt+R discards the partial reply and resends the request without re-running earlier tools or adding another prompt. During backoff the status shows the retry countdown. A completed reply keeps a note if the request retried. `/debug request` prints the latest request's phase and timings as they are at that moment.

## Profile home

Everything one profile's work produces lives in its profile home: `~/.mu` (`$MU_HOME`) without a profile, `~/.mu/profiles/<name>` under one. That covers sessions, their owner records and inbox, artifacts and `local://` files, image blobs, durable plans and deliveries, memory and the session search index, prompt history, the ghost-text corpus, cached MCP tool lists, the trusted `@`-import directories, API keys and model caches. The profile home is created with mode 0700, session files and `history.jsonl` with 0600; an older session file or history is tightened to 0600 the next time mu opens it for writing. Image blobs that no session, run record, inbox or delivery file in the profile references and that are more than 30 days old are removed at start-up, at most once a day (on a background thread, stamped in `blobs.gc`); a file that cannot be read skips that day's run. Profiles never see each other's: `-c`, `--resume`, `/plans` and the jobs panel show only the active profile's. Install-wide files stay in `~/.mu`: `bin/`, `plugins/`, `logs/`, `models/`, the shared `themes/` and the shared `config.toml`. Two of those a profile can add to: `<profile home>/config.toml` is merged over `~/.mu/config.toml` (tables key by key, any other value or an array replaces the shared one; what mu saves itself, a theme choice or an "everywhere" permission grant, goes to the profile's file), and a theme in `<profile home>/themes/` shadows one of the same name in `~/.mu/themes`.

Before this split, mu kept that state in `~/.mu` for every profile. `mu migrate-profile NAME` moves it into `NAME`'s profile home once: close every mu first (it refuses while a session in `~/.mu` is open), and `--dry-run` lists what would move. Where the profile already has a file of the same name, the profile's copy wins: identical files are dropped, prompt history is joined (older lines first) and any other clash stays in place and is reported (exit 1). Session headers, plans and deliveries name sessions by absolute path; those paths are rewritten to the new location so subagent and fork links survive.

Thinking levels are `off`, `low`, `medium`, `high`, `xhigh` and `max` (`minimal` is an alias for `low`). Models that advertise `persistent` also offer that mode (`∞` in the status line). Select it with `--thinking persistent`, `/thinking persistent` or a `:persistent` model suffix. See [thinking per provider](providers.md#thinking-per-provider) for how mu maps levels to model efforts.

`-p` runs one prompt and prints the answer. `--agent` runs it as a [custom agent](custom-agents.md); `--max-cost` aborts once the session has cost more than that many USD and always prints `mu: cost $X` to stderr. Exit codes, interrupting and taking over a `-p` run are in [Detached runs](detached-runs.md).

`--no-tools` disables all tools for `-p`, overriding a custom agent's tool list. With `--output-schema`, `yield` is the only tool it leaves enabled. The local Codex and Antigravity runtimes do not support `--no-tools`: mu cannot disable their native tools.

`--output-schema` makes the answer structured, for scripts. Its value is a [JSON Schema](https://json-schema.org) (the subset subagents' `outputSchema` takes: no `$ref`) or a JTD document, inline when it starts with `{`, otherwise a file path. The model submits the result with the `yield` tool, which `-p` then offers even when the agent's `tools` list is empty, and stdout is only the result as one line of JSON.

The model gets up to three schema-mismatch errors to correct. If the next result still mismatches, `--output-schema-mode strict` (the default) exits 4; `permissive` prints the result and warns on stderr. Six consecutive rejected `yield` calls (for example, calls missing both `data` and `error`) end the run in either mode. If an otherwise successful run ends without a result, mu asks once more. If it still has no result to print, stdout stays empty and it exits 4. An unreadable, invalid or empty (`{}`) schema exits 1 before the run starts.

```sh
mu -p 'How many TODOs are in src?' --output-schema '{"type":"object","required":["count"],"properties":{"count":{"type":"integer"}}}'
```

While a turn runs, Enter steers (the message is delivered after the current tool call), Ctrl+Q queues a follow-up, and Esc [aborts](keys.md) and returns queued text to the composer. After a failed or aborted turn, `/retry` resends the request as it was without recording the prompt a second time. A withdrawn prompt must be sent from the composer instead.

When the model asks for several tools in one message, calls that only read and need no approval run at the same time (at most 8): `read`, `grep`, `glob`, `present`, `bash` lines made only of read-only commands (no `cd`, assignment, redirect, `pty` or `async`), and plugin tools whose manifest says `tier = "read"`. Anything else (a write, a call that asks for approval or is denied, `task`, `ask`, `chart`, `web_search`, `todo`) waits for the calls before it, runs alone, and the calls after it wait for it. Start and end events and the results follow the order of the calls whatever order they finish in, `tool_call` hooks still run call by call in that order, and Esc aborts every call in flight. In a headless run (no background jobs) `bash` lines share one shell and still run one at a time.

The agent can show charts (`chart`) and images or illustrated reports (`present`) without waiting for an answer. On mobile and desktop they stay in the conversation when you fold the work. The terminal shows charts and a text description of presented files. Headless runs, subagents and ACP clients do not get these tools.

- `chart` draws a line, scatter, time, bar or spark chart. In the terminal it uses the width at the time the result arrives (up to 100 columns).
- `present` takes up to eight titled files with optional captions: PNG, JPEG, GIF or WebP images (5 MiB and 40 megapixels each) or Markdown reports (1 MiB each). mu saves a snapshot so later edits don’t change what you see on replay. On mobile, previews use thumbnails; opening an image loads the original.
- To include a figure, put `![caption](chart.png)` in a plain paragraph, using a path relative to the report. mu includes up to six images per report and twelve per call. Files follow `read` permissions. An embedded image that needs approval is skipped; the agent can present it separately. Reports never fetch external images.

The model links a pull request to the session with the `pr_link` tool (a PR URL or `owner/repo#N`; `unlink: true` removes it). A `gh pr create` that the session's shell runs links its PR on its own. A session keeps its 64 most recent links. The links are kept in a small file next to the session file (`<session>.prs.json`, with the repository `origin` points at) and shown in the status; the tool needs no approval and does no network call. `[github] enabled = false` turns this off, and `[github] draft = true` tells the model to open the PRs it creates as drafts (see [config](config.md)).

A prompt can also be sent later, without staying at the keyboard: `/schedule 10m <prompt>` (see [Scheduled prompts](schedule.md)).

Ctrl+C only exits: the first press says so and changes nothing else, and the second exits mu whatever is on screen (a running turn, a panel, a wizard, an embedded terminal). Esc is what backs out of those, one screen at a time, and in an embedded terminal it kills the command instead of being typed into it.

Shift+Enter inserts a newline only in terminals with the kitty keyboard protocol. In tmux and other terminals, use Ctrl+J or Alt+Enter.

Type `!command` to run a shell command and share its output with the agent, or `!!command` to leave its output out of context. Pasted commands are messages. Multiline pastes appear as a single marker. A paste over 2,000 lines is saved in a private session file on the **agent's host** when you send, and the prompt gets a file reference. Older hosts keep the text inline. Set `[paste] auto_file_threshold` in the [host config](config.md) to change the limit (`0` disables it).

Assistant replies format GitHub callouts, diff fences, and source and commit references. Terminal file links open local files. For a remote file, use `/open <file:line>` to open a copy; desktop and mobile can open at the referenced line.

The shortcuts named here and elsewhere are defaults: every one can be rebound in `[keys]` of `config.toml` (see [Key bindings](keys.md)).

On Linux, `bash` subprocesses and their descendants get an `oom_score_adj` of 1000 so the kernel prefers them over mu when it runs out of memory. Builtins run inside mu and are not covered. The system prompt includes detected cgroup memory and CPU limits below the system totals.

File tools (`read`, `write`, `edit`, `grep`, `glob`) resolve relative paths against the session's directory, not against wherever a `cd` in `bash` has moved the shell. When the shell is elsewhere and a call used a relative path, the result ends with a note naming both directories, so a mistaken edit shows on the first call. `read` takes ranges inline in `path` (`a.rs:10-20`). It also accepts range arguments such as `offset`/`limit` and `start_line`/`end_line`, but rejects invalid ranges or arguments that disagree. `raw: true` is equivalent to the `:raw` suffix. See [configuration](config.md) for the `edit` format. In `sloppy` mode, a line that starts with `@@:` but is not a header, such as `@@:replace` or `@@:find all`, is refused instead of being written into the file. An `@@:before` or `@@:after` whose body repeats its `@@:find` lines (the find is only the anchor) is refused too, unless the anchor is under 8 characters. The persistent shell keeps `export`s between `bash` calls, so a call that sets or changes an exported variable ends with a reminder naming it (never its value).

Besides the built-in slash commands, mu-native project custom agents are in `.mu/agents`, and profile agents are in `<profileHome>/agents`; project MCP config is `.mu/mcp.json` and user MCP config is `<profileHome>/mcp.json`. Existing `.omp` and pi sources remain readable but mu writes only its own config files. Prompt templates from `.mu/commands`, `.omp/commands`, `<profileHome>/commands`, `<ompAgentDir>/commands`, `.claude/commands`, `.omp/prompts`, pi's `.pi/prompts` and `~/.pi/agent/prompts`, and the harness-neutral `.agent/commands` and `.agents/commands` (in the project and in `~`) run as slash commands, and skills as `/skill:<name>`. On a name clash the earlier directory in that list wins. A pi template keeps pi's argument syntax: `"…"` or `'…'` quoting where an argument starts, `$10`, `${1:-default}`, `${@:-default}`, `${@:N}` and `${@:N:L}` (other templates take `$1`..`$9`, `$@`, `$ARGUMENTS` and double quotes).

In an interactive session the agent can offer to archive the session once its work is done (the `archive` tool); you decide. A skill or command of your own (in your home directory or mu profile, not in a project) with `grants: archive` in its front matter lets the agent archive the session itself when you invoke it as `/name` or `/skill:name`. The grant lasts for that request only: a question or approval prompt, a new message or a failed turn ends it. Scheduled prompts, `mu notify` messages and skills the agent reads on its own never grant it.

pi's files are read next to omp's, live: `~/.pi/agent` (or `$PI_CODING_AGENT_DIR`; read once when omp's agent directory is the same one) and the project's `.pi/`. They add `AGENTS.override.md` (which replaces `AGENTS.md` and `CLAUDE.md` in its directory; pi's global `AGENTS.md` follows omp's), `skills/` (searched recursively, unlike omp's one level; frontmatter `disable-model-invocation: true` hides a skill from the model), `prompts/` and `APPEND_SYSTEM.md` (global and project, kept as rules on every request, like omp's `RULES.md`), and `mcp.json` ([MCP](mcp.md)). Skills, prompts and rules from the project's `.pi/` need no trust, like `.omp/`; its `mcp.json` does. Not read: `SYSTEM.md` (mu has its own system prompt), `settings.json` resource lists (`skills`, `prompts`, `extensions`, `packages`), extensions and themes. `mu models import` copies pi's models, keys and display settings once; a pi session opens by path (`mu --resume <file>`), as an omp one does.

Context files (`AGENTS.md`, `CLAUDE.md`) can pull in other files with `@path` (relative to the importing file, `~/…` or absolute) outside code spans and fences, up to 5 levels deep. An import is read only if it is a regular file of at most 256 KiB under the project (the session's directory or the directory of the context file), `~/.omp`, `$MU_HOME`, the agent directory or a directory you have [trusted](#trusted-import-directories); the path is resolved through symlinks first, so a link out of those directories does not count. Anything else (`@~/.ssh/id_ed25519`, `@../other-repo/x.md`, a FIFO, a device) is not read: the text carries a `[@-import … skipped: reason]` line and mu shows a warning. Imported text goes to the provider after the same secret redaction as everything else (see [secrets](secrets.md)).

### Trusted import directories

An import that lies outside those directories is skipped, and mu offers to trust the directory the file is in. At startup the terminal UI opens **Allow context files to import from outside the project?**, listing each context file, the file it imports and the directory to trust. **Trust** allows every file under that directory (symlinks resolved, so a link out of it is still refused), for any context file that imports from there; **Not now** leaves the imports skipped. When another dialog is open, or after a `/cd` into a directory whose files import from outside, mu shows a notice instead.

- `/context` (or `/context list`) lists the trusted directories.
- `/context trust [DIR]` trusts `DIR`; without one it trusts the directories of the imports refused now. The session reads its context files again, so the import takes effect at once.
- `/context untrust DIR` removes a directory.

The list is `<profile home>/context/trusted.json`, an array of canonical directory paths. An entry whose directory no longer exists is ignored. `/`, your home directory and any directory that contains it (which would take in `~/.ssh`) cannot be trusted; trust a narrower directory such as `~/code/notes`. The desktop app offers the trust at start and has the same `/context` ([desktop app](desktop-app.md)).

`/usage` opens the current profile's usage panel without an active session. **Limits** shows cached account quotas while mu refreshes them from the gateway, Antigravity, Codex and Claude Code. Claude Code reports its own plan limits independently of the gateway login. If the gateway stops reporting limits for all accounts, mu warns and keeps the previous gateway limits. For a native ChatGPT sign-in, see [ChatGPT Settings → Usage](https://chatgpt.com/settings/usage); mu does not fetch limits for that sign-in.

**Cost** and **Tokens** combine recorded usage from this computer and remote hosts that report usage for the same profile. A model shows — for cost if all its replies are unpriced. Errors from hosts mu discovers appear alongside the available data.

In **Tokens**, **Total input** includes uncached input, cache reads and cache writes, both in the overview and for each model. The cache columns are part of total input, not additional tokens. Total tokens (including the chart) are total input plus output. Cache hit rate is cache reads divided by total input; it is unavailable when no input was recorded.

Use **l**, **c**, **t**, or **Tab** to switch tabs, **1–4** to select 24h, 7d, 30d, or 90d, **r** to refresh, and **Esc** to close. Scroll with the arrow keys or **j**/**k**.

`/refresh` (or `/refresh status`) refreshes Git status and requests the active model's limits from its gateway or local CLI (Antigravity, Codex or Claude Code) without starting a model turn. Quota updates arrive asynchronously; native API models do not use gateway quota. During a turn the refresh is queued until the turn finishes.

`/copy` opens a picker of recent replies, code blocks and bash commands; `/copy code`, `/copy cmd` and `/copy link` copy the latest one directly. `/copy local` copies the path of the session's `local://` directory (creating it first, so you can `cd` there before anything is written); `/session` prints that path too. Under tmux the text goes through `tmux load-buffer -w`; otherwise via OSC 52, plus `wl-copy`/`xclip` when a local display exists.

`/memory` opens the memory picker: the user's memory file, this repository's, each note, and the history. Enter on a file opens it in `$VISUAL` or `$EDITOR`. Enter on the history lists the last 50 commits; Enter on one shows its message and diff in the transcript, and `r` reverts it. The history is only there when git is installed and memory has been written. `/memory` waits for a running turn to finish.

Kitty-compatible terminals can show inline prompt images and tool results. Set `PI_NO_KITTY_FILES=1` to send the image directly to the terminal instead of using a private temporary file on the same machine.

Images: paste an image file path, run `/image <path>`, press Ctrl+V (reads `wl-paste`/`xclip`), or paste an image from the terminal clipboard when it supports kitty's OSC 5522 (not inside tmux, which implements none of that protocol: mu leaves the mode off there and a paste arrives as ordinary text, so use Ctrl+V or `/image <path>`). PNG, JPEG, GIF and WebP up to 5 MB; no resizing.

`/open <path>` shows a file the agent mentioned: text opens in `$VISUAL`/`$EDITOR` on a copy (changes are not sent back), anything else goes to the system's opener, and extensions that would run (`exe`, `command`, `app`, …) are refused with the copy's path. `/open` with no path picks from files the agent's tools touched or its replies mentioned. Mentioned paths are detected heuristically, without checking whether they exist. When attached, the path is the agent's and the copy lands here; locally it is an ordinary read.

`/upload <path>…` sends files from this machine to the agent's, when the agent runs on another one: each lands in `<session local dir>/uploads/` with a random prefix, and its `local://uploads/…` name goes into the composer. Pasting a path that names a local file only suggests it; nothing is sent without the command. See [remote use](remote.md#open-upload-and-ports).
