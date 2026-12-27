# Config

`~/.mu/config.toml` is optional, and so is every key in it. Changes to `config.toml` and `models.toml` are watched on disk and reload automatically in running TUI, `mu agent` and desktop app sessions (and `/reload` forces an immediate reload); malformed files are rejected with a warning while keeping the previous config, and settings that cannot be hot-swapped (such as `[agent] state_key`) warn that they need a restart. Under a [profile](usage.md#profile-home) (`--profile`, `MU_PROFILE`) `~/.mu/profiles/<name>/config.toml` is merged over it: a table is merged key by key, any other value (an array included) replaces the shared one, and what mu saves itself (`/theme`, an "everywhere" permission grant) is written to the profile's file. A file that does not parse is skipped with a warning naming it. The values below are the defaults. Model roles, [rate-limit failover](model-roles.md#rate-limit-failover), per-model limits and compaction thresholds live in [`models.toml`](model-roles.md#models-toml), not here; a `[compaction]` table left in `config.toml` is no longer read and warns at startup.

```toml
[theme]
source = "tokyo-night"  # default; or "terminal" (follow your terminal's palette), "omarchy", a bundled or ~/.mu/themes name, or a colors.toml path
# accent = "blue"     # palette key or "#rrggbb"
cards = "filled"      # or "outline"

# [keys.chat]         # rebind any shortcut: action = "ctrl+t" or ["ctrl+t", "f5"]; see keys.md
# toggle_thinking = "f5"

[predict]
enabled = true
threshold = 0.3       # minimum confidence for ghost text; 0.15 saves a few more keystrokes but shows about 55% more wrong ghosts
engine = "ngram"     # or "smollm" (opt-in, see ghost-text.md); any other value warns and means "ngram"
threads = 4          # CPU threads for SmolLM; 0 = all cores. Linux only: macOS runs SmolLM on the GPU
other_histories = true  # also learn from omp's history.db and Claude Code's history.jsonl (read-only); false = mu's own history only

[ask]
nudge = true         # when a turn ends with a decision question in prose, remind the model to use `ask` instead

[edit]
mode = "sloppy"       # find/replace by text; or "hashline": edits by line number under the tag `read` prints

[retry]               # waiting out a provider's Retry-After (a 429, mostly); a request is retried when either holds
max_wait = "2m"       # Retry-After up to this: "90s", "30m", "2h", "1d", "1h30m". Longer fails at once
# context_below = 50  # or the context is less than this percent full (default: off)
max_attempts = 5     # attempts per request, retries included: 1 to 20; any other value warns and means 5
# [retry.providers.anthropic]   # both keys again, for one provider
# max_wait = "3h"
# context_below = 60

[status]              # the footer is mu's own layout (omp's `statusLine` is not read); these set when its context share turns yellow (warn) or red (err); a level is reached at its percent of the window or its token count, whichever is lower
warn_percent = 50
warn_tokens = 270000
err_percent = 70
err_tokens = 500000
# wrap = false        # true: a footer too wide for the terminal flows onto more lines instead of dropping segments from its end

# [autocompact]       # compact a session idle this long since its last reply (waiting for a prompt, or blocked on a tool/wait), across all providers and subagents. Unset or "off" disables it
# after_idle = "4m"            # pick less than the provider's prompt cache lifetime, so the summary is made while the cache is warm; a deadline missed by more than a minute (the machine slept) is skipped, never made up at the next request
# min_tokens = 200000          # only a context of more than this many tokens is compacted; smaller ones are left to expire

# [paste]              # set on the agent's host
# auto_file_threshold = 2000   # replace pastes above this line count with a private session file reference on send; 0 keeps all pastes inline

# [providers]
# cache_retention = "short"  # OpenAI-compatible requests: side calls share the conversation's cache route by default.
# "none" isolates side calls and omits explicit Responses cache fields on direct requests.
# "long" requests 12 h (vs 30 min) for the shared tools and static system prompt on OpenAI GPT-5.6+ with an API key.

# [providers.anthropic]
# dump_refusals = false    # save refused Anthropic Messages requests, partial replies and event timing to $MU_HOME/logs/refusals/ (shared by profiles)
#                         # on save, prune logs older than 7 days or over a 64 MiB budget, keeping the new file. Logs can contain conversation text despite redaction

# [images]             # leave old images out of requests as needed, but keep them in history. Omissions last until compaction or cache expiry, per model
# eviction_step = 25   # omit images in steps of this percent of the limit to preserve the cached prefix. 0 omits only the excess. Applies to provider API requests, not external runtimes

[permissions]
mode = "yolo"          # ask | edits | yolo; new-profile setup saves a choice (see permissions.md); --permissions overrides it for one run
readonly_bash = true   # the built-in read-only command set counts as reading; false makes every bash call ask unless a rule allows it

# [permissions.rules]  # tool-name globs, or pattern tables for bash, write, edit, read, grep, glob and fetch
# bash = { "cargo test *" = "allow", "git push *" = "deny" }
# "mcp__github_*" = "allow"

[bell]                # the alias of [notify] below, for existing settings: `attention` is `request` and `turn_end` is `turn_end`. Ignored when [notify] is set. What rings the terminal (BEL, plus a toast in some terminals; see detached-runs.md); omp's `completion: {notify: off}` silences both
turn_end = true       # a turn you typed ends with no background command or subagent running
attention = true      # a running turn asks you something or needs an approval or plan review, or a pty command waits for keyboard input, whoever started it

# [notify]              # one switch per event that notifies: the TUI rings the terminal, the app posts an OS notification. Without this table [bell] sets request and turn_end; with it, [bell] is ignored (a warning says so). omp's `completion: {notify: off}` silences all of them
# request = true        # a running turn needs you: a question, an approval, a plan review or web setup
# turn_end = true       # a turn you typed ends with no background command or subagent running
# turn_failed = false   # a turn ends on a fatal error (while this is off, a failed turn rings as a turn end)
# job_done = false      # a background job or subagent finishes
# locked = false        # an agent's state is sealed and needs unlocking (no UI sends this notice yet)
# PR switches notify in the desktop app and ring the terminal, not notify_command.
# pr_checks_failed = true  # a watched open or draft pull request's checks start failing
# pr_review = true         # a watched open or draft pull request becomes approved or has changes requested
# pr_merged = false        # a watched pull request is merged

# [display]
# hide_thinking_block = false  # hide the model's thinking blocks; unset follows omp's `hideThinkingBlock` in the terminal, and folds thinking to its marker in the desktop app. `mu models import --from pi` sets it from pi's setting
# hyperlinks = true           # write URLs in replies as OSC 8 links your terminal opens on click (see remote.md#open-upload-and-ports for tmux)
# smooth_streaming = true     # reveal streamed text at a steady pace; unset follows omp's `display.smoothStreaming`
# fold = "folded"             # "folded" (default) or "expanded": where tool cards, thinking and job rows start; Ctrl+O still toggles them all
# bash_tail = 10              # the last lines of a bash card's output (a running one shows this many too)
# stream_tail = 12            # the last lines of a `write` or `edit` call's body while it streams
# text_cut = 10               # the lines of a plain text result
# error_lines = 10            # the lines of an error
# job_tail = 8                # the last lines of a bash job's output under its row in the jobs list
# diff_cut = 40               # the rows of a diff

# [display.usage]             # host setting for usage lines in the transcript
# enabled = true
# items = ["turn.time", "turn.tokens", "turn.cost"]  # default: e.g. "4.0s · 3K tok · $0.02 this turn"
#                             # for per-request lines: "request.stamp" (end time), "request.delta" (since prompt), "request.duration",
#                             # "request.input", "request.output", "request.cache" (tokens), "request.ttft" (time to first output), "request.cost", "request.rate" (tok/s)
#                             # duration, ttft and rate require timing data from a request made by mu

# [gui]                       # the desktop app's agent list (left bar) and its number keys
# agent_group = "none"        # "none" (default): one list of sessions, newest activity first; "project": folders by project, with "Show more" after project_rows
# agent_list = "all"          # "all" (default), "live" (no ended sessions), "tab" (the agents the tab's tiles show) or "project" (the focused session's project)
# project_rows = 5            # with agent_group = "project": agents a folder lists before its "Show more" row; 0 lists them all
# jump_counts = "shown"       # what Cmd+1…9 (Ctrl+Shift+1…9 on Linux) counts: "shown", the rows the list draws, or "on_screen", only those scrolled into view
# number_hints = true         # show each agent's number while that modifier is held
# shortcut_hints = true       # show the primary keyboard shortcut beside buttons, tabs, menu rows and in the status bar
# open_session = "fit"        # where a session opened from the list, the palette or the number keys goes: "fit" (a new column beside the others while each stays min_tile_width wide, else a new tab), "replace" (the focused tile), "split" (a split of the focused tile) or "tab" (a new tab); a session a tile already shows is focused instead
# close_agent = "ask"         # closing the last tile of a listed idle agent: "ask" (default), "keep" it running, or "stop" it; busy agents keep running
# close_tile_on_stop = true   # Stop Agent also closes the agent's tile; false keeps the tile
# ask_layout = "tile"         # where an ask option's artifact (an image, a document or a page) is shown: "tile" (it fills the session's tile, with the question under it) or "beside" (a pane beside the session's tile that follows the highlighted option)
# min_tile_width = 500        # with open_session = "fit": the narrowest a tile may get, in points (at least 200 in Settings)
# keyboard = "mac"            # Linux desktop shortcuts: "mac" (Super is Command) or "native" (Linux); restart to change
# zoom = 100                  # the size of the profile's desktop-app windows in percent, 50 to 300; Cmd+= / Cmd+- (Ctrl+Shift+= / Ctrl+Shift+- on Linux) step it by 10 and save it here

[mcp]
lifetime = "session"  # MCP server processes: "session", "idle:10m" or "call"

# [gateway]
# plugin = "gateway-pi"  # the installed plugin that serves as the gateway; unset, the only plugin whose backend (omp or pi) is installed in `~/.mu/bin`; with several and none named, no gateway is used (`mu dependencies activate omp` writes the choice). A name that is not loaded, or has no `provider = "gateway"`, is an error; MU_GATEWAY_URL and MU_GATEWAY_TOKEN still bypass it

# [claude]               # local Claude Code CLI runtime (`claude-code/<alias-or-id>` models, requires claude >= 2.1.332)
# enabled = true         # false hides claude-code/* models and disables probing/spawning
# command = "claude"     # executable path or program name on PATH (relative paths with separators resolve against mu's config dir)
# config_dir = "~/.claude"  # optional CLAUDE_CONFIG_DIR override; unset inherits the environment or CLI default

# [antigravity]          # local Antigravity CLI ACP runtime (`antigravity/<model>` models)
# enabled = true         # false hides antigravity/* models and disables probing/spawning
# command = "antigravity" # executable path or program name on PATH (unset searches `antigravity` then `agy`)
# gemini_dir = "~/.gemini" # optional --gemini-dir override
# app_data_dir = "antigravity-acp" # optional --app-data-dir relative directory name (must not be absolute)

# [codex]                # local Codex CLI app-server runtime (`codex/<model>` models)
# enabled = true         # false hides codex/* models and disables probing/spawning
# command = "codex"      # executable path or program name on PATH (unset searches `codex`)

[task]                # a subagent's soft request budget: cross it and it is told to wrap up, at 1.5x it is stopped and asked for what it has, and five requests later the run ends; 0 turns the guard off
soft_request_budget = 200  # a scout is capped at 100 however high this is
budget_notice = true       # the wrap-up notice at the budget
running_notice = "30m"     # how often to update the parent on running background subagents; "off" disables notices
prompt_cache_fanout = false  # OpenAI GPT-5.6+ with an API key: subagents with a matching cache prefix wait for the first request to produce output before sending theirs
# agent_mcp = { task = ["linear"] }  # per agent name, replaces the agent file's `mcp:` or the built-in default; scouts default to none (custom-agents.md#mcp-servers)

# [agent]                # `mu agent` with no client attached (see remote.md#when-nobody-is-attached)
# notify_command = "notify-send \"mu $1\" \"$2\""  # run under sh -c when a question or approval starts waiting; $1 is the session id, $2 a one-line summary
# approval_timeout = 0   # seconds after which a waiting approval is answered "unavailable" (a question is cancelled); 0 waits for ever
# idle_stop = "10m"      # stop an idle agent when no connection keeps it alive; "off" disables this, overriding a shared default
# state_key = "off"      # "ssh": seal auth.json and plugin secrets under a key a client unlocks with its SSH ed25519 key (see remote.md#encrypted-state)
# state_key_file = "/run/secrets/state-key"  # unattended instead: a 32-byte key (raw or 64 hex characters) read at start; implies encryption, wins over the command
# state_key_command = "cat /run/secrets/state-key"  # the same, printed by a command run under sh -c

# [experiment]           # the tool-set A/B test (see tool-experiment.md)
# tools = "off"          # "random": each new session gets the control or the shell arm; "control" or "shell": every new session gets that arm

# [sessions]             # the Sessions tab, beside this machine's (see remote-contracts.md#d-session-sources-contract-2)
# sources = [["mu", "remote", "rows"]]  # commands that print other machines' agents as JSON lines: id, cwd, started, title, client, waiting, host, hint, attach, helper, state_key. Unset, it is `mu remote rows` (the `[remote.NAME]` tables below); any list, `[]` included, replaces that

# [remote.devbox]        # a machine reached over ssh (see remote.md#named-remotes); listing it trusts it
# host = "devbox"        # required: an ssh alias (ssh's own config does the rest)
# state_key = "~/.ssh/id_ed25519"  # the SSH ed25519 private key that unlocks a sealed agent there; this is the default

[cwd]
restore = true        # /new goes back to the directory mu started in after /cd or the model's set_cwd, and quitting records it as the session's last directory (so `--resume` from there starts where the run began); false leaves both where they were

[github]
enabled = true        # GitHub pull request features (needs GH_TOKEN, GITHUB_TOKEN or `gh auth login`); false turns them all off, and the model no longer gets `pr_link`
draft = false         # true tells the agent to open the PRs it creates as drafts

[update]
check = true          # daily release check at startup

[secrets]
env = []              # extra environment variables whose values count as secrets (redaction is always on; see secrets.md)

[memory]
review = true         # review sessions in the background and save what is worth keeping (see memory.md)
user_cap = 1500       # characters in user.md
project_cap = 4000    # characters in a repository's memory.md
```

`/theme` opens a picker of the bundled palettes, your `~/.mu/themes/*.toml` (and the profile's own `themes/*.toml`, which shadow them), `terminal`, and `omarchy` when its colours file exists, each tagged dark or light. The screen takes the highlighted theme as you move (the picker, composer and status line recolour; output already printed keeps its colours), Esc puts the old one back, and Enter keeps it and writes `[theme] source` to `config.toml`, leaving its comments and other keys alone. `/theme <name>` does the same without the picker. `terminal` reads the terminal's colours once, at start-up, so it can be previewed only when it was the theme then; chosen from another theme it is saved and takes effect on the next start. `--theme` still overrides the saved source for a run. `mu models import --from pi` also writes `[theme] source` from pi's `theme` (`dark` is `tokyo-night`, `light` is `catppuccin-latte`, `system` is `terminal`) unless one is set.
