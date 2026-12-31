#!/usr/bin/env bash
# Run an isolated Linux X11 editor smoke test with a silent fixture.
set -euo pipefail
work=$(mktemp -d)
export XDG_STATE_HOME="$work/state"
# Opens no plug-in of this computer.
export BROTOOLS_CLAP_FOLDERS=
trap 'echo "Kept test files in $work"' EXIT
python3 - "$work" <<'PY'
from pathlib import Path
import sys
import wave
with wave.open(str(Path(sys.argv[1])/"silence.wav"), "wb") as output:
    output.setparams((2,3,48000,0,"NONE",""))
    output.writeframes(bytes(48000*6))
PY
target/release/brotools import "$work/test.brotools" "$work/silence.wav"
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
  target/release/brotools studio "$1" &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus windowmove 0 0 windowsize 1300 800
  sleep 2
  xdotool mousemove 822 325 sleep .25 click 1
  sleep .3
  xdotool key --delay 55 b
  sleep .3
  xdotool key --delay 55 ctrl+z
  sleep .3
  xdotool key --delay 55 ctrl+shift+z
  sleep .3
  xdotool key --delay 55 m
  sleep .3
  xdotool key --delay 55 ctrl+s
  for _ in {1..50}; do
    if compgen -G "$(dirname "$1")/brotools-backup-*.json" >/dev/null; then break; fi
    sleep .1
  done
  compgen -G "$(dirname "$1")/brotools-backup-*.json" >/dev/null
  sleep .4
  # Leave another unsaved change, then exercise the normal window close protocol.
  xdotool key --delay 55 ctrl+z
  sleep .4
  python3 tools/request_close_x11.py "$(xdotool getwindowfocus)"
  sleep .6
  kill -0 "$pid"
  xdotool mousemove 675 420 sleep .25 click 1
  timeout 8 tail --pid="$pid" -f /dev/null
  wait "$pid"
  trap - EXIT
' test "$work/test.brotools"
python3 - "$work" <<'PY'
import json, sys
from pathlib import Path
folder=Path(sys.argv[1])
a,b=json.loads((folder/"test.brotools").read_text())["tracks"][0]["clips"]
marker,=json.loads((folder/"test.brotools").read_text())["locations"]
assert marker["start"] == b["start"] and marker["number"] == 1
assert a["frames"] == b["start"] == b["offset"] > 0
assert a["frames"] + b["frames"] == 48000
backup,=folder.glob("brotools-backup-*.json")
assert len(json.loads(backup.read_text())["tracks"][0]["clips"]) == 1
print("Desktop split, undo, redo, marker, save and discard-close passed")
PY
