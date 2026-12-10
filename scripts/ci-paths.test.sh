#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)

assert_paths() {
  local name=$1 expected=$2 input=$3 actual
  actual=$(printf '%s\n' "$input" | "$here/ci-paths.sh" --stdin | tr '\n' ' ' | sed 's/ $//')
  if [ "$actual" != "$expected" ]; then
    echo "FAIL [$name]: expected '$expected', got '$actual'" >&2
    exit 1
  fi
}

assert_paths "docs only" \
  "core=false gui=false bundle=false scripts=false" \
  "AGENTS.md
docs/desktop-app.md
crates/mu-gui/AGENTS.md"

assert_paths "gui only" \
  "core=false gui=true bundle=false scripts=false" \
  "crates/mu-gui/src/shell.rs
docs/desktop-app.md"

assert_paths "tui only" \
  "core=true gui=false bundle=false scripts=false" \
  "crates/mu-tui/src/app.rs"

assert_paths "core and gui" \
  "core=true gui=true bundle=false scripts=false" \
  "crates/mu-front/src/ask.rs
crates/mu-gui/src/views/request.rs"

assert_paths "icon only triggers bundle" \
  "core=false gui=false bundle=true scripts=false" \
  "assets/mu.icns"

assert_paths "release script triggers scripts only" \
  "core=false gui=false bundle=false scripts=true" \
  "scripts/release/setup.sh
README.md"

assert_paths "package script triggers bundle and scripts" \
  "core=false gui=false bundle=true scripts=true" \
  "scripts/package-gui.sh"

assert_paths "upstream pin triggers core" \
  "core=true gui=false bundle=false scripts=false" \
  "upstream.toml"

assert_paths "embedded prompt markdown triggers core and gui" \
  "core=true gui=true bundle=false scripts=false" \
  "crates/mu-tools/src/prompts/ask-tool.md"

assert_paths "gateway-pi triggers scripts only" \
  "core=false gui=false bundle=false scripts=true" \
  "plugins/gateway-pi/proxy.mjs"

assert_paths "mcp-http triggers core and bundle" \
  "core=true gui=false bundle=true scripts=false" \
  "plugins/mcp-http/src/main.rs"

assert_paths "empty input fails safe" \
  "core=true gui=true bundle=true scripts=true" \
  ""

echo "ci-paths.test: ok"
