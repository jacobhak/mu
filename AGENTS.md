# mu

Rust coding agent. Toolchain (with rustfmt and clippy) is pinned in `rust-toolchain.toml`; formatting in `rustfmt.toml`.

CI (`.github/workflows/ci.yml`) runs `scripts/ci-checks.sh` before pushing: fmt check, shellcheck (warnings and above, over every tracked shell script; skipped with a note when it is not installed, a failure when `MU_REQUIRE_SHELLCHECK=1`, which the Linux release build sets), cargo-deny (`licenses bans sources` from `deny.toml`; skipped with a note when not installed, a failure when `MU_REQUIRE_CARGO_DENY=1`; run `cargo deny check advisories` by hand now and then), the pi gateway's `node --test` translation tests (skipped with a note when node is not installed, a failure when `MU_REQUIRE_NODE=1`), clippy `-D warnings`, the workspace tests and the MCP bridge's tests. The gates include `plugins/remote`'s tests, which run the workspace-built `target/debug/mu`, and the pod adapter's fake-kubectl test, which is skipped with a note without `jq` and fails without it when `MU_REQUIRE_JQ=1`, which the Linux release build sets. The release workflow and the maintenance bot's `scripts/maint/check.sh` run the same script, so every gate runs one list. The catalog generator's test is a bump-time guard and runs in `scripts/maint/check.sh` instead. Run the same before pushing:

```sh
scripts/ci-checks.sh
```

Never report a `-p <crate>` failure as pre-existing: run the script, or fix it.

A full run is ~90 s with sccache warm (~240 s with its cache empty), almost all of it compiling; the last stretch of that runs on one core because the heaviest crates are a chain (`mu-tools` -> `mu-agent` -> `mu-tui`), so the box looks idle while it works. Every worktree builds into its own `target/`: cargo keys artifacts by workspace-relative paths, so a target dir shared between worktrees hands one branch's crates to another (the build then fails on a field only the other branch has, or silently reuses a stale crate). Instead, `scripts/start.sh` writes `rustc-wrapper = "sccache"` into the new worktree's git-ignored `.cargo/local.toml`, which the tracked `.cargo/config.toml` includes: compiled crates come from sccache's cache (`~/.cache/sccache`) rather than from a neighbour's target dir, which brings a fresh worktree's full check run to ~90 s cold instead of 240 s. Everything that changes what is built lives in tracked files (the dev profile, including `incremental = false`, which sccache needs, and `.cargo/config.toml`), never in a CI environment or a wrapper, so a build here, in CI and in an offloaded job produce the same artifacts. A worktree made before `.cargo/config.toml` was tracked has those settings in an untracked `.cargo/config.toml` that blocks a rebase: `mv .cargo/config.toml .cargo/local.toml` there first. Worktrees older still have a `target` symlink into `.mu-target`: `rm` the symlink there, and delete `.mu-target` once no worktree points at it.

PR checks run on the PR merged with `main`; if CI fails on files you didn't touch, merge `origin/main`, fix, and push.

The desktop app, `crates/mu-gui`, is a workspace member that `scripts/ci-checks.sh` leaves out of clippy and the tests (`--exclude mu-gui`): GPUI needs system libraries on Linux (listed in `.github/runner/Dockerfile`) and a long build. `scripts/gui-checks.sh` (clippy `-D warnings` and the tests for `-p mu-gui`) runs in the `gui-linux` and `gui-macos` jobs of `ci.yml`; run it before pushing a change to that crate, through offload on both platforms (`offload run -- …`, `offload run --os macos -- …`). The rules for changing the app are in `crates/mu-gui/AGENTS.md`. cargo-deny still covers its dependency tree. On macOS it builds with only the Command Line Tools, because `gpui-pre-platform`'s `runtime_shaders` feature compiles the Metal shaders at run time.

`ci.yml` has a `macos` job on the self-hosted Mac as well as the Linux one, and release builds run `scripts/ci-checks.sh` on both platforms. Nothing gates a merge on either job (branch protection is not enabled), so a red job is a signal to act on, not a block. Be careful about platform specifics: `/proc`, `/sys`, `readlink -f`, GNU `sed`/`date`/`stat` flags, `/tmp` vs `$TMPDIR`, case-insensitive filesystems and Linux-only syscalls. mu supports Linux and macOS equally: use portable APIs, and where the platforms differ, implement both rather than skipping one.

CI uses no GitHub Actions cache (no `rust-cache`): caches counted against the account's shared Actions storage, filled it, and a release artifact upload failed. Linux jobs get compiled crates from sccache; the macOS job builds cold (about as fast as a cache restore was). Do not add one back.

Start work in a worktree with `scripts/start.sh <branch>`, never in the main checkout.

Run builds, tests and checks as `offload run -- <command>` (for example `offload run -- scripts/ci-checks.sh`), never locally. macOS: `offload run --os macos -- <command>` (the LAN Mac over ssh). A subagent that builds must run where `offload` is available: with a `[task] launcher`, list only agent kinds that need no build in `launch` (workers behind a launcher have no toolchain or `offload`).

`scripts/install.sh --from-source` (so `scripts/ship.sh`'s install step) builds on an offload node as well: on Linux, with `offload` installed (one that has `run --fetch`/`--arch`) and an `offload.toml`, it runs the release build there for this machine's architecture and fetches the binaries into `target/release/`; `MU_BUILD_SHA` gives the build the real commit, since the job's checkout is a snapshot commit. Anywhere else (macOS, no `offload`, `MU_INSTALL_OFFLOAD=0`, or a failed offloaded build) it builds locally as before.

Enable the pre-commit fmt check once per clone: `git config core.hooksPath .githooks`.
