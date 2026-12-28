"""Check independent WAV media sets in local ZIPs. No playback, PTX parsing or retained media."""
import argparse
from collections import Counter, defaultdict
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import struct
import subprocess
import tempfile
import zipfile

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "target/release" / ("brotools.exe" if os.name == "nt" else "brotools")


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


@dataclass(frozen=True)
class Source:
    path: Path
    rate: int
    channels: int
    bits: int
    encoding: str
    reference: int | None
    offset: int
    frames: int

    @property
    def stamp(self):
        if self.reference is not None and self.reference < self.rate * 86400:
            return self.reference
        return None

    def read(self, first, count):
        sample_bytes = self.bits // 8
        block = self.channels * sample_bytes
        with self.path.open("rb") as f:
            f.seek(self.offset + first * block)
            data = f.read(count * block)
        require(len(data) == count * block, "partial sample block")
        if self.encoding == "float":
            values = np.frombuffer(data, "<f4")
        else:
            if self.bits == 24:
                low, mid, high = np.frombuffer(data, "u1").reshape(-1, 3).astype(np.int32).T
                values = low + (mid << 8) + (((high ^ 128) - 128) << 16)
            elif self.bits == 8:
                values = np.frombuffer(data, "u1").astype(np.int16) - 128
            else:
                values = np.frombuffer(data, f"<i{sample_bytes}")
            values = values.astype(np.float32) * np.float32(2.0 ** (1 - self.bits))
        return values.reshape(count, self.channels)


def scan(path):
    fmt = audio = ref = None
    with path.open("rb") as f:
        riff, size, form = struct.unpack("<4sI4s", f.read(12))
        require((riff, form) == (b"RIFF", b"WAVE") and size + 8 <= path.stat().st_size, "bad RIFF")
        while f.tell() < size + 8:
            require(f.tell() + 8 <= size + 8, "partial WAV chunk header")
            tag, n = struct.unpack("<4sI", f.read(8))
            end = f.tell() + n
            require(end <= size + 8, "truncated chunk")
            if tag == b"fmt ":
                require(fmt is None and n >= 16, "ambiguous format")
                fmt = f.read(min(n, 40))
            elif tag == b"bext":
                require(ref is None and n >= 602, "ambiguous bext")
                f.seek(338, 1)
                ref, = struct.unpack("<Q", f.read(8))
            elif tag == b"data":
                require(audio is None, "multiple data chunks")
                audio = f.tell(), n
            f.seek(end + n % 2)
    require(fmt and audio, "missing format or audio")
    codec, ch, rate, _, block, bits = struct.unpack_from("<HHIIHH", fmt)
    if codec == 65534:
        codec, = struct.unpack_from("<H", fmt, 24)
    require((codec == 1 and bits in (8, 16, 24, 32)) or (codec == 3 and bits == 32), "unsupported format")
    offset, n = audio
    require(ch in (1, 2) and rate and block == ch * bits // 8 and n and n % block == 0, "bad geometry")
    return Source(path, rate, ch, bits, "pcm" if codec == 1 else "float", ref, offset, n // block)


def run(*args, rejected=None):
    result = subprocess.run([APP, *args], capture_output=True)
    if rejected:
        require(result.returncode != 0 and not Path(args[1]).exists() and
                rejected in result.stderr.decode(errors="replace"), f"expected refusal for {rejected}")
    elif result.returncode:
        raise ValueError(result.stderr.decode(errors="replace"))
    return result.stdout


def regions(sources, starts):
    # Compare all occupied intervals, without rendering hours of intervening silence.
    spans = []
    for a, b in sorted((x, x + s.frames) for s, x in zip(sources, starts, strict=True)):
        if spans and a - spans[-1][1] <= 48000:
            spans[-1][1] = max(spans[-1][1], b)
        else:
            spans.append([a, b])
    return spans


def verify(sources, spot, folder):
    mode = "spot-bwf" if spot else "import"
    starts = [s.stamp if spot else 0 for s in sources]
    rate = sources[0].rate
    project = folder / f"{mode}-{rate}.brotools"
    run(mode, project, *(s.path for s in sources))
    doc = json.loads(project.read_bytes())
    require(doc["sample_rate"] == rate, "wrong session clock")
    for source, start, track in zip(sources, starts, doc["tracks"], strict=True):
        clip, = track["clips"]
        with source.path.open("rb") as audio:
            identity = hashlib.file_digest(audio, "sha256").hexdigest()
        require((clip["start"], clip["offset"], clip["frames"], clip["media"], clip["sha256"]) ==
                (start, 0, source.frames, source.path.name, identity), "incorrect clip or media binding")
    spans = regions(sources, starts)
    for first, end in spans:
        mix = folder / "output.wav"
        run("render", project, mix, str(first), str(end))
        result = scan(mix)
        require((result.rate, result.channels, result.encoding, result.frames) ==
                (rate, 2, "float", end - first), "wrong render format")
        for a in range(first, end, 131072):
            b = min(a + 131072, end)
            expected = np.zeros((b - a, 2), dtype=np.float32)
            for source, start in zip(sources, starts, strict=True):
                left, right = max(a, start), min(b, start + source.frames)
                if left < right:
                    expected[left-a:right-a] += source.read(left - start, right - left)
            actual = result.read(a - first, b - a)
            if not np.array_equal(expected, actual):
                i, ch = np.argwhere(expected != actual)[0]
                raise ValueError(f"{mode} mismatch at frame {a + i}, channel {ch}")
        mix.unlink()
    print(f"  {mode} {rate} Hz · {len(sources)} files · {len(set(starts))} starts · "
          f"{len(spans)} ranges · {sum(b-a for a,b in spans)} exact stereo frames", flush=True)


def check(paths, folder):
    sources = [scan(p) for p in paths]
    batch = json.loads(run("inspect-wav", *paths))
    groups = defaultdict(list)
    for source, row in zip(sources, batch["files"], strict=True):
        groups[source.rate].append(source)
        require(row["audio_error"] is None and Path(row["path"]) == source.path, "unreadable source")
        for field in ("frames", "rate", "channels", "encoding", "bits"):
            require(row[field] == getattr(source, field), f"{field} mismatch")
        require(row["spot_frame"] == source.stamp and (row["spot_error"] is None) == (source.stamp is not None),
                "timestamp diagnosis mismatch")
    require(sorted(groups) == batch["rates"], "wrong rate groups")
    if len(groups) > 1:
        run("import", folder / "mixed.brotools", *paths, rejected="mixed sample rates")
    for rate, group in groups.items():
        timed = [s for s in group if s.stamp is not None]
        missing = sum(s.reference is None for s in group)
        formats = Counter(f"{s.channels}ch-{s.encoding}{s.bits}" for s in group)
        print(f"  {rate} Hz · {dict(formats)} · {missing} missing · {len(group)-len(timed)-missing} out-of-day", flush=True)
        if len(timed) != len(group):
            bad = next(s for s in group if s.stamp is None)
            reason = "missing BWF" if bad.reference is None else "invalid time of day"
            run("spot-bwf", folder / "invalid.brotools", *(s.path for s in group), rejected=reason)
        verify(group, False, folder)
        if timed:
            verify(timed, True, folder)


def validate(archive):
    with zipfile.ZipFile(archive) as z:
        groups = defaultdict(list)
        for member in z.infolist():
            p = PurePosixPath(member.filename)
            if (p.parent.name.casefold() == "audio files" and p.suffix.casefold() in {".wav", ".bwf"}
                    and "__MACOSX" not in p.parts and not p.name.startswith("._")):
                groups[p.parent.parent].append(member)
        require(groups, "no Audio Files directories with WAV or BWF")
        seen = set()
        for group, members in groups.items():
            with tempfile.TemporaryDirectory(dir=ROOT / "target") as work:
                folder = Path(work)
                paths = []
                for i, member in enumerate(members):
                    # Never treat archive names as extraction paths.
                    path = folder / f"{i:05}.wav"
                    with z.open(member) as src, path.open("xb") as dest:
                        shutil.copyfileobj(src, dest)
                    paths.append(path)
                identities = []
                for path in paths:
                    with path.open("rb") as audio:
                        identities.append(hashlib.file_digest(audio, "sha256").digest())
                fingerprint = tuple(sorted(identities))
                if fingerprint in seen:
                    print(f"{group.name} · duplicate media set excluded", flush=True)
                    continue
                seen.add(fingerprint)
                print(f"{group.name} · {len(members)} sources", flush=True)
                check(paths, folder)
        print(f"{len(seen)} distinct media sets · {sum(map(len, seen))} files checked")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archives", nargs="+", type=Path)
    for archive in parser.parse_args().archives:
        validate(archive)
