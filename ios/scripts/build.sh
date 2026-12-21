#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
usage="usage: $0 [iphonesimulator|iphoneos] [--release] [--no-app]"
sdk=iphonesimulator
release=0
no_app=0
if [[ $# -gt 0 && $1 != -* ]]; then
    sdk=$1
    shift
fi
while [[ $# -gt 0 ]]; do
    case $1 in
        --release) release=1 ;;
        --no-app) no_app=1 ;;
        *) echo "$usage" >&2; exit 2 ;;
    esac
    shift
done
case $sdk in
    iphonesimulator) target=aarch64-apple-ios-sim; signing=YES ;;
    iphoneos) target=aarch64-apple-ios; signing=NO ;;
    *) echo "$usage" >&2; exit 2 ;;
esac
if [[ $release -eq 1 ]]; then
    cargo_args=(--release)
    profile=release
    configuration=Release
else
    cargo_args=(--features demo)
    profile=debug
    configuration=Debug
fi
out="$root/build"
cd "$root/rust"
if ! rustup target list --installed | grep -qx "$target"; then
    echo "error: Rust target $target is not installed; run scripts/setup-ios.sh" >&2
    exit 1
fi

export IPHONEOS_DEPLOYMENT_TARGET=26.0
cargo build --quiet --locked --lib --target "$target" "${cargo_args[@]}"
mkdir -p "$out/lib" "$out/generated"
cp "target/$target/$profile/libmu_ios_spike.a" "$out/lib/"
lib_sha=$(shasum -a 256 "$out/lib/libmu_ios_spike.a" | awk '{print $1}')
if [[ ! -f "$out/generated/module.modulemap" ]] || [[ "$(cat "$out/generated/.lib.sha256" 2>/dev/null || true)" != "$lib_sha" ]]; then
    rm -rf "${out:?}/generated"
    mkdir -p "$out/generated"
    cargo run --quiet --locked --features bindgen --bin uniffi-bindgen -- \
        generate --library "$out/lib/libmu_ios_spike.a" --language swift --out-dir "$out/generated"
    cp "$out/generated/mu_ios_spikeFFI.modulemap" "$out/generated/module.modulemap"
    printf '%s\n' "$lib_sha" > "$out/generated/.lib.sha256"
fi
if [[ $no_app -eq 1 ]]; then exit 0; fi

cd "$root"
xcodebuild -quiet -project MuSpike.xcodeproj -target MuSpike -configuration "$configuration" \
    -sdk "$sdk" -arch arm64 SYMROOT="$out/xcode" CODE_SIGNING_ALLOWED="$signing" build
