#!/usr/bin/env bash
set -euo pipefail

helper=$(cd "$(dirname "$0")" && pwd)/ci-mac-target.sh
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export MU_MAC_TARGET_MAX_KIB=1024 MU_MAC_TARGET_RESERVE_KIB=0

checkout() {
  export RUNNER_TEMP="$root/$1/_work/_temp" GITHUB_WORKSPACE="$root/$1/_work/mu/mu"
  mkdir -p "$RUNNER_TEMP" "$GITHUB_WORKSPACE"
  target=$GITHUB_WORKSPACE/target
}

checkout first
"$helper" restore
[ ! -e "$target" ]
mkdir -p "$target/debug"
printf 'first\n' > "$target/debug/example"
"$helper" save

# Simulate a later job on this slot after the JIT supervisor wipes _work.
rm -rf "$root/first/_work"
checkout first
"$helper" restore
[ "$(cat "$target/debug/example")" = first ]
printf 'unsaved\n' > "$target/debug/example"
rm -rf "$target"
"$helper" restore
[ "$(cat "$target/debug/example")" = first ]

# A successful replacement supersedes the old snapshot; an oversized save does not.
printf 'second\n' > "$target/debug/example"
"$helper" save
printf 'oversized\n' > "$target/debug/example"
MU_MAC_TARGET_MAX_KIB=1 "$helper" save
rm -rf "$target"
"$helper" restore
[ "$(cat "$target/debug/example")" = second ]

# A partial clone is never published (and a later restore still works).
mkdir "$root/bin"
cat > "$root/bin/cp" <<'STUB'
#!/bin/bash
mkdir "$3"
touch "$3/partial"
exit 1
STUB
chmod +x "$root/bin/cp"
rm -rf "$target"
PATH="$root/bin:$PATH" "$helper" restore
[ ! -e "$target" ]
"$helper" restore
[ "$(cat "$target/debug/example")" = second ]

checkout other
"$helper" restore
[ ! -e "$target" ]

# A snapshot above the restore cap is evicted and cannot warm the next job.
checkout first
rm -rf "$target"
MU_MAC_TARGET_MAX_KIB=1 "$helper" restore
"$helper" restore
[ ! -e "$target" ]

# The iOS target has its own snapshot: neither kind restores or replaces the other.
checkout mobile
mkdir -p "$GITHUB_WORKSPACE/ios/rust" "$target"
ios_target=$GITHUB_WORKSPACE/ios/rust/target
printf 'desktop\n' > "$target/example"
"$helper" save
"$helper" restore ios
[ ! -e "$ios_target" ]
mkdir "$ios_target"
printf 'ios\n' > "$ios_target/example"
"$helper" save ios
rm -rf "$root/mobile/_work"
checkout mobile
mkdir -p "$GITHUB_WORKSPACE/ios/rust"
"$helper" restore ios
[ ! -e "$target" ]
[ "$(cat "$ios_target/example")" = ios ]
"$helper" restore
[ "$(cat "$target/example")" = desktop ]

# A symlinked parent must not redirect the restore outside the checkout.
rm -rf "$GITHUB_WORKSPACE/ios"
mkdir -p "$root/elsewhere/rust"
ln -s "$root/elsewhere" "$GITHUB_WORKSPACE/ios"
"$helper" restore ios
[ ! -e "$root/elsewhere/rust/target" ]

# ios-derived preserves Build/Intermediates.noindex and strips Build/Products.
checkout derived
mkdir -p "$GITHUB_WORKSPACE/ios/build/uitest-derived/Build/Intermediates.noindex" \
  "$GITHUB_WORKSPACE/ios/build/uitest-derived/Build/Products"
printf 'obj\n' > "$GITHUB_WORKSPACE/ios/build/uitest-derived/Build/Intermediates.noindex/a.o"
printf 'stale\n' > "$GITHUB_WORKSPACE/ios/build/uitest-derived/Build/Products/MuSpike.app"
"$helper" save ios-derived
rm -rf "$root/derived/_work"
checkout derived
mkdir -p "$GITHUB_WORKSPACE/ios"
"$helper" restore ios-derived
[ "$(cat "$GITHUB_WORKSPACE/ios/build/uitest-derived/Build/Intermediates.noindex/a.o")" = obj ]
[ ! -e "$GITHUB_WORKSPACE/ios/build/uitest-derived/Build/Products" ]

# Offload jobs share a cache directory beside OFFLOAD_JOB_DIR without RUNNER_TEMP.
unset RUNNER_TEMP GITHUB_WORKSPACE
export OFFLOAD_JOB_DIR="$root/offload/offload-mu-11111111"
export OFFLOAD_WORKDIR="$OFFLOAD_JOB_DIR/work"
mkdir -p "$OFFLOAD_WORKDIR/ios/rust/target"
printf 'warm\n' > "$OFFLOAD_WORKDIR/ios/rust/target/marker"
"$helper" save ios
export OFFLOAD_JOB_DIR="$root/offload/offload-mu-22222222"
export OFFLOAD_WORKDIR="$OFFLOAD_JOB_DIR/work"
mkdir -p "$OFFLOAD_WORKDIR/ios/rust"
"$helper" restore ios
[ "$(cat "$OFFLOAD_WORKDIR/ios/rust/target/marker")" = warm ]

# Save prunes old Cargo build-dir hashes beyond MU_MAC_TARGET_MAX_HASHES before checking the size cap.
checkout prune
mkdir -p "$target/debug/build/mu-base/h1" "$target/debug/build/mu-base/h2" "$target/debug/build/mu-base/h3" \
  "$target/tmp" "$target/debug/incremental"
printf 'old\n' > "$target/debug/build/mu-base/h1/lib.rlib"
printf 'mid\n' > "$target/debug/build/mu-base/h2/lib.rlib"
printf 'new\n' > "$target/debug/build/mu-base/h3/lib.rlib"
touch -t 202601010000 "$target/debug/build/mu-base/h1"
touch -t 202601020000 "$target/debug/build/mu-base/h2"
touch -t 202601030000 "$target/debug/build/mu-base/h3"
printf 'tmp\n' > "$target/tmp/junk"
printf 'inc\n' > "$target/debug/incremental/junk"
MU_MAC_TARGET_MAX_HASHES=2 "$helper" save
rm -rf "$target"
"$helper" restore
[ ! -e "$target/debug/build/mu-base/h1" ]
[ -f "$target/debug/build/mu-base/h2/lib.rlib" ]
[ -f "$target/debug/build/mu-base/h3/lib.rlib" ]
[ ! -e "$target/tmp" ]
[ ! -e "$target/debug/incremental" ]

# The mu-only snapshot (used by macos-ios) stays isolated from the full desktop target snapshot.
checkout isolated
mkdir -p "$target"
printf 'gui\n' > "$target/marker"
"$helper" save
rm -rf "$target"
mkdir -p "$target"
printf 'mu-only\n' > "$target/marker"
"$helper" save mu
rm -rf "$target"
"$helper" restore
[ "$(cat "$target/marker")" = gui ]
rm -rf "$target"
"$helper" restore mu
[ "$(cat "$target/marker")" = mu-only ]

printf 'mac-target tests passed\n'
