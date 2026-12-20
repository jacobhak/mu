#!/usr/bin/env bash
# The desktop app's checks: clippy and tests for mu-gui. scripts/ci-checks.sh leaves the crate out (it needs
# GPUI's system libraries and a long build); the gui-linux and macos jobs in ci.yml run this instead.
# On Linux the libraries are in .github/runner/Dockerfile.
set -euo pipefail
cd "$(dirname "$0")/.."

# The end-to-end tests (crates/mu-gui/src/e2e) run the real `mu`, and `mu-remote` for the remote journeys: build them
# first and hand the tests their paths, unless the caller already built up-to-date binaries (avoids a second full
# workspace build when feature sets differ from `cargo test --workspace --exclude mu-gui`).
if [ -z "${MU_BIN:-}" ] || [ -z "${MU_REMOTE_BIN:-}" ]; then
  cargo build -p mu -p mu-remote --locked
  export MU_BIN="${MU_BIN:-$PWD/target/debug/mu}"
  export MU_REMOTE_BIN="${MU_REMOTE_BIN:-$PWD/target/debug/mu-remote}"
fi

cargo clippy -p mu-gui --all-targets --locked -- -D warnings
# The scenes of `mu-gui --shots` (headless review renders) are only built with this feature.
cargo clippy -p mu-gui --all-targets --features shots --locked -- -D warnings
# Runs the full unit/e2e suite and the shots::check fixtures in one test binary (default features are checked by clippy above).
cargo test -p mu-gui --features shots --locked --no-run
# Build while the tests wait on agents, at lower priority than the tests.
builds=$(mktemp)
(
  if [ "${MU_GUI_SKIP_PERF_BUDGET:-0}" != "1" ]; then
    nice cargo test -p mu-gui --release --locked --no-run
  fi
  nice cargo build -p mu-gui --features shots --locked
) >"$builds" 2>&1 &
build_job=$!
tests=0
cargo test -p mu-gui --features shots --locked || tests=$?
built=0
wait "$build_job" || built=$?
cat "$builds"
rm -f "$builds"
[ "$tests" = 0 ] || exit "$tests"
[ "$built" = 0 ] || exit "$built"
# The frame-time budgets (crates/mu-gui/src/session/tests.rs) are asserted in a release build only, and run with
# nothing else of this script's beside them.
# Set MU_GUI_SKIP_PERF_BUDGET=1 to skip when another job (e.g. macos) already enforces it.
if [ "${MU_GUI_SKIP_PERF_BUDGET:-0}" != "1" ]; then
  cargo test -p mu-gui --release --locked perf_budget
fi

# Every scene renders: none panics, none stays unsettled for 20 s (the watchdog), none draws a single colour, and the
# painted text of each holds its contrast, is not cut by a clip and does not stick out of its box. The
# PNGs are left in $MU_SHOTS_DIR for the job to upload.
shots="${MU_SHOTS_DIR:-$PWD/target/shots}"
rm -rf "$shots"
MU_SHOTS_TIMEOUT=20 cargo run -p mu-gui --features shots --locked -- --shots "$shots" >/dev/null
