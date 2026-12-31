#!/usr/bin/env bash
# Insert a plug-in, move a control, undo it and save, in the real window.
set -euo pipefail
work=$(mktemp -d)
trap 'echo "Kept test files in $work"' EXIT
export XDG_STATE_HOME="$work/state"
# Opens no plug-in of this computer.
export BROTOOLS_CLAP_FOLDERS=
python3 - "$work" <<'PY'
import math,struct,sys,wave
with wave.open(sys.argv[1]+"/take.wav","wb") as output:
    output.setparams((1,2,48000,0,"NONE",""))
    output.writeframes(b"".join(struct.pack("<h",int(20000*math.sin(n*.1))) for n in range(48000)))
PY
app=target/release/brotools
"$app" import "$work/song.brotools" "$work/take.wav"
"$app" render "$work/song.brotools" "$work/before.wav"
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
  "$1" studio "$2/song.brotools" &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus
  sleep 1.5
  shot() { if command -v import >/dev/null; then import -window root "$2/$1.png"; fi; }
  shot start "$2"
  if [ -n "${3:-}" ]; then for step in $3; do
    case $step in
      shot*) shot "$step" "$2";;
      key:*) xdotool key --delay 65 "${step#key:}";;
      drag:*) IFS=, read -r a b c d <<<"${step#drag:}"; xdotool mousemove $a $b sleep .2 mousedown 1 sleep .1 mousemove $c $d sleep .2 mouseup 1;;
      *) xdotool mousemove ${step/,/ } sleep .25 click 1;;
    esac
    sleep .6
  done; fi
' test "$app" "$work" "${STEPS:-}"
