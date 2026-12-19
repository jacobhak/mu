#!/usr/bin/env bash
# restart.sh: stops the driven app and its agents, sets up a fresh private home and launches the app in front.
set -u
[ -n "${GUI_DRIVE_AWAKE:-}" ] || GUI_DRIVE_AWAKE=1 exec caffeinate -d -i -u bash "$0" "$@"
D=$HOME/gui-drive
MUB=$D/mu.app/Contents/MacOS
here="$(cd "$(dirname "$0")" && pwd)"
if [ -d "$D/run/mu" ]; then
  ids=$(MU_HOME=$D/run/mu HOME=$D/run/home "$MUB/mu" agent list --json 2>/dev/null |
    python3 -c 'import sys,json; [print(a["id"]) for a in json.load(sys.stdin)]' 2>/dev/null || true)
  for id in $ids; do
    MU_HOME=$D/run/mu HOME=$D/run/home "$MUB/mu" agent stop "$id" >/dev/null 2>&1 || true
  done
fi
pkill -f "gui-drive/mu.app/Contents/MacOS/mu-gui"
pkill -f "gui-drive/mu.app/Contents/MacOS/mu agent"
sleep 1
bash "$here/setup.sh" >/dev/null && sh "$D/run/launch.sh"
sleep 5
bash "$here/d.sh" raise
