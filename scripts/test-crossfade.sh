#!/usr/bin/env bash
set -euo pipefail
work=$(mktemp -d)
trap 'echo "Kept test files in $work"' EXIT
export XDG_STATE_HOME="$work/state"
# Opens no plug-in of this computer.
export BROTOOLS_CLAP_FOLDERS=
python3 - "$work" <<'PY'
import sys, wave, json,struct
from pathlib import Path
root=Path(sys.argv[1])
for i in range(2):
    with wave.open(str(root/f"signal{i}.wav"),"wb") as f:
        f.setparams((2,2,48000,0,"NONE",""))
        f.writeframes(struct.pack("<hh",*((8192,0) if i==0 else (0,8192)))*48000)
clips=[dict(media=f"signal{i}.wav",start=i*24000,offset=0,frames=48000,gain=1.0) for i in range(2)]
doc=dict(version=1,sample_rate=48000,tracks=[dict(name="Power check",mute=False,balance=0.,gain=1.,clips=clips)])
(root/"mix.brotools").write_text(json.dumps(doc))
PY
env -u WAYLAND_DISPLAY LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -eu -c '
  target/release/brotools studio "$1" &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  timeout 15 xdotool search --sync --onlyvisible --name "Bro Tools" windowfocus windowmove 0 0 windowsize 1300 800
  sleep 2
  xdotool mousemove 822 325 sleep .3 click 1
  sleep .5
  xdotool key --delay 75 x
  sleep .5
  xdotool key --delay 75 ctrl+s
  python3 - "$1" <<"PY"
from pathlib import Path
import sys,json,time
for _ in range(100):
    clips=json.loads(Path(sys.argv[1]).read_bytes())["tracks"][0]["clips"]
    if (clips[0].get("fades",{}).get("out_shape")=="equal_power" and
            clips[1].get("fades",{}).get("in_shape")=="equal_power"):
        break
    time.sleep(.1)
else:
    raise SystemExit("Timed out waiting for both envelopes in the saved project")
PY
' test "$work/mix.brotools"
target/release/brotools render "$work/mix.brotools" "$work/mix.wav"
python3 - "$work" <<'PY'
from pathlib import Path
import json, sys, struct
root=Path(sys.argv[1])
clips=json.loads((root/"mix.brotools").read_text())["tracks"][0]["clips"]
assert clips[0]["fades"]["out_shape"]==clips[1]["fades"]["in_shape"]=="equal_power"
data=(root/"mix.wav").read_bytes()
frames=list(struct.iter_unpack("<ff",data[data.index(b"data")+8:]))
assert len(frames)==72000
residual=max(abs(l*l+r*r-0.0625) for l,r in frames)
print("maximum squared level residual",residual)
assert residual<1e-8
PY
