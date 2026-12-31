#!/usr/bin/env bash
# Real worktrees, local origin, fake gh and coordinator. MU_MAINT_LIVE_BIN optionally exercises the real coordinator.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.org
export PATH="$tmp/bin:$PATH" CLONE="$tmp/clone" MU="$tmp/bin/mu" MU_MAINT_CI_WAIT_SECS=0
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
# CI: main is green unless CASE=main-red; a bump PR fails in ci-red, and in ci-fix until a fix lands.
cat > "$tmp/bin/gh" <<'SH'
#!/bin/bash
echo "$*" >> "$MAINT/gh"
if [[ $* == *'check-runs'*'| .id'* ]]; then echo 99; exit 0; fi
case "$1 $2" in
  'release list') echo v2.0 ;;
  'release view')
    if [ "$3" = v2.0 ]; then echo 'Fixed spelling in the contributor guide.'; else echo v2.0; fi ;;
  'pr create') echo https://example.org/pull/42 ;;
  'api '*/actions/jobs/99/logs) echo 'test result: FAILED' ;;
  'api '*/check-runs*)
    sha=${2#repos/*/commits/}; sha=${sha%%/*}
    subject=$(git -C "$MAINT/wt/nightly" log -1 --format=%s "$sha" 2> /dev/null || true)
    if [ "$sha" = "$BASE" ]; then
      if [ "$CASE" = main-red ]; then echo failure; else echo success; fi
    elif [ "$CASE" = ci-red ] || [ "$CASE" = ci-blocked ] || { [ "$CASE" = ci-fix ] && [ "$subject" != 'Apply maintenance fix' ]; }; then
      echo failure
    else
      echo success
    fi ;;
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
if [ -n "${ROUND:-}" ]; then
  [[ $2 == *"$RUN/ci-$ROUND/failed.log"* ]]
  grep -q FAILED "$RUN/ci-$ROUND/failed.log"
  if [ "$CASE" = ci-blocked ]; then echo '{"action":"blocked","report":"runner lost"}'; exit 0; fi
  mkdir -p docs
  if [ "$CASE" = ci-fix ]; then echo fix > docs/fix.md; else touch "code-$ROUND.rs"; fi
  "$step" commit >&2
  printf '{"action":"review","report":"round %s report"}\n' "$ROUND"
  exit 0
fi
case "$CASE" in
  startup) echo 'Unknown model' >&2; exit 1 ;;
  malformed) echo 'not json'; exit 0 ;;
  digest) "$step" digest; action=digest ;;
  blocked) "$step" bump; touch code.rs; action=blocked ;;
  *) "$step" bump || [ "$CASE" = pin ]
     if [ "$CASE" != missing ]; then
       echo "session: $RUN/session.jsonl" >&2
       echo '{"message":{"role":"toolResult","toolName":"task","details":{"subagents":[{"agent":"maint-triage","data":{"behaviour_change":false}}]}}}' > "$RUN/session.jsonl"
     fi
     if [ "$CASE" = code ]; then touch code.rs; "$step" commit; fi ;;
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
  if [ "$rc" != "$2" ]; then cat "$MAINT"/runs/*/decision*.json* >&2; exit 1; fi
}
no() { if grep -q "$1" "$MAINT/gh"; then echo "unexpected: $1" >&2; exit 1; fi; }
if [ -n "${MU_MAINT_LIVE_BIN:-}" ]; then
  export MU="$MU_MAINT_LIVE_BIN" MU_MAINT_DRY_RUN=1
  run green 0
  cat "$MAINT"/runs/*/result
  run digest 0 digest
  cat "$MAINT"/runs/*/result
  exit 0
fi
for c in startup malformed main-red; do
  run "$c" 75
  test "$(grep -c '^issue create' "$MAINT/gh")" = 1
  grep -q 'issue create .*maint:bot-error' "$MAINT/gh"
  no '^pr create'
done
grep -q 'no bump was attempted' "$MAINT"/runs/*/report.md
run green 0
grep -q '^pr create .*maint:auto' "$MAINT/gh"
grep -q '^pr merge 42 .*--match-head-commit' "$MAINT/gh"
# The merge deletes the branch; the next bump must still push.
git -C "$tmp/origin" branch -qD maint/omp-bump
for c in code missing pin; do
  run "$c" 0
  grep -q '^pr create .*maint:needs-review' "$MAINT/gh"
  no '^pr merge'
done
run blocked 75
grep -q '^pr create .*maint:needs-review' "$MAINT/gh"
grep -q 'issue create .*maint:bot-error' "$MAINT/gh"
grep -q 'up for review in https://github.com/jacobhak/mu/pull/42' "$MAINT"/runs/*/report.md
test "$(git -C "$tmp/origin" log -1 --format=%s maint/omp-bump)" = 'Unfinished maintenance fix'
no '^pr merge'
# A docs-only fix for a failed CI run still merges.
run ci-fix 0
grep -q '^api repos/jacobhak/mu/actions/jobs/99/logs' "$MAINT/gh"
test "$(grep -c '^pr comment 42' "$MAINT/gh")" = 1
grep -q '^pr merge 42' "$MAINT/gh"
# Two code fixes that CI keeps failing leave the PR red.
run ci-red 0
test "$(grep -c 'actions/jobs/99/logs' "$MAINT/gh")" = 2
grep -q 'labels\[\]=maint:red' "$MAINT/gh"
grep -q 'still failed after 2 fix rounds' "$MAINT/gh"
no '^pr merge'
# A repair round that is blocked leaves the PR red and reports the run as blocked.
run ci-blocked 75
grep -q 'labels\[\]=maint:red' "$MAINT/gh"
grep -q 'issue create .*maint:bot-error' "$MAINT/gh"
grep -q 'left for review' "$MAINT"/runs/*/report-1.md
no '^pr merge'
run digest 0 digest
grep -q 'issue create .*maint:digest' "$MAINT/gh"
test "$(cat "$MAINT/digest-last")" = 2.0
