#!/usr/bin/env bash
# The checks CI runs, in order: formatting, shellcheck, cargo-deny, the pi gateway's translation tests, clippy,
# the workspace's tests, the MCP bridge's tests and release selection tests.
# ci.yml, release.yml, ship.sh, the maintenance bot's check.sh and AGENTS.md
# all run this one list. The catalog generator's test is not here: it guards a bump-time transform that
# no runner touches, so `scripts/maint/check.sh` runs it.
set -euo pipefail
cd "$(dirname "$0")/.."

run_cargo_test() {
  if [ "${MU_CI_NO_NEXTEST:-0}" != "1" ] && command -v cargo-nextest >/dev/null 2>&1; then
    cargo nextest run --no-fail-fast "$@"
  else
    cargo test "$@"
  fi
}

# Set MU_CI_PLATFORM_ONLY=1 on macOS PRs to run only platform-sensitive checks (Linux `check` runs the full suite).
if [ "${MU_CI_PLATFORM_ONLY:-0}" = "1" ]; then
  scope="ALL"
  if [ "${MU_CI_PR_SCOPE:-0}" = "1" ]; then
    scope=$(scripts/ci-test-crates.sh)
  fi
  if [ "$scope" = "ALL" ]; then
    cargo check --workspace --exclude mu-gui --all-targets --locked
    run_cargo_test -p mu-base -p mu-common -p mu-tools -p mu-tui --lib --locked
    run_cargo_test -p mu --bin mu --locked
  else
    check_args=()
    lib_args=()
    run_mu_bin=0
    while IFS= read -r c; do
      [ -n "$c" ] || continue
      check_args+=(-p "$c")
      case "$c" in
        mu-base|mu-common|mu-tools|mu-tui) lib_args+=(-p "$c") ;;
        mu) run_mu_bin=1 ;;
      esac
    done <<< "$scope"
    echo "ci-checks: scoped macOS PR crates: ${check_args[*]}"
    cargo check "${check_args[@]}" --all-targets --locked
    if [ "${#lib_args[@]}" -gt 0 ]; then
      run_cargo_test "${lib_args[@]}" --lib --locked
    fi
    if [ "$run_mu_bin" -eq 1 ]; then
      run_cargo_test -p mu --bin mu --locked
    fi
  fi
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
  scope="ALL"
  if [ "${MU_CI_PR_SCOPE:-0}" = "1" ]; then
    scope=$(scripts/ci-test-crates.sh)
  fi
  if [ "$scope" = "ALL" ]; then
    cargo clippy --workspace --exclude mu-gui --all-targets --locked -- -D warnings
    run_cargo_test --workspace --exclude mu-gui --locked
    # The terminal UI's tests again with every command and event sent through the wire form (see mu_base::wire).
    MU_WIRE_LOOPBACK=1 run_cargo_test -p mu-tui -p mu-front --lib --locked
    scripts/build-mcp-http.sh test
  else
    pkg_args=()
    need_loopback=0
    while IFS= read -r c; do
      [ -n "$c" ] || continue
      pkg_args+=(-p "$c")
      case "$c" in mu-tui|mu-front) need_loopback=1 ;; esac
    done <<< "$scope"
    echo "ci-checks: scoped PR crates: ${pkg_args[*]}"
    cargo clippy "${pkg_args[@]}" --all-targets --locked -- -D warnings
    run_cargo_test "${pkg_args[@]}" --locked
    if [ "$need_loopback" = "1" ]; then
      MU_WIRE_LOOPBACK=1 run_cargo_test -p mu-tui -p mu-front --lib --locked
    fi
  fi
  if command -v jq > /dev/null 2>&1; then scripts/maint/check.test.sh; fi
fi
scripts/install.test.sh
scripts/ci-paths.test.sh
# The release tests are skipped with a note when jq is missing; MU_REQUIRE_JQ=1 makes that a failure.
if command -v jq > /dev/null 2>&1; then
  scripts/ci-test-crates.test.sh
  scripts/smoke-model.test.sh
  scripts/maint/reporting.test.sh
  scripts/maint/workflow.test.sh
  bash ios/scripts/uitest.test.sh
  scripts/release-nightly.test.sh
  scripts/publish-offload-base.test.sh
else
  echo "jq: not installed" >&2
  [ -z "${MU_REQUIRE_JQ:-}" ] || exit 1
fi
