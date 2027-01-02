"""Offline DAWproject stem exchange and plain WAV timeline import."""
import argparse
import json
import hashlib
import math
import os
from pathlib import Path
import shutil
import struct
import tempfile
import xml.etree.ElementTree as ET
from zipfile import BadZipFile, ZipFile

MAX_TRACKS = 512
MAX_TOTAL = 64 << 30


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def audio(stream, size):
    """Read ordinary RIFF, including the float WAVs from Print Stems."""
    tag, length, kind = struct.unpack("<4sI4s", stream.read(12))
    require((tag, kind, length + 8) == (b"RIFF", b"WAVE", size), "expected a RIFF WAV")
    spec = frames = None
    while stream.tell() < size:
        tag, length = struct.unpack("<4sI", stream.read(8))
        end = stream.tell() + length + length % 2
        require(end <= size, "truncated WAV chunk")
        if tag == b"fmt ":
            require(spec is None and length in (16, 18), "invalid WAV format")
            code, channels, rate, speed, block, bits = struct.unpack("<HHIIHH", stream.read(16))
            require((code, bits) in {(1, 16), (1, 24), (3, 32)}, "unsupported WAV encoding")
            require(channels in (1, 2) and rate and block == channels * bits // 8
                    and speed == rate * block, "expected mono or stereo WAV")
            if length == 18:
                require(stream.read(2) == bytes(2), "unexpected WAV extension")
            spec = channels, rate
        elif tag == b"data":
            require(spec and frames is None and length and length % block == 0, "invalid WAV data")
            frames = length // block
        stream.seek(end)
    require(frames, "empty WAV")
    return (*spec, frames)


def unique(name, names):
    require(name.strip() and not any(ord(c) < 32 for c in name), "invalid track name")
    require(name.casefold() not in names, "duplicate track name")
    require(not any(x in name for x in r'<>:"/\|?*') and len(name.encode()) <= 200,
            "track needs a portable file name")
    require(name.split(".")[0].upper() not in {"CON", "PRN", "AUX", "NUL"} and
            not (name.split(".")[0][:3].upper() in {"COM", "LPT"} and
                 name.split(".")[0][3:].isdigit()), "reserved track name")
    names.add(name.casefold())


def pack(dest, paths):
    require(0 < len(paths) <= MAX_TRACKS, "choose 1 to 512 stems")
    require(dest.suffix.lower() == ".dawproject", "select a .dawproject output")
    if os.path.lexists(dest):
        raise FileExistsError(dest)
    root = ET.Element("Project", version="1.0")
    ET.SubElement(root, "Application", name="Bro Tools", version="1")
    tracks = ET.SubElement(root, "Structure")
    lanes = ET.SubElement(ET.SubElement(root, "Arrangement"), "Lanes", timeUnit="seconds")
    names = set()
    rates = set()
    total = 0
    with tempfile.TemporaryDirectory(dir=dest.parent) as work:
        staged = Path(work) / "session.dawproject"
        with ZipFile(staged, "w") as archive:
            archive.writestr("metadata.xml", "<MetaData/>")
            for i, path in enumerate(paths, 1):
                unique(path.stem, names)
                ref = f"t{i}"
                entry = f"audio/{i}.wav"
                with path.open("rb") as source:
                    before = os.fstat(source.fileno())
                    total += before.st_size
                    require(total <= MAX_TOTAL, "too much audio")
                    channels, rate, frames = audio(source, before.st_size)
                    rates.add(rate)
                    require(len(rates) == 1, "mixed sample rates")
                    source.seek(0)
                    with archive.open(entry, "w", force_zip64=before.st_size >= (1 << 31)) as out:
                        shutil.copyfileobj(source, out)
                    after = os.fstat(source.fileno())
                    require((before.st_size, before.st_mtime_ns) ==
                            (after.st_size, after.st_mtime_ns), "source changed")
                ET.SubElement(tracks, "Track", id=ref, name=path.stem, contentType="audio")
                clips = ET.SubElement(ET.SubElement(lanes, "Lanes", track=ref), "Clips")
                duration = str(frames / rate)
                clip = ET.SubElement(clips, "Clip", time="0", duration=duration,
                                     playStart="0", contentTimeUnit="seconds")
                item = ET.SubElement(clip, "Audio", duration=duration,
                                     channels=str(channels), sampleRate=str(rate))
                ET.SubElement(item, "File", path=entry)
            xml = ET.tostring(root, encoding="utf-8", xml_declaration=True)
            require(len(xml) <= 2 << 20, "project description too large")
            archive.writestr("project.xml", xml)
        os.link(staged, dest)


def document(archive, name):
    require(archive.getinfo(name).file_size <= 2 << 20, "description too large")
    text = archive.read(name).decode("utf-8-sig")
    require("<!" not in text, "unsupported XML declaration")
    return ET.fromstring(text)


def node(element, tag, allowed=""):
    require(element.tag == tag and not (element.attrib.keys() - set(allowed.split()))
            and not (element.text or "").strip() and not (element.tail or "").strip(),
            f"unexpected {element.tag} or unsupported fields in {tag}")
    return element.attrib


def sample(value, rate):
    frames = float(value) * rate
    require(math.isfinite(frames) and 0 <= frames <= 1 << 53 and
            abs(round(frames) - frames) < 0.0001, "expected whole sample positions")
    return round(frames)


def timeline_clip(archive, clip, work, entries, rates, assets):
    c = node(clip, "Clip", "time duration playStart contentTimeUnit id")
    require(c.get("contentTimeUnit") == "seconds", "expected seconds for clip content")
    item, = clip
    a = node(item, "Audio", "duration channels sampleRate id")
    link, = item
    entry = node(link, "File", "path")["path"]
    require(not len(link) and entry and not entry.endswith("/"), "expected embedded WAV")
    if entry not in assets:
        require(entry in entries, "missing embedded WAV")
        entries.remove(entry)
        path = Path(work) / f"Audio-{len(assets) + 1:04}.wav"
        with archive.open(entry) as src, path.open("xb") as out:
            shutil.copyfileobj(src, out)
        with path.open("rb") as src:
            channels, rate, total = audio(src, path.stat().st_size)
            src.seek(0)
            digest = hashlib.sha256()
            for block in iter(lambda: src.read(1 << 20), b""):
                digest.update(block)
        rates.add(rate)
        require(len(rates) == 1 and 8000 <= rate <= 192000, "unsupported session rate")
        assets[entry] = path, channels, rate, total, digest.hexdigest()
    path, channels, rate, total, digest = assets[entry]
    require(int(a["channels"]) == channels and int(a["sampleRate"]) == rate
            and sample(a["duration"], rate) == total, "audio format mismatch")
    start = sample(c["time"], rate)
    offset = sample(c.get("playStart", 0), rate)
    length = sample(c["duration"], rate)
    require(length and offset + length <= total and start + length <= 1 << 53,
            "invalid clip extent")
    return dict(media=path.name, sha256=digest, start=start, offset=offset, frames=length, gain=1)


def unpack(src, dest, timeline=False):
    """Only create a new directory. Never extract archive paths directly."""
    with ZipFile(src) as archive:
        entries = set(archive.namelist())
        require(len(entries) == len(archive.infolist()) <= MAX_TRACKS + 2, "unexpected entries")
        require(sum(i.file_size for i in archive.infolist()) <= MAX_TOTAL + (4 << 20),
                "archive too large")
        if "metadata.xml" in entries:
            meta = document(archive, "metadata.xml")
            node(meta, "MetaData")
            require(not len(meta), "metadata needs a separate transfer")
            entries.remove("metadata.xml")
        root = document(archive, "project.xml")
        entries.remove("project.xml")
        require(node(root, "Project", "version")["version"] == "1.0", "expected version 1.0")
        application, structure, arrangement = root
        app = node(application, "Application", "name version")
        require(app["name"].strip() and app["version"].strip(), "missing application details")
        require(not len(application), "unexpected application data")
        node(structure, "Structure")
        node(arrangement, "Arrangement", "id")
        lanes, = arrangement
        require(node(lanes, "Lanes", "id timeUnit")["timeUnit"] == "seconds",
                "only seconds-based timelines are supported")
        names, refs, rates = set(), set(), set()
        require(0 < len(structure) == len(lanes) <= MAX_TRACKS, "expected one lane per track")
        with tempfile.TemporaryDirectory(dir=dest.parent) as work:
            files, tracks, assets = [], [], {}
            for i, (track, lane) in enumerate(zip(structure, lanes), 1):
                t = node(track, "Track", "id name contentType")
                require(not len(track) and t["contentType"] == "audio", "expected plain audio tracks")
                unique(t["name"], names)
                require(t["id"] not in refs and node(lane, "Lanes", "track id")["track"] == t["id"],
                        "track reference mismatch")
                refs.add(t["id"])
                clips, = lane
                node(clips, "Clips", "id")
                if timeline:
                    require(len(clips) > 0, "expected clips on each track")
                    events = [timeline_clip(archive, event, work, entries, rates, assets)
                              for event in clips]
                    events.sort(key=lambda e: e["start"])
                    for left, right in zip(events, events[1:]):
                        require(left["start"] + left["frames"] <= right["start"],
                                "overlapping clips need a rendered track")
                    tracks.append(dict(name=t["name"], gain=1, balance=0, mute=False, clips=events))
                    continue
                clip, = clips
                c = node(clip, "Clip", "time duration playStart contentTimeUnit id")
                require(float(c["time"]) == float(c.get("playStart", 0)) == 0 and
                        c.get("contentTimeUnit", "seconds") == "seconds", "expected untrimmed audio")
                item, = clip
                a = node(item, "Audio", "duration channels sampleRate id")
                link, = item
                entry = node(link, "File", "path")["path"]
                require(not len(link) and entry in entries, "expected unique embedded WAVs")
                entries.remove(entry)
                name = t["name"]
                path = Path(work) / (name + ".wav")
                require(not getattr(os.path, "isreserved", lambda _: False)(path.name),
                        "reserved file name")
                with archive.open(entry) as source, path.open("xb") as out:
                    shutil.copyfileobj(source, out)
                with path.open("rb") as source:
                    channels, rate, frames = audio(source, path.stat().st_size)
                rates.add(rate)
                require(len(rates) == 1 and int(a["channels"]) == channels and
                        int(a["sampleRate"]) == rate, "audio format mismatch")
                for span in (a, c):
                    duration = float(span["duration"])
                    require(math.isfinite(duration) and abs(duration * rate - frames) < 0.5,
                            "clip length mismatch")
                files.append(path)
            require(not entries, "unexpected media or data")
            if timeline:
                project = Path(work) / "Session.brotools"
                doc = dict(version=1, sample_rate=next(iter(rates)), tracks=tracks)
                project.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
                files = [asset[0] for asset in assets.values()] + [project]
            dest.mkdir()
            # Never delete a published path. A failed link can leave complete
            # files in the new directory, but cannot replace an existing file.
            for path in files:
                os.link(path, dest / path.name)
            return [dest / path.name for path in files]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    write = commands.add_parser("pack")
    write.add_argument("project", type=Path)
    write.add_argument("wavs", type=Path, nargs="+")
    read = commands.add_parser("unpack")
    read.add_argument("project", type=Path)
    read.add_argument("folder", type=Path)
    timeline = commands.add_parser("timeline", help="import whole-sample WAV edits into a new session")
    timeline.add_argument("project", type=Path)
    timeline.add_argument("folder", type=Path)
    args = parser.parse_args()
    try:
        if args.action == "pack":
            pack(args.project, args.wavs)
        else:
            for file in unpack(args.project, args.folder, args.action == "timeline"):
                print(file)
    except (OSError, ValueError, KeyError, ET.ParseError, struct.error, BadZipFile, RuntimeError) as error:
        parser.error(f"cannot transfer these stems ({error})")
