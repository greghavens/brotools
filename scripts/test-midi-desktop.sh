#!/usr/bin/env bash
# Edit a generated MIDI session in a private Xvfb display.
set -euo pipefail
work=$(mktemp -d)
export XDG_STATE_HOME="$work/state"
trap 'echo "Kept test files in $work"' EXIT
PYTHONPATH="tools${PYTHONPATH:+:$PYTHONPATH}" python3 -c 'from validate_midi import fixture;import sys;fixture(sys.argv[1],1)' "$work/input.mid"
target/release/brotools import-midi "$work/notes.brotools" "$work/input.mid" 48000
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
 target/release/brotools studio "$1" &
 pid=$!
 trap "kill $pid 2>/dev/null || true" EXIT
 timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus
 sleep 1
 xdotool mousemove 55 348 sleep .25 click 1
 sleep 1
 xdotool mousemove 282 520 sleep .25 click 1
 sleep .3
 xdotool mousemove 90 670 sleep .25 click 1
 sleep .4
 python3 tools/request_close_x11.py "$(xdotool getwindowfocus)"
 sleep .5
 xdotool mousemove 520 404 sleep .25 click 1
 sleep .4
 xdotool key --delay 55 Escape
 sleep .4
 xdotool key --delay 55 ctrl+z
 sleep .3
 xdotool key --delay 55 ctrl+shift+z
 sleep .3
 xdotool mousemove 145 348 sleep .25 click 1
 sleep 1
 xdotool mousemove 270 435 sleep .25 click 1
 sleep .3
 xdotool mousemove 735 355 sleep .25 click 1
 sleep .3
 xdotool mousemove 187 533 sleep .25 click 1
 sleep .4
 xdotool key --delay 55 ctrl+z
 sleep .3
 xdotool key --delay 55 ctrl+shift+z
 sleep .3
 xdotool key --delay 55 ctrl+s
 sleep .6
' test "$work/notes.brotools"
target/release/brotools export-midi "$work/notes.brotools" "$work/revised.mid"
python3 - "$work/revised.mid" "$work/notes.brotools" <<'PY'
import sys
import mido, json
with open(sys.argv[2], encoding="utf-8") as project:
    a, b = json.load(project)["tracks"][1]["gain_points"]
assert a["frame"] < b["frame"] and 0 < a["gain"] < 1 < b["gain"] < 3,(a,b)
events=mido.MidiFile(sys.argv[1]).tracks[1]
notes=[(m.note,m.velocity) for m in events if m.type=="note_on" and m.velocity]
assert notes == [(69,96),(60,100)],notes
print("Piano roll insert, gain automation, undo, redo, save and MIDI export passed")
PY
