#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/omp" <<'FAKE'
#!/usr/bin/env bash
[ "$1 $2 $3" = "models ls --json" ] || exit 2
cat "$LIST"
FAKE
chmod +x "$tmp/omp"
export LIST="$tmp/list.json"
unset MU_SMOKE_MODEL MU_SMOKE_MODELS
pick() { "$here/smoke-model.sh" "$tmp/omp"; }
expect() { [ "$1" = "$2" ] || { echo "FAIL $3: got '$1', want '$2'" >&2; exit 1; }; }

echo '{"models":[]}' > "$LIST"
expect "$(pick)" "" "no credentials: nothing to run"

echo '{"models":[{"provider":"openai-codex","id":"gpt-x"},{"provider":"anthropic","id":"claude-haiku-4-5"}]}' > "$LIST"
expect "$(pick)" "anthropic/claude-haiku-4-5" "preference list"

echo '{"models":[{"provider":"openai-codex","id":"gpt-x"}]}' > "$LIST"
expect "$(pick)" "" "do not select an arbitrary paid model"
expect "$(MU_SMOKE_MODELS=openai-codex/gpt-x pick)" "openai-codex/gpt-x" "configured model"
echo '{}' > "$LIST"
rc=0; pick 2>/dev/null || rc=$?
expect "$rc" 75 "listing errors are not an empty catalog"

expect "$(MU_SMOKE_MODEL=a/b pick)" "a/b" "override"
# The CLI can emit a quota warning as a successful assistant message.
ln -s /usr/bin/true "$tmp/agy"
cat > "$tmp/mu" <<'FAKE'
#!/bin/sh
case "$4" in
  antigravity/*) echo '⚠ RESOURCE_EXHAUSTED (code 429): Resource has been exhausted (e.g. check quota).' ;;
  *) echo 'MU_RUNTIME_SMOKE_42' ;;
esac
FAKE
chmod +x "$tmp/mu"
rc=0; PATH="$tmp:$PATH" "$here/smoke-runtimes.sh" "$tmp/mu" || rc=$?
expect "$rc" 75 'runtime quota is not a regression'
echo "ok smoke-model"
