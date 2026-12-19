#!/usr/bin/env bash
# shot.sh NAME: captures only mu-gui's window to ~/gui-drive/NAME.png (1700 px wide), if mu-gui is frontmost.
set -eu
[ -n "${GUI_DRIVE_AWAKE:-}" ] || GUI_DRIVE_AWAKE=1 exec caffeinate -d -i -u bash "$0" "$@"
front=$(osascript -e 'tell application "System Events" to get name of first process whose frontmost is true')
[ "$front" = mu-gui ] || { echo "frontmost is $front, not mu-gui" >&2; exit 1; }
id=$(osascript -l JavaScript -e '
ObjC.import("CoreGraphics");
const arr = ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0));
let out = "";
for (let i = 0; i < arr.count && !out; i++) {
  const w = ObjC.deepUnwrap(arr.objectAtIndex(i));
  if (w.kCGWindowOwnerName === "mu" && w.kCGWindowLayer === 0) out = String(w.kCGWindowNumber);
}
out')
[ -n "$id" ] || { echo "no mu-gui window on screen" >&2; exit 1; }
d="$HOME/gui-drive"
screencapture -x -o -l "$id" "$d/$1-full.png"
sips -Z 1700 "$d/$1-full.png" --out "$d/$1.png" >/dev/null
rm -f "$d/$1-full.png"
echo "$d/$1.png window $id"
