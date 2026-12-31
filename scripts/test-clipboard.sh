#!/usr/bin/env bash
# Drive the actual native egui-winit copy, cut and paste events.
set -euo pipefail
work=$(mktemp -d)
trap 'echo "Kept test files in $work"' EXIT
export XDG_STATE_HOME="$work/state"
# Opens no plug-in of this computer.
export BROTOOLS_CLAP_FOLDERS=
python3 - "$work" <<'PY'
import wave, sys
with wave.open(sys.argv[1] + "/dialogue.wav", "wb") as out:
    out.setparams((1, 2, 48000, 0, "NONE", ""))
    out.writeframes(bytes(96000))
PY
app=target/release/brotools
"$app" import "$work/Session.brotools" "$work/dialogue.wav"
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
    "$1" studio "$2/Session.brotools" &
    pid=$!
    trap "kill $pid 2>/dev/null || true" EXIT
    timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus windowmove 0 0 windowsize 1300 800
    sleep 2
    xdotool mousemove 822 325 sleep .2 click 1 sleep .25 key --delay 80 ctrl+x
    sleep .5
    xdotool key --delay 80 ctrl+v
    sleep .5
    xdotool key --delay 80 ctrl+c
    sleep .5
    xdotool key --delay 80 ctrl+v
    sleep .5
    xdotool key --delay 80 ctrl+s
    sleep .8
' test "$app" "$work"
python3 - "$work/Session.brotools" <<'PY'
import sys, json
first, second = json.load(open(sys.argv[1], encoding="utf-8"))["tracks"][0]["clips"]
assert first["start"] == 0 and second["start"] == 48000, (first, second)
assert first["sha256"] == second["sha256"]
PY
echo "Native clipboard cut, paste, copy, paste and reload passed"
