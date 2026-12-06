#!/usr/bin/env bash
# Decides whether a CI job needs to run GUI checks based on files changed between HEAD^1 and HEAD.
# Fails safe (prints "true") whenever a diff cannot be computed.
set -euo pipefail

if ! git rev-parse --verify HEAD^1 >/dev/null 2>&1; then
  echo "true"
  exit 0
fi

changed=$(git diff --name-only HEAD^1 HEAD)
if [ -z "$changed" ]; then
  echo "true"
  exit 0
fi

while IFS= read -r f; do
  case "$f" in
    Cargo.toml|Cargo.lock|rust-toolchain.toml|.cargo/*|src/*|plugins/remote/*|\
    crates/mu-gui/*|crates/mu-front/*|crates/mu-base/*|crates/mu-common/*|\
    crates/mu-session/*|crates/mu-agent/*|crates/mu-antigravity/*|crates/mu-claude/*|\
    crates/mu-provider/*|crates/mu-tools/*|crates/mu-tui/*|crates/mu-testutil/*|\
    scripts/gui-checks.sh|scripts/package-gui.sh|scripts/ci-gui-paths.sh|\
    scripts/lib-layout.sh|scripts/build-mcp-http.sh|\
    .github/workflows/ci.yml|.github/runner/*)
      echo "true"
      exit 0
      ;;
  esac
done <<< "$changed"

echo "false"
