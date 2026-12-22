#!/usr/bin/env bash
# Usage: run.sh nightly|digest
# Launch one coordinator. Only publish outcomes supported by its local checks.
set -Eeuo pipefail
MODE="${1:?usage: run.sh nightly|digest}"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/lib.sh"

[ -x "$MU" ] || { echo "run.sh: $MU is not installed (run scripts/install.sh first)" >&2; exit 1; }
exec 9> "$MAINT/lock"
if ! flock -n 9; then
  log "another maint run holds the lock; exiting"
  exit 0
fi

TS="$(date +%Y%m%d-%H%M%S)"
RUN="$MAINT/runs/$TS-$MODE"
mkdir -p "$RUN"
git -C "$CLONE" fetch -q --tags origin
BASE=$(git -C "$CLONE" rev-parse origin/main)
export BASE RUN MODE REPO
wt="$MAINT/wt/$MODE"

# pr_create <branch> <title> <bodyfile> <label>...
pr_create() {
  local branch="$1" title="$2" body="$3"; shift 3
  local labels=() l
  for l in "$@"; do labels+=(--label "$l"); done
  ghw pr create -R "$REPO" --base main --head "$branch" --title "$title" --body-file "$body" "${labels[@]}"
}

# pr_update <number> <title> <bodyfile> <label>...: retitle an open PR and swap its maint status labels.
# REST, not `gh pr edit`: older gh releases fail that command on the retired classic-projects query.
pr_update() {
  local n="$1" title="$2" body="$3"; shift 3
  local add=() l
  ghw api --silent -X PATCH "repos/$REPO/pulls/$n" -f title="$title" -F body=@"$body"
  for l in maint:auto maint:needs-review maint:red; do
    [[ " $* " == *" $l "* ]] || ghw api --silent -X DELETE "repos/$REPO/issues/$n/labels/$l" 2>/dev/null || true
  done
  for l in "$@"; do add+=(-f "labels[]=$l"); done
  ghw api --silent -X POST "repos/$REPO/issues/$n/labels" "${add[@]}"
}

ci_wait() {
  local sha="$1" deadline state
  deadline=$((SECONDS + ${MU_MAINT_CI_WAIT_SECS:-3600}))
  while :; do
    state="$(gh api "repos/$REPO/commits/$sha/check-runs?per_page=100" -q '[.check_runs[] | select(.name == "check")] | sort_by(.id) | last | if . == null then "" elif .status != "completed" then "pending" else .conclusion end' 2> /dev/null || true)"
    case "$state" in
      success) return 0 ;;
      "" | pending) ;;
      *) return 1 ;;
    esac
    [ "$SECONDS" -lt "$deadline" ] || return 2
    sleep 30
  done
}

# The specialist's validated output, not the coordinator's account of it.
triage_cleared() {
  local session
  session=$(sed -n 's/^session: //p' "$out.err" | head -1)
  [ -f "$session" ] && jq -es '
    [.[] | .message | select(.role == "toolResult" and .toolName == "task")
      | .details.subagents[]? | select(.agent == "maint-triage")] as $rows
    | ($rows | length) == 1 and $rows[0].data.behaviour_change == false
  ' "$session" >/dev/null
}

publish_bump() {
  local branch=maint/omp-bump pr title url sha ci=0
  local labels=(maint:bump)
  pr=$(cat "$RUN/bump/pr")
  title=$(cat "$RUN/bump/title")
  sha=$(git -C "$wt" rev-parse HEAD)
  test "$(cat "$RUN/baseline/status")" = 0
  test "$(cat "$checked/commit")" = "$sha"
  test -z "$(git -C "$wt" status --porcelain)"
  git -C "$wt" diff --quiet "$BASE" HEAD -- .github
  if [ "$action" = auto ] && [ "$(cat "$RUN/bump/status")" = 0 ] && [ "$status" = 0 ] &&
      { [ "$checked" = "$RUN/bump" ] || [ -f "$checked/test-only" ]; } &&
      [ ! -e "$RUN/baseline/reduced" ] && [ ! -e "$RUN/bump/reduced" ] && [ ! -e "$checked/reduced" ] && triage_cleared; then
    labels+=(maint:auto)
  else
    action=review
    labels+=(maint:needs-review)
    if [ "$status" != 0 ]; then labels+=(maint:red); fi
  fi
  pushw "$wt" push --force-with-lease origin "HEAD:refs/heads/$branch"
  if [ -n "$pr" ]; then
    pr_update "$pr" "$title" "$body" "${labels[@]}"
    url="https://github.com/$REPO/pull/$pr"
  else
    url=$(pr_create "$branch" "$title" "$body" "${labels[@]}")
  fi
  if [ -s "$RUN/findings.md" ]; then
    ghw issue create -R "$REPO" --label maint:finding --title "Maintenance finding: $title" --body-file "$RUN/findings.md"
  fi
  if [ "$action" = auto ]; then
    dry || ci_wait "$sha" || ci=$?
    if [ "$ci" = 0 ]; then
      ghw pr merge "$branch" -R "$REPO" --match-head-commit "$sha" --squash --delete-branch
    else
      local why="the PR's CI run failed"
      [ "$ci" = 1 ] || why="the PR's CI run did not finish within ${MU_MAINT_CI_WAIT_SECS:-3600} s"
      log "bump PR $branch not merged: $why"
      action=review
      local num="${pr:-${url##*/}}"
      ghw api --silent -X POST "repos/$REPO/issues/$num/labels" -f "labels[]=maint:needs-review"
      ghw api --silent -X DELETE "repos/$REPO/issues/$num/labels/maint:auto" 2> /dev/null || true
      ghw pr comment "$num" -R "$REPO" --body "Not auto-merged: $why. The local checks were green."
    fi
  fi
}

case "$MODE" in
  nightly) cap=$(awk -v t="$MU_MAINT_TRIAGE_USD" -v f="$MU_MAINT_FIX_USD" 'BEGIN {print t+f+1}') ;;
  digest) cap=$(awk -v d="$MU_MAINT_DIGEST_USD" 'BEGIN {print d+1}') ;;
  *) echo "unknown mode: $MODE" >&2; exit 2 ;;
esac
worktree "$MODE" "$BASE"
cat > "$RUN/prompt" <<EOF
Run $MODE maintenance at $BASE. Step command: $here/step.sh STEP
Run directory: $RUN (each step has a directory of its name; material is in $RUN/material).
omp clone: $OMPSRC. Task maxCost: maint-triage $MU_MAINT_TRIAGE_USD, maint-fixer $MU_MAINT_FIX_USD, maint-digest $MU_MAINT_DIGEST_USD.
EOF
out="$RUN/decision.json"
body="$RUN/report.md"
rc=0
run_agent maint "$cap" "$wt" "$RUN/prompt" "$out" || rc=$?
if [ "$rc" = 10 ]; then exit 10; fi
if [ "$rc" != 0 ] || ! jq -es 'length == 1 and (.[0].report | type == "string" and test("\\S")) and
    (.[0].action | IN("auto", "review", "blocked", "regression", "digest", "nothing"))' "$out" >/dev/null; then
  reason="Coordinator failed or returned an invalid decision (exit $rc)."
  if grep -qi 'unknown model' "$out.err"; then reason='The provider rejected the coordinator model. Check the default role and provider login.'; fi
  echo "$reason See $(basename "$RUN")/decision.json.err on the bot host." > "$body"
  action=blocked
else
  action=$(jq -r .action "$out")
  jq -r .report "$out" > "$body"
  jq -r '.findings // empty | select(length > 0)' "$out" > "$RUN/findings.md"
fi
case "$MODE:$action" in
  *:blocked)
    issue_upsert maint:bot-error "Maintenance blocked ($MODE)" "$body"
    echo blocked > "$RUN/result"
    exit 75 ;;
  digest:digest|digest:nothing)
    to=$(cat "$RUN/digest/version")
    if [ "$action" = digest ]; then
      ghw issue create -R "$REPO" --label maint:digest --title "omp parity digest v$(cat "$MAINT/digest-last") → v$to" --body-file "$body"
    fi
    if ! dry; then echo "$to" > "$MAINT/digest-last"; fi ;;
  nightly:nothing) test -s "$RUN/bump/skip" ;;
  nightly:regression|nightly:review|nightly:auto)
    checked="$RUN/bump"
    if [ "$action" = regression ]; then checked="$RUN/baseline"; fi
    if [ -d "$RUN/verify" ]; then checked="$RUN/verify"; fi
    status=$(cat "$checked/status")
    [[ $status = 0 || $status = 1 ]]
    { echo; echo '## Checks'; echo '```'; cat "$checked/check.txt"; echo '```'; } >> "$body"
    if [ "$action" = regression ]; then
      test "$(cat "$RUN/baseline/status")" = 1
      if [ "$status" = 0 ]; then
        branch="maint/fix-main-${BASE:0:8}"
        test "$(cat "$checked/commit")" = "$(git -C "$wt" rev-parse HEAD)"
        git -C "$wt" diff --quiet "$BASE" HEAD -- .github
        pushw "$wt" push --force-with-lease origin "HEAD:refs/heads/$branch"
        url=$(pr_create "$branch" "Fix baseline failure at ${BASE:0:8}" "$body" maint:needs-review)
        printf '\nProposed fix: %s\n' "$url" >> "$body"
      fi
      issue_upsert maint:s0 "Maintenance: confirmed regression at ${BASE:0:8}" "$body"
    else
      publish_bump
    fi ;;
  *) log 'Invalid coordinator action'; exit 1 ;;
esac
echo "$action" > "$RUN/result"
log "maint: result=$action"
