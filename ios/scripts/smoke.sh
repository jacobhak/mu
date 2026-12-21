#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
script=$root/scripts/$(basename "$0")
cd "$root"
if [[ ${MU_SMOKE_PHASE:-} != run ]]; then
    scripts/package-simulator.sh
    cargo build --quiet --locked --manifest-path rust/Cargo.toml --bin smoke-host
    if [[ -f /usr/local/var/mac-heavy-slots/simulator && ${MAC_SIMULATOR_SLOT:-} != 1 ]]; then
        MU_SMOKE_PHASE=run exec /usr/local/bin/mac-heavy-slot simulator -- "$script" "$@"
    fi
fi

bundle=dev.mu.spike
udid=
server=
work=$(mktemp -d)
cleanup() {
    if [[ -n $server ]]; then
        kill "$server" 2>/dev/null || true
        wait "$server" 2>/dev/null || true
    fi
    if [[ -n $udid ]]; then
        xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true
        xcrun simctl delete "$udid" >/dev/null 2>&1 || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT

ditto -x -k build/mu-simulator.zip "$work"
mkfifo "$work/endpoint"
MU_SMOKE_TRACE="$work/trace" rust/target/debug/smoke-host > "$work/endpoint" &
server=$!
read -r -t 10 port pin < "$work/endpoint"
[[ $port =~ ^[0-9]+$ && $pin = SHA256:* ]] || { echo 'invalid test host endpoint' >&2; exit 1; }

journey() {
    local name=$1 result='' deadline rc line expected requests
    shift
    : > "$work/trace"
    deadline=$((SECONDS + ${MU_SMOKE_TIMEOUT:-60}))
    exec 3< <(xcrun simctl launch --console "$udid" "$bundle" "$@" 2>&1)
    while [[ $SECONDS -lt $deadline ]]; do
        rc=0
        IFS= read -r -t 2 line <&3 || rc=$?
        if [[ $rc = 0 ]]; then
            echo "app: $line"
            case $line in MU_SMOKE*) result=$line; break ;; esac
        elif [[ $rc -le 128 ]]; then
            break
        fi
    done
    # The app keeps polling while simctl captures the screen. End the measurement at the verdict.
    requests=$(<"$work/trace")
    xcrun simctl io "$udid" screenshot "build/screenshots/$name.png"
    [[ $result = 'MU_SMOKE OK'* ]] || { echo "smoke failed ($name): ${result:-no result from app}" >&2; exit 1; }
    case $name in
        *-terminals) expected=$'list\nlist\nhost\nmobile_recent' ;;
        *-resume) expected=$'list\nattach\nattach\nattach' ;;
        *) expected='' ;;
    esac
    if [[ -n $expected && $requests != "$expected" ]]; then
        printf 'Unexpected SSH requests (%s). Expected:\n%s\nGot:\n%s\n' "$name" "$expected" "$requests" >&2
        exit 1
    fi
    xcrun simctl terminate "$udid" "$bundle"
    exec 3<&-
}

mkdir -p build/screenshots
if [[ $# = 0 ]]; then set -- iphone ipad; fi
for kind in "$@"; do
    case $kind in
        iphone) type_name="iPhone 17" ;;
        ipad) type_name="iPad Pro 11-inch (M5)" ;;
        *) echo "usage: $0 [iphone|ipad] ..." >&2; exit 2 ;;
    esac
    udid=$(xcrun simctl create "mu-ios-spike-$$" "$type_name")
    xcrun simctl boot "$udid"
    xcrun simctl bootstatus "$udid" -b >/dev/null
    xcrun simctl install "$udid" "$work/MuSpike.app"
    if [[ -n ${MU_SMOKE_TIMINGS:-} ]]; then
        export SIMCTL_CHILD_MU_SMOKE_TIMINGS=$MU_SMOKE_TIMINGS
        for ((i = 1; i <= MU_SMOKE_TIMINGS; i++)); do
            journey "$kind-terminals" -MuSmoke "$port" "$pin" -MuSmokeLifecycle
            journey "$kind-resume" -MuSmoke "$port" "$pin" -MuResume
        done
        xcrun simctl shutdown "$udid"
        xcrun simctl delete "$udid"
        udid=
        continue
    fi
    journey "$kind-connect" -MuIdentitySmoke
    journey "$kind-sample" -MuSampleSmoke list
    journey "$kind-choice" -MuSampleSmoke ask
    journey "$kind-code" -MuSampleSmoke diff
    journey "$kind-refresh" -MuSampleSmoke refresh
    xcrun simctl ui "$udid" appearance dark
    journey "$kind-followup" -MuSampleSmoke chat
    xcrun simctl ui "$udid" appearance light
    journey "$kind" -MuSmoke "$port" "$pin"
    journey "$kind-slash" -MuSmoke "$port" "$pin" -MuSlash
    journey "$kind-dock" -MuSmoke "$port" "$pin" -MuDock
    journey "$kind-artifact" -MuSmoke "$port" "$pin" -MuArtifact
    journey "$kind-review" -MuSmoke "$port" "$pin" -MuReview
    journey "$kind-terminals" -MuSmoke "$port" "$pin" -MuSmokeLifecycle
    journey "$kind-gateway" -MuSmoke "$port" "$pin" -MuGateway
    journey "$kind-gateway-review" -MuSmoke "$port" "$pin" -MuGateway -MuReview
    journey "$kind-banner" -MuSmoke "$port" "$pin" -MuSplit -MuBanner
    journey "$kind-split" -MuSmoke "$port" "$pin" -MuSplit
    journey "$kind-resume" -MuSmoke "$port" "$pin" -MuResume
    journey "$kind-secret" -MuSmoke "$port" "$pin" -MuResume -MuSecret
    journey "$kind-legacy-busy" -MuSmoke "$port" "$pin" -MuResume -MuLegacy
    if [[ $kind = ipad ]]; then
        journey "$kind-split-jobs" -MuSmoke "$port" "$pin" -MuSplit -MuJobs
        journey "$kind-split-usage" -MuSmoke "$port" "$pin" -MuSplit -MuUsage
    fi
    xcrun simctl shutdown "$udid"
    xcrun simctl delete "$udid"
    udid=
    echo "smoke passed on $type_name"
done
