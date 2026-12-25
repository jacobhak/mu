#!/usr/bin/env bash
# Usage: scripts/package-ios.sh   Builds and packages dist/mu-ios-unsigned.ipa (unsigned iphoneos arm64).
#   MU_PACKAGE_PROFILE=debug packages a Debug build instead of Release.
set -euo pipefail
[ "$(uname -s)" = Darwin ] || { echo "package-ios: macOS required" >&2; exit 1; }
root="$(cd "$(dirname "$0")/.." && pwd)"
profile="${MU_PACKAGE_PROFILE:-release}"
case "$profile" in
  release)
    build_args=(iphoneos --release)
    configuration=Release
    ;;
  debug)
    build_args=(iphoneos)
    configuration=Debug
    ;;
  *)
    echo "package-ios: unsupported MU_PACKAGE_PROFILE=$profile (expected release or debug)" >&2
    exit 2
    ;;
esac

"$root/ios/scripts/build.sh" "${build_args[@]}"
app="$root/ios/build/xcode/${configuration}-iphoneos/MuSpike.app"
[ -d "$app" ] || { echo "package-ios: $app is missing" >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
staged="$tmp/Payload/MuSpike.app"
mkdir -p "$tmp/Payload"
ditto "$app" "$staged"

read -r ios_version ios_build < <(cd "$root" && "$root/scripts/ios-altstore-source.sh" version "${GITHUB_REF_NAME:-}" HEAD)
plutil -replace CFBundleShortVersionString -string "$ios_version" "$staged/Info.plist"
plutil -replace CFBundleVersion -string "$ios_build" "$staged/Info.plist"

[ ! -e "$staged/_CodeSignature" ] || { echo "package-ios: unexpected _CodeSignature in unsigned bundle" >&2; exit 1; }
[ "$(plutil -extract CFBundleShortVersionString raw "$staged/Info.plist")" = "$ios_version" ] || { echo "package-ios: failed to set CFBundleShortVersionString" >&2; exit 1; }
[ "$(plutil -extract CFBundleVersion raw "$staged/Info.plist")" = "$ios_build" ] || { echo "package-ios: failed to set CFBundleVersion" >&2; exit 1; }
icon=$(plutil -extract CFBundleIcons.CFBundlePrimaryIcon.CFBundleIconName raw "$staged/Info.plist")
[[ $icon == AppIcon && -s "$staged/Assets.car" ]] || { echo "package-ios: missing mu app icon" >&2; exit 1; }
file "$staged/MuSpike" | grep -q 'arm64' || { echo "package-ios: MuSpike is not arm64" >&2; exit 1; }

mkdir -p "$root/dist"
ipa="$root/dist/mu-ios-unsigned.ipa"
rm -f "$ipa"
(cd "$tmp" && ditto -c -k --keepParent Payload "$ipa")
unzip -Z1 "$ipa" | grep -qx 'Payload/MuSpike.app/Info.plist' || { echo "package-ios: invalid ipa layout" >&2; exit 1; }
echo "dist/mu-ios-unsigned.ipa"
