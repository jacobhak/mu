#!/usr/bin/env bash
# CPU of the desktop app's real window with no turn running, while a turn waits on the model, and while a reply
# streams, against a loopback fake Anthropic server. macOS only; run as the console user (it drives the app through
# System Events, which needs Accessibility access).
# Usage: scripts/measure-gui.sh path/to/mu.app
# A private HOME and MU_HOME hold a 2,000-message session that the app's one tile restores. Each run samples the app's
# CPU time, GPU time (Metal AppUsage) and interrupt wakeups (proc_pid_rusage) for 30 s. Run 1 sends nothing (idle).
# Run 2 sends `ping` to a reply the fake holds open without output (waiting: the loader turns and the elapsed time
# ticks). Run 3 does the same with the window sent to the background (waiting_inactive: spinners and frame timers
# pause). Run 4 sends it to a reply that streams ~12 words every 50 ms for 45 s (streaming). Runs 2-4 sample from 5 s
# after the fake saw the request. Prints <mode>_cpu_pct, <mode>_gpu_pct and <mode>_wakeups_ps; exits 1 when any
# budget is exceeded, 2 when the app never came to the front or the console is locked.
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

# Prints "<cpu_s> <gpu_s> <wakeups>" for PID $1: CPU from `ps`, cumulative Metal GPU seconds from IOAccelerator
# AppUsage, and interrupt wakeups from proc_pid_rusage (RUSAGE_INFO_V4 ri_interrupt_wkups).
sample_metrics() {
  cpu="$(ps -o cputime= -p "$1" | awk '{n = split($1, p, ":"); s = 0; for (i = 1; i <= n; i++) s = s * 60 + p[i]; printf "%.6f", s}')"
  python3 - "$1" "$cpu" <<'PY'
import ctypes, plistlib, subprocess, sys

pid = int(sys.argv[1])
cpu = float(sys.argv[2])

lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
buf = (ctypes.c_uint64 * 64)()
# RUSAGE_INFO_V4 = 4; ri_interrupt_wkups is at uint64 index 5 (after 16-byte uuid + 4 uint64s).
wakeups = buf[5] if lib.proc_pid_rusage(pid, 4, ctypes.byref(buf)) == 0 else 0

gpu_ns = 0
prefix = f"pid {pid},"
raw = subprocess.check_output(["ioreg", "-r", "-k", "AppUsage", "-a"])
for dev in plistlib.loads(raw):
    creator = dev.get("IOUserClientCreator", "")
    if creator.startswith(prefix):
        for entry in dev.get("AppUsage", []):
            gpu_ns += int(entry.get("accumulatedGPUTime", 0))

print(f"{cpu:.6f} {gpu_ns / 1e9:.6f} {wakeups}")
PY
}

# run_once MODE STREAM_SECONDS: MODE is idle (no turn), waiting, waiting_inactive or streaming (a `ping` turn; the
# fake streams for STREAM_SECONDS, or holds the reply open when it is 0). Writes "<cpu_pct> <gpu_pct> <wakeups_ps>"
# over the 30 s window to $T/result.
run_once() {
  mode="$1"
  stream="$2"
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
  if [ "$mode" = idle ]; then
    # The session is read and drawn in the first seconds; the window is then still.
    sleep 12
  else
    osascript -e 'tell application "System Events" to keystroke "ping"'
    [ "$(frontmost || true)" = mu-gui ] || { echo "measure-gui.sh: mu-gui lost focus" >&2; return 2; }
    osascript -e 'tell application "System Events" to key code 36'

    i=0
    until grep -q '^POST' "$T/req.log" 2>/dev/null; do
      i=$((i + 1)); [ "$i" -le 120 ] || { echo "measure-gui.sh: the fake never saw the request" >&2; return 1; }
      sleep 0.5
    done
    if [ "$mode" = waiting_inactive ]; then
      osascript -e 'tell application "Finder" to activate'
    fi
    sleep 5
  fi
  kill -0 "$pid" 2>/dev/null || { echo "measure-gui.sh: mu-gui exited" >&2; return 1; }
  read -r c0 g0 w0 <<EOF
$(sample_metrics "$pid")
EOF
  sleep 30
  read -r c1 g1 w1 <<EOF
$(sample_metrics "$pid")
EOF
  awk -v c0="$c0" -v c1="$c1" -v g0="$g0" -v g1="$g1" -v w0="$w0" -v w1="$w1" \
    'BEGIN {printf "%.2f %.2f %.1f\n", (c1 - c0) / 30 * 100, (g1 - g0) / 30 * 100, (w1 - w0) / 30}' >"$T/result"
  stop_run
}

run_once idle 0
read -r idle_cpu idle_gpu idle_wakeups <"$T/result"
run_once waiting 0
read -r waiting_cpu waiting_gpu waiting_wakeups <"$T/result"
run_once waiting_inactive 0
read -r inactive_cpu inactive_gpu inactive_wakeups <"$T/result"
run_once streaming 45
read -r streaming_cpu streaming_gpu streaming_wakeups <"$T/result"
echo "idle_cpu_pct=$idle_cpu idle_gpu_pct=$idle_gpu idle_wakeups_ps=$idle_wakeups"
echo "waiting_cpu_pct=$waiting_cpu waiting_gpu_pct=$waiting_gpu waiting_wakeups_ps=$waiting_wakeups"
echo "waiting_inactive_cpu_pct=$inactive_cpu waiting_inactive_gpu_pct=$inactive_gpu waiting_inactive_wakeups_ps=$inactive_wakeups"
echo "streaming_cpu_pct=$streaming_cpu streaming_gpu_pct=$streaming_gpu streaming_wakeups_ps=$streaming_wakeups"
awk -v ic="$idle_cpu" -v ig="$idle_gpu" -v iw="$idle_wakeups" \
    -v wc="$waiting_cpu" -v wg="$waiting_gpu" \
    -v bc="$inactive_cpu" -v bg="$inactive_gpu" -v bw="$inactive_wakeups" \
    -v sc="$streaming_cpu" \
    'BEGIN {exit !(ic < 2 && ig < 0.5 && iw < 25 && wc < 10 && wg < 2.5 && bc < 2 && bg < 0.5 && bw < 15 && sc < 30)}'
