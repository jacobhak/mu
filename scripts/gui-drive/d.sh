#!/usr/bin/env bash
# d.sh front | raise | click X Y | hover X Y | type TEXT | key NAME | shot NAME      (macOS; the gui-drive skill)
# Every action first checks that mu-gui is the frontmost process and stops when it is not. X Y are pixels of a
# `shot` image (scaled to 1700 wide), turned into screen points through the window's place and size.
set -eu
[ -n "${GUI_DRIVE_AWAKE:-}" ] || GUI_DRIVE_AWAKE=1 exec caffeinate -d -i -u bash "$0" "$@"
here="$(cd "$(dirname "$0")" && pwd)"
front() {
  osascript -e 'tell application "System Events" to get name of first process whose frontmost is true'
}
check() {
  local f
  f=$(front)
  [ "$f" = mu-gui ] || { echo "frontmost is $f, not mu-gui; stopping" >&2; exit 1; }
}
bounds() {
  osascript -e 'tell application "System Events" to tell process "mu-gui" to get {position, size} of front window' | tr -d ' ' | tr ',' ' '
}
case "${1:-}" in
  front) front ;;
  raise)
    osascript -e 'tell application "System Events" to set frontmost of process "mu-gui" to true'
    sleep 0.5
    check ;;
  click | hover)
    check
    read -r wx wy ww _ <<< "$(bounds)"
    sx=$(awk -v w="$wx" -v ww="$ww" -v x="$2" 'BEGIN{printf "%d", w + x * ww / 1700}')
    sy=$(awk -v w="$wy" -v ww="$ww" -v y="$3" 'BEGIN{printf "%d", w + y * ww / 1700}')
    # System Events `click at` does not reach GPUI; CGEvent mouse events do.
    osascript -l JavaScript -e "
ObjC.import('ApplicationServices');
const p = {x: $sx, y: $sy};
const post = (t) => { const e = \$.CGEventCreateMouseEvent(null, t, p, \$.kCGMouseButtonLeft); \$.CGEventPost(\$.kCGHIDEventTap, e); };
post(\$.kCGEventMouseMoved);
if ('$1' === 'click') { delay(0.1); post(\$.kCGEventLeftMouseDown); delay(0.08); post(\$.kCGEventLeftMouseUp); }
'ok'"
    echo "$1 $sx,$sy" ;;
  scroll)
    # LINES lines of the wheel over the middle of the window: positive scrolls up, to earlier content.
    check
    read -r wx wy ww wh <<< "$(bounds)"
    osascript -l JavaScript -e "
ObjC.import('ApplicationServices');
const p = {x: $wx + $ww / 2, y: $wy + $wh / 2};
\$.CGEventPost(\$.kCGHIDEventTap, \$.CGEventCreateMouseEvent(null, \$.kCGEventMouseMoved, p, \$.kCGMouseButtonLeft));
delay(0.1);
\$.CGEventPost(\$.kCGHIDEventTap, \$.CGEventCreateScrollWheelEvent(null, \$.kCGScrollEventUnitLine, 1, $2));
'ok'" ;;
  type)
    check
    osascript -e "tell application \"System Events\" to keystroke \"$2\"" ;;
  key)
    check
    case "$2" in
      return) code=36 ;; escape) code=53 ;; tab) code=48 ;; down) code=125 ;; up) code=126 ;; left) code=123 ;; right) code=124 ;; space) code=49 ;; delete) code=51 ;;
      *) echo "unknown key $2" >&2; exit 2 ;;
    esac
    osascript -e "tell application \"System Events\" to key code $code" ;;
  shot)
    check
    bash "$here/shot.sh" "$2" ;;
  *) echo "usage: d.sh front|raise|click X Y|hover X Y|type TEXT|key NAME|shot NAME" >&2; exit 2 ;;
esac
