#!/usr/bin/env bash
# mu-front is the part of a front end that draws nothing: of mu's crates it may depend only on mu-base and
# mu-common, and it may not pull in a terminal library.
set -euo pipefail
cd "$(dirname "$0")/.."

tree=$(cargo tree -p mu-front -e normal --prefix none --locked)
bad=$(printf '%s\n' "$tree" | awk '{print $1}' | sort -u |
  grep -E '^(mu-(agent|bench|provider|session|testutil|tools|tui)|crossterm|ratatui[a-z-]*|terminput[a-z-]*)$' || true)
if [ -n "$bad" ]; then
  echo "mu-front depends on crates it must not use:" >&2
  printf '%s\n' "$bad" >&2
  exit 1
fi
