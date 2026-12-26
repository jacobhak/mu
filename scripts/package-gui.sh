#!/usr/bin/env bash
# Usage: scripts/package-gui.sh   Packages the desktop app from an existing target/release (mu-gui, mu, and all first-party plugins).
#   MU_PACKAGE_PROFILE=debug packages target/debug instead (the macos-gui job checks the bundle that way).
#   macOS: dist/mu.app (Contents/MacOS/{mu-gui,mu,mu-*}, Info.plist, ad-hoc signed) and dist/mu-gui-darwin-arm64.tar.gz of it
#   Linux: dist/mu-gui-linux-x64.tar.gz (mu-gui, mu, mu-*, mu-gui.desktop under mu-gui/)
# An icon is optional: assets/mu.icns (macOS) and assets/mu.png (Linux) are used when present.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=lib-layout.sh
. "$root/scripts/lib-layout.sh"
profile="${MU_PACKAGE_PROFILE:-release}"
rel="${CARGO_TARGET_DIR:-$root/target}/$profile"
flag="--release"
[ "$profile" = release ] || flag=""
bins=(mu-gui "${MU_BINS[@]}")
for b in "${bins[@]}"; do
  [ -x "$rel/$b" ] || { echo "package-gui: $rel/$b is missing; run cargo build $flag --workspace --locked && scripts/build-mcp-http.sh build first" >&2; exit 1; }
done
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
version="${version:-0}"
mkdir -p "$root/dist"

case "$(uname -s)/$(uname -m)" in
  Darwin/*)
    app="$root/dist/mu.app"
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    for b in "${bins[@]}"; do
      cp "$rel/$b" "$app/Contents/MacOS/$b"
    done
    icon=""
    if [ -f "$root/assets/mu.icns" ]; then
      cp "$root/assets/mu.icns" "$app/Contents/Resources/mu.icns"
      icon="mu"
    fi
    cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>dev.mu.app</string>
  <key>CFBundleName</key><string>mu</string>
  <key>CFBundleDisplayName</key><string>mu</string>
  <key>CFBundleExecutable</key><string>mu-gui</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
${icon:+  <key>CFBundleIconFile</key><string>$icon</string>}
</dict>
</plist>
PLIST
    stage_gateways "$root" "$app/Contents/Resources/mu-gateways"
    codesign --force --deep -s - "$app"
    if [ "${MU_PACKAGE_NO_TAR:-0}" != "1" ]; then
      tar -C "$root/dist" -czf "$root/dist/mu-gui-darwin-arm64.tar.gz" mu.app
    fi
    echo "dist/mu.app"
    ;;
  Linux/x86_64)
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    d="$tmp/mu-gui"
    mkdir -p "$d"
    stage_gateways "$root" "$d/mu-gateways"
    for b in "${bins[@]}"; do
      cp "$rel/$b" "$d/$b"
    done
    [ ! -f "$root/assets/mu.png" ] || cp "$root/assets/mu.png" "$d/mu.png"
    cat > "$d/mu-gui.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=mu
Comment=Coding agent
Exec=mu-gui
Icon=mu
Terminal=false
Categories=Development;
DESKTOP
    tar -C "$tmp" -czf "$root/dist/mu-gui-linux-x64.tar.gz" mu-gui
    echo "dist/mu-gui-linux-x64.tar.gz"
    ;;
  *) echo "package-gui: unsupported platform" >&2; exit 1 ;;
esac
