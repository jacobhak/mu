#!/usr/bin/env bash
# CPU of the desktop app's real window, idle and while a reply streams, against a loopback fake Anthropic server.
# macOS only; run as the console user (it drives the app through System Events, which needs Accessibility access).
# Usage: scripts/measure-gui.sh path/to/mu.app
# A private HOME and MU_HOME hold a 2,000-message session that the app's one tile restores. Run 1 sends `ping` to a
# reply the fake holds open without output; run 2 to one that streams ~12 words every 50 ms for 45 s. Each samples the
# app's CPU time for 30 s, from 5 s after the fake saw the request. Prints idle_cpu_pct and streaming_cpu_pct (percent
# of one core); exits 1 when idle >= 2 or streaming >= 30, 2 when the app never came to the front.
set -eu
[ "$(uname -s)" = Darwin ] || { echo "measure-gui.sh: macOS only" >&2; exit 2; }
[ $# -eq 1 ] && [ -d "$1" ] || { echo "usage: $0 path/to/mu.app" >&2; exit 2; }
[ -n "${MEASURE_GUI_AWAKE:-}" ] || MEASURE_GUI_AWAKE=1 exec caffeinate -d -i -u "$0" "$@"
if ioreg -n Root -d1 -a | grep -A1 CGSSessionScreenIsLocked | grep -q '<true/>'; then
  echo "measure-gui.sh: the console session is locked; turn the screen lock off for this user (System Settings > Lock Screen)" >&2
  exit 2
fi
here="$(cd "$(dirname "$0")" && pwd)"
app="$(cd "$1" && pwd)"
mu="$app/Contents/MacOS/mu"
gui="$app/Contents/MacOS/mu-gui"
[ -x "$mu" ] && [ -x "$gui" ] || { echo "measure-gui.sh: $app has no mu and mu-gui in Contents/MacOS" >&2; exit 2; }

T="$(mktemp -d "${TMPDIR:-/tmp}/measure-gui.XXXXXX")"
export HOME="$T/home" MU_HOME="$T/mu" PI_CODING_AGENT_DIR="$T/home/agent"
mkdir -p "$HOME/agent" "$MU_HOME/gui" "$T/work"
unset OMP_PROFILE MU_PROFILE ANTHROPIC_API_KEY MU_GATEWAY_URL MU_GATEWAY_TOKEN

fake_pid=
agent_id=
direct_pid=

stop_run() {
  if [ -n "$agent_id" ]; then "$mu" agent stop "$agent_id" >/dev/null 2>&1 || true; agent_id=; fi
  pkill -f "$gui" 2>/dev/null || true
  if [ -n "$direct_pid" ]; then kill "$direct_pid" 2>/dev/null || true; direct_pid=; fi
  if [ -n "$fake_pid" ]; then kill "$fake_pid" 2>/dev/null || true; wait "$fake_pid" 2>/dev/null || true; fake_pid=; fi
}
cleanup() {
  stop_run
  rm -rf "$T"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

frontmost() {
  osascript -e 'tell application "System Events" to get name of first application process whose frontmost is true' 2>/dev/null
}

# Seconds of CPU time in a `ps -o cputime=` value: [[hh:]mm:]ss.cc
cpu_seconds() {
  ps -o cputime= -p "$1" | awk '{n = split($1, p, ":"); s = 0; for (i = 1; i <= n; i++) s = s * 60 + p[i]; print s}'
}

# run_once STREAM_SECONDS: writes the app's CPU percentage over the 30 s window to $T/result.
run_once() {
  stream="$1"
  rm -f "$T/port" "$T/req.log"
  python3 "$here/fake-anthropic.py" "$T/port" 90 "$T/req.log" "$stream" &
  fake_pid=$!
  i=0
  while [ ! -s "$T/port" ]; do
    i=$((i + 1)); [ "$i" -le 50 ] || { echo "measure-gui.sh: the fake server did not start" >&2; return 1; }
    sleep 0.2
  done
  url="http://127.0.0.1:$(cat "$T/port")"
  printf 'sk-fake-native' | "$mu" auth add anthropic --chat --base-url "$url" --no-validate >/dev/null 2>&1
  printf '[sets.main]\ndefault = "anthropic/claude-sonnet-5-5"\n' >"$MU_HOME/models.toml"

  python3 "$here/gen-session.py" "$T/session.jsonl" "$T/work"
  started="$(cd "$T/work" && "$mu" agent --detach --resume "$T/session.jsonl" | awk 'NF {print; exit}')"
  agent_id="$(printf '%s' "$started" | python3 -c 'import json, sys; print(json.load(sys.stdin)["id"])')"
  printf '{"active":0,"tabs":[{"root":{"node":"session","agent":"%s"}}],"sessions":{"%s":{"file":"%s","cwd":"%s"}}}\n' \
    "$agent_id" "$agent_id" "$T/session.jsonl" "$T/work" >"$MU_HOME/gui/workspace.json"

  if ! open -n --env "HOME=$HOME" --env "MU_HOME=$MU_HOME" --env "PI_CODING_AGENT_DIR=$PI_CODING_AGENT_DIR" "$app" 2>/dev/null; then
    "$gui" >"$T/gui.log" 2>&1 &
    direct_pid=$!
  fi

  i=0
  while :; do
    pid="$(pgrep -n -f "$gui" || true)"
    if [ -n "$pid" ] && [ "$(frontmost || true)" = mu-gui ]; then break; fi
    i=$((i + 1)); [ "$i" -le 60 ] || { echo "measure-gui.sh: mu-gui did not come to the front (window missing?)" >&2; return 2; }
    sleep 0.5
  done

  [ "$(frontmost || true)" = mu-gui ] || { echo "measure-gui.sh: mu-gui is not frontmost" >&2; return 2; }
  osascript -e 'tell application "System Events" to keystroke "ping"'
  [ "$(frontmost || true)" = mu-gui ] || { echo "measure-gui.sh: mu-gui lost focus" >&2; return 2; }
  osascript -e 'tell application "System Events" to key code 36'

  i=0
  until grep -q '^POST' "$T/req.log" 2>/dev/null; do
    i=$((i + 1)); [ "$i" -le 120 ] || { echo "measure-gui.sh: the fake never saw the request" >&2; return 1; }
    sleep 0.5
  done
  sleep 5
  kill -0 "$pid" 2>/dev/null || { echo "measure-gui.sh: mu-gui exited" >&2; return 1; }
  c0="$(cpu_seconds "$pid")"
  sleep 30
  c1="$(cpu_seconds "$pid")"
  awk -v a="$c0" -v b="$c1" 'BEGIN {printf "%.2f\n", (b - a) / 30 * 100}' >"$T/result"
  stop_run
}

run_once 0
idle="$(cat "$T/result")"
run_once 45
streaming="$(cat "$T/result")"
echo "idle_cpu_pct=$idle"
echo "streaming_cpu_pct=$streaming"
awk -v i="$idle" -v s="$streaming" 'BEGIN {exit !(i < 2 && s < 30)}'
