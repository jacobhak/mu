#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

assert_crates() {
  local name=$1 expected=$2 input=$3 actual
  actual=$(printf '%s\n' "$input" | "$here/ci-test-crates.sh" --stdin | tr '\n' ' ' | sed 's/ $//')
  if [ "$actual" != "$expected" ]; then
    echo "FAIL [$name]: expected '$expected', got '$actual'" >&2
    exit 1
  fi
}

assert_crates "empty fails safe" "ALL" ""
assert_crates "Cargo.lock triggers ALL" "ALL" "Cargo.lock"
assert_crates "root src triggers ALL" "ALL" "src/main.rs"
assert_crates "leaf plugin memory only tests mu-memory" \
  "mu-memory" \
  "plugins/memory/src/lib.rs"
assert_crates "leaf plugin web only tests mu-web" \
  "mu-web" \
  "plugins/web/src/lib.rs"
assert_crates "mu-codex includes root mu" \
  "mu mu-agent mu-codex mu-deps mu-provider mu-tools mu-tui" \
  "crates/mu-codex/src/lib.rs"
assert_crates "mu-tui includes root mu" \
  "mu mu-tui" \
  "crates/mu-tui/src/app.rs"
assert_crates "mcp-http alone falls back safely" \
  "ALL" \
  "plugins/mcp-http/src/main.rs"

echo "ci-test-crates.test: ok"
