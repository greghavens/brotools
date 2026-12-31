#!/usr/bin/env bash
# Wait for a completed autosave, kill only the editor started here, and reopen.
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
cp "$work/original.brotools" "$work/before"
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
  "$1" studio "$2/original.brotools" &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus windowmove 0 0 windowsize 1300 800
  sleep 2
  xdotool mousemove 822 325 sleep .25 click 1
  sleep .35
  xdotool key --delay 55 b
  shopt -s nullglob
  for _ in {1..120}; do
    files=("$XDG_STATE_HOME"/Brotools/Recovery/*.autosave.brotools)
    if (( ${#files[@]} == 1 )); then break; fi
    sleep .1
  done
  (( ${#files[@]} == 1 ))
  kill -KILL "$pid"
  wait "$pid" || test "$?" = 137
  trap - EXIT
  "$1" studio "${files[0]}" &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus windowmove 0 0 windowsize 1300 800
  sleep 2
  python3 tools/request_close_x11.py "$(xdotool getwindowfocus)"
  sleep .6
  kill -0 "$pid"
  xdotool mousemove 675 420 sleep .25 click 1
  timeout 8 tail --pid="$pid" -f /dev/null
  wait "$pid"
  trap - EXIT
' test "$app" "$work"
cmp "$work/before" "$work/original.brotools"
copy=("$XDG_STATE_HOME"/Brotools/Recovery/*.autosave.brotools)
python3 - "${copy[0]}" <<'PY'
import json,sys
with open(sys.argv[1]) as f:
    a,b=json.load(f)["tracks"][0]["clips"]
assert a["frames"] == b["start"] == b["offset"] > 0
assert a["frames"] + b["frames"] == 48000
PY
"$app" render "$work/original.brotools" "$work/a.wav"
"$app" render "${copy[0]}" "$work/b.wav"
cmp "$work/a.wav" "$work/b.wav"
echo "Forced exit, unsaved restart, source preservation and render passed"
