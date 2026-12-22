#!/usr/bin/env bash
# Run: scripts/maint/reporting.test.sh   Cases for lib.sh issue_upsert, on_err and on_term with a fake gh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin"
cat > "$tmp/bin/gh" <<'SH'
#!/bin/sh
# State in $FAKE: issues (one "number label" per line), comments, body. FAKE_LIST_FAIL=1 fails lookups.
case "$1 $2" in
  "issue list")
    [ "${FAKE_LIST_FAIL:-0}" = 1 ] && { echo "boom SECRET-TOKEN" >&2; exit 1; }
    awk -v l="$6" '$2 == l { print $1; exit }' "$FAKE/issues" ;;
  "issue create")
    echo "$(($(wc -l < "$FAKE/issues") + 1)) $6" >> "$FAKE/issues"
    cp "${10}" "$FAKE/body" ;;
  "issue comment") echo comment >> "$FAKE/comments"; cp "$7" "$FAKE/body" ;;
esac
SH
chmod +x "$tmp/bin/gh"

fresh() {
  export FAKE="$tmp/f$1" MAINT="$tmp/m$1" HOME="$tmp/h$1" PATH="$tmp/bin:$PATH"
  rm -rf "$FAKE" "$MAINT"; mkdir -p "$FAKE" "$MAINT"; : > "$FAKE/issues"
  unset MU_MAINT_DRY_RUN FAKE_LIST_FAIL
}
lib() { # shellcheck disable=SC1091
  . "$here/lib.sh"; }
fail() { echo "FAIL: $*" >&2; exit 1; }

# creates when none open, comments when one is
(
  fresh 1; lib; echo hi > "$tmp/b"
  issue_upsert maint:x T "$tmp/b" > /dev/null
  [ "$(wc -l < "$FAKE/issues")" -eq 1 ] || fail "no create"
  issue_upsert maint:x T "$tmp/b" > /dev/null
  [ "$(wc -l < "$FAKE/issues")" -eq 1 ] && [ -s "$FAKE/comments" ] || fail "no comment"
)

# a failing lookup fails closed: nothing created, gh stderr not logged
(
  fresh 2; lib; echo hi > "$tmp/b"
  export FAKE_LIST_FAIL=1
  if issue_upsert maint:x T "$tmp/b" > /dev/null; then fail "lookup failure returned 0"; fi
  [ ! -s "$FAKE/issues" ] || fail "created despite lookup failure"
  ! grep -q SECRET "$LOGFILE" || fail "gh stderr leaked to log"
)

# on_err and on_term report mode and exit status, never log contents
(
  fresh 3; MODE=nightly; lib
  echo "token ghp_SECRETLINE" >> "$LOGFILE"
  rc=0; (set +e; (exit 7); on_err) > /dev/null 2>&1 || rc=$?
  [ "$rc" = 7 ] || fail "on_err exit $rc"
  grep -q 'nightly' "$FAKE/body" && grep -q 'exit 7' "$FAKE/body" && grep -q "$LOGFILE" "$FAKE/body" || fail "on_err body"
  ! grep -q SECRETLINE "$FAKE/body" || fail "log content leaked into issue"
  : > "$FAKE/issues"
  rc=0; (on_term) > /dev/null 2>&1 || rc=$?
  [ "$rc" = 143 ] || fail "on_term exit $rc"
  grep -q 'terminated' "$FAKE/body" || fail "on_term body"
  ! grep -q SECRETLINE "$FAKE/body" || fail "log content leaked into issue"
  : > "$FAKE/issues"
  (export FAKE_LIST_FAIL=1; on_term) > /dev/null 2>&1 || true
  [ ! -s "$FAKE/issues" ] || fail "on_term created despite lookup failure"
)
echo ok
