#!/usr/bin/env bash
# Usage: bash scripts/smoke-chatgpt.sh [path-to-mu]
# Live ChatGPT artifact check (using the active profile's sign-in), then the offline native TUI check.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd) || exit 75
mu=${1:-target/release/mu}
mu=$(cd "$(dirname "$mu")" && printf '%s/%s\n' "$PWD" "$(basename "$mu")") || exit 75
work=$(mktemp -d) || exit 75
trap 'rm -rf "$work"' EXIT

# Put an unpredictable marker outside both ends retained in the bash preview.
marker="probe-$RANDOM-$RANDOM-$RANDOM"
printf 'seq 1 19999\necho %s\nseq 20001 40000\n' "$marker" > "$work/probe.sh" || exit 75
out=$(cd "$work" && "$mu" -p 'Run bash probe.sh with the bash tool. Then use read on artifact://1:20000+1 and reply only with the contents of line 20000, without its line number.' \
  --model openai-chatgpt/gpt-6-luna 2> "$work/events") || { cat "$work/events" >&2; exit 75; }
cat "$work/events" >&2
fail=0
if [ "$out" = "$marker" ] && grep -Fxq '● read artifact://1:20000+1' "$work/events"; then
  echo 'ok   ChatGPT artifact spill + read selector'
else
  echo 'FAIL ChatGPT artifact spill + read selector'
  fail=1
fi
"$here/smoke-native.sh" "$mu" || fail=1
exit "$fail"
