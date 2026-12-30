#!/usr/bin/env bash
# mu-front may only depend on the shared mu crates, even with every feature enabled.
set -euo pipefail
cd "$(dirname "$0")/.."

# Resolve mu-front features without unifying them with its desktop and terminal dependents.
front_tree() {
  cargo --config 'resolver.feature-unification="selected"' tree -p mu-front -e normal --prefix none --locked "$@"
}

tree=$(front_tree --all-features)
bad=$(awk '
  $1 ~ /^mu-/ && $1 !~ /^(mu-front|mu-base|mu-common|mu-github)$/ { print $1 }
  $1 ~ /^(crossterm$|ratatui|terminput)/ { print $1 }
' <<< "$tree" | sort -u)
if [ -n "$bad" ]; then
  echo "mu-front depends on crates it must not use:" >&2
  printf '%s\n' "$bad" >&2
  exit 1
fi

direct=$(front_tree --no-default-features --depth 1)
if grep -q '^libc ' <<< "$direct"; then
  echo "mu-front depends directly on libc without the local-host feature" >&2
  exit 1
fi
