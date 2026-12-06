#!/usr/bin/env bash
# Usage: scripts/package-gui.sh   Packages the desktop app from an existing target/release (mu-gui and mu).
#   MU_PACKAGE_PROFILE=debug packages target/debug instead (the gui-macos job checks the bundle that way).
#   macOS: dist/mu.app (Contents/MacOS/{mu-gui,mu}, Info.plist, ad-hoc signed) and dist/mu-gui-darwin-arm64.tar.gz of it
#   Linux: dist/mu-gui-linux-x64.tar.gz (mu-gui, mu, mu-gui.desktop under mu-gui/)
# An icon is optional: assets/mu.icns (macOS) and assets/mu.png (Linux) are used when present.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
profile="${MU_PACKAGE_PROFILE:-release}"
rel="${CARGO_TARGET_DIR:-$root/target}/$profile"
flag="--release"
[ "$profile" = release ] || flag=""
for b in mu-gui mu; do
  [ -x "$rel/$b" ] || { echo "package-gui: $rel/$b is missing; run cargo build $flag -p mu-gui -p mu first" >&2; exit 1; }
done
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
version="${version:-0}"
mkdir -p "$root/dist"

case "$(uname -s)/$(uname -m)" in
  Darwin/*)
    app="$root/dist/mu.app"
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    cp "$rel/mu-gui" "$rel/mu" "$app/Contents/MacOS/"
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
    codesign --force --deep -s - "$app"
    tar -C "$root/dist" -czf "$root/dist/mu-gui-darwin-arm64.tar.gz" mu.app
    echo "dist/mu.app"
    ;;
  Linux/x86_64)
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    d="$tmp/mu-gui"
    mkdir -p "$d"
    cp "$rel/mu-gui" "$rel/mu" "$d/"
    [ ! -f "$root/assets/mu.png" ] || cp "$root/assets/mu.png" "$d/mu.png"
    cat > "$d/mu-gui.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=mu
Comment=Coding agent
Exec=mu-gui
Icon=${icon:-mu}
Terminal=false
Categories=Development;
DESKTOP
    tar -C "$tmp" -czf "$root/dist/mu-gui-linux-x64.tar.gz" mu-gui
    echo "dist/mu-gui-linux-x64.tar.gz"
    ;;
  *) echo "package-gui: unsupported platform" >&2; exit 1 ;;
esac
