# Optional dependencies

ChatGPT sign-in, API keys and custom endpoints need none of these tools. For other providers, choose **Set up an app or gateway…** in `/login`. To manage tools directly, open `/dependencies`. When attached to a remote agent, you manage the agent's machine. Check the host, destination and action before you confirm.

`mu doctor` checks the configured integrations. `/dependencies` shows what is in use and what is available; nothing is installed or changed until you confirm its plan. `mu dependencies list` inventories all supported tools, including programs you haven't enabled.

| id | What | Kind | Where it lives |
|---|---|---|---|
| `omp` | The omp CLI behind the `gateway` plugin: provider sign-ins | pinned download, about 300 MB | `$MU_HOME/bin/omp` |
| `pi` | The pi CLI behind the `gateway-pi` plugin | pinned download, about 130 MB | `$MU_HOME/bin/pi`, `pi.pkg` |
| `claude`, `codex`, `antigravity` | Your own Claude Code, Codex and Antigravity CLIs, for `claude-code/*`, `codex/*` and `antigravity/*` models | external: found, never installed by mu | wherever you installed them |
| `smollm` | SmolLM2, the optional prediction model | data, fetched by the predict plugin | `$MU_HOME/models/SmolLM2-135M` |
| `mcp:<name>` | The command an MCP server in your config starts | reported only | your `PATH` |

## Commands

```
mu dependencies [list [--json]]     every dependency: state, version, pin, path
mu dependencies check [--json]      what the config asks for that does not work; exit 1 on an error
mu dependencies install ID [--yes]  the action, after showing the plan and asking
mu dependencies update ID [--yes]
mu dependencies remove ID [--yes]
mu dependencies activate ID [--yes] choose it: [gateway] plugin for omp and pi, [predict] engine for smollm
mu doctor [--json]                  mu's home, profile, config, the gateway in use, and the same findings as check
```

`list` and `check` never download. `install`, `update`, `remove` and `activate` print the plan first and need `--yes` (or a `y` at the prompt): without a terminal and without `--yes` they stop after printing it. A plan states:

- the **host** (machine and `MU_HOME`) that changes;
- for a download, the **source** URL, the **pin** (the version `upstream.toml` fixes for this mu), the **destination** files, the **verification** (the download's SHA-256 against the sums published with that release; nothing is kept on a mismatch) and the size;
- the **impacts**: which gateway runs afterwards, what is written to `config.toml`, what restarts, and that no billing route changes.

`mu update --upstream [omp|pi]` is unchanged and uses the same pins and fetch scripts. `install.sh --with-omp` and `--with-pi` still work.

## State, enabled, and signing in

A dependency's **state** is `missing`, `ok`, `behind` (a pinned tool that is not at mu's pin), `incompatible` (an external tool older than mu supports: Claude Code before 2.1.332) or `broken` (it does not run or report a version). Whether mu **uses** it (`enabled`) is separate: the gateway in use, a runtime that is enabled and that your config mentions, the configured prediction engine. Signing in is a third question: `mu dependencies list --json` carries an `auth` object with the command that signs in (`claude auth login`, `codex login`, `agy login`, or `/login` for the gateways) and `state: "unchecked"`, because listing never starts a program that could open a browser.

The installer, `mu dependencies install` and `update` never touch something that is not theirs:

- A copy of `omp` or `pi` on `PATH` is shown (`elsewhere`) but is not used by mu and is not activation. The gateway runs the one in `$MU_HOME/bin`.
- A symlink at `$MU_HOME/bin/omp` or `pi` is someone else's program: it is reported, never replaced or removed.
- Claude Code, Codex and Antigravity are never installed, updated or removed by mu. The plan for one prints the vendor's own commands and says mu runs no installer: `curl -fsSL https://claude.ai/install.sh | bash` or `brew install --cask claude-code`; `curl -fsSL https://chatgpt.com/codex/install.sh | sh`; `curl -fsSL https://antigravity.google/cli/install.sh | bash`. mu finds them as the runtime does: `[claude] command`, `[codex] command`, `[antigravity] command`, else `PATH`.

## Which gateway runs

Both gateway plugin manifests ship with mu, and the installer lays them down whether or not a backend is installed. A plugin is inert without its backend. mu uses, in this order: `MU_GATEWAY_URL`; the plugin named by `[gateway] plugin`; the only plugin whose backend is installed under `$MU_HOME/bin`. With two backends installed and none named, no gateway is used and `mu doctor` says so; `mu dependencies activate omp` (or `pi`) writes the choice.

- Installing the first backend makes it the gateway at once, in running sessions too, with no restart and no config written.
- Installing a second one writes `[gateway] plugin` for the first before it downloads (and takes it back if the download fails), so adding a backend never changes the gateway in use.
- An explicit `[gateway] plugin` is never rewritten by `install`, `update` or `remove`. Removing the backend it names leaves it in place and the error says to choose another or reinstall.
- Activation changes only which plugin serves models that no key or sign-in in mu serves. `mu auth use` choices and per-token billing routes are never changed.

## Host calls

For front ends. Types are in `mu_base::dependencies`, the engine in `mu-deps`, the calls in [remote contracts](remote-contracts.md) (wire 37).

| Call | Arguments | Answer |
|---|---|---|
| `dependencies` | none | the list, as `Dependency` rows, with the `actions` each allows now |
| `dependency_plan` | `{id, action}` | a `Plan`: `plan` (an id the host minted), `facts`, `runnable`, `guidance` |
| `dependency_run` | `{plan}` | nothing, once the run has started |
| `dependency_cancel` | none | nothing; stops the running action |
| `dependency_step` (pushed) | | `{"Output": line}` while it runs, then `{"Done": {"Ok": summary}}` or `{"Done": {"Err": reason}}` |

A client never sends a command, URL or path. It names a dependency and an action; the host plans from its own catalog, keeps the plan, and `dependency_run` executes exactly that plan, once. Before it runs, the host plans again and refuses (`the plan changed since it was shown: plan again`) if the facts differ from what the client was shown. A plan with `runnable: false` (an external tool) has nothing to run: show its `guidance`. One action runs at a time per host. After a successful run the host re-reads `[gateway] plugin` and forgets the gateway's model list, so a newly installed or activated gateway serves `/model` and `/login` immediately. An agent older than wire 37 answers these calls with an error.
