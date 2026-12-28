"""Validate Low Roar timestamps and the complete float mix without retaining content."""
from pathlib import Path
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "target/release" / ("brotools.exe" if os.name == "nt" else "brotools")


def read_audio(path):
    with path.open("rb") as f:
        if f.read(12)[8:] != b"WAVE":
            raise ValueError("expected WAVE")
        reference = None
        audio = None
        fmt = None
        while header := f.read(8):
            name, size = struct.unpack("<4sI", header)
            end = f.tell() + size + size % 2
            if name == b"bext":
                f.seek(338, 1)
                reference, = struct.unpack("<Q", f.read(8))
            if name == b"fmt ":
                data = f.read(size)
                fmt, channels, rate, _, _, bits = struct.unpack_from("<HHIIHH", data)
                if fmt == 65534:
                    fmt, = struct.unpack_from("<H", data, 24)
            if name == b"data":
                audio = (f.tell(), size)
            f.seek(end)
        if fmt != 3 or channels not in (1, 2) or bits != 32 or rate != 48000 or not audio:
            raise ValueError(f"unexpected reference encoding in {path.name}")
        start, length = audio
    frames = np.memmap(path, mode="r", dtype="<f4", offset=start, shape=(length // (4*channels), channels))
    return reference, frames


def validate(archive, root):
    files = []
    with zipfile.ZipFile(archive) as z:
        for member in z.infolist():
            if member.filename.lower().endswith(".wav") and not member.filename.startswith("__MACOSX/"):
                path = root / f"input-{len(files):03}.wav"
                with z.open(member) as source, path.open("xb") as dest:
                    shutil.copyfileobj(source, dest)
                files.append(path)
    if len(files) != 73:
        raise ValueError("unexpected Low Roar archive revision")
    doc = root/"timestamped.json"
    mix = root/"mix.wav"
    subprocess.run([APP, "spot-bwf", doc, *files], check=True)
    subprocess.run([APP, "render", doc, mix], check=True)
    session = json.loads(doc.read_text())
    _, result = read_audio(mix)
    if result.shape[1] != 2 or session["sample_rate"] != 48000:
        raise ValueError("incorrect render format")
    expected = np.zeros_like(result, subok=False)
    positions = set()
    end = 0
    for track, path in zip(session["tracks"], files, strict=True):
        ref, samples = read_audio(path)
        clip, = track["clips"]
        if ref is None or clip["start"] != ref or clip["frames"] != len(samples) or clip["media"] != path.name:
            raise ValueError(f"incorrect placement for {path.name}")
        positions.add(ref)
        end = max(end, ref+len(samples))
        expected[ref:ref+len(samples)] += samples
        del samples
    if len(result) != end or not np.array_equal(expected, result):
        raise ValueError("sample null comparison failed")
    print(f"{len(files)} files, {len(positions)} distinct timestamps, first at {min(positions)}, {end} stereo frames verified exactly")
    del result


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=ROOT/"target") as temp:
        validate(Path(sys.argv[1]), Path(temp))
