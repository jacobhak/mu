#!/usr/bin/env bash
# Usage: run.sh nightly|digest
# Launch the coordinator and publish what it produced. The PR's CI checks a bump; the bot gets up to
# MU_MAINT_CI_ROUNDS rounds to fix its failures. Only a bump that CI passed and that needed no review merges.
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
# --prune: pushes lease against origin/*, which must not outlive a merged branch.
git -C "$CLONE" fetch -q --prune --tags origin
BASE=$(git -C "$CLONE" rev-parse origin/main)
export BASE RUN MODE REPO
wt="$MAINT/wt/$MODE"
branch=maint/omp-bump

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

# ci_wait <sha>: 0 when its latest `check` run passed, 1 when it failed, 2 when it did not finish in time.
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
  session=$(sed -n 's/^session: //p' "$RUN/decision.json.err" | head -1)
  [ -f "$session" ] && jq -es '
    [.[] | .message | select(.role == "toolResult" and .toolName == "task")
      | .details.subagents[]? | select(.agent == "maint-triage")] as $rows
    | ($rows | length) == 1 and $rows[0].data.behaviour_change == false
  ' "$session" >/dev/null
}

# Every fix committed after the bump touches only tests or docs.
fixes_test_only() {
  local d
  for d in "$RUN"/commit "$RUN"/commit-*; do
    [ ! -d "$d" ] || [ -f "$d/test-only" ] || return 1
  done
}

# Merges without review once CI passes: the coordinator said `auto`, triage found no behaviour change, the pin
# resolved and every fix touched only tests or docs.
auto_eligible() {
  [ "$first" = auto ] && grep -qx 'bump ok' "$RUN/bump/status.txt" && fixes_test_only && triage_cleared
}

# coordinate <cap> <out> <body> <actions>: run the coordinator on $RUN/prompt; sets $action (`budget` when the
# monthly budget is used up), writes its report.
coordinate() {
  local cap="$1" out="$2" body="$3" actions="$4" rc=0 reason
  run_agent maint "$cap" "$wt" "$RUN/prompt" "$out" || rc=$?
  if [ "$rc" = 10 ]; then action=budget; return; fi
  if [ "$rc" != 0 ] || ! jq -es --arg a "$actions" 'length == 1 and (.[0].report | type == "string" and test("\\S")) and
      (.[0].action | IN($a | split(" ")[]))' "$out" >/dev/null; then
    reason="Coordinator failed or returned an invalid decision (exit $rc)."
    if grep -qi 'unknown model' "$out.err"; then reason='ChatGPT rejected the pinned coordinator model. Check that the signed-in plan has access to it.'; fi
    echo "$reason See $(basename "$RUN")/$(basename "$out").err on the bot host." > "$body"
    action=blocked
  else
    action=$(jq -r .action "$out")
    jq -r .report "$out" > "$body"
    jq -r '.findings // empty | select(length > 0)' "$out" >> "$RUN/findings.md"
  fi
}

# The bump commit and any fix after it, with nothing left uncommitted.
committed() {
  [ -f "$RUN/bump/commit" ] && [ -z "$(git -C "$wt" status --porcelain)" ] &&
    git -C "$wt" merge-base --is-ancestor "$(cat "$RUN/bump/commit")" HEAD
}

# A fixer that stopped before the commit step leaves its edits uncommitted; keep them for review.
keep_leftovers() {
  [ -f "$RUN/bump/commit" ] && [ -n "$(git -C "$wt" status --porcelain)" ] || return 0
  git -C "$wt" add -A
  if git -C "$wt" diff --cached --quiet -- .github; then git -C "$wt" commit -qm 'Unfinished maintenance fix'; fi
}

file_findings() {
  if [ -s "$RUN/findings.md" ]; then
    ghw issue create -R "$REPO" --label maint:finding --title "Maintenance finding: $(cat "$RUN/bump/title")" --body-file "$RUN/findings.md"
  fi
}

blocked() {
  issue_upsert maint:bot-error "Maintenance blocked ($MODE)" "$1"
  echo blocked > "$RUN/result"
  exit 75
}

# publish <label>...: push HEAD to the bump branch and open or update its PR with the report in $body.
publish() {
  local pr title
  pr=$(cat "$RUN/bump/pr")
  title=$(cat "$RUN/bump/title")
  git -C "$wt" diff --quiet "$BASE" HEAD -- .github
  pushw "$wt" push --force-with-lease origin "HEAD:refs/heads/$branch"
  if [ -n "$pr" ]; then
    pr_update "$pr" "$title" "$body" "$@"
    num=$pr
  else
    num=$(pr_create "$branch" "$title" "$body" "$@")
    num=${num##*/}
  fi
  url="https://github.com/$REPO/pull/$num"
}

relabel() {
  local label="$1" l
  shift
  for l in "$@"; do ghw api --silent -X DELETE "repos/$REPO/issues/$num/labels/$l" 2> /dev/null || true; done
  [ -z "$label" ] || ghw api --silent -X POST "repos/$REPO/issues/$num/labels" -f "labels[]=$label"
}

# The log of the failed `check` job on <sha>. Per job: the workflow's other jobs may still be running.
ci_logs() {
  local sha="$1" dir="$2" id
  mkdir -p "$dir"
  id=$(gh api "repos/$REPO/commits/$sha/check-runs?per_page=100" \
    -q '[.check_runs[] | select(.name == "check")] | sort_by(.id) | last | .id') || return 1
  [ -n "$id" ] && gh api "repos/$REPO/actions/jobs/$id/logs" > "$dir/failed.log"
}

body="$RUN/report.md"
: > "$RUN/findings.md"

if [ "$MODE" = digest ]; then
  worktree digest "$BASE"
  cat > "$RUN/prompt" <<EOP
Run digest maintenance at $BASE. Step command: $here/step.sh STEP
Run directory: $RUN (each step has a directory of its name; material is in $RUN/material).
omp clone: $OMPSRC. Task maxCost: maint-digest $MU_MAINT_DIGEST_USD.
EOP
  coordinate "$(awk -v d="$MU_MAINT_DIGEST_USD" 'BEGIN {print d+1}')" "$RUN/decision.json" "$body" "digest nothing blocked"
  case "$action" in
    budget) exit 10 ;;
    blocked) blocked "$body" ;;
  esac
  to=$(cat "$RUN/digest/version")
  if [ "$action" = digest ]; then
    ghw issue create -R "$REPO" --label maint:digest --title "omp parity digest v$(cat "$MAINT/digest-last") → v$to" --body-file "$body"
  fi
  if ! dry; then echo "$to" > "$MAINT/digest-last"; fi
  echo "$action" > "$RUN/result"
  log "maint: result=$action"
  exit 0
fi
[ "$MODE" = nightly ] || { echo "unknown mode: $MODE" >&2; exit 2; }

# Main's CI stands in for a baseline: never bump onto a red or unfinished main.
main_ci=0
dry || ci_wait "$BASE" || main_ci=$?
if [ "$main_ci" != 0 ]; then
  why="failed"
  [ "$main_ci" = 1 ] || why="did not finish within ${MU_MAINT_CI_WAIT_SECS:-3600} s"
  echo "Main's CI \`check\` run at ${BASE:0:8} $why, so no bump was attempted. The next run retries once main is green." > "$body"
  blocked "$body"
fi

worktree nightly "$BASE"
cat > "$RUN/prompt" <<EOP
Run nightly maintenance at $BASE. Step command: $here/step.sh STEP
Run directory: $RUN (each step has a directory of its name; material is in $RUN/material).
omp clone: $OMPSRC. Task maxCost: maint-triage $MU_MAINT_TRIAGE_USD, maint-fixer $MU_MAINT_FIX_USD.
EOP
coordinate "$(awk -v t="$MU_MAINT_TRIAGE_USD" -v f="$MU_MAINT_FIX_USD" 'BEGIN {print t+f+1}')" \
  "$RUN/decision.json" "$body" "nothing blocked review auto"
first=$action
case "$first" in
  budget) exit 10 ;;
  nothing)
    test -s "$RUN/bump/skip"
    echo nothing > "$RUN/result"
    exit 0 ;;
  blocked)
    # Committed work still goes up for review, so the PR's CI can check it.
    keep_leftovers
    if committed; then
      publish maint:bump maint:needs-review
      file_findings
      printf '\nThe bump is up for review in %s.\n' "$url" >> "$body"
    fi
    blocked "$body" ;;
esac
committed
if auto_eligible; then publish maint:bump maint:auto; else publish maint:bump maint:needs-review; fi

# Wait for the PR's CI; on a failure the coordinator sends the fixer at the failed logs.
round=0 ci=0 stop=""
while :; do
  sha=$(git -C "$wt" rev-parse HEAD)
  ci=0
  dry || ci_wait "$sha" || ci=$?
  if [ "$ci" = 0 ]; then break; fi
  if [ "$ci" = 2 ]; then stop="the PR's CI did not finish within ${MU_MAINT_CI_WAIT_SECS:-3600} s"; break; fi
  if [ "$round" -ge "${MU_MAINT_CI_ROUNDS:-2}" ]; then stop="CI still failed after $round fix rounds"; break; fi
  round=$((round + 1))
  if ! ci_logs "$sha" "$RUN/ci-$round"; then stop="the failed CI logs could not be fetched"; break; fi
  cat > "$RUN/prompt" <<EOP
Fix CI round $round of nightly maintenance at $BASE: the bump PR's CI failed at ${sha:0:12}. Step command: $here/step.sh STEP
Run directory: $RUN. Failed job logs: $RUN/ci-$round/failed.log. Task maxCost: maint-fixer $MU_MAINT_FIX_USD.
EOP
  export ROUND=$round
  coordinate "$(awk -v f="$MU_MAINT_FIX_USD" 'BEGIN {print f+1}')" "$RUN/decision-$round.json" "$RUN/report-$round.md" "review blocked"
  unset ROUND
  if [ "$action" = budget ]; then stop="the monthly agent budget ran out"; break; fi
  if [ "$action" != review ] || ! committed || [ "$(git -C "$wt" rev-parse HEAD)" = "$sha" ]; then
    stop="the CI fix in round $round did not produce a commit"
    ghw pr comment "$num" -R "$REPO" --body-file "$RUN/report-$round.md"
    if [ "$action" = blocked ]; then repair_blocked=1; fi
    break
  fi
  pushw "$wt" push --force-with-lease origin "HEAD:refs/heads/$branch"
  ghw pr comment "$num" -R "$REPO" --body-file "$RUN/report-$round.md"
done

if [ "$ci" = 0 ] && auto_eligible; then
  ghw pr merge "$num" -R "$REPO" --match-head-commit "$sha" --squash --delete-branch
  result=auto
else
  result=review
  relabel maint:needs-review maint:auto
  if [ "$ci" = 1 ]; then relabel maint:red; fi
  if [ "$ci" = 0 ] && [ "$first" = auto ]; then
    ghw pr comment "$num" -R "$REPO" --body "Not auto-merged: CI passed, but the bump needs review (triage concerns or a fix beyond tests and docs)."
  elif [ -n "$stop" ]; then
    ghw pr comment "$num" -R "$REPO" --body "Not merged: $stop."
  fi
fi
file_findings
if [ -n "${repair_blocked:-}" ]; then
  printf '\nThe bump PR %s is left for review.\n' "$url" >> "$RUN/report-$round.md"
  blocked "$RUN/report-$round.md"
fi
echo "$result" > "$RUN/result"
log "maint: result=$result"
