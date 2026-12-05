#!/usr/bin/env bash
# The desktop app's checks: clippy and tests for mu-gui. scripts/ci-checks.sh leaves the crate out (it needs
# GPUI's system libraries and a long build); the gui-linux and gui-macos jobs in ci.yml run this instead.
# On Linux the libraries are in .github/runner/Dockerfile.
set -euo pipefail
cd "$(dirname "$0")/.."

# The end-to-end tests (crates/mu-gui/src/e2e) run the real `mu`, and `mu-remote` for the remote journeys: build them
# first and hand the tests their paths.
cargo build -p mu -p mu-remote --locked
export MU_BIN="$PWD/target/debug/mu"
export MU_REMOTE_BIN="$PWD/target/debug/mu-remote"

cargo clippy -p mu-gui --all-targets --locked -- -D warnings
# The scenes of `mu-gui --shots` (headless review renders) are only built with this feature.
cargo clippy -p mu-gui --all-targets --features shots --locked -- -D warnings
cargo test -p mu-gui --locked
# The render checks' own fixtures (what the scenes' painted text is held to); the run below applies them to every scene.
cargo test -p mu-gui --features shots --locked shots::check
# The frame-time budgets (crates/mu-gui/src/session/tests.rs) are asserted in a release build only.
cargo test -p mu-gui --release --locked perf_budget

# Every scene renders: none panics, none stays unsettled for 20 s (the watchdog), none draws a single colour, and the
# painted text of each holds its contrast, is not cut by a clip and does not stick out of its box. The
# PNGs are left in $MU_SHOTS_DIR for the job to upload.
shots="${MU_SHOTS_DIR:-$PWD/target/shots}"
rm -rf "$shots"
MU_SHOTS_TIMEOUT=20 cargo run -p mu-gui --features shots --locked -- --shots "$shots" >/dev/null
