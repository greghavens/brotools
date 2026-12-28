"""Synthetic multitrack recordings for every target rate, independent of any DAW."""
import json
import math
from pathlib import Path
import random
import struct
import tempfile

import numpy as np

from validate_corpus import check, require, run, scan


def chunk(tag, data):
    return tag + struct.pack("<I", len(data)) + data + bytes(len(data) % 2)


def recording(rate, index, stamp):
    # Every sample width occurs in both mono and stereo. Different lengths,
    # offsets and polarity make swapped channels and boundary errors visible.
    channels = index % 2 + 1
    codec, bits = [(1, 8), (1, 16), (1, 24), (1, 32), (3, 32)][index // 2]
    width = channels * bits // 8
    fmt = struct.pack("<HHIIHH", codec, channels, rate, rate * width, width, bits)
    bext = bytearray(602)
    if stamp is not None:
        struct.pack_into("<Q", bext, 338, stamp)
    rng = random.Random(rate + index)
    raw = bytearray()
    frames = 4097 + 71 * index
    for frame in range(frames):
        for ch in range(channels):
            t = frame / rate
            if frame in (0, 127, 128, frames - 1):
                x = -1.0 if (frame + ch) % 2 else 1.0
            elif frame < 512:
                x = 0.0
            elif index % 3 == 0:
                x = rng.uniform(-0.45, 0.45)
            elif index % 3 == 1:
                x = 0.25 * math.sin(math.tau * (220 + 82000 * t) * t)
            else:
                x = sum(0.15 * math.sin(math.tau * hz * t) for hz in (97, 805, 12437))
            if ch:
                x *= -0.625
            if codec == 3:
                raw += struct.pack("<f", x)
            else:
                scale = 1 << (bits - 1)
                value = min(scale - 1, round(x * scale))
                if bits == 8:
                    value += 128
                raw += value.to_bytes(bits // 8, "little", signed=bits > 8)
    metadata = chunk(b"bext", bext) if stamp is not None else b""
    body = chunk(b"fmt ", fmt) + chunk(b"JUNK", b"odd") + chunk(b"data", raw)
    return chunk(b"RIFF", b"WAVE" + (body + metadata if index % 2 else metadata + body))


def post_edit(folder, files, rate):
    """Build an original two-take edit over a stereo bed, then move it offline."""
    base = json.loads((folder / f"import-{rate}.brotools").read_bytes())
    dialogue, bed = base["tracks"][8], base["tracks"][5]
    take = dialogue["clips"][0]
    # Two different trims overlap for exactly 65 samples, on a nonzero origin.
    origin = rate * 3600
    dialogue.update(name="Dialogue", gain=0.5, clips=[
        dict(take, start=origin + 127, offset=517, frames=1537,
             fades=dict(first=517, end=2054, fade_in=0, fade_out=65)),
        dict(take, start=origin + 1599, offset=2200, frames=1477,
             fades=dict(first=2200, end=3677, fade_in=65, fade_out=0)),
    ], routing=dict(output="Print", sends=[dict(bus="Fold", pre_fader=True, gain=0.25)]))
    bed["clips"][0].update(start=origin, frames=4096, gain=0.25)
    bed.update(name="Bed", gain_points=[
        dict(frame=origin + 1024, gain=1.0, step=True),
        dict(frame=origin + 1152, gain=0.25),
        dict(frame=origin + 3200, gain=1.0),
    ], routing=dict(output="Print", sends=[dict(bus="Fold", pre_fader=False, gain=0.5)]))
    def aux(name, gain):
        return dict(name=name, gain=gain, balance=0.0, mute=False, clips=[], routing=dict(auxiliary=True))
    base.update(tracks=[aux("Print", 0.5), dialogue, bed, aux("Fold", 0.25)],
                locations=[dict(number=1, name="Pickup", start=origin+1599, end=origin+1664)])
    project = folder / "Post.brotools"
    project.write_text(json.dumps(base), encoding="utf-8")
    export = folder / "Collected"
    run("collect", project, export)
    moved = export.rename(folder / "Moved")
    rebuilt, = moved.glob("*.brotools")
    require(json.loads(rebuilt.read_bytes())["locations"] == base["locations"], "lost cue range")
    voice = scan(files[8]).read(0, 3677)
    background = scan(files[5]).read(0, 4096)
    files[8].unlink()
    files[5].unlink()
    dry = np.zeros((4096, 1), dtype=np.float32)
    dry[127:1664] = voice[517:2054]
    weights = np.linspace(0.0, 1.0, 65, dtype=np.float32)[:, None]
    dry[1599:1664] *= 1.0 - weights
    dry[1599:1664] += voice[2200:2265] * weights
    dry[1664:3076] = voice[2265:3677]
    background *= 0.25
    background[1152:3201] *= np.linspace(0.25, 1.0, 2049, dtype=np.float32)[:, None]
    expected = (dry * 0.5 + background) * 0.5 + (dry * 0.25 + background * 0.5) * 0.25
    for i, (a, b) in enumerate([(0, 4096), (1601, 2117)]):
        path = folder / f"bounce{i}.wav"
        run("render", rebuilt, path, str(origin + a), str(origin + b))
        output = scan(path)
        require(output.frames == b-a and np.array_equal(output.read(0, b-a), expected[a:b]),
                "post-production mix or partial crossfade seek mismatch")
    print(f"  {rate} Hz · post edit, cues, automation, sends, relocation and partial bounce passed")


def main():
    for rate in (44100, 48000, 88200, 96000, 176400, 192000):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            files = []
            origin = rate * 72000
            for index, shift in enumerate([0, 1, 15, 16, 127, 128, 255, 256, 4095, 4096]):
                path = folder / f"Track {index}.wav"
                path.write_bytes(recording(rate, index, origin + shift))
                files.append(path)
            check(files, folder)
            post_edit(folder, files, rate)
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        paths = []
        for i, (hz, origin) in enumerate([(48000, 0), (48000, 48000 * 86400),
                                          (48000, (1 << 64) - 1), (44100, None),
                                          (44100, 44100 * 86400 - 1)]):
            path = folder / f"Test {i}.wav"
            path.write_bytes(recording(hz, i, origin))
            paths.append(path)
        check(paths, folder)
        # Exercise the missing reference independently of the out-of-day files.
        run("spot-bwf", folder / "missing.brotools", paths[3], rejected="missing BWF")
        require(all(p.exists() for p in paths), "lost source")
        # A partial trailing chunk does not change the audio extent. It does
        # prevent an unambiguous complete scan for duplicate time references.
        trailing = folder / "partial.wav"
        raw = bytearray(recording(48000, 1, 27)) + b"ab"
        struct.pack_into("<I", raw, 4, len(raw) - 8)
        trailing.write_bytes(raw)
        run("import", folder / "audio-only.brotools", trailing)
        run("spot-bwf", folder / "ambiguous.brotools", trailing, rejected="partial WAV chunk header")
        try:
            scan(trailing)
        except ValueError as error:
            require(str(error) == "partial WAV chunk header", "unexpected validation failure")
        else:
            raise ValueError("oracle accepted incomplete trailing chunk")
    print("Six clock rates, ten formats per rate and mixed-clock refusal passed")


if __name__ == "__main__":
    main()
