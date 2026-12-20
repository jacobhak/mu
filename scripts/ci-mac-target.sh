#!/usr/bin/env bash
# One snapshot per target per serial JIT runner slot. Cargo builds in the checkout, never in the snapshot.
# Xcode DerivedData is deliberately not snapshotted: it can carry stale products between commits.
set -u -o pipefail

usage() { printf 'usage: %s restore|save [ios]\n' "$0" >&2; exit 2; }
case ${1:-} in
  restore|save) action=$1 ;;
  *) usage ;;
esac
case ${2:-} in
  '') kind=target subdir=target cache_name=.mu-pr-target-v1 max_gib=20 ;;
  ios) kind=ios subdir=ios/rust/target cache_name=.mu-pr-ios-target-v1 max_gib=4 ;;
  *) usage ;;
esac

start=$SECONDS
log() { printf 'mac-target %s %s %s elapsed_s=%s\n' "$action" "$kind" "$*" "$((SECONDS - start))"; }
skip() { log "$*"; exit 0; }

# GitHub puts RUNNER_TEMP at <slot>/_work/_temp. The supervisor wipes only _work.
[ "$(uname -s)" = Darwin ] || skip 'skip: not macOS'
[[ -n ${RUNNER_TEMP:-} && -n ${GITHUB_WORKSPACE:-} ]] || skip 'skip: not a runner checkout'
temp=$(cd "${RUNNER_TEMP:?}" && pwd -P) || skip 'skip: missing runner temp'
workspace=$(cd "${GITHUB_WORKSPACE:?}" && pwd -P) || skip 'skip: missing workspace'
case "$temp" in */_work/_temp) work=${temp%/_temp} ;; *) skip 'skip: unknown runner layout' ;; esac
case "$workspace" in "$work"/*/*) ;; *) skip 'skip: unknown workspace layout' ;; esac

cache=${work%/_work}/$cache_name
snapshot=$cache/snapshot
staging=$cache/staging
target=$workspace/$subdir
max_kib=${MU_MAC_TARGET_MAX_KIB:-$((max_gib * 1024 * 1024))}
reserve_kib=${MU_MAC_TARGET_RESERVE_KIB:-$((20 * 1024 * 1024))}

[ ! -L "$cache" ] || skip 'skip: unexpected cache symlink'
mkdir -p "$cache" || skip 'skip: cache directory unavailable'
# No two jobs use this slot concurrently; recover staging left by a cancelled copy.
rm -rf "$staging" || skip 'skip: cannot clear staging'
[[ ! -L $snapshot && ! -L $target ]] || skip 'skip: unexpected symlink'
[ "$(cd "${target%/*}" && pwd -P)" = "${target%/*}" ] || skip 'skip: unexpected parent symlink'

# cp -c can silently fall back to a real copy. Require the same APFS volume and
# enough space for even that copy (du -l counts each link, as cp -R copies each).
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
size_kib=$(du -sklx "$source" | cut -f 1) || skip 'skip: cannot size source'
case "$size_kib" in ''|*[!0-9]*) skip 'skip: invalid source size' ;; esac
metrics="size_kib=$size_kib free_kib=$free_kib"

if [ "$free_kib" -lt "$reserve_kib" ] || { [ "$action" = restore ] && [ "$size_kib" -gt "$max_kib" ]; }; then
  rm -rf "$snapshot" || skip "skip: cannot evict snapshot $metrics"
  skip "evicted: cache over limit or low disk $metrics"
fi
[ "$size_kib" -le "$max_kib" ] || skip "skip: target over limit $metrics"
[ "$((free_kib - size_kib))" -ge "$reserve_kib" ] || skip "skip: insufficient copy headroom $metrics"

if ! cp -cRpPx "$source" "$staging"; then
  rm -rf "$staging"
  skip "skip: clone failed $metrics"
fi
# Publish only the complete clone. A failed/interrupted restore never leaves a partial target.
if { [ "$action" = restore ] || rm -rf "$snapshot"; } && mv "$staging" "$destination"; then
  log "ok $metrics"
else
  rm -rf "$staging"
  skip "skip: cannot publish clone $metrics"
fi
