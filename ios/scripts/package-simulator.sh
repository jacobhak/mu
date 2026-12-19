#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
scripts/build.sh iphonesimulator
cd build
app=xcode/Debug-iphonesimulator/MuSpike.app
archive=mu-simulator.zip
ditto -c -k --keepParent "$app" "$archive"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
ditto -x -k "$archive" "$work"
codesign --verify --deep --strict "$work/MuSpike.app"
icon=$(plutil -extract CFBundleIcons.CFBundlePrimaryIcon.CFBundleIconName raw "$work/MuSpike.app/Info.plist")
[[ $icon == AppIcon && -s "$work/MuSpike.app/Assets.car" ]] || { echo 'Missing mu app icon' >&2; exit 1; }
echo "Unzip $PWD/$archive, drag MuSpike.app onto a running simulator and open mu."
