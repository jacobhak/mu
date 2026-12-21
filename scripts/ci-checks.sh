#!/usr/bin/env bash
# The checks CI runs, in order: formatting, shellcheck, cargo-deny, the pi gateway's translation tests, clippy,
# the workspace's tests, the MCP bridge's tests, release selection tests, and the remote pod adapter's fake-kubectl test.
# ci.yml, release.yml, ship.sh, the maintenance bot's check.sh and AGENTS.md
# all run this one list. The catalog generator's test is not here: it guards a bump-time transform that
# no runner touches, so `scripts/maint/check.sh` runs it.
set -euo pipefail
cd "$(dirname "$0")/.."

# Set MU_CI_PLATFORM_ONLY=1 on macOS PRs to run only platform-sensitive checks (Linux `check` runs the full suite).
if [ "${MU_CI_PLATFORM_ONLY:-0}" = "1" ]; then
  cargo check --workspace --exclude mu-gui --all-targets --locked
  cargo test -p mu-base -p mu-common -p mu-tools -p mu-tui --lib --locked
  cargo test -p mu --bin mu --locked
  scripts/install.test.sh
  exit 0
fi

cargo fmt --all --check
scripts/shellcheck.sh
scripts/cargo-deny.sh
# Skipped with a note when node is missing; MU_REQUIRE_NODE=1 makes that a failure.
if command -v node > /dev/null 2>&1; then
  node --test plugins/gateway-pi/test/translate.test.mjs
else
  echo "node: not installed" >&2
  [ -z "${MU_REQUIRE_NODE:-}" ] || exit 1
fi
# Plain cargo, no wrappers or env overrides: every build here, in CI and in offloaded jobs is the same build,
# so artifacts made by one are reused by the others. Lint levels live in [workspace.lints] in Cargo.toml.
scripts/check-front-deps.sh
scripts/check-test-scripts.sh
# Set MU_CI_SKIP_RUST=1 to run only the fast lint/script checks (used by PR CI when no non-GUI Rust files changed).
if [ "${MU_CI_SKIP_RUST:-0}" != "1" ]; then
  # mu-gui (the desktop app) is checked by scripts/gui-checks.sh, in its own CI step: it needs system libraries the
  # runners for this script need not have, and a GPU stack that takes minutes to build.
  cargo clippy --workspace --exclude mu-gui --all-targets --locked -- -D warnings
  cargo test --workspace --exclude mu-gui --locked
  # The terminal UI's tests again with every command and event sent through the wire form (see mu_base::wire).
  MU_WIRE_LOOPBACK=1 cargo test -p mu-tui -p mu-front --lib --locked
  scripts/build-mcp-http.sh test
  if command -v jq > /dev/null 2>&1; then scripts/maint/check.test.sh; fi
fi
scripts/install.test.sh
scripts/ci-paths.test.sh
# The release and pod tests are skipped with a note when jq is missing; MU_REQUIRE_JQ=1 makes that a failure.
if command -v jq > /dev/null 2>&1; then
  scripts/release-nightly.test.sh
  scripts/publish-offload-base.test.sh
  plugins/remote/scripts/test-pod-run.sh
else
  echo "jq: not installed" >&2
  [ -z "${MU_REQUIRE_JQ:-}" ] || exit 1
fi
