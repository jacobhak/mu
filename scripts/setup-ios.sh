#!/usr/bin/env bash
set -euo pipefail

# Resolve rust-toolchain.toml here, even when invoked outside the checkout.
cd "$(dirname "$0")/.."
xcrun --sdk iphoneos --show-sdk-version
xcrun --sdk iphonesimulator --show-sdk-version
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
