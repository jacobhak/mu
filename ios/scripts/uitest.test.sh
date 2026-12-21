#!/usr/bin/env bash
set -euo pipefail

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/scripts"
cp "$(dirname "$0")/uitest.sh" "$work/scripts/"

xcrun() {
    case $2 in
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
        bash "$work/scripts/uitest.sh" iphone || rc=$?
        [[ $rc == "$status" ]]
        expected=$'boot saved\nshutdown saved'
        if [[ $reuse == 0 ]]; then
            expected=$'boot temporary\nshutdown temporary\ndelete temporary'
        fi
        diff -u <(printf '%s\n' "$expected") "$work/events"
    done
done
