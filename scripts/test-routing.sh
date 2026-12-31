#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d)
trap 'echo "Kept test files in $work"' EXIT
export XDG_STATE_HOME="$work/state"
# Opens no plug-in of this computer.
export BROTOOLS_CLAP_FOLDERS=
python3 - "$work" <<'PY'
import wave,sys,struct
with wave.open(sys.argv[1]+"/take.wav","wb") as output:
    output.setparams((1,2,48000,0,"NONE",""))
    output.writeframes(struct.pack("<hh", 1024, -256)*24000)
PY
app=target/release/brotools
"$app" import "$work/original.brotools" "$work/take.wav"
cp "$work/original.brotools" "$work/before.brotools"
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
  "$1" studio "$2/original.brotools" &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus windowmove 0 0 windowsize 1300 800
  sleep 2
  xdotool key r
  sleep 1
  xdotool mousemove 429 350 sleep .25 click 1 sleep .3
  xdotool type --delay 80 Music
  xdotool key Return
  sleep .6
  xdotool mousemove 498 386 sleep .25 click 1 sleep .3
  sleep .4
  xdotool mousemove 461 438 sleep .25 click 1 sleep .3
  sleep .5
  xdotool mousemove 214 466 sleep .25 click 1 sleep .3
  sleep .5
  xdotool key --delay 65 ctrl+z
  sleep .4
  xdotool key --delay 65 ctrl+s
  sleep .6
  python3 -c "import json,sys; tracks=json.load(open(sys.argv[1]))[\"tracks\"];assert len(tracks)==1 and \"routing\" not in tracks[0]" "$2/original.brotools"
  xdotool key --delay 65 ctrl+shift+z
  sleep .4
  xdotool key --delay 65 ctrl+s
  sleep .7
' test "$app" "$work"
python3 - "$work/original.brotools" <<'PY'
import json, sys
with open(sys.argv[1],encoding="utf-8") as src:
    audio,aux=json.load(src)["tracks"]
assert audio["routing"]["output"] == "Music"
assert aux["routing"]["auxiliary"] and aux["name"]=="Music"
PY
"$app" render "$work/before.brotools" "$work/before.wav"
"$app" render "$work/original.brotools" "$work/after.wav"
cmp "$work/before.wav" "$work/after.wav"
echo "Auxiliary output, undo, redo, save and unity routing passed"
