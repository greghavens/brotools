#!/usr/bin/env bash
# Edit a generated MIDI session in a private Xvfb display.
set -euo pipefail
work=$(mktemp -d)
export XDG_STATE_HOME="$work/state"
# Opens no plug-in of this computer.
export BROTOOLS_CLAP_FOLDERS=
trap 'echo "Kept test files in $work"' EXIT
PYTHONPATH="tools${PYTHONPATH:+:$PYTHONPATH}" python3 -c 'from validate_midi import fixture;import sys;fixture(sys.argv[1],1)' "$work/input.mid"
target/release/brotools import-midi "$work/notes.brotools" "$work/input.mid" 48000
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
 target/release/brotools studio "$1" &
 pid=$!
 trap "kill $pid 2>/dev/null || true" EXIT
 edit=$(timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" | head -1)
 xdotool windowfocus "$edit" windowmove "$edit" 0 0 windowsize "$edit" 1300 800
 sleep 3
 # Track View of the second track, then its MIDI Editor.
 xdotool mousemove 200 426 sleep .3 click 1 sleep 1
 xdotool mousemove 185 450 sleep .3 click 1
 roll=$(timeout 15 xdotool search --sync --onlyvisible --name "^MIDI Editor$" | head -1)
 sleep 2
 xdotool windowfocus "$roll"
 # The Pencil writes C3 in the second bar.
 xdotool mousemove 343 19 sleep .3 click 1 sleep 1
 xdotool mousemove 617 430 sleep .3 click 1 sleep 1
 python3 tools/request_close_x11.py "$roll"
 sleep 1
 xdotool windowfocus "$edit"
 sleep 1
 xdotool key --delay 55 ctrl+z
 sleep 1
 xdotool key --delay 55 ctrl+s
 sleep 2
 cp "$1" "$2"
 xdotool key --delay 55 ctrl+shift+z
 sleep 1
 # Volume automation of the same track: two points, then Apply.
 xdotool mousemove 200 426 sleep .3 click 1 sleep 1
 xdotool mousemove 208 473 sleep .3 click 1 sleep 1
 xdotool mousemove 300 477 sleep .3 click 1 sleep 1
 xdotool mousemove 800 403 sleep .3 click 1 sleep 1
 xdotool mousemove 209 551 sleep .3 click 1 sleep 1
 xdotool key --delay 55 ctrl+z
 sleep 1
 xdotool key --delay 55 ctrl+shift+z
 sleep 1
 xdotool key --delay 55 ctrl+s
 sleep 2
' test "$work/notes.brotools" "$work/undone.brotools"
target/release/brotools export-midi "$work/notes.brotools" "$work/revised.mid"
target/release/brotools export-midi "$work/undone.brotools" "$work/undone.mid"
python3 - "$work/revised.mid" "$work/notes.brotools" "$work/undone.mid" <<'PY'
import sys
import mido, json
with open(sys.argv[2], encoding="utf-8") as project:
    a, b = json.load(project)["tracks"][1]["gain_points"]
assert a["frame"] < b["frame"] and 0 < a["gain"] < 1 < b["gain"] < 3,(a,b)
def notes(path):
    return [(m.note,m.velocity) for m in mido.MidiFile(path).tracks[1] if m.type=="note_on" and m.velocity]
assert notes(sys.argv[3]) == [(69,96)],notes(sys.argv[3])
assert notes(sys.argv[1]) == [(69,96),(60,80)],notes(sys.argv[1])
print("MIDI Editor insert, gain automation, undo, redo, save and MIDI export passed")
PY
