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
  "core=false gui=false bundle=false scripts=false iphone=false" \
  "AGENTS.md
docs/desktop-app.md
crates/mu-gui/AGENTS.md"

assert_paths "gui only" \
  "core=false gui=true bundle=false scripts=false iphone=false" \
  "crates/mu-gui/src/shell.rs
docs/desktop-app.md"

assert_paths "tui only" \
  "core=true gui=false bundle=false scripts=false iphone=false" \
  "crates/mu-tui/src/app.rs"

assert_paths "shared front and gui" \
  "core=true gui=true bundle=false scripts=false iphone=true" \
  "crates/mu-front/src/ask.rs
crates/mu-gui/src/views/request.rs"

assert_paths "icon only triggers bundle" \
  "core=false gui=false bundle=true scripts=false iphone=false" \
  "assets/mu.icns"

assert_paths "release script triggers scripts only" \
  "core=false gui=false bundle=false scripts=true iphone=false" \
  "scripts/release/setup.sh
README.md"

assert_paths "package script triggers bundle and scripts" \
  "core=false gui=false bundle=true scripts=true iphone=false" \
  "scripts/package-gui.sh"

assert_paths "upstream pin triggers core" \
  "core=true gui=false bundle=false scripts=false iphone=false" \
  "upstream.toml"

assert_paths "embedded prompt markdown triggers core and gui" \
  "core=true gui=true bundle=false scripts=false iphone=false" \
  "crates/mu-tools/src/prompts/ask-tool.md"

assert_paths "gateway-pi triggers scripts only" \
  "core=false gui=false bundle=false scripts=true iphone=false" \
  "plugins/gateway-pi/proxy.mjs"

assert_paths "mcp-http triggers core and bundle" \
  "core=true gui=false bundle=true scripts=false iphone=false" \
  "plugins/mcp-http/src/main.rs"

for path in ios/App/Sources/App.swift ios/UITests/ConversationFlowUITests.swift ios/Debug.xcconfig \
  ios/MuSpike.xcodeproj/project.pbxproj ios/rust/Cargo.lock docs/design/ios-actions.md; do
  assert_paths "$path" "core=false gui=false bundle=false scripts=false iphone=true" "$path"
done

assert_paths "simulator build" \
  "core=false gui=false bundle=false scripts=true iphone=true" \
  "ios/scripts/build.sh"

assert_paths "transitive mobile dependency" \
  "core=true gui=false bundle=false scripts=false iphone=true" \
  "crates/mu-github/src/lib.rs"

assert_paths "iOS docs and desktop lockfile" \
  "core=true gui=true bundle=true scripts=false iphone=false" \
  "ios/README.md
Cargo.lock"

assert_paths "empty input fails safe" \
  "core=true gui=true bundle=true scripts=true iphone=true" \
  ""

echo "ci-paths.test: ok"
