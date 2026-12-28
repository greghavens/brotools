"""Make a private BWF-based audition project from a local demo ZIP. No PTX parsing."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

import numpy as np

from validate_bwf import APP, ROOT, read_audio


def prepare(archive):
    dest = ROOT/"private"/"Low Roar Media"
    dest.mkdir(mode=0o700, parents=True, exist_ok=False)
    audio = dest/"Audio"
    audio.mkdir()
    files = []
    with zipfile.ZipFile(archive) as z:
        for member in z.infolist():
            if "/Audio Files/" not in member.filename or member.filename.startswith("__MACOSX/"):
                continue
            if not member.filename.lower().endswith(".wav"):
                continue
            name = member.filename.rsplit("/", 1)[-1]
            if any(c in name for c in "\\:/"):
                raise ValueError("nonportable member")
            path = audio/name
            with path.open("xb") as dst, z.open(member) as src:
                shutil.copyfileobj(src, dst)
            files.append(path)
    if len(files) != 73:
        raise ValueError("unexpected number of media members")
    with tempfile.TemporaryDirectory(dir=dest) as temp:
        unity = dest/"Unity.json"
        subprocess.run([APP,"spot-bwf",unity,*files],check=True)
        wave = Path(temp)/"unity.wav"
        subprocess.run([APP,"render",unity,wave],check=True)
        _, samples = read_audio(wave)
        peak = float(np.abs(samples).max())
        del samples
    attenuation = 0.5 / max(peak,0.5)
    doc = json.loads(unity.read_text(encoding="utf-8"))
    for track in doc["tracks"]:
        track["gain"] = attenuation
    audition = dest/"Audition.brotools"
    with audition.open("x",encoding="utf-8") as f:
        json.dump(doc,f,indent=2)
    (dest/"README.txt").write_text(
        "Private audio-only study. Do not redistribute.\n"
        "One track per source WAV in archive order. Absolute BWF sample placement.\n"
        "This is not the original edit, track order, routing, level balance or effects.\n"
        f"Unity.json has a measured sample peak of {peak:.6f}. Reduce monitor volume.\n"
        f"Audition.brotools uses a uniform gain of {attenuation:.8f} for headroom.\n"
        "Original media samples are unchanged. The source ZIP and PTX remain intact.\n",
        encoding="utf-8")
    subprocess.run([APP,"check",audition],check=True)
    print(audition)


if __name__ == "__main__":
    prepare(Path(sys.argv[1]))
