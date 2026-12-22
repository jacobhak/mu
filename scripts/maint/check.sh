#!/usr/bin/env bash
# Usage: check.sh <worktree> <outdir>. Exit 75 for unavailable infrastructure, 1 for a failed check.
set -uo pipefail
wt="$(cd "${1:?usage: check.sh <worktree> <outdir>}" && pwd)" || exit 75
out="${2:?usage: check.sh <worktree> <outdir>}"
MAINT="${MAINT:-$HOME/.mu/maint}"
mkdir -p "$out" || exit 75
out="$(cd "$out" && pwd)" || exit 75
cd "$wt" || exit 75
stage_secs="${MU_MAINT_STAGE_SECS:-2400}"
case "$(uname -s)/$(uname -m)" in
  Linux/x86_64) arch=amd64 ;;
  Linux/aarch64|Linux/arm64) arch=arm64 ;;
  *) echo 'maintenance needs a matching Linux offload worker' >&2; exit 75 ;;
esac
sha=$(git rev-parse --short=12 HEAD) || exit 75

# Only a failure reported by the remote command is evidence against the candidate.
offload_run() {
  local log attempt rc
  log=$(mktemp) || return 75
  for attempt in 1 2; do
    timeout "$stage_secs" offload run --arch "$arch" "$@" 2>&1 | tee "$log"
    rc=${PIPESTATUS[0]}
    if [ "$rc" = 0 ]; then break; fi
    if grep -qx 'maint: worker check failed' "$log"; then rc=1; break; fi
    rc=75
    if [ "$attempt" = 1 ]; then echo 'offload: retrying after worker failure'; fi
  done
  rm -f "$log"
  return "$rc"
}
worker=(-- env CARGO_BUILD_JOBS="${MU_MAINT_OFFLOAD_JOBS:-2}" MU_BUILD_SHA="$sha" bash -c
  '"$@" || { echo "maint: worker check failed" >&2; exit 1; }' maint)

cmd_build() {
  local b fetch=()
  for b in mu mu-gateway mu-web mu-mcp-http mu-predict mu-memory; do
    fetch+=(--fetch "target/release/$b")
  done
  offload_run "${fetch[@]}" "${worker[@]}" bash -ec '
    cargo build --release --workspace --exclude mu-gui --locked
    scripts/build-mcp-http.sh build
  ' || return $?
  # The catalog check reads the bot's local upstream mirror.
  scripts/maint/gen-catalog.sh --check && node --test scripts/maint/gen-catalog.test.mjs && scripts/maint/test-only.test.sh
}
cmd_test() {
  # --fetch merges directories, so discard harnesses from an earlier candidate.
  rm -rf target/maint-contracts || return 75
  offload_run --fetch target/maint-contracts "${worker[@]}" bash -ec '
    scripts/ci-checks.sh
    scripts/maint/contract-bins.sh
  '
}
cmd_contract() {
  local ver omp pi_ver pi bin
  ver="$(sed -n 's/^omp = "\(.*\)"/\1/p' upstream.toml)"
  omp="$MAINT/omp/$ver/omp"
  timeout "$stage_secs" scripts/fetch-omp.sh "$ver" "$omp" || return 1
  for bin in target/maint-contracts/*; do
    [ -x "$bin" ] || { echo 'missing contract binaries' >&2; return 75; }
    MU_GATEWAY_OMP="$omp" timeout "$stage_secs" "$bin" --ignored contract_ || return 1
  done
  pi_ver="$(sed -n 's/^pi = "\(.*\)"/\1/p' upstream.toml)"
  pi="$MAINT/pi/$pi_ver/pi"
  timeout "$stage_secs" scripts/fetch-pi.sh "$pi_ver" "$pi" \
    && MU_GATEWAY_PI="$pi" timeout "$stage_secs" node --test plugins/gateway-pi/test/*.test.mjs
}
cmd_smoke() {
  local script rc
  for script in scripts/smoke.sh scripts/smoke-runtimes.sh; do
    timeout 900 "$script" "$wt/target/release/mu" || {
      rc=$?
      if [ "$rc" = 124 ]; then echo "$script timed out"; return 75; fi
      return "$rc"
    }
  done
}

rm -f "$out"/*.retried "$out/reduced"
: > "$out/check.txt"
failed=0
for s in build test contract smoke; do
  if [ "$failed" != 0 ]; then
    echo "$s skipped" >> "$out/check.txt"
  elif "cmd_$s" > "$out/$s.log" 2>&1; then
    echo "$s ok" >> "$out/check.txt"
  else
    rc=$?
    if [ "$s" = smoke ] && [ "$rc" != 75 ]; then
      if cmd_smoke >> "$out/$s.log" 2>&1; then
        touch "$out/smoke.retried"
        echo 'smoke ok (retried)' >> "$out/check.txt"
        continue
      else
        rc=$?
      fi
    fi
    if [ "$rc" = 75 ]; then
      echo "$s infrastructure failure" >> "$out/check.txt"
      failed=75
    else
      echo "$s FAILED" >> "$out/check.txt"
      failed=1
    fi
  fi
done
if ! grep -q '^smoke skipped' "$out/check.txt" && grep -q 'live @smol and native TUI instead' "$out/smoke.log" 2>/dev/null; then
  touch "$out/reduced"
  echo 'Reduced coverage: live @smol and native TUI; gateway unavailable' >> "$out/check.txt"
fi
cat "$out/check.txt"
exit "$failed"
