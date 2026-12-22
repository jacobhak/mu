#!/usr/bin/env bash
# Live smoke checks for external CLI runtimes (Antigravity ACP and Claude Code CLI).
# Exercises readiness, model/thinking selection, full built-in tool schemas, and a loopback MCP tool call.
# Skips a runtime when its CLI is not installed or not authenticated on this machine.
# Usage: scripts/smoke-runtimes.sh [path-to-mu]
set -uo pipefail

mu="${1:-target/release/mu}"
if command -v readlink >/dev/null 2>&1 && readlink -f "$mu" >/dev/null 2>&1; then
  mu="$(readlink -f "$mu")"
else
  mu="$(cd "$(dirname "$mu")" && pwd)/$(basename "$mu")"
fi

MU_HOME="$(mktemp -d)"
work="$(mktemp -d)"
export MU_HOME
fail=0
cleanup() { rm -rf "$MU_HOME" "$work"; }
trap cleanup EXIT

pass() { echo "ok   $1"; }
skip() { echo "skip $1"; }
bad() { echo "FAIL $1"; fail=1; }

printf 'MU_RUNTIME_SMOKE_42\n' > "$work/probe.txt"
cd "$work" || exit 1

run_runtime_smoke() {
  local name="$1" model="$2" out err rc
  err="$work/$name.err"
  out="$("$mu" -p "Use the read tool to read probe.txt and reply with only its exact contents." --model "$model" 2>"$err")"
  rc=$?
  if [ "$rc" -ne 0 ] && grep -qiE 'not authenticated|authentication required|not logged in|please log in|sign in' "$err"; then
    skip "$name (not authenticated)"
    return 0
  fi
  if [ "$rc" -eq 0 ] && printf '%s' "$out" | grep -qF "MU_RUNTIME_SMOKE_42"; then
    pass "$name ($model: schema + MCP read)"
  elif grep -qiE 'RESOURCE_EXHAUSTED \(code 429\)|HTTP 429|Individual quota reached' "$err" ||
       grep -qiE 'RESOURCE_EXHAUSTED \(code 429\)|Individual quota reached' <<< "$out"; then
    echo "blocked $name ($model: provider rate limit)"
    if [ "$fail" = 0 ]; then fail=75; fi
  else
    bad "$name ($model: rc=$rc)"
    sed 's/^/     | /' "$err" | head -n 40
    printf '     out: %s\n' "$out"
  fi
}

if command -v antigravity >/dev/null 2>&1 || command -v agy >/dev/null 2>&1; then
  run_runtime_smoke "antigravity" "${MU_SMOKE_ANTIGRAVITY_MODEL:-antigravity/gemini-4-neon:low}"
else
  skip "antigravity (CLI not installed)"
fi

if command -v claude >/dev/null 2>&1; then
  run_runtime_smoke "claude-code" "${MU_SMOKE_CLAUDE_MODEL:-claude-code/haiku:low}"
else
  skip "claude-code (CLI not installed)"
fi

exit $fail
