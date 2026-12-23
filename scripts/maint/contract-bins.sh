#!/usr/bin/env bash
# Fetch only offline gateway contract harnesses; mu-provider's ignored contracts call live APIs.
set -euo pipefail
out=target/maint-contracts
rm -rf "$out"
mkdir -p "$out"
cargo test -p mu-gateway --locked --no-run --message-format=json-render-diagnostics \
  | jq -r 'select(.reason == "compiler-artifact" and .profile.test and .executable) | .executable' \
  | while IFS= read -r bin; do
      tests=$("$bin" --ignored contract_ --list)
      if [[ $tests == *': test'* ]]; then cp "$bin" "$out/"; fi
    done
