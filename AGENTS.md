# mu

Rust coding agent. Toolchain (with rustfmt and clippy) is pinned in `rust-toolchain.toml`; formatting in `rustfmt.toml`.

`.github/workflows/ci.yml` runs `scripts/ci-checks.sh` (and `scripts/gui-checks.sh` for `mu-gui`) on PRs across Linux and macOS; do not run the full check scripts before pushing a PR. During development, run `cargo fmt --all` and focused checks for the crates or tests you touched (via `offload run -- …`), and let PR CI run the full suite. `scripts/ci-checks.sh` is the single gate list shared by CI, `release.yml` and `scripts/ship.sh` (`MU_REQUIRE_SHELLCHECK=1`, `MU_REQUIRE_CARGO_DENY=1`, `MU_REQUIRE_NODE=1` and `MU_REQUIRE_JQ=1` turn skipped tools into failures; run `cargo deny check advisories` by hand now and then). CI adds `scripts/upstream-checks.sh` when the omp or pi pins, the gateways or `scripts/maint` change.

Never report a `-p <crate>` failure as pre-existing without verifying or fixing it.

For user-visible changes to iOS, desktop or terminal, run `skill://ux-review` before calling the change done. Review the rendered workflow against `DESIGN.md` (“Client interfaces”), not just the diff.

Every worktree builds into its own `target/`; never share a target dir between worktrees. `scripts/start.sh` sets up sccache for the new worktree in its git-ignored `.cargo/local.toml`. Everything that changes what is built lives in tracked files (the dev profile, `.cargo/config.toml`), never in a CI environment or a wrapper. A worktree with an untracked `.cargo/config.toml` that blocks a rebase: `mv .cargo/config.toml .cargo/local.toml` first. A worktree with a `target` symlink into `.mu-target`: `rm` the symlink.

PR checks test the merge with `main`. For failures outside the diff, compare with CI on the tested base commit before attributing them to the PR.

The desktop app, `crates/mu-gui`, is a workspace member that `scripts/ci-checks.sh` leaves out of clippy and the tests (`--exclude mu-gui`): GPUI needs system libraries on Linux (listed in `.github/runner/Dockerfile`) and a long build. `scripts/gui-checks.sh` runs clippy `-D warnings`, tests, and `--shots` renders for `-p mu-gui` in `gui-linux` (and compile-checks `-p mu-gui` with `MU_GUI_CHECK_ONLY=1` in `macos-gui`) when GUI-relevant paths change. The rules for changing the app are in `crates/mu-gui/AGENTS.md`. cargo-deny still covers its dependency tree. On macOS it builds with only the Command Line Tools, because `gpui-pre-platform`'s `runtime_shaders` feature compiles the Metal shaders at run time.

`ci.yml` has `macos` and `macos-gui` jobs on GitHub-hosted macOS runners as well as the Linux one, and release builds run `scripts/ci-checks.sh` on Linux and the self-hosted Mac. Treat a red job as a signal to act on. Be careful about platform specifics: `/proc`, `/sys`, `readlink -f`, GNU `sed`/`date`/`stat` flags, `/tmp` vs `$TMPDIR`, case-insensitive filesystems and Linux-only syscalls. mu supports Linux and macOS equally: use portable APIs, and where the platforms differ, implement both rather than skipping one.

Start work in a worktree with `scripts/start.sh <branch>`, never in the main checkout.

Run builds, tests and checks as `offload run -- <command>` (for example `offload run -- cargo test -p <crate>`), never locally. macOS: `offload run --os macos -- <command>` (the LAN Mac over ssh).

`scripts/install.sh --from-source` (so `scripts/ship.sh`'s install step) builds on an offload node when it can: on Linux, with `offload` installed (one that has `run --fetch`/`--arch`) and an `offload.toml`. Set `MU_BUILD_SHA` to give that build the real commit, since the job's checkout is a snapshot commit. `MU_INSTALL_OFFLOAD=0` forces a local build; so does any other platform, no `offload`, or a failed offloaded build.

Enable the pre-commit fmt check once per clone: `git config core.hooksPath .githooks`.
