#!/usr/bin/env bash
# Decides which CI checks a PR needs based on files changed between HEAD^1 and HEAD.
# Prints key=value lines for $GITHUB_OUTPUT: core, gui, gui_ui, bundle, scripts, iphone, iphone_rust, upstream.
# Fails safe (all true) whenever a diff cannot be computed. Pass --stdin to classify paths from stdin (tests).
set -euo pipefail

if [ "${1:-}" = "--stdin" ]; then
  changed=$(cat)
else
  # Classify both ends of a move, including a deletion from a checked directory.
  changed=$(git diff --no-renames --name-only HEAD^1 HEAD) || changed=''
fi

if [ -z "$changed" ]; then
  printf 'core=true\ngui=true\ngui_ui=true\nbundle=true\nscripts=true\niphone=true\niphone_rust=true\nupstream=true\n'
  exit 0
fi

core=false
gui=false
gui_ui=false
bundle=false
scripts=false
iphone=false
iphone_rust=false
upstream=false

while IFS= read -r f; do
  [ -n "$f" ] || continue

  case "$f" in
    crates/mu-gui/*|plugins/gateway-pi/*|*/README.md|*/AGENTS.md) ;;
    Cargo.toml|Cargo.lock|build.rs|clippy.toml|rust-toolchain.toml|upstream.toml|.cargo/*|\
    src/*|tests/*|crates/*|plugins/*|\
    scripts/ci-checks.sh|scripts/build-mcp-http.sh|scripts/ci-paths.sh|scripts/ci-test-crates.sh|\
    .github/workflows/ci.yml|.github/runner/*)
      core=true
      ;;
  esac

  case "$f" in
    */README.md|*/AGENTS.md) ;;
    Cargo.toml|Cargo.lock|build.rs|clippy.toml|rust-toolchain.toml|.cargo/*|\
    src/*|\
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
    crates/mu-gui/*|crates/mu-front/*|\
    scripts/gui-checks.sh|scripts/ci-paths.sh|\
    .github/workflows/ci.yml|.github/runner/*)
      gui_ui=true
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
    *.sh|.githooks/*|plugins/gateway-pi/*|\
    deny.toml|rustfmt.toml|.github/workflows/ci.yml)
      scripts=true
      ;;
  esac

  # Simulator XCUITest runs for iOS app/test/bridge changes and wire/transcript parity inputs.
  case "$f" in
    */README.md|*/AGENTS.md) ;;
    ios/App/*|ios/Tests/*|ios/UnitTests/*|ios/UITests/*|ios/MuSpike.xcodeproj/*|ios/Debug.xcconfig|ios/rust/*|\
    ios/scripts/build.sh|ios/scripts/uitest.sh|ios/scripts/real-host-uitest.sh|docs/design/ios-actions.md|\
    crates/mu-base/src/wire.rs|crates/mu-front/src/block/*|crates/mu-front/src/transcript*|\
    scripts/ci-paths.sh|.github/workflows/ci.yml)
      iphone=true
      ;;
  esac

  # Rust-only compile/unit/parity checks for crates linked into ios/rust or parsed by parity checks without booting the Simulator.
  case "$f" in
    */README.md|*/AGENTS.md) ;;
    ios/rust/*|crates/mu-base/*|crates/mu-common/*|crates/mu-front/*|crates/mu-github/*|crates/mu-gui/*|\
    docs/design/ios-parity.md|\
    Cargo.toml|rust-toolchain.toml|.cargo/*|scripts/ci-paths.sh|.github/workflows/ci.yml)
      iphone_rust=true
      ;;
  esac

  # scripts/upstream-checks.sh: the pinned omp and pi releases against the catalog, the gateways and the bot.
  case "$f" in
    */README.md|*/AGENTS.md) ;;
    upstream.toml|Cargo.toml|Cargo.lock|crates/mu-provider/src/model/catalog.json|\
    plugins/gateway/*|plugins/gateway-pi/*|scripts/maint/*|\
    scripts/fetch-omp.sh|scripts/fetch-pi.sh|scripts/upstream-checks.sh|scripts/ci-paths.sh|.github/workflows/ci.yml)
      upstream=true
      ;;
  esac
done <<< "$changed"

printf 'core=%s\ngui=%s\ngui_ui=%s\nbundle=%s\nscripts=%s\niphone=%s\niphone_rust=%s\nupstream=%s\n' \
  "$core" "$gui" "$gui_ui" "$bundle" "$scripts" "$iphone" "$iphone_rust" "$upstream"
