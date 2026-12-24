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
  "core=false gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false" \
  "AGENTS.md
docs/desktop-app.md
crates/mu-gui/AGENTS.md"

assert_paths "gui only" \
  "core=false gui=true gui_ui=true bundle=false scripts=false iphone=false iphone_rust=true" \
  "crates/mu-gui/src/shell.rs
docs/desktop-app.md"

assert_paths "ios parity doc only" \
  "core=false gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=true" \
  "docs/design/ios-parity.md"

assert_paths "tui only" \
  "core=true gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false" \
  "crates/mu-tui/src/app.rs"

assert_paths "shared front and gui" \
  "core=true gui=true gui_ui=true bundle=false scripts=false iphone=false iphone_rust=true" \
  "crates/mu-front/src/ask.rs
crates/mu-gui/src/views/request.rs"

assert_paths "wire change triggers full iphone parity" \
  "core=true gui=true gui_ui=false bundle=false scripts=false iphone=true iphone_rust=true" \
  "crates/mu-base/src/wire.rs"

assert_paths "front transcript block triggers full iphone parity" \
  "core=true gui=true gui_ui=true bundle=false scripts=false iphone=true iphone_rust=true" \
  "crates/mu-front/src/block/mod.rs"

assert_paths "icon only triggers bundle" \
  "core=false gui=false gui_ui=false bundle=true scripts=false iphone=false iphone_rust=false" \
  "assets/mu.icns"

assert_paths "release script triggers scripts only" \
  "core=false gui=false gui_ui=false bundle=false scripts=true iphone=false iphone_rust=false" \
  "scripts/release/setup.sh
README.md"

assert_paths "package script triggers bundle and scripts" \
  "core=false gui=false gui_ui=false bundle=true scripts=true iphone=false iphone_rust=false" \
  "scripts/package-gui.sh"

assert_paths "upstream pin triggers core" \
  "core=true gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false" \
  "upstream.toml"

assert_paths "embedded prompt markdown triggers core and gui (not gui_ui)" \
  "core=true gui=true gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false" \
  "crates/mu-tools/src/prompts/ask-tool.md"

assert_paths "gateway-pi triggers scripts only" \
  "core=false gui=false gui_ui=false bundle=false scripts=true iphone=false iphone_rust=false" \
  "plugins/gateway-pi/proxy.mjs"

assert_paths "mcp-http triggers core and bundle" \
  "core=true gui=false gui_ui=false bundle=true scripts=false iphone=false iphone_rust=false" \
  "plugins/mcp-http/src/main.rs"

for path in ios/App/Sources/App.swift ios/Tests/DevicePreferencesTests.swift ios/UITests/ConversationFlowUITests.swift ios/Debug.xcconfig \
  ios/MuSpike.xcodeproj/project.pbxproj docs/design/ios-actions.md; do
  assert_paths "$path" "core=false gui=false gui_ui=false bundle=false scripts=false iphone=true iphone_rust=false" "$path"
done

assert_paths "ios/rust/Cargo.lock" \
  "core=false gui=false gui_ui=false bundle=false scripts=false iphone=true iphone_rust=true" \
  "ios/rust/Cargo.lock"

for path in ios/scripts/build.sh ios/scripts/uitest.sh ios/scripts/real-host-uitest.sh; do
  assert_paths "$path" "core=false gui=false gui_ui=false bundle=false scripts=true iphone=true iphone_rust=false" "$path"
done

assert_paths "transitive mobile dependency checks rust only" \
  "core=true gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=true" \
  "crates/mu-github/src/lib.rs"

assert_paths "iOS docs and desktop lockfile" \
  "core=true gui=true gui_ui=true bundle=true scripts=false iphone=false iphone_rust=false" \
  "ios/README.md
Cargo.lock"

assert_paths "empty input fails safe" \
  "core=true gui=true gui_ui=true bundle=true scripts=true iphone=true iphone_rust=true" \
  ""

echo "ci-paths.test: ok"
