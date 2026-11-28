#!/usr/bin/env bash
# macOS: screenshots of the sketch's scenes. Usage: shoot.sh <out-dir> <scene>[@<tab>] [<palette>...]
# Opens the release binary on the scene (a name or an index) and tab, in each palette (index; default 0), and
# captures its window with screencapture -l. Build first: cargo build --release.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="$1" spec="$2"
shift 2
palettes=("$@")
[ "${#palettes[@]}" -gt 0 ] || palettes=(0)
scene="${spec%%@*}"
tab=""
[ "$spec" = "$scene" ] || tab="${spec#*@}"
mkdir -p "$out"

window_id() {
  swift -e '
import CoreGraphics
let pid = Int32(CommandLine.arguments[1])!
let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]]
for w in list where (w[kCGWindowOwnerPID as String] as? Int32) == pid && (w[kCGWindowLayer as String] as? Int) == 0 {
  print(w[kCGWindowNumber as String]!); break
}' "$1"
}

for p in "${palettes[@]}"; do
  MU_SKETCH_SCENE="$scene" MU_SKETCH_TAB="$tab" MU_SKETCH_PALETTE="$p" "$here/target/release/mu-gui-sketch" &
  pid=$!
  id=""
  for _ in $(seq 1 40); do
    sleep 0.25
    id="$(window_id "$pid" 2>/dev/null || true)"
    [ -n "$id" ] && break
  done
  sleep 1.5
  name="$(printf '%s' "$scene" | tr -c 'A-Za-z0-9_-' _)${tab:+-$tab}-p$p.png"
  if [ -n "$id" ]; then
    screencapture -x -o -l "$id" "$out/$name"
    echo "$out/$name"
  else
    echo "shoot: no window for $spec in palette $p" >&2
  fi
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
done
