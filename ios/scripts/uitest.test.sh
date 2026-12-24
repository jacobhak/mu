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
        create) printf 'temporary\n' ;;
        boot|shutdown|delete) printf '%s %s\n' "$2" "$3" >>"$work/events" ;;
        bootstatus) return 0 ;;
        *) return 1 ;;
    esac
}
xcodebuild() { return "$status"; }

export -f xcrun xcodebuild
export work status MU_UITEST_PHASE=run MU_UITEST_SKIP_SHOTS=1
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
        expected=$'boot saved\nshutdown saved'
        if [[ $reuse == 0 ]]; then
            expected=$'boot temporary\nshutdown temporary\ndelete temporary'
        fi
        diff -u <(printf '%s\n' "$expected") "$work/events"
    done
done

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
