#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
cache_helper=$PWD/../scripts/ci-mac-target.sh
if [[ -z ${MU_TEST_BINARY:-} ]]; then
    if [[ -n ${OFFLOAD_JOB_DIR:-} && -x $cache_helper ]]; then
        "$cache_helper" restore mu || true
    fi
    cargo build --locked --manifest-path ../Cargo.toml --bin mu
    if [[ -n ${OFFLOAD_JOB_DIR:-} && -x $cache_helper ]]; then
        "$cache_helper" save mu || true
    fi
    export MU_TEST_BINARY="$PWD/../target/debug/mu"
fi
if [[ -n ${OFFLOAD_JOB_DIR:-} && -x $cache_helper ]]; then
    "$cache_helper" restore ios || true
fi
required="RealHostUITests testChosenModelServesTheTurnAndSurvivesReconnect"
if [[ ${1:-} == --core ]]; then
    shift
elif [[ ${1:-} == --onboarding ]]; then
    shift
    required="OnboardingUITests testSessionOnlyChoiceClosesThePickerAndShowsReady"
    if [[ ${MU_UITEST_SHOTS:-0} == 1 ]]; then
        set -- OnboardingUITests "$@"
    else
        set -- "${required%% *}/${required#* }" "$@"
    fi
elif [[ ${1:-} == --lifecycle ]]; then
    shift
    required="LifecycleUITests testArchiveReadContinueAndAcceptTheOffer"
    set -- LifecycleUITests "$@"
elif [[ ${1:-} == --request ]]; then
    shift
    required="RealHostUITests testStalledRequestCanBeRestartedFromTheComposer"
    set -- "${required%% *}/${required#* }" "$@"
else
    set -- RealHostUITests "$@"
fi
real_host_bin=${CARGO_TARGET_DIR:-rust/target}/debug/real-host
if [[ ${MU_UITEST_SKIP_BUILD:-0} == 1 && -x $real_host_bin ]]; then
    "$real_host_bin" iphone "$@"
else
    cargo run --locked --manifest-path rust/Cargo.toml --features simulator-journey --bin real-host -- \
        iphone "$@"
fi
# An absent TEST_RUNNER_ variable or an obsolete test selector would otherwise turn a skip into a green build.
method=${required#* }
grep -Eq "($required\]|\.$method\(\))' passed" "${MU_UITEST_OUT:-build/uitest}/result.txt"
