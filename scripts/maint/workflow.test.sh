#!/usr/bin/env bash
# Real worktrees, local origin. MU_MAINT_LIVE_BIN optionally exercises the coordinator against fixtures.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.org
export PATH="$tmp/bin:$PATH" CLONE="$tmp/clone" MU="$tmp/bin/mu"
mkdir -p "$tmp/bin" "$tmp/origin" "$tmp/scripts"
cp run.sh step.sh lib.sh test-only.sh material.sh "$tmp/scripts/"
# The Linux timer serialises runs; these fixtures are already sequential.
if ! command -v flock >/dev/null; then ln -s /usr/bin/true "$tmp/bin/flock"; fi
mkdir -p "$tmp/origin/.mu" "$tmp/origin/.omp"
cp -r ../../.mu/agents "$tmp/origin/.mu/"
cp -r ../../.omp/agents "$tmp/origin/.omp/"
printf 'omp = "1.0"\npi = "1.0"\n' > "$tmp/origin/upstream.toml"
git -C "$tmp/origin" init -qb main
git -C "$tmp/origin" add .
git -C "$tmp/origin" commit -qm base
git clone -q "$tmp/origin" "$CLONE"
cat > "$tmp/bin/gh" <<'SH'
#!/bin/bash
echo "$*" >> "$MAINT/gh"
case "$1 $2" in
  'release list') echo v2.0 ;;
  'release view')
    if [ "$3" = v2.0 ]; then echo 'Fixed spelling in the contributor guide.'; else echo v2.0; fi ;;
  'pr create') echo https://example.org/pull/42 ;;
  'api '*/check-runs*) echo success ;;
esac
SH
export OMPSRC="$tmp/omp"
upstream="$tmp/upstream"
git init -qb main "$upstream"
mkdir -p "$upstream/packages/coding-agent/src/cli"
echo 'Contributer guide' > "$upstream/packages/coding-agent/src/cli/README.md"
git -C "$upstream" add .
git -C "$upstream" commit -qm base
git -C "$upstream" tag v1.0
echo 'Contributor guide' > "$upstream/packages/coding-agent/src/cli/README.md"
echo 'Fixed spelling in the contributor guide.' > "$upstream/packages/coding-agent/CHANGELOG.md"
git -C "$upstream" add .
git -C "$upstream" commit -qm 'Correct typo in contributor guide'
git -C "$upstream" tag v2.0
git clone -q "$upstream" "$OMPSRC"
cat > "$tmp/scripts/bump.sh" <<'SH'
#!/bin/bash
printf 'omp = "%s"\npi = "%s"\n' "$2" "$3" > upstream.toml
if [ "$CASE" = pin ]; then exit 76; fi
SH
cat > "$tmp/scripts/check.sh" <<'SH'
#!/bin/bash
case "$CASE:${2##*/}" in
  smoke:baseline) echo 'smoke infrastructure failure' > "$2/check.txt"; echo 'HTTP 404: Unknown model: openai-chatgpt/gpt-6-luna' > "$2/smoke.log"; exit 75 ;;
  regression:baseline) echo 'test FAILED' > "$2/check.txt"; exit 1 ;;
  smoke-bump:bump) echo 'smoke FAILED' > "$2/check.txt"; exit 1 ;;
esac
echo 'test ok' > "$2/check.txt"
SH
cat > "$MU" <<'SH'
#!/bin/bash
set -eu
[ "$3 $4 $5" = '--agent maint --max-cost' ]
[ "$MU_DISABLE_TASK_MODEL_OVERRIDE" = 1 ]
[ "$(git remote get-url --push origin)" = /dev/null ]
[ -z "${GH_TOKEN:-}${GITHUB_TOKEN:-}" ]
step=${2#*Step command: }; step=${step%% *}
echo 'mu: cost $0.125' >&2
action=auto
case "$CASE" in
  startup) echo 'Unknown model' >&2; exit 1 ;;
  malformed) echo 'not json'; exit 0 ;;
  digest) "$step" digest; action=digest ;;
  smoke) "$step" baseline || :; action=blocked ;;
  regression) "$step" baseline || :; touch fix.rs; "$step" verify; action=regression ;;
  *) "$step" baseline; "$step" bump || [[ $CASE = pin || $CASE = smoke-bump ]]
     if [ "$CASE" != missing ]; then
       echo "session: $RUN/session.jsonl" >&2
       echo '{"message":{"role":"toolResult","toolName":"task","details":{"subagents":[{"agent":"maint-triage","data":{"behaviour_change":false}}]}}}' > "$RUN/session.jsonl"
     fi
     if [ "$CASE" = code ]; then touch code.rs; "$step" verify; fi ;;
esac >&2
printf '{"action":"%s","report":"fixture report"}\n' "$action"
SH
chmod +x "$tmp/bin/"* "$tmp/scripts/"*.sh
run() {
  export CASE=$1 MAINT="$tmp/$1"
  mkdir "$MAINT"
  echo 1.0 > "$MAINT/digest-last"
  local rc=0
  "$tmp/scripts/run.sh" "${3:-nightly}" || rc=$?
  if [ "$rc" != "$2" ]; then cat "$MAINT"/runs/*/decision.json* >&2; exit 1; fi
}
if [ -n "${MU_MAINT_LIVE_BIN:-}" ]; then
  export MU="$MU_MAINT_LIVE_BIN" MU_MAINT_DRY_RUN=1
  run smoke 75
  grep -Eiq 'unknown model|404|luna' "$MAINT"/runs/*/report.md || { cat "$MAINT"/runs/*/report.md; exit 1; }
  grep -q 'maint:bot-error' "$MAINT"/logs/*
  run green 0
  grep -q 'pr merge .*--match-head-commit' "$MAINT"/logs/* || { cat "$MAINT"/runs/*/report.md; exit 1; }
  run digest 0 digest
  cat "$MAINT"/runs/*/result
  exit 0
fi
for c in startup malformed smoke; do
  run "$c" 75
  test "$(grep -c '^issue create' "$MAINT/gh")" = 1
  grep -q 'issue create .*maint:bot-error' "$MAINT/gh"
  ! grep -q 'maint:s0' "$MAINT/gh"
done
run regression 0
test "$(grep -c '^issue create' "$MAINT/gh")" = 1
grep -q 'maint:s0' "$MAINT/gh"
grep -q '^pr create .*maint:needs-review' "$MAINT/gh"
run green 0
grep -q '^pr merge .*--match-head-commit' "$MAINT/gh"
# The merge deletes the branch; the next bump must still push.
git -C "$tmp/origin" branch -qD maint/omp-bump
for c in code smoke-bump missing pin; do
  run "$c" 0
  grep -q '^pr create .*maint:needs-review' "$MAINT/gh"
  if grep -q '^pr merge' "$MAINT/gh"; then exit 1; fi
done
grep -q 'maint:red' "$MAINT/gh"
run digest 0 digest
grep -q 'issue create .*maint:digest' "$MAINT/gh"
test "$(cat "$MAINT/digest-last")" = 2.0
