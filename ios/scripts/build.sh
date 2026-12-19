#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
sdk=${1:-iphonesimulator}
usage="usage: $0 [iphonesimulator|iphoneos] [--no-app]"
case $sdk in
    iphonesimulator) target=aarch64-apple-ios-sim; signing=YES ;;
    iphoneos) target=aarch64-apple-ios; signing=NO ;;
    *) echo "$usage" >&2; exit 2 ;;
esac
case ${2:-} in
    ''|--no-app) ;;
    *) echo "$usage" >&2; exit 2 ;;
esac
out="$root/build"
cd "$root/rust"
if ! rustup target list --installed | grep -qx "$target"; then
    echo "error: Rust target $target is not installed; run scripts/setup-ios.sh" >&2
    exit 1
fi

export IPHONEOS_DEPLOYMENT_TARGET=26.0
cargo build --quiet --locked --lib --target "$target" --features demo
rm -rf "${out:?}/lib" "$out/generated"
mkdir -p "$out/lib" "$out/generated"
cp "target/$target/debug/libmu_ios_spike.a" "$out/lib/"

cargo run --quiet --locked --features bindgen --bin uniffi-bindgen -- \
    generate --library "$out/lib/libmu_ios_spike.a" --language swift --out-dir "$out/generated"
cp "$out/generated/mu_ios_spikeFFI.modulemap" "$out/generated/module.modulemap"
if [[ ${2:-} = --no-app ]]; then exit 0; fi

cd "$root"
xcodebuild -quiet -project MuSpike.xcodeproj -target MuSpike -configuration Debug \
    -sdk "$sdk" -arch arm64 SYMROOT="$out/xcode" CODE_SIGNING_ALLOWED="$signing" build
