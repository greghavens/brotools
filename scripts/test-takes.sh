#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d)
trap 'echo "Kept test files in $work"' EXIT
export XDG_STATE_HOME="$work/state"
# Opens no plug-in of this computer.
export BROTOOLS_CLAP_FOLDERS=
app=target/release/brotools
python3 - "$work" <<'PY'
from pathlib import Path
import sys, wave, struct
with wave.open(str(Path(sys.argv[1]) / "guide.wav"), "wb") as out:
    out.setparams((1, 2, 48000, 0, "NONE", ""))
    out.writeframes(struct.pack("<hh", -1024, 8192) * 24000)
PY
"$app" import "$work/Edit.brotools" "$work/guide.wav"
"$app" render "$work/Edit.brotools" "$work/before.wav"
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
    "$1" studio "$2/Edit.brotools" &
    pid=$!
    trap "kill $pid 2>/dev/null || true" EXIT
    timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus windowmove 0 0 windowsize 1300 800
    sleep 2
    xdotool mousemove 822 325 sleep .25 click 1 sleep .4 key --delay 75 shift+t
    sleep .8
    xdotool mousemove 822 422 sleep .25 click 1 sleep .4 key t
    sleep .5
    xdotool key --delay 75 ctrl+s
    sleep .8
    cp "$2/Edit.brotools" "$2/selected.brotools"
    xdotool key --delay 75 ctrl+z
    sleep .5
    xdotool key --delay 75 ctrl+s
    sleep .8
' test "$app" "$work"
python3 - "$work" <<'PY'
import json, sys
from pathlib import Path
for name, expected in [("selected", [True, False]), ("Edit", [False, True])]:
    tracks = json.loads((Path(sys.argv[1]) / f"{name}.brotools").read_bytes())["tracks"]
    assert [t["mute"] for t in tracks] == expected, tracks
    assert [t["take"]["lane"] for t in tracks] == [0,1]
    assert tracks[0]["clips"] == tracks[1]["clips"]
PY
"$app" render "$work/selected.brotools" "$work/selected.wav"
cmp "$work/before.wav" "$work/selected.wav"
echo "Take duplication, audition, undo and render passed"
