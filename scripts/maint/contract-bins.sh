#!/usr/bin/env bash
# Run on the worker. Only ship harnesses with ignored contract tests back to the host with credentials.
set -euo pipefail
out=target/maint-contracts
rm -rf "$out"
mkdir -p "$out"
cargo test --workspace --exclude mu-gui --locked --no-run --message-format=json-render-diagnostics \
  | jq -r 'select(.reason == "compiler-artifact" and .profile.test and .executable) | .executable' \
  | while IFS= read -r bin; do
      tests=$("$bin" --ignored contract_ --list)
      if [[ $tests == *': test'* ]]; then cp "$bin" "$out/"; fi
    done
