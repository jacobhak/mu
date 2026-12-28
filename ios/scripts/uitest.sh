#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
script=$root/scripts/$(basename "$0")
cd "$root"
mode=${1:-iphone}
case $mode in
    iphone) device='iPhone 17'; out=${MU_UITEST_OUT:-build/uitest} ;;
    ipad) device='iPad Pro 11-inch (M5)'; out=${MU_UITEST_OUT:-build/uitest-ipad} ;;
    unit) device='iPhone 17'; out=${MU_UITEST_OUT:-build/unittest} ;;
    *) echo "usage: $0 [iphone|ipad|unit] [test-class[/test-method] ...]" >&2; exit 2 ;;
esac

if [[ ${MU_UITEST_PHASE:-} != run ]]; then
    if [[ ${MU_UITEST_SKIP_BUILD:-0} != 1 ]]; then
        cache_helper=$root/../scripts/ci-mac-target.sh
        if [[ -n ${OFFLOAD_JOB_DIR:-} && -x $cache_helper ]]; then
            "$cache_helper" restore ios || true
            "$cache_helper" restore ios-derived || true
        fi
        scripts/build.sh iphonesimulator --no-app
        xcodebuild -quiet build-for-testing -project MuSpike.xcodeproj -scheme MuSpikeUITests -configuration Debug \
            -destination "generic/platform=iOS Simulator" -derivedDataPath build/uitest-derived \
            ARCHS=arm64 ONLY_ACTIVE_ARCH=YES COMPILER_INDEX_STORE_ENABLE=NO DEBUG_INFORMATION_FORMAT=dwarf
        if [[ -n ${OFFLOAD_JOB_DIR:-} && -x $cache_helper ]]; then
            "$cache_helper" save ios || true
            "$cache_helper" save ios-derived || true
        fi
    fi
    if [[ -f /usr/local/var/mac-heavy-slots/simulator && ${MAC_SIMULATOR_SLOT:-} != 1 ]]; then
        rc=0
        MU_UITEST_PHASE=run /usr/local/bin/mac-heavy-slot simulator -- "$script" "$@" || rc=$?
        if [[ $rc -eq 75 ]]; then
            while IFS= read -r stale; do
                [[ -n $stale ]] && xcrun simctl shutdown "$stale" >/dev/null 2>&1 || true
            done < <(xcrun simctl list devices booted -j 2>/dev/null | jq -r '.devices[][] | select(.name | contains("mu-ios-uitest-")) | .udid' || true)
            MU_UITEST_PHASE=run exec /usr/local/bin/mac-heavy-slot simulator -- "$script" "$@"
        fi
        exit "$rc"
    fi
fi

if [[ $# -gt 0 ]]; then shift; fi
if [[ ${MU_UITEST_PARALLEL:-0} -gt 1 ]]; then
    filters=(-parallel-testing-enabled YES -parallel-testing-worker-count "$MU_UITEST_PARALLEL")
else
    filters=(-parallel-testing-enabled NO)
fi
if [[ $mode == unit ]]; then
    if [[ $# = 0 ]]; then
        filters+=(-only-testing:MuSpikeTests)
    else
        for test in "$@"; do filters+=("-only-testing:MuSpikeTests/$test"); done
    fi
else
    if [[ $# = 0 ]]; then
        if [[ $mode == ipad ]]; then
            set -- TabletWorkspaceUITests
        else
            filters+=(-skip-testing:MuSpikeTests -skip-testing:MuSpikeUITests/TabletWorkspaceUITests -skip-testing:MuSpikeUITests/ScrollBenchmarkUITests)
            if [[ -z ${TEST_RUNNER_MU_REAL_HOST:-} ]]; then
                filters+=(-skip-testing:MuSpikeUITests/RealHostUITests -skip-testing:MuSpikeUITests/LifecycleUITests)
            fi
        fi
    fi
    for test in "$@"; do
        case $test in
            MuSpikeTests|MuSpikeTests/*) filters+=("-only-testing:$test") ;;
            *) filters+=("-only-testing:MuSpikeUITests/$test") ;;
        esac
    done
fi

# macOS has flock(2) but no flock command. The shell keeps the descriptor open through cleanup.
try_lock() {
    perl -MFcntl=:flock -e 'open my $lock, ">&=", shift or die $!; exit !flock($lock, LOCK_EX | LOCK_NB)' "$1"
}
mkdir -p "$(dirname "$out")"
exec 8>>"$out.lock"
if ! try_lock 8; then
    echo "Cannot lock $out; set MU_UITEST_OUT for a concurrent run" >&2
    exit 1
fi
rm -rf "$out"
mkdir -p "$out"
reuse=0
if [[ ${MU_UITEST_REUSE_SIM:-1} == 1 ]]; then
    # Parallel workers clone the template without booting it to uninstall the app.
    sim_name="mu-ios-uitest-${device// /-}"
    if [[ ${MU_UITEST_PARALLEL:-0} -gt 1 ]]; then sim_name+=-template; fi
    sim_name=${MU_UITEST_SIM_NAME:-$sim_name}
    mkdir -p "$HOME/Library/Caches/mu-uitest"
    exec 9>>"$HOME/Library/Caches/mu-uitest/${sim_name//\//-}.lock"
    if try_lock 9; then
        reuse=1
    else
        echo "$sim_name is in use; using a temporary simulator" >&2
    fi
fi
if [[ $reuse == 1 ]]; then
    udid=$(xcrun simctl list devices available -j | jq -r --arg name "$sim_name" '
        [.devices[] | .[] | select(.name == $name and .isAvailable == true) | .udid] | first // empty
    ')
    if [[ -z $udid ]]; then
        udid=$(xcrun simctl create "$sim_name" "$device")
    fi
    trap 'xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true' EXIT
else
    udid=$(xcrun simctl create "mu-ios-uitest-$$" "$device")
    trap 'xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true; xcrun simctl delete "$udid"' EXIT
fi
# Parallel testing clones the destination simulator itself; booting the template is wasted work.
if [[ ${MU_UITEST_PARALLEL:-0} -le 1 ]]; then
    xcrun simctl boot "$udid" >/dev/null 2>&1 || true
    xcrun simctl bootstatus "$udid" -b >/dev/null
    # Hardware-key tests leave HardwareKeyboardLastSeen=true on a reused simulator, which minimizes the software
    # keyboard off-screen on later runs unless automatic minimization is disabled.
    xcrun simctl spawn "$udid" defaults write com.apple.keyboard.preferences AutomaticMinimizationEnabled -bool false >/dev/null 2>&1 || true
    xcrun simctl spawn "$udid" defaults write com.apple.keyboard.preferences HardwareKeyboardLastSeen -bool false >/dev/null 2>&1 || true
    if [[ $reuse == 1 ]]; then
        xcrun simctl uninstall "$udid" dev.mu.spike >/dev/null 2>&1 || true
    fi
fi

export TEST_RUNNER_MU_SHOTS=${MU_UITEST_SHOTS:-0}

# Prefer the .xctestrun bundle from build-for-testing when unambiguous so concurrent xcodebuild
# processes do not contend on the shared derivedDataPath lock.
xctestrun=''
xctestrun_count=0
for candidate in build/uitest-derived/Build/Products/MuSpikeUITests_iphonesimulator*.xctestrun; do
    if [[ -f $candidate ]]; then
        xctestrun=$candidate
        xctestrun_count=$((xctestrun_count + 1))
    fi
done
if ((xctestrun_count != 1)); then
    xctestrun=''
fi
if [[ -n $xctestrun ]]; then
    target_args=(-xctestrun "$xctestrun")
else
    target_args=(
        -project MuSpike.xcodeproj -scheme MuSpikeUITests -configuration Debug
        -derivedDataPath build/uitest-derived ARCHS=arm64 ONLY_ACTIVE_ARCH=YES
    )
fi

rc=0
xcodebuild test-without-building "${target_args[@]}" \
    -destination "platform=iOS Simulator,id=$udid" \
    -resultBundlePath "$out/MuSpikeUITests.xcresult" \
    -test-timeouts-enabled YES -default-test-execution-time-allowance 180 "${filters[@]}" \
    2>&1 | tee "$out/xcodebuild.log" | while IFS= read -r line; do
        case $line in
            *'Test Case '*|*'Test case '*|*'error:'*|*'** TEST'*) printf '%s\n' "$line" ;;
        esac
    done || rc=$?

if ((rc != 0)); then
    xcrun xcresulttool get test-results summary --path "$out/MuSpikeUITests.xcresult" |
        jq -r '.testFailures[] | "\(.testIdentifierString): \(.failureText)"' || true
fi

if [[ $TEST_RUNNER_MU_SHOTS == 1 ]]; then
    mkdir -p "$out/screenshots"
    xcrun xcresulttool export attachments --path "$out/MuSpikeUITests.xcresult" --output-path "$out/attachments" >/dev/null || true
    if [[ -f $out/attachments/manifest.json ]]; then
        jq -r '.. | objects | select((.exportedFileName // "") | endswith(".png")) | "\(.exportedFileName)\t\(.suggestedHumanReadableName)"' \
            "$out/attachments/manifest.json" |
            while IFS=$'\t' read -r file name; do
                cp "$out/attachments/$file" "$out/screenshots/${name%_0_*}.png"
            done
    fi
fi
{
    echo "exit $rc"
    grep -E "error:|Test [Cc]ase .*(passed|failed)|\*\* TEST" "$out/xcodebuild.log" || true
} >"$out/result.txt"
exit "$rc"
