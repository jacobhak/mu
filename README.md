# mu

**A personal coding agent that runs where your code lives.**

Work with the same agents from your desktop, terminal, iPhone or iPad. You choose the machines and the [models](docs/providers.md).

![mu showing two sessions side by side on desktop, a sync fix and passing tests in the terminal, and agents grouped by status on iPhone](assets/mu-workspace.png)

- **[Keyboard-first GUI](docs/desktop-app.md)** for macOS and Linux.
- **[`ask` tool that models actually use](docs/desktop-app.md#answering-questions).**
- **[Terminal](docs/usage.md).** Work interactively in your checkout, attach to an agent over SSH or run mu from a script.
- **[iPhone and iPad](ios/README.md).** Start an agent on your dev box, inspect a diff and ask for changes. On iPad, open two sessions side by side.

## Get started

Install the **desktop app and CLI** on Linux x86_64 or Apple Silicon macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/jacobhak/mu/main/scripts/install.sh | bash -s -- --gui
```

For **just the CLI**, including on a remote development machine:

```sh
curl -fsSL https://raw.githubusercontent.com/jacobhak/mu/main/scripts/install.sh | bash
```

Open mu in a checkout: choose its folder in the desktop app, or `cd` there and run `mu` in a terminal. On a new profile, follow setup: choose **Ask first** to start, sign in to a provider, then pick a model. You can use it for this session only or save it as the default. Skip optional imports for now. Try a short, read-only task:

> Read README.md and tell me in two sentences what this project does. Don't change files or run commands.

A reply about the project means your first session is working. See [first-session setup and troubleshooting](docs/usage.md#your-first-session) if you get stuck.

On **iPhone or iPad** (iOS or iPadOS 26+), [sideload the app](ios/README.md#run-on-a-device) and tap **Explore sample workspace** to try mu offline, without a host or model account.

## Keep working across devices

Leave your first session open. From another device, connect to the **same host, SSH account and mu profile**, then open the same conversation in the agent list. On iPhone or iPad, use [Set up a new host](ios/README.md#set-up-a-host-for-ssh) to connect directly over SSH. From desktop, use **Add Remote…** in the [host picker](docs/desktop-app.md#how-it-starts-attaches-and-quits-agents) to find detached agents on that host. Try sending a follow-up that refers to the first reply. Both clients can see the conversation; the checkout, tools and sign-ins stay on the host.

For work that should outlast closing a terminal or disconnecting a laptop, run a [detached agent on a host that stays on](docs/remote.md#continue-the-same-session-from-another-device). When attached to that agent from a terminal, `/detach` leaves it running; `/quit` ends it. Attaching is not a transfer: use [`/move`](docs/remote.md#move-a-session) only when you want work to continue on a different host.

## Work in parallel

While one agent investigates a flaky test, another can review a pull request in a separate checkout. Within a session, mu can also delegate parts of a task to subagents and run commands in the background. Press `Alt+J` to [check jobs and other sessions](docs/background-jobs.md).

You decide when to step in:

- **Review a plan later.** [Park a plan](docs/durable-plans.md) and reopen it in another session. mu tells you which files have changed since it was written. Approve it there, or use `/deliver` to have mu implement, review and commit it in a separate Git worktree.
- **Reply point by point.** Press `Ctrl+R` to [pick sentences, list items or lines of code](docs/reply-picker.md) from the last reply and quote them in your answer.
- **Set boundaries.** Choose [which tool calls need approval](docs/permissions.md), or define a [mode](docs/modes.md) in Markdown with its own instructions, model and allowed tools.

## Choose your models

Sign in with ChatGPT, use an Anthropic, OpenAI or Baseten API key, or connect a custom endpoint. Claude Code, Codex and Antigravity use their own CLIs. An optional [gateway](docs/providers.md#gateway-plugins) supports other providers.

Use one model throughout or assign [different models](docs/model-roles.md) to planning, research and code review.

## Lightweight by design

mu keeps the agent loop, terminal UI and built-in tools in one Rust binary. Web search, memory and prediction start on demand and exit when idle. Sessions can share a model gateway, and direct API keys and ChatGPT sign-in need none. Large tool outputs and images go to disk.

See the [memory measurements](BENCHMARKS.md) and [design notes](DESIGN.md) for what each session costs and what's shared.

## Status

mu is experimental and changing quickly. Each release is a build of `main`, tagged `mu-YYYYMMDD-<sha>`. Config, flags and plugin interfaces can change without notice. Issues and PRs are welcome but may go unanswered.

## Installation details

The installer verifies the download against the release's checksums and, where available, its build attestation. It puts `mu`, `mu-gateway` and the plugins under `~/.mu` and links `mu` and `mu-gateway` into `~/.local/bin`. A private fork needs an authenticated `gh` for `install.sh` and `mu update`.

To install a specific release, set `TAG` to the [release tag](https://github.com/jacobhak/mu/releases). Alternatively, build from a checkout:

```sh
curl -fsSL https://raw.githubusercontent.com/jacobhak/mu/main/scripts/install.sh | bash -s -- --tag "$TAG"
scripts/install.sh --from-source .
```

### Updating

`mu update` installs the latest release; `mu update --check` only reports, and also says when an installed `~/.mu/bin/omp` or `pi` is not at the version this build pins. `mu update --check --json` prints one object (`version`, `sha`, `dev`, `wire`, `min_wire`, `update`, `upstream`, `gateway`) for tools. `mu update --upstream [omp|pi]` brings those binaries to the pins (checksum-verified, as the installer does) without touching mu; a running `mu-gateway` then restarts on the new binary once its clients are idle. The TUI checks for a newer release once a day and shows a notice; turn that off with `[update] check = false` in config.toml.

### Manual build

```sh
cargo build --release --workspace        # target/release/{mu,mu-gateway,mu-web,mu-predict,mu-memory}
scripts/build-mcp-http.sh                # target/release/mu-mcp-http (see docs/mcp.md)
mkdir -p ~/.mu/plugins
for p in gateway web memory predict; do ln -sfn "$PWD/plugins/$p" ~/.mu/plugins/$p; done
```

Plugins are found in `~/.mu/plugins/*/plugin.toml`, and their binaries are resolved next to the `mu` binary. The gateway's source is in [`plugins/gateway`](plugins/gateway/README.md).

## Documentation

Usage, configuration and the individual features are documented in [`docs/`](docs/README.md).

## Development

### Tests

Run focused checks for the crates you change and leave the full [`scripts/ci-checks.sh`](scripts/ci-checks.sh) suite to PR CI. `scripts/smoke.sh` and `scripts/smoke-native.sh` are opt-in live end-to-end checks, and `scripts/measure-idle.sh target/release/mu` reports idle memory.

### Maintenance bot

Local systemd timers keep mu current with oh-my-pi ([`scripts/maint`](scripts/maint/README.md)) and tag nightly releases (`scripts/release/setup.sh`).

## Acknowledgements

mu builds on the Rust crates of [oh-my-pi](https://github.com/can1357/oh-my-pi) (omp) and borrows many of its prompts and much of its interaction design. [T3 Code](https://github.com/pingdotgg/t3code) was also an inspiration.

If you're coming from omp, mu reads its context files, skills and MCP config and writes sessions in its format. [Model import](docs/model-roles.md#import-settings-from-another-tool) can also bring over model settings from omp, pi, Claude Code or Codex. TypeScript extensions aren't supported. You don't need omp installed unless you choose its gateway (`--with-omp`).

## License

MIT, see `LICENSE`. mu includes prompts and other material from [oh-my-pi](https://github.com/can1357/oh-my-pi) (MIT) and colour palettes from [omarchy](https://github.com/basecamp/omarchy) (MIT); see `THIRD-PARTY-NOTICES.md`.
