# mu

Rust coding agent. Toolchain (with rustfmt and clippy) is pinned in `rust-toolchain.toml`; formatting in `rustfmt.toml`.

Run `scripts/ci-checks.sh` before pushing. It is the one list of gates that `.github/workflows/ci.yml`, the release workflow and `scripts/maint/check.sh` run; its header and comments say what each gate does. A missing tool skips its gate with a note; `MU_REQUIRE_SHELLCHECK=1`, `MU_REQUIRE_CARGO_DENY=1`, `MU_REQUIRE_NODE=1` and `MU_REQUIRE_JQ=1` turn that into a failure. Run `cargo deny check advisories` by hand now and then.

```sh
scripts/ci-checks.sh
```

Never report a `-p <crate>` failure as pre-existing: run the script, or fix it.

Every worktree builds into its own `target/`; never share a target dir between worktrees. `scripts/start.sh` sets up sccache for the new worktree in its git-ignored `.cargo/local.toml`. Everything that changes what is built lives in tracked files (the dev profile, `.cargo/config.toml`), never in a CI environment or a wrapper. A worktree with an untracked `.cargo/config.toml` that blocks a rebase: `mv .cargo/config.toml .cargo/local.toml` first. A worktree with a `target` symlink into `.mu-target`: `rm` the symlink.

PR checks run on the PR merged with `main`; if CI fails on files you didn't touch, merge `origin/main`, fix, and push.

The desktop app, `crates/mu-gui`, is a workspace member that `scripts/ci-checks.sh` leaves out of clippy and the tests (`--exclude mu-gui`): GPUI needs system libraries on Linux (listed in `.github/runner/Dockerfile`) and a long build. `scripts/gui-checks.sh` (clippy `-D warnings` and the tests for `-p mu-gui`) runs in the `gui-linux` and `gui-macos` jobs of `ci.yml`; run it before pushing a change to that crate, through offload on both platforms (`offload run -- …`, `offload run --os macos -- …`). The rules for changing the app are in `crates/mu-gui/AGENTS.md`. cargo-deny still covers its dependency tree. On macOS it builds with only the Command Line Tools, because `gpui-pre-platform`'s `runtime_shaders` feature compiles the Metal shaders at run time.

`ci.yml` has a `macos` job on the self-hosted Mac as well as the Linux one, and release builds run `scripts/ci-checks.sh` on both. Treat a red job as a signal to act on. Be careful about platform specifics: `/proc`, `/sys`, `readlink -f`, GNU `sed`/`date`/`stat` flags, `/tmp` vs `$TMPDIR`, case-insensitive filesystems and Linux-only syscalls. mu supports Linux and macOS equally: use portable APIs, and where the platforms differ, implement both rather than skipping one.

Do not add a GitHub Actions cache (no `rust-cache`) to CI.

Start work in a worktree with `scripts/start.sh <branch>`, never in the main checkout.

Run builds, tests and checks as `offload run -- <command>` (for example `offload run -- scripts/ci-checks.sh`), never locally. macOS: `offload run --os macos -- <command>` (the LAN Mac over ssh). A subagent that builds must run where `offload` is available: with a `[task] launcher`, list only agent kinds that need no build in `launch` (workers behind a launcher have no toolchain or `offload`).

`scripts/install.sh --from-source` (so `scripts/ship.sh`'s install step) builds on an offload node when it can: on Linux, with `offload` installed (one that has `run --fetch`/`--arch`) and an `offload.toml`. Set `MU_BUILD_SHA` to give that build the real commit, since the job's checkout is a snapshot commit. `MU_INSTALL_OFFLOAD=0` forces a local build; so does any other platform, no `offload`, or a failed offloaded build.

Enable the pre-commit fmt check once per clone: `git config core.hooksPath .githooks`.
