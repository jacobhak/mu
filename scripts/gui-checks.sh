#!/usr/bin/env bash
# The desktop app's checks: clippy and tests for mu-gui. scripts/ci-checks.sh leaves the crate out (it needs
# GPUI's system libraries and a long build); the gui-linux and gui-macos jobs in ci.yml run this instead.
# On Linux the libraries are in .github/runner/Dockerfile.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo clippy -p mu-gui --all-targets --locked -- -D warnings
# The scenes of `mu-gui --shots` (headless review renders) are only built with this feature.
cargo clippy -p mu-gui --all-targets --features shots --locked -- -D warnings
cargo test -p mu-gui --locked
