#!/usr/bin/env bash
set -euo pipefail

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/scripts"
cp "$(dirname "$0")/uitest.sh" "$work/scripts/"

xcrun() {
    case $2 in
        get)
            [[ $* == 'xcresulttool get test-results summary --path build/uitest/MuSpikeUITests.xcresult' ]] || return 1
            [[ $MU_UITEST_REUSE_SIM == 1 ]] || return 1
            printf '%s\n' '{"testFailures":[{"testIdentifierString":"ActivityTests/testStatus()","failureText":"XCTAssertEqual failed: idle"}]}'
            ;;
        list) printf '%s\n' '{"devices":{"iOS":[{"name":"mu-ios-uitest-iPhone-17","isAvailable":true,"udid":"saved"}]}}' ;;
        create) printf '%s\n' "$3" >"$work/created"; printf 'temporary\n' ;;
        export) printf 'export\n' >>"$work/events" ;;
        boot|uninstall|shutdown|delete) printf '%s %s\n' "$2" "$3" >>"$work/events" ;;
        bootstatus) return 0 ;;
        *) return 1 ;;
    esac
}
xcodebuild() {
    printf '%s\n' "$TEST_RUNNER_MU_SHOTS" "$@" >"$work/args"
    return "$status"
}

export -f xcrun xcodebuild
export work status MU_UITEST_PHASE=run HOME="$work"
unset MU_UITEST_SHOTS TEST_RUNNER_MU_REAL_HOST
for status in 0 65; do
    for reuse in 1 0; do
        export MU_UITEST_REUSE_SIM=$reuse
        : >"$work/events"
        rc=0
        output=$(bash "$work/scripts/uitest.sh" iphone 2>&1) || rc=$?
        [[ $rc == "$status" ]]
        if [[ $status == 65 && $reuse == 1 ]]; then
            grep -Fq 'ActivityTests/testStatus(): XCTAssertEqual failed: idle' <<<"$output"
        else
            [[ $output != *XCTAssertEqual* ]]
        fi
        expected=$'boot saved\nuninstall saved\nshutdown saved'
        if [[ $reuse == 0 ]]; then
            expected=$'boot temporary\nshutdown temporary\ndelete temporary'
        fi
        diff -u <(printf '%s\n' "$expected") "$work/events"
    done
done
grep -qx 0 "$work/args"
grep -Fxq -- '-skip-testing:MuSpikeUITests/RealHostUITests' "$work/args"
[[ ! -d $work/build/uitest/screenshots ]]

export status=0

unset MU_UITEST_REUSE_SIM
: >"$work/events"
bash "$work/scripts/uitest.sh" iphone >/dev/null
diff -u <(printf 'boot saved\nuninstall saved\nshutdown saved\n') "$work/events"

grep -Fxq -- 'NO' "$work/args"

# Parallel clones must not inherit the app state from a serial run.
: >"$work/events"
MU_UITEST_PARALLEL=2 bash "$work/scripts/uitest.sh" iphone >/dev/null
grep -Fxq 'mu-ios-uitest-iPhone-17-template' "$work/created"
diff -u <(printf 'shutdown temporary\n') "$work/events"

# A busy result directory must survive an overlapping run.
exec 7>>"$work/build/uitest.lock"
perl -MFcntl=:flock -e 'open my $lock, ">&=", 7 or die $!; exit !flock($lock, LOCK_EX | LOCK_NB)'
touch "$work/build/uitest/in-progress"
if bash "$work/scripts/uitest.sh" iphone >/dev/null 2>&1; then exit 1; fi
[[ -f $work/build/uitest/in-progress ]]
exec 7>&-

# A run that finds the reused simulator taken leaves it alone and uses a temporary one.
exec 8>>"$work/Library/Caches/mu-uitest/mu-ios-uitest-iPhone-17.lock"
perl -MFcntl=:flock -e 'open my $lock, ">&=", 8 or die $!; exit !flock($lock, LOCK_EX | LOCK_NB)'
: >"$work/events"
bash "$work/scripts/uitest.sh" iphone >/dev/null 2>&1
diff -u <(printf 'boot temporary\nshutdown temporary\ndelete temporary\n') "$work/events"
exec 8>&-

TEST_RUNNER_MU_REAL_HOST=sample bash "$work/scripts/uitest.sh" iphone
grep -Fxq -- '-skip-testing:MuSpikeUITests/TabletWorkspaceUITests' "$work/args"
if grep -Eq 'only-testing|RealHostUITests' "$work/args"; then exit 1; fi
bash "$work/scripts/uitest.sh" ipad
grep -Fxq -- '-only-testing:MuSpikeUITests/TabletWorkspaceUITests' "$work/args"
MU_UITEST_SHOTS=1 bash "$work/scripts/uitest.sh" iphone LayoutUITests
grep -Fxq -- '-only-testing:MuSpikeUITests/LayoutUITests' "$work/args"
grep -qx 1 "$work/args"
grep -qx export "$work/events"

# MU_UITEST_SKIP_BUILD=1 skips build.sh and xcodebuild build-for-testing when running outside MU_UITEST_PHASE=run.
cat >"$work/scripts/build.sh" <<'EOF'
#!/usr/bin/env bash
echo "unexpected build.sh" >&2
exit 99
EOF
chmod +x "$work/scripts/build.sh"
xcodebuild() {
    printf '%s\n' "$1" >>"$work/xcode_ops"
    return 0
}
export -f xcodebuild
: >"$work/xcode_ops"
MU_UITEST_PHASE='' MU_UITEST_SKIP_BUILD=1 MAC_SIMULATOR_SLOT=1 MU_UITEST_REUSE_SIM=1 \
    bash "$work/scripts/uitest.sh" iphone >/dev/null
diff -u <(printf 'test-without-building\n') "$work/xcode_ops"

# MU_UITEST_OUT isolates concurrent uitest.sh runs so they do not clobber build/uitest.
MU_UITEST_OUT=build/uitest-custom MU_UITEST_REUSE_SIM=0 \
    bash "$work/scripts/uitest.sh" iphone ComposerFlowUITests >/dev/null
[[ -f $work/build/uitest-custom/result.txt ]]

# MU_UITEST_SIM_NAME selects a dedicated reused simulator (created if absent) without touching the parallel template.
: >"$work/events"
MU_UITEST_REUSE_SIM=1 MU_UITEST_SIM_NAME=mu-ios-uitest-iPhone-17-serial MU_UITEST_OUT=build/uitest-serial \
    bash "$work/scripts/uitest.sh" iphone ComposerFlowUITests >/dev/null
diff -u <(printf 'boot temporary\nuninstall temporary\nshutdown temporary\n') "$work/events"

# unit mode targets the in-process MuSpikeTests bundle.
xcodebuild() {
    printf '%s\n' "$@" >"$work/args"
    return 0
}
export -f xcodebuild
MU_UITEST_REUSE_SIM=1 bash "$work/scripts/uitest.sh" unit >/dev/null
grep -Fxq -- '-only-testing:MuSpikeTests' "$work/args"
MU_UITEST_REUSE_SIM=1 bash "$work/scripts/uitest.sh" unit LayoutUnitTests >/dev/null
grep -Fxq -- '-only-testing:MuSpikeTests/LayoutUnitTests' "$work/args"
MU_UITEST_REUSE_SIM=1 bash "$work/scripts/uitest.sh" iphone MuSpikeTests ComposerFlowUITests >/dev/null
grep -Fxq -- '-only-testing:MuSpikeTests' "$work/args"
grep -Fxq -- '-only-testing:MuSpikeUITests/ComposerFlowUITests' "$work/args"

# When build-for-testing produced an .xctestrun bundle, pass -xctestrun instead of -derivedDataPath.
mkdir -p "$work/build/uitest-derived/Build/Products"
touch "$work/build/uitest-derived/Build/Products/MuSpikeUITests_iphonesimulator27.0-arm64.xctestrun"
MU_UITEST_REUSE_SIM=1 bash "$work/scripts/uitest.sh" iphone ComposerFlowUITests >/dev/null
grep -Fxq -- '-xctestrun' "$work/args"
grep -Fxq -- 'build/uitest-derived/Build/Products/MuSpikeUITests_iphonesimulator27.0-arm64.xctestrun' "$work/args"
if grep -Fxq -- '-derivedDataPath' "$work/args"; then exit 1; fi

# Multiple .xctestrun bundles are ambiguous (e.g. across SDK upgrades); fall back to -derivedDataPath.
touch "$work/build/uitest-derived/Build/Products/MuSpikeUITests_iphonesimulator26.0-arm64.xctestrun"
MU_UITEST_REUSE_SIM=1 bash "$work/scripts/uitest.sh" iphone ComposerFlowUITests >/dev/null
grep -Fxq -- '-derivedDataPath' "$work/args"
if grep -Fxq -- '-xctestrun' "$work/args"; then exit 1; fi

cp "$(dirname "$0")/real-host-uitest.sh" "$work/scripts/"
export MU_TEST_BINARY="$work/mu"
unset OFFLOAD_JOB_DIR MU_UITEST_SKIP_BUILD
cargo() {
    printf '%s\n' "${!#}" >"$work/selection"
    printf "Test Case '-[MuSpikeUITests.%s]' passed\n" "$passed_test" >build/uitest/result.txt
}
export -f cargo
export passed_test='OnboardingUITests testSessionOnlyChoiceClosesThePickerAndShowsReady'
bash "$work/scripts/real-host-uitest.sh" --onboarding
grep -Fxq 'OnboardingUITests/testSessionOnlyChoiceClosesThePickerAndShowsReady' "$work/selection"
MU_UITEST_SHOTS=1 bash "$work/scripts/real-host-uitest.sh" --onboarding
grep -Fxq 'OnboardingUITests' "$work/selection"
passed_test='RealHostUITests testStalledRequestCanBeRestartedFromTheComposer' \
    bash "$work/scripts/real-host-uitest.sh" --request
grep -Fxq 'RealHostUITests/testStalledRequestCanBeRestartedFromTheComposer' "$work/selection"
