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
printf 'mac-target tests passed\n'
