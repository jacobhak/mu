#!/usr/bin/env bash
# One APFS CoW snapshot per target per CI runner slot (or shared offload cache). Builds run in the checkout,
# never in the snapshot. For ios-derived, Build/Products is stripped so stale products never cross commits.
set -u -o pipefail

usage() { printf 'usage: %s restore|save [mu|ios|ios-derived]\n' "$0" >&2; exit 2; }
case ${1:-} in
  restore|save) action=$1 ;;
  *) usage ;;
esac
case ${2:-} in
  '') kind=target subdir=target cache_name=.mu-pr-target-v1 max_gib=20 ;;
  mu) kind=mu subdir=target cache_name=.mu-pr-mu-target-v1 max_gib=12 ;;
  ios) kind=ios subdir=ios/rust/target cache_name=.mu-pr-ios-target-v1 max_gib=8 ;;
  ios-derived) kind=ios-derived subdir=ios/build/uitest-derived cache_name=.mu-pr-ios-derived-v1 max_gib=6 ;;
  *) usage ;;
esac

start=$SECONDS
log() { printf 'mac-target %s %s %s elapsed_s=%s\n' "$action" "$kind" "$*" "$((SECONDS - start))"; }
skip() { log "$*"; exit 0; }

[ "$(uname -s)" = Darwin ] || skip 'skip: not macOS'
if [[ -n ${RUNNER_TEMP:-} && -n ${GITHUB_WORKSPACE:-} ]]; then
  # GitHub puts RUNNER_TEMP at <slot>/_work/_temp. The supervisor wipes only _work.
  mode=ci
  temp=$(cd "${RUNNER_TEMP:?}" && pwd -P) || skip 'skip: missing runner temp'
  workspace=$(cd "${GITHUB_WORKSPACE:?}" && pwd -P) || skip 'skip: missing workspace'
  case "$temp" in */_work/_temp) work=${temp%/_temp} ;; *) skip 'skip: unknown runner layout' ;; esac
  case "$workspace" in "$work"/*/*) ;; *) skip 'skip: unknown workspace layout' ;; esac
  cache=${work%/_work}/$cache_name
elif [[ -n ${OFFLOAD_JOB_DIR:-} && -n ${OFFLOAD_WORKDIR:-} ]]; then
  mode=offload
  job_dir=$(cd "${OFFLOAD_JOB_DIR:?}" && pwd -P) || skip 'skip: missing offload job dir'
  workspace=$(cd "${OFFLOAD_WORKDIR:?}" && pwd -P) || skip 'skip: missing offload workdir'
  [ "$workspace" = "$job_dir/work" ] || skip 'skip: unknown offload layout'
  cache_parent=${job_dir%/*}/.mu-offload-cache
  [ ! -L "$cache_parent" ] || skip 'skip: unexpected cache parent symlink'
  mkdir -p "$cache_parent" || skip 'skip: cache parent unavailable'
  [ "$(cd "$cache_parent" && pwd -P)" = "$cache_parent" ] || skip 'skip: unexpected cache parent symlink'
  cache=$cache_parent/$cache_name
else
  skip 'skip: not a runner or offload checkout'
fi

snapshot=$cache/snapshot
staging=$cache/staging
target=$workspace/$subdir
max_kib=${MU_MAC_TARGET_MAX_KIB:-$((max_gib * 1024 * 1024))}
reserve_kib=${MU_MAC_TARGET_RESERVE_KIB:-$((8 * 1024 * 1024))}

[ ! -L "$cache" ] || skip 'skip: unexpected cache symlink'
mkdir -p "$cache" || skip 'skip: cache directory unavailable'
if [ "$mode" = offload ] && [ "${MU_MAC_TARGET_LOCKED:-0}" != 1 ]; then
  command -v lockf >/dev/null 2>&1 || skip 'skip: lockf unavailable'
  wait_s=0
  [ "$action" = restore ] && wait_s=10
  rc=0
  MU_MAC_TARGET_LOCKED=1 lockf -s -t "$wait_s" "$cache/lock" "$0" "$@" || rc=$?
  [ "$rc" -eq 75 ] && skip 'skip: cache busy'
  exit "$rc"
fi
# Serialized per CI slot or offload cache lock; recover staging left by a cancelled copy.
rm -rf "$staging" || skip 'skip: cannot clear staging'
[[ ! -L $snapshot && ! -L $target ]] || skip 'skip: unexpected symlink'
if [ "$action" = save ] && [ ! -d "$target" ]; then
  skip 'skip: no target'
fi
parent=${target%/*}
if [ "$action" = restore ] && [ ! -e "$parent" ]; then
  check=$parent
  while [ "$check" != "$workspace" ] && [ ! -e "$check" ]; do
    check=${check%/*}
  done
  [ "$(cd "$check" && pwd -P)" = "$check" ] || skip 'skip: unexpected parent symlink'
  mkdir -p "$parent" || skip 'skip: cannot create target parent'
fi
[ -d "$parent" ] && [ "$(cd "$parent" && pwd -P)" = "$parent" ] || skip 'skip: unexpected parent symlink'

# Require the same APFS volume so cp -c performs a copy-on-write clone rather than duplicating blocks.
volume=$(stat -f %d "$cache") || skip 'skip: cannot determine cache device'
[ "$volume" = "$(stat -f %d "$workspace")" ] || skip 'skip: different cache/workspace devices'
free_kib=$(LC_ALL=C df -kPT apfs "$cache" | awk 'NR == 2 { print $4 }')
case "$free_kib" in ''|*[!0-9]*) skip 'skip: cannot determine APFS free space' ;; esac

if [ "$action" = restore ]; then
  [ ! -e "$target" ] || skip 'skip: checkout already has a target'
  source=$snapshot
  destination=$target
  [ -d "$source" ] || skip 'miss: no snapshot'
else
  source=$target
  destination=$snapshot
  [ -d "$source" ] || skip 'skip: no target'
fi
[ "$volume" = "$(stat -f %d "$source")" ] || skip 'skip: different source device'
if [ "$action" = save ] && [ "$kind" != ios-derived ]; then
  # Reap accumulated old Cargo build-dir hashes so snapshots stay below max_gib instead of skipping saves permanently.
  rm -rf "$source/tmp" "$source/cargo-timings" "$source"/*/incremental "$source"/*/*/incremental
  # Keep enough hashes for crates with multiple active versions/host+target units (e.g. getrandom=8, libc=6).
  max_hashes=${MU_MAC_TARGET_MAX_HASHES:-24}
  for build_dir in "$source"/*/build "$source"/*/*/build; do
    [ -d "$build_dir" ] || continue
    for crate_dir in "$build_dir"/*; do
      [ -d "$crate_dir" ] || continue
      idx=0
      while IFS= read -r hash_name; do
        [ -n "$hash_name" ] || continue
        idx=$((idx + 1))
        if [ "$idx" -gt "$max_hashes" ]; then
          rm -rf "${crate_dir:?}/${hash_name:?}"
        fi
      done < <(LC_ALL=C ls -1t "$crate_dir" 2>/dev/null || true)
    done
  done
fi
size_kib=$(du -sklx "$source" | cut -f 1) || skip 'skip: cannot size source'
case "$size_kib" in ''|*[!0-9]*) skip 'skip: invalid source size' ;; esac
metrics="size_kib=$size_kib free_kib=$free_kib"

if [ "$free_kib" -lt "$reserve_kib" ] || { [ "$action" = restore ] && [ "$size_kib" -gt "$max_kib" ]; }; then
  rm -rf "$snapshot" || skip "skip: cannot evict snapshot $metrics"
  skip "evicted: cache over limit or low disk $metrics"
fi
[ "$size_kib" -le "$max_kib" ] || skip "skip: target over limit $metrics"

if ! cp -cRpPx "$source" "$staging"; then
  rm -rf "$staging"
  skip "skip: clone failed $metrics"
fi
if [ "$kind" = ios-derived ] && [ -e "$staging/Build" ]; then
  if [ -L "$staging/Build" ] || ! rm -rf "$staging/Build/Products"; then
    rm -rf "$staging"
    skip "skip: cannot strip Build/Products $metrics"
  fi
fi
# Publish only the complete clone. A failed/interrupted restore never leaves a partial target.
if { [ "$action" = restore ] || rm -rf "$snapshot"; } && mv "$staging" "$destination"; then
  log "ok $metrics"
else
  rm -rf "$staging"
  skip "skip: cannot publish clone $metrics"
fi
