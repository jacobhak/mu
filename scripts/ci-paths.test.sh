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
  "core=false gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false upstream=false" \
  "AGENTS.md
docs/desktop-app.md
crates/mu-gui/AGENTS.md"

assert_paths "gui only" \
  "core=false gui=true gui_ui=true bundle=false scripts=false iphone=false iphone_rust=true upstream=false" \
  "crates/mu-gui/src/shell.rs
docs/desktop-app.md"

assert_paths "ios parity doc only" \
  "core=false gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=true upstream=false" \
  "docs/design/ios-parity.md"

assert_paths "tui only" \
  "core=true gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false upstream=false" \
  "crates/mu-tui/src/app.rs"

assert_paths "shared front and gui" \
  "core=true gui=true gui_ui=true bundle=false scripts=false iphone=false iphone_rust=true upstream=false" \
  "crates/mu-front/src/ask.rs
crates/mu-gui/src/views/request.rs"

assert_paths "wire change triggers full iphone parity" \
  "core=true gui=true gui_ui=false bundle=false scripts=false iphone=true iphone_rust=true upstream=false" \
  "crates/mu-base/src/wire.rs"

assert_paths "front transcript block triggers full iphone parity" \
  "core=true gui=true gui_ui=true bundle=false scripts=false iphone=true iphone_rust=true upstream=false" \
  "crates/mu-front/src/block/mod.rs"

assert_paths "icon only triggers bundle" \
  "core=false gui=false gui_ui=false bundle=true scripts=false iphone=false iphone_rust=false upstream=false" \
  "assets/mu.icns"

assert_paths "release script triggers scripts only" \
  "core=false gui=false gui_ui=false bundle=false scripts=true iphone=false iphone_rust=false upstream=false" \
  "scripts/release/setup.sh
README.md"

assert_paths "package script triggers bundle and scripts" \
  "core=false gui=false gui_ui=false bundle=true scripts=true iphone=false iphone_rust=false upstream=false" \
  "scripts/package-gui.sh"

assert_paths "upstream pin triggers core and upstream" \
  "core=true gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false upstream=true" \
  "upstream.toml"

assert_paths "embedded prompt markdown triggers core and gui (not gui_ui)" \
  "core=true gui=true gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false upstream=false" \
  "crates/mu-tools/src/prompts/ask-tool.md"

assert_paths "gateway-pi triggers scripts and upstream" \
  "core=false gui=false gui_ui=false bundle=false scripts=true iphone=false iphone_rust=false upstream=true" \
  "plugins/gateway-pi/proxy.mjs"

assert_paths "mcp-http triggers core and bundle" \
  "core=true gui=false gui_ui=false bundle=true scripts=false iphone=false iphone_rust=false upstream=false" \
  "plugins/mcp-http/src/main.rs"

for path in ios/App/Sources/App.swift ios/Tests/DevicePreferencesTests.swift ios/UITests/ConversationFlowUITests.swift ios/Debug.xcconfig \
  ios/MuSpike.xcodeproj/project.pbxproj docs/design/ios-actions.md; do
  assert_paths "$path" "core=false gui=false gui_ui=false bundle=false scripts=false iphone=true iphone_rust=false upstream=false" "$path"
done

assert_paths "ios/rust/Cargo.lock" \
  "core=false gui=false gui_ui=false bundle=false scripts=false iphone=true iphone_rust=true upstream=false" \
  "ios/rust/Cargo.lock"

for path in ios/scripts/build.sh ios/scripts/uitest.sh ios/scripts/real-host-uitest.sh; do
  assert_paths "$path" "core=false gui=false gui_ui=false bundle=false scripts=true iphone=true iphone_rust=false upstream=false" "$path"
done

assert_paths "transitive mobile dependency checks rust only" \
  "core=true gui=false gui_ui=false bundle=false scripts=false iphone=false iphone_rust=true upstream=false" \
  "crates/mu-github/src/lib.rs"

assert_paths "iOS docs and desktop lockfile" \
  "core=true gui=true gui_ui=true bundle=true scripts=false iphone=false iphone_rust=false upstream=true" \
  "ios/README.md
Cargo.lock"

assert_paths "empty input fails safe" \
  "core=true gui=true gui_ui=true bundle=true scripts=true iphone=true iphone_rust=true upstream=true" \
  ""

assert_paths "maintenance script triggers scripts and upstream" \
  "core=false gui=false gui_ui=false bundle=false scripts=true iphone=false iphone_rust=false upstream=true" \
  "scripts/maint/run.sh"

assert_paths "model catalog triggers core and upstream" \
  "core=true gui=true gui_ui=false bundle=false scripts=false iphone=false iphone_rust=false upstream=true" \
  "crates/mu-provider/src/model/catalog.json"

echo "ci-paths.test: ok"
