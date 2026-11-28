#!/usr/bin/env bash
# macOS: every scene tab past the core one and every Settings pane, in each palette (default all four), with
# shoot.sh. Needs an unlocked screen: a locked one gives "could not create image from window".
# Usage: shoot-all.sh <out-dir> [<palette>...]
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="$1"
shift
palettes=("$@")
[ "${#palettes[@]}" -gt 0 ] || palettes=(0 1 2 3)
mkdir -p "$out"
MU_SKETCH_LIST=1 "$here/target/release/mu-gui-sketch" > "$out/index.tsv"
specs=()
while IFS=$'\t' read -r scene _name tab _title; do
  [ "$scene" = 0 ] || specs+=("$scene@$tab")
done < "$out/index.tsv"
for pane in Accounts Models "Web search" "MCP servers" Memory Appearance Transcript Notifications Keys "Status levels"; do
  specs+=("settings/$pane")
done
for s in "${specs[@]}"; do
  "$here/shoot.sh" "$out" "$s" "${palettes[@]}" >/dev/null
done
echo "$(find "$out" -name '*.png' | wc -l | tr -d ' ') screenshots in $out; index.tsv maps scene numbers to names"
