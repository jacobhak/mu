#!/usr/bin/env bash
# Decides which CI checks a PR needs based on files changed between HEAD^1 and HEAD.
# Prints key=value lines for $GITHUB_OUTPUT: core, gui, bundle, scripts.
# Fails safe (all true) whenever a diff cannot be computed. Pass --stdin to classify paths from stdin (tests).
set -euo pipefail

if [ "${1:-}" = "--stdin" ]; then
  changed=$(cat)
else
  if ! git rev-parse --verify HEAD^1 >/dev/null 2>&1; then
    printf 'core=true\ngui=true\nbundle=true\nscripts=true\n'
    exit 0
  fi
  changed=$(git diff --name-only HEAD^1 HEAD)
fi

if [ -z "$changed" ]; then
  printf 'core=true\ngui=true\nbundle=true\nscripts=true\n'
  exit 0
fi

core=false
gui=false
bundle=false
scripts=false

while IFS= read -r f; do
  [ -n "$f" ] || continue

  case "$f" in
    crates/mu-gui/*|plugins/gateway-pi/*|plugins/remote/scripts/*|*/README.md|*/AGENTS.md) ;;
    Cargo.toml|Cargo.lock|build.rs|clippy.toml|rust-toolchain.toml|upstream.toml|.cargo/*|\
    src/*|tests/*|crates/*|plugins/*|\
    scripts/ci-checks.sh|scripts/build-mcp-http.sh|scripts/ci-paths.sh|\
    .github/workflows/ci.yml|.github/runner/*)
      core=true
      ;;
  esac

  case "$f" in
    plugins/remote/scripts/*|*/README.md|*/AGENTS.md) ;;
    Cargo.toml|Cargo.lock|build.rs|clippy.toml|rust-toolchain.toml|.cargo/*|\
    src/*|plugins/remote/*|\
    crates/mu-gui/*|crates/mu-front/*|crates/mu-base/*|crates/mu-common/*|\
    crates/mu-session/*|crates/mu-agent/*|crates/mu-antigravity/*|crates/mu-claude/*|\
    crates/mu-provider/*|crates/mu-tools/*|crates/mu-testutil/*|\
    scripts/gui-checks.sh|scripts/ci-paths.sh|\
    .github/workflows/ci.yml|.github/runner/*)
      gui=true
      ;;
  esac

  case "$f" in
    */README.md|*/AGENTS.md) ;;
    Cargo.toml|Cargo.lock|rust-toolchain.toml|.cargo/*|\
    plugins/mcp-http/*|assets/mu.icns|assets/mu.png|\
    scripts/package-gui.sh|scripts/lib-layout.sh|scripts/build-mcp-http.sh|scripts/ci-paths.sh|\
    .github/workflows/ci.yml)
      bundle=true
      ;;
  esac

  case "$f" in
    */README.md|*/AGENTS.md) ;;
    *.sh|.githooks/*|plugins/remote/adapters/*|plugins/gateway-pi/*|\
    deny.toml|rustfmt.toml|.github/workflows/ci.yml)
      scripts=true
      ;;
  esac
done <<< "$changed"

printf 'core=%s\ngui=%s\nbundle=%s\nscripts=%s\n' "$core" "$gui" "$bundle" "$scripts"
