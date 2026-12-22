#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z ${MU_TEST_BINARY:-} ]]; then
    cargo build --locked --manifest-path ../Cargo.toml --bin mu
    export MU_TEST_BINARY="$PWD/../target/debug/mu"
fi
cargo run --locked --manifest-path rust/Cargo.toml --features simulator-journey --bin real-host -- \
    iphone RealHostUITests "$@"
# An absent TEST_RUNNER_ variable or an obsolete test selector would otherwise turn a skip into a green build.
grep -Eq "(RealHostUITests testChosenModelServesTheTurnAndSurvivesReconnect\]|\.testChosenModelServesTheTurnAndSurvivesReconnect\(\))' passed" build/uitest/result.txt
