"""Offline DAWproject stem exchange and plain WAV timeline import."""
import argparse
from decimal import Decimal, localcontext
from fractions import Fraction
import json
import hashlib
import math
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile
import uuid
import xml.etree.ElementTree as ET
from zipfile import BadZipFile, ZipFile

INSTANCE_PREFIX = {"Vst3Plugin": "brotools-vst3-", "ClapPlugin": "brotools-clap-"}
MAX_TRACKS = 512
MAX_TOTAL = 64 << 30


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def audio(stream, size, *, layout=False):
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
            data_start = stream.tell()
            frames = length // block
        stream.seek(end)
    require(frames, "empty WAV")
    if layout:
        return (*spec, frames, data_start, code, block)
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
    write_project(dest, [(path.stem, [(path, None)]) for path in paths])


def note_clip(name, midi):
    require(isinstance(midi, dict) and type(midi.get("format")) is int
            and type(midi.get("ppq")) is int, "invalid MIDI sheet")
    events = midi["events"]
    require(isinstance(events, list) and len(events) >= 4, "expected a nonempty MIDI sheet")
    for event in events:
        require(isinstance(event, dict) and type(event.get("tick")) is int
                and 0 <= event["tick"] <= 1 << 40 and type(event.get("status")) is int
                and type(event.get("meta", 0)) is int and isinstance(event.get("data"), list)
                and all(type(x) is int and 0 <= x <= 255 for x in event["data"]),
                "invalid MIDI event")
    clip = ET.Element("Clip", time="0", duration=str(events[-1]["tick"] / 1920),
                      playStart="0", contentTimeUnit="seconds")
    notes = ET.SubElement(clip, "Notes", timeUnit="seconds")
    held = {}
    for event in events[1:-1]:
        tick, status = event["tick"], event["status"]
        require(len(event["data"]) == 2, "expected a key and velocity")
        key, velocity = event["data"]
        voice = status % 16, key
        if 144 <= status < 160 and voice not in held:
            note = ET.SubElement(notes, "Note", time=str(tick / 1920), channel=str(voice[0]),
                                 key=str(key), vel=str(velocity / 127))
            held[voice] = tick, note
        else:
            require(128 <= status < 144 and voice in held, "unsupported MIDI event or overlap")
            start, note = held.pop(voice)
            note.set("duration", str((tick - start) / 1920))
            note.set("rel", str(velocity / 127))
    require(not held and note_track(name, [clip])["midi"] == midi,
            "cannot preserve this sheet, event order or metadata")
    return clip


def separate_wav(path, pair, rate, remaining):
    """Copy only canonical stereo WAVs. Extra chunks may carry recording metadata."""
    with path.open("rb") as src, pair[0].open("xb") as left, pair[1].open("xb") as right:
        before = os.fstat(src.fileno())
        channels, hz, frames = audio(src, before.st_size)
        require(channels == 2 and hz == rate, "expected stereo audio at session rate")
        src.seek(0)
        header = src.read(44)
        width = struct.unpack_from("<H", header, 34)[0] // 8
        size = frames * width
        require(header[12:20] == b"fmt " + struct.pack("<I", 16)
                and header[36:] == struct.pack("<4sI", b"data", size * 2)
                and before.st_size == 44 + size * 2, "split requires a plain stereo WAV without metadata")
        remaining[0] -= before.st_size
        require(remaining[0] >= 0, "too much audio")
        mono = bytearray(header)
        struct.pack_into("<I", mono, 4, 36 + size + size % 2)
        struct.pack_into("<HIIH", mono, 22, 1, hz, hz * width, width)
        struct.pack_into("<I", mono, 40, size)
        left.write(mono)
        right.write(mono)
        digest = hashlib.sha256(header)
        while frames:
            count = min(frames, 65536)
            block = src.read(count * width * 2)
            require(len(block) == count * width * 2, "short stereo WAV")
            digest.update(block)
            for side, out in enumerate((left, right)):
                data = bytearray(count * width)
                for byte in range(width):
                    data[byte::width] = block[side * width + byte::2 * width]
                out.write(data)
            frames -= count
        if size % 2:
            left.write(bytes(1))
            right.write(bytes(1))
        after = os.fstat(src.fileno())
        require((before.st_size, before.st_mtime_ns) == (after.st_size, after.st_mtime_ns),
                "stereo recording changed")
        return digest.hexdigest()


def separate_panners(work, tracks, sources, rate):
    outputs, controls, stored = [], [], {}
    remaining = [MAX_TOTAL]
    for (name, events), source in zip(tracks, sources, strict=True):
        if "right" not in source.get("pan", {}):
            outputs.append((name, events))
            controls.append(source)
            continue
        curve = source.get("pan_points", [])
        require(isinstance(curve, list) and all(isinstance(p, dict)
                and not p.keys() - {"left", "right", "step", "frame"}
                and {"left", "right"} <= p.keys() for p in curve), "expected paired pan points")
        for side, key in enumerate(("left", "right")):
            label = name + (" L", " R")[side]
            clips = []
            for path, event in events:
                if "right" in event:
                    single = event.copy()
                    right = single.pop("right")
                    if side:
                        single.pop("sha256", None)
                        single.update(right)
                    clips.append((path[side], single))
                    continue
                if path not in stored:
                    require(len(stored) < MAX_TRACKS // 2, "too many split recordings")
                    pair = [work / f"{len(stored)}-{i}.wav" for i in range(2)]
                    stored[path] = pair, separate_wav(path, pair, rate, remaining)
                pair, digest = stored[path]
                require(event.get("sha256", digest) == digest, "stereo recording changed")
                clips.append((pair[side], {k: v for k, v in event.items() if k != "sha256"}))
            points = [dict(frame=p["frame"], left=p[key], step=p.get("step", False)) for p in curve]
            outputs.append((label, clips))
            controls.append(dict(source, name=label, pan=dict(left=source["pan"][key], center=-3),
                                 pan_points=points))
    require(len(outputs) <= MAX_TRACKS, "too many tracks after splitting panners")
    return outputs, controls


def device_formats(vst3, clap_defaults, vst3_defaults, bro_trim, clap_state,
                   bro_trim_gain, bro_trim_switches, bro_width, bro_width_automation,
                   bro_warmth, bro_warmth_automation, bro_comp, bro_comp_threshold, bro_comp_automation):
    """Treat a preset and an intentionally unset device as separate choices."""
    require(not (bro_trim_gain or bro_trim_switches) or bro_trim, "Bro Trim automation requires --bro-trim")
    require(not bro_width_automation or bro_width, "Bro Width automation requires --bro-width")
    require(not bro_warmth_automation or bro_warmth, "Bro Warmth automation requires --bro-warmth")
    require(not (bro_comp_threshold or bro_comp_automation) or bro_comp, "Bro Comp automation requires --bro-comp")
    modes = (("vst3", True, vst3), ("vst3", False, vst3_defaults),
             ("clap", True, clap_state), ("clap", False, clap_defaults),
             ("trim", False, bro_trim), ("trim", "gain", bro_trim_gain),
             ("trim", "switches", bro_trim_switches), ("width", False, bro_width),
             ("width", "automation", bro_width_automation), ("warmth", False, bro_warmth),
             ("warmth", "automation", bro_warmth_automation), ("comp", False, bro_comp),
             ("comp", "threshold", bro_comp_threshold or bro_comp_automation),
             ("comp", "automation", bro_comp_automation))
    return {(fmt, state) for fmt, state, allowed in modes if allowed}


def clap_id(value):
    require(len(value) <= 255 and re.fullmatch(r"[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)+", value),
            "expected a dot-separated CLAP identifier")
    return value


def export_balance(track):
    """Replace only an isolated, enabled Bro Balance lane with standard Pan."""
    inserts = track.get("inserts", [])
    if not any(isinstance(item, dict) and item.get("plugin") == "balance" for item in inserts):
        return
    require(isinstance(inserts, list) and len(inserts) == 1 and track["balance"] == 0
            and "midi" not in track and "pan" not in track,
            "balance automation needs one Bro Balance on centered stereo audio")
    insert = inserts[0]
    params = insert.get("params", {})
    moves = insert.get("moves", {})
    require(insert.keys() - {"params", "bypass"} == {"plugin", "moves"}
            and insert.get("bypass", False) is False
            and isinstance(params, dict) and not params.keys() - {"position"}
            and isinstance(moves, dict) and moves.keys() == {"position"}
            and isinstance(moves["position"], list) and moves["position"],
            "expected an active Bro Balance with only Position automation")
    track["balance"] = params.get("position", 0)
    track["balance_points"] = moves["position"]
    del track["inserts"]


def import_balance(track):
    """Position is signed, its editable insert automation uses normalized values."""
    points = track.pop("balance_points", None)
    if not points:
        return
    require("inserts" not in track, "balance automation needs a stereo track without devices")
    curve = [dict(frame=p["frame"], gain=float(normalized(p["balance"])), step=p["step"]) for p in points]
    insert = dict(plugin="balance", moves=dict(position=curve))
    if track["balance"]:
        insert["params"] = dict(position=track["balance"])
    track["balance"] = 0
    track["inserts"] = [insert]


def export(src, dest, vst3=False, mono_pan=False, split_panners=False, clap_defaults=False,
           balance_lane=False, vst3_defaults=False, bro_trim=False, clap_state=False,
           bro_trim_gain=False, bro_trim_switches=False, bro_width=False, bro_width_automation=False,
           bro_warmth=False, bro_warmth_automation=False, bro_comp=False, bro_comp_threshold=False,
           bro_comp_automation=False):
    """Only accept sessions whose entire musical content can be represented."""
    def fields(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs), "duplicate session field")
        return result

    with src.open("rb") as stream:
        data = stream.read((8 << 20) + 1)
    require(len(data) <= 8 << 20, "session description too large")
    doc = json.loads(data, object_pairs_hook=fields)
    require(isinstance(doc, dict) and doc.keys() == {"version", "sample_rate", "tracks"}
            and type(doc["version"]) is int and doc["version"] == 1, "expected a plain version 1 audio session")
    rate = doc["sample_rate"]
    require(type(rate) is int and 8000 <= rate <= 192000, "unsupported session rate")
    require(isinstance(doc["tracks"], list) and 0 < len(doc["tracks"]) <= MAX_TRACKS,
            "expected audio tracks")
    def collected(media):
        path = (src.parent / media).resolve(strict=True)
        require(path.is_relative_to(src.parent.resolve()) and path.is_file(),
                "collect audio into the project folder before export")
        return path

    tracks = []
    extra = {"midi", "gain_points", "mute_points"}
    formats = device_formats(vst3, clap_defaults, vst3_defaults, bro_trim, clap_state,
                             bro_trim_gain, bro_trim_switches, bro_width, bro_width_automation,
                             bro_warmth, bro_warmth_automation, bro_comp, bro_comp_threshold, bro_comp_automation)
    if formats or balance_lane:
        extra.add("inserts")
    if mono_pan or split_panners:
        extra.update({"pan", "pan_points"})
    for track in doc["tracks"]:
        require(isinstance(track, dict) and track.keys() - extra == {"name", "gain", "balance", "mute", "clips"}
                and all(type(track[k]) in (int, float) for k in ("gain", "balance"))
                and 0 <= track["gain"] <= 4 and -1 <= track["balance"] <= 1 and type(track["mute"]) is bool,
                "expected balance from -1 to 1 and gain from zero to four")
        if "pan" in track or "pan_points" in track:
            pan = track["pan"]
            require("midi" not in track and "inserts" not in track and track["balance"] == 0
                    and isinstance(pan, dict) and pan["center"] == -3
                    and ((mono_pan and pan.keys() == {"left", "center"})
                         or (split_panners and pan.keys() == {"left", "right", "center"})),
                    "expected an enabled plain panner with a -3 dB center")
        if balance_lane:
            export_balance(track)
        if "midi" in track:
            require(track["clips"] == [] and isinstance(track["name"], str),
                    "expected a named instrument without audio")
            tracks.append((track["name"], note_clip(track["name"], track["midi"])))
            continue
        events = []
        require(isinstance(track["clips"], list) and track["clips"], "expected nonempty tracks")
        for clip in track["clips"]:
            require(isinstance(clip, dict) and not clip.keys() - {"media", "start", "offset",
                    "frames", "gain", "sha256", "muted", "right"} and type(clip["gain"]) in (float, int) and clip["gain"] == 1
                    and clip.get("muted", False) is False, "unsupported clip fields")
            require(all(type(clip[k]) is int and 0 <= clip[k] <= 1 << 53
                        for k in ("start", "offset", "frames")) and clip["frames"] > 0,
                    "invalid sample positions")
            path = collected(clip["media"])
            if "right" in clip:
                right = clip["right"]
                require(split_panners and "right" in track.get("pan", {})
                        and isinstance(right, dict) and not right.keys() - {"media", "sha256"},
                        "paired recordings require split dual panners")
                path = (path, collected(right["media"]))
            events.append((path, clip))
        events.sort(key=lambda e: e[1]["start"])
        tracks.append((track["name"], events))
    require(rate == 48000 or any(isinstance(events, list) for _, events in tracks),
            "note-only exchange requires 48 kHz")
    if split_panners:
        with tempfile.TemporaryDirectory(dir=dest.parent) as work:
            tracks, controls = separate_panners(Path(work), tracks, doc["tracks"], rate)
            write_project(dest, tracks, rate, controls, formats)
    else:
        write_project(dest, tracks, rate, doc["tracks"], formats)


def project_instances(root, *, allow_native):
    """Project references are strings. The native host shares one number space across formats."""
    ids, numbers, instances = set(), set(), {}
    for element in root.iter():
        identifier = element.get("id")
        if identifier is None:
            continue
        require(identifier not in ids, "duplicate project ID")
        ids.add(identifier)
        if not identifier.startswith(tuple(INSTANCE_PREFIX.values())):
            continue
        prefix = INSTANCE_PREFIX.get(element.tag)
        require(prefix and identifier.startswith(prefix), "native instance ID on the wrong device type")
        require(allow_native, "confirm your own unmodified export with --native-ids")
        digits = identifier[len(prefix):]
        require(re.fullmatch(r"[1-9][0-9]{0,19}", digits) and int(digits) < 1 << 64,
                "invalid native device instance ID")
        number = int(digits)
        require(number not in numbers, "duplicate native instance number")
        numbers.add(number)
        instances[identifier] = number
    return instances


# Our own BuiltinDevice profile. Keep these parameter numbers stable even
# if the native controls are later rearranged in the editor.
TRIM = dict(deviceID="trim", deviceName="Bro Trim", deviceRole="audioFX", deviceVendor="Bro Tools")
TRIM_CONTROLS = (
    ("RealParameter", dict(parameterID="0", name="gain", unit="decibel", min="-96", max="12")),
    ("IntegerParameter", dict(parameterID="1", name="range", min="0", max="1")),
    ("BoolParameter", dict(parameterID="2", name="invert")),
    ("BoolParameter", dict(parameterID="3", name="mute")),
)


# Each pair is indexed by the native switch position. DAWproject automates
# Enabled, so native bypass zero means enabled and bypass one means disabled.
TRIM_SWITCHES = {
    "range": ("IntegerPoint", ("0", "1")),
    "invert": ("BoolPoint", ("false", "true")),
    "mute": ("BoolPoint", ("false", "true")),
    "bypass": ("BoolPoint", ("true", "false")),
}


WIDTH = dict(deviceID="width", deviceName="Bro Width", deviceRole="audioFX", deviceVendor="Bro Tools")
# Stable profile order is the parameterID. Native delay is in milliseconds.
WIDTH_CONTROLS = (
    ("mode", None, 0, 2, 0),
    ("width", "percent", 0, 200, 100),
    ("low", "percent", 0, 200, 100),
    ("mid", "percent", 0, 200, 100),
    ("high", "percent", 0, 200, 100),
    ("delay", "seconds", 0, 8, 0),
    ("level", "decibel", -60, 12, 0),
    ("pan", "percent", -100, 100, 0),
)


# Stable parameter IDs and native dimensionless scales for our own inserts.
WARMTH = dict(deviceID="warmth", deviceName="Bro Warmth", deviceRole="audioFX", deviceVendor="Bro Tools")
WARMTH_CONTROLS = (
    ("drive", "linear", -6, 6, 0),
    ("tone", "linear", -6, 6, 0),
)
# A private BuiltinDevice profile. The generic Compressor fields cannot
# express the reduction cap, soft knee, detector filters and listen switch.
COMP = dict(deviceID="comp", deviceName="Bro Comp", deviceRole="audioFX", deviceVendor="Bro Tools")
COMP_CONTROLS = (
    ("threshold", "decibel", -60, 0, -24),
    ("ratio", "linear", 1, 100, 3),
    ("attack", "seconds", 0.01, 300, 10),
    ("release", "seconds", 5, 4000, 80),
    ("knee", "decibel", 0, 30, 0),
    ("gain", "decibel", 0, 40, 0),
    ("depth", "decibel", 0, 100, 100),
    ("key_hp", "hertz", 20, 20000, 20),
    ("key_lp", "hertz", 20, 20000, 20000),
    ("key_listen", None, 0, 1, 0),
)
STEREO_PROFILES = {
    "comp": (COMP, COMP_CONTROLS),
    "width": (WIDTH, WIDTH_CONTROLS),
    "warmth": (WARMTH, WARMTH_CONTROLS),
}


# A linear segment follows native knob position. On logarithmic controls,
# interpolate normalized points and keep the resting parameter in physical
# units. Interpolating seconds or hertz directly would change the curve.
COMP_LOG = {"ratio", "attack", "release", "key_hp", "key_lp"}
REAL_LANES = {
    ("trim", "gain"): ("decibel", -96, 12),
    **{("comp", name): (unit, low, high) for name, unit, low, high, _ in COMP_CONTROLS if unit == "decibel"},
    **{("comp", name): ("normalized", 0, 1) for name in COMP_LOG},
    **{("warmth", name): (unit, low, high) for name, unit, low, high, _ in WARMTH_CONTROLS},
    **{("width", name): (unit, low, high if name != "delay" else Decimal(high) / 1000)
       for name, unit, low, high, _ in WIDTH_CONTROLS if unit},
}
SWITCH_LANES = {
    ("comp", "key_listen"): ("BoolPoint", ("false", "true")),
    **{(plugin, "bypass"): TRIM_SWITCHES["bypass"] for plugin in STEREO_PROFILES},
    ("width", "mode"): ("IntegerPoint", ("0", "1", "2")),
    **{("trim", name): switch for name, switch in TRIM_SWITCHES.items()},
}


def device_ref(plugin, track, slot, name, formats):
    key = (plugin, name)
    require(key in REAL_LANES or key in SWITCH_LANES, "unsupported insert automation lane")
    if plugin == "trim":
        mode = "gain" if name == "gain" else "switches"
    elif key == ("comp", "threshold"):
        mode = "threshold"
    else:
        mode = "automation"
    require((plugin, mode) in formats, f"confirm insert automation with --bro-{plugin}-{mode}")
    require(re.fullmatch(r"t[1-9][0-9]{0,2}", track), "expected a native track ID")
    return f"bro-{plugin}-{track}-{slot}-{name}"


def point_value(key, position):
    # RealPoint values are strings. Keep precision even for tiny native
    # positions offset by a negative lower bound (level or pan).
    require(type(position) in (float, int) and (position == 0 or 1e-45 <= position <= 1),
            "invalid insert control position")
    _, low, high = REAL_LANES[key]
    with localcontext() as ctx:
        ctx.prec = 80
        value = low + Decimal(str(float(position))) * (high - low)
        return format(value.normalize(), "f")


def lane_attrs(target, key):
    attrs = dict(id=target + "-curve", timeUnit="seconds")
    if key in REAL_LANES:
        attrs["unit"] = REAL_LANES[key][0]
    return attrs


def write_device_lane(lane, rate, target, key, curve):
    require(isinstance(curve, list) and curve, "empty insert automation lane")
    points = ET.SubElement(lane, "Points", **lane_attrs(target, key))
    ET.SubElement(points, "Target", parameter=target)
    previous = None
    for point in curve:
        require(isinstance(point, dict) and not point.keys() - {"frame", "gain", "step"}
                and type(point.get("step", False)) is bool, "invalid insert point")
        frame = point["frame"]
        require(type(frame) is int and (frame == 0 if previous is None else previous < frame <= 1 << 53),
                "expected ascending insert frames from zero")
        time = str(frame / rate)
        require(sample(time, rate) == frame, "cannot represent insert frame in seconds")
        value = point["gain"]
        if key in REAL_LANES:
            ET.SubElement(points, "RealPoint", time=time, value=point_value(key, value),
                          interpolation="hold" if point.get("step") else "linear")
        else:
            tag, choices = SWITCH_LANES[key]
            steps = len(choices) - 1
            require(point.get("step") is True and type(value) in (int, float)
                    and value * steps in range(len(choices)), "expected held points at exact switch positions")
            ET.SubElement(points, tag, time=time, value=choices[int(value * steps)])
        previous = frame


def read_device_lane(points, rate, target, key):
    attrs = node(points, "Points", "id timeUnit unit")
    require(attrs == lane_attrs(target, key), "incorrect insert lane ID or units")
    curve = []
    for child in points[1:]:
        if key in REAL_LANES:
            p = node(child, "RealPoint", "time value interpolation")
            method = p["interpolation"]
        else:
            tag, choices = SWITCH_LANES[key]
            p = node(child, tag, "time value")
            method = "hold"
        frame = sample(p["time"], rate)
        require(not len(child) and method in ("hold", "linear") and str(frame / rate) == p["time"]
                and (frame > curve[-1]["frame"] if curve else frame == 0), "invalid insert point")
        text = p["value"]
        if key in SWITCH_LANES:
            require(text in choices, "invalid insert switch point")
            position = choices.index(text) / (len(choices) - 1)
        else:
            require(re.fullmatch(r"-?[0-9]{1,3}(?:\.[0-9]{1,66})?", text), "invalid insert point value")
            _, low, high = REAL_LANES[key]
            with localcontext() as ctx:
                ctx.prec = 80
                position = float((Decimal(text) - low) / (high - low))
            require(point_value(key, position) == text, "cannot preserve insert point value")
        curve.append(dict(frame=frame, gain=position, step=method == "hold"))
    return curve


def write_trim(devices, insert, targets):
    params = insert.get("params", {})
    require(not insert.keys() - {"plugin", "params", "bypass", "moves"}
            and type(insert.get("bypass", False)) is bool
            and isinstance(params, dict) and not params.keys() - {a["name"] for _, a in TRIM_CONTROLS},
            "unsupported Bro Trim settings")
    device = ET.SubElement(devices, "BuiltinDevice", **TRIM)
    controls = ET.SubElement(device, "Parameters")
    for tag, attrs in TRIM_CONTROLS:
        value = params.get(attrs["name"], 0)
        require(type(value) in (int, float), "expected numeric Bro Trim settings")
        if tag == "RealParameter":
            require(-96 <= value <= 12, "invalid Bro Trim gain")
            text = str(float(value))
        else:
            require(value in (0, 1), "invalid Bro Trim switch")
            text = str(int(value)) if tag == "IntegerParameter" else str(bool(value)).lower()
        if attrs["name"] in targets:
            attrs = dict(attrs, id=targets[attrs["name"]])
        ET.SubElement(controls, tag, value=text, **attrs)
    write_enabled(device, insert, targets)


def write_enabled(device, insert, targets):
    enabled = ET.SubElement(device, "Enabled", value=str(not insert.get("bypass", False)).lower())
    if "bypass" in targets:
        enabled.set("id", targets["bypass"])


def read_trim(device, track, slot, formats, device_targets):
    require(node(device, "BuiltinDevice", " ".join(TRIM)) == TRIM, "unknown built-in device")
    controls, enabled = device
    node(controls, "Parameters")
    params = {}
    insert = dict(plugin="trim")
    for child, (tag, expected) in zip(controls, TRIM_CONTROLS, strict=True):
        if "id" in child.attrib:
            name = expected["name"]
            target = device_ref("trim", track, slot, name, formats)
            expected = dict(expected, id=target)
            device_targets[target] = (insert, name)
        fields = node(child, tag, " ".join(expected) + " value").copy()
        text = fields.pop("value")
        require(not len(child) and fields == expected, "unsupported Bro Trim parameter")
        if tag == "RealParameter":
            value = float(text)
            require(-96 <= value <= 12 and text == str(value), "invalid Bro Trim gain")
        elif tag == "IntegerParameter":
            require(text in ("0", "1"), "invalid Bro Trim range")
            value = int(text)
        else:
            value = int(boolean(text))
        if value:
            params[expected["name"]] = value
    if params:
        insert["params"] = params
    read_enabled(enabled, insert, track, slot, formats, device_targets)
    return insert


def read_enabled(enabled, insert, track, slot, formats, device_targets):
    switch = node(enabled, "Enabled", "value id")
    require(not len(enabled), "expected a plain insert switch")
    if "id" in switch:
        target = device_ref(insert["plugin"], track, slot, "bypass", formats)
        require(switch["id"] == target, "incorrect insert bypass target")
        device_targets[target] = (insert, "bypass")
    if not boolean(switch["value"]):
        insert["bypass"] = True


def require_stereo_profile(plugin, formats, notes):
    device, _ = STEREO_PROFILES[plugin]
    require((plugin, False) in formats and not notes,
            f"{device['deviceName']} needs --bro-{plugin} and stereo audio")


# Time controls in these profiles are milliseconds in native sessions.
MILLISECONDS = {"delay", "attack", "release"}


def stereo_number(name, value):
    if name == "mode":
        require(value in (0, 1, 2), "invalid Bro Width mode")
        return str(int(value))
    number = Decimal(str(float(value)))
    return format(number.scaleb(-3 if name in MILLISECONDS else 0).normalize(), "f")


def stereo_fields(controls):
    for index, (name, unit, low, high, default) in enumerate(controls):
        attrs = dict(parameterID=str(index), name=name)
        if name == "key_listen":
            yield "BoolParameter", attrs, low, high, default
            continue
        attrs.update(min=stereo_number(name, low), max=stereo_number(name, high))
        if unit:
            attrs["unit"] = unit
        yield "RealParameter" if unit else "IntegerParameter", attrs, low, high, default


def write_stereo_device(devices, insert, targets):
    identity, settings = STEREO_PROFILES[insert["plugin"]]
    params = insert.get("params", {})
    require(not insert.keys() - {"plugin", "params", "bypass", "moves"}
            and type(insert.get("bypass", False)) is bool
            and isinstance(params, dict) and not params.keys() - {p[0] for p in settings},
            "unsupported stereo insert settings")
    device = ET.SubElement(devices, "BuiltinDevice", **identity)
    controls = ET.SubElement(device, "Parameters")
    for tag, attrs, low, high, default in stereo_fields(settings):
        name = attrs["name"]
        value = params.get(name, default)
        require(type(value) in (int, float) and low <= value <= high
                and (value == 0 or abs(value) >= 1e-45), "invalid stereo insert setting")
        if name in targets:
            attrs["id"] = targets[name]
        if tag == "BoolParameter":
            require(value in (0, 1), "expected an exact Bro Comp Key Listen switch")
            text = str(bool(value)).lower()
        else:
            text = stereo_number(name, value)
        ET.SubElement(controls, tag, value=text, **attrs)
    write_enabled(device, insert, targets)


def read_stereo_device(device, track, slot, formats, device_targets):
    plugin = device.get("deviceID")
    identity, settings = STEREO_PROFILES[plugin]
    require(node(device, "BuiltinDevice", " ".join(identity)) == identity, "unknown stereo insert")
    controls, enabled = device
    node(controls, "Parameters")
    params = {}
    insert = dict(plugin=plugin)
    for child, (tag, attrs, low, high, default) in zip(controls, stereo_fields(settings), strict=True):
        if "id" in child.attrib:
            name = attrs["name"]
            target = device_ref(plugin, track, slot, name, formats)
            attrs["id"] = target
            device_targets[target] = (insert, name)
        fields = node(child, tag, " ".join(attrs) + " value").copy()
        text = fields.pop("value")
        require(not len(child) and fields == attrs, "unsupported stereo insert parameter")
        name = attrs["name"]
        if tag == "BoolParameter":
            value = int(boolean(text))
        else:
            require(re.fullmatch(r"-?[0-9]{1,5}(?:\.[0-9]{1,66})?", text), "invalid stereo insert value")
            value = float(Decimal(text).scaleb(3 if name in MILLISECONDS else 0))
            require(low <= value <= high and (value == 0 or abs(value) >= 1e-45)
                    and stereo_number(name, value) == text, "cannot preserve stereo insert setting")
        if value != default:
            params[name] = value
    if params:
        insert["params"] = params
    read_enabled(enabled, insert, track, slot, formats, device_targets)
    return insert


CLAP_PROFILE = "Bro Tools CLAP state v1"


def clap_path(track, slot, attrs, data):
    """Detect swapped or damaged blobs in our own files. This does not establish trust."""
    require(data, "empty CLAP state")
    identity = json.dumps([track, slot, attrs], sort_keys=True, separators=(",", ":"))
    digest = hashlib.sha256(identity.encode() + b"\0")
    digest.update(data)
    return f"plugins/{digest.hexdigest()}.clapstate"


def write_devices(channel, inserts, ref, archive, remaining, notes, formats, lane, rate):
    require(isinstance(inserts, list) and 1 <= len(inserts) <= 10, "expected one to ten devices")
    devices = ET.SubElement(channel, "Devices")
    for i, insert in enumerate(inserts):
        plugin = insert.get("plugin") if isinstance(insert, dict) else None
        if plugin == "trim" or plugin in STEREO_PROFILES:
            if plugin in STEREO_PROFILES:
                require_stereo_profile(plugin, formats, notes)
                channel.set("audioChannels", "2")
            else:
                require(("trim", False) in formats and not (notes and i == 0),
                        "Bro Trim needs --bro-trim and an audio effect slot")
            targets = {}
            if "moves" in insert:
                moves = insert["moves"]
                require(isinstance(moves, dict) and moves, "expected insert automation lanes")
                for name, curve in moves.items():
                    target = device_ref(plugin, f"t{ref}", i + 1, name, formats)
                    write_device_lane(lane, rate, target, (plugin, name), curve)
                    targets[name] = target
            writer = write_trim if plugin == "trim" else write_stereo_device
            writer(devices, insert, targets)
            continue
        require(isinstance(insert, dict) and insert.keys() - {"bypass"} == {"plugin", "foreign"}
                and insert["plugin"] == "" and type(insert.get("bypass", False)) is bool,
                "expected an ordinary hosted device without automation or sidechain")
        kept = insert["foreign"]
        instrument = notes and i == 0
        require(isinstance(kept, dict) and kept.get("format") in ("vst3", "clap")
                and (kept["format"], "state" in kept) in formats,
                "allow each trusted device with --vst3, --vst3-defaults, --clap-state or --clap-defaults")
        clap = kept["format"] == "clap"
        fields = kept.keys() - {"vendor", "version", "instrument", "instance"}
        if "state" not in kept:
            require(fields == {"format", "id", "name"},
                    "default devices cannot transfer parameter values or automation")
        else:
            require(fields == {"format", "id", "name", "state"},
                    "expected only device identity and embedded state")
        require(kept.get("instrument", False) is instrument
                and all(isinstance(v, str) for k, v in kept.items() if k not in ("instrument", "instance"))
                and kept["name"].strip(), "invalid device identity or role")
        if clap:
            identity = clap_id(kept["id"])
        else:
            identity = uuid.UUID(kept["id"])
            require(kept["id"] == identity.hex.upper(), "expected a native VST3 class ID")
        info = dict(deviceRole="instrument" if instrument else "audioFX", deviceID=str(identity), deviceName=kept["name"])
        tag = "ClapPlugin" if clap else "Vst3Plugin"
        if "instance" in kept:
            number = kept["instance"]
            require(type(number) is int and 0 < number < 1 << 64, "invalid device instance")
            info["id"] = INSTANCE_PREFIX[tag] + str(number)
        for key, attr in [("vendor", "deviceVendor"), ("version", "pluginVersion")]:
            if key in kept:
                info[attr] = kept[key]
        require(all(all(ch.isprintable() for ch in value) for value in info.values()),
                "invalid device text")
        if clap and "state" in kept:
            info["comment"] = CLAP_PROFILE
        device = ET.SubElement(devices, tag, **info)
        ET.SubElement(device, "Enabled", value=str(not insert.get("bypass", False)).lower())
        if "state" not in kept:
            continue
        if clap:
            text = kept["state"]
            require(0 < len(text) <= remaining[0] * 2 and len(text) % 2 == 0
                    and re.fullmatch(r"[0-9a-fA-F]+", text),
                    "expected nonempty hexadecimal CLAP state within the combined 3 MiB budget")
            raw = bytes.fromhex(text)
            remaining[0] -= len(raw)
            path = clap_path(f"t{ref}", i + 1, info, raw)
            archive.writestr(path, raw)
            ET.SubElement(device, "State", path=path, external="false")
            continue
        raw = bytes.fromhex(kept["state"])
        require(raw[:4] == b"VST3" and len(raw) >= 8, "invalid native preset")
        length, = struct.unpack_from("<I", raw, 4)
        data = raw[8:]
        require(0 < length <= len(data), "invalid VST3 component")
        chunks = [(b"Comp", 48, length)]
        if length < len(data):
            chunks.append((b"Cont", 48 + length, len(data) - length))
        header = struct.pack("<4si32sq", b"VST3", 1, kept["id"].encode(), 48 + len(data))
        table = struct.pack("<4si", b"List", len(chunks))
        payload = header + data + table + b"".join(struct.pack("<4sqq", *c) for c in chunks)
        require(vst_state(payload, kept["id"]) == kept["state"].lower(), "preset not preserved")
        remaining[0] -= len(payload)
        require(remaining[0] >= 0, "combined presets exceed 3 MiB")
        path = f"plugins/{ref}-{i + 1}.vstpreset"
        archive.writestr(path, payload)
        ET.SubElement(device, "State", path=path, external="false")


def normalized(position):
    require(type(position) in (float, int) and -1 <= position <= 1, "invalid pan")
    position = Decimal(str(position))
    value = (position + 1) / 2
    require(2 * value - 1 == position and Decimal(str(float(value))) == value,
            "cannot preserve normalized pan")
    return str(value)


def signed(value):
    raw = float(value)
    require(0 <= raw <= 1, "invalid normalized pan")
    value = Decimal(str(raw))
    position = float(2 * value - 1)
    require((Decimal(str(position)) + 1) / 2 == value, "cannot preserve pan")
    return position


def write_controls(track, lane, source, rate, ref, archive, remaining, formats):
    channel = ET.Element("Channel")
    if "inserts" in source:
        write_devices(channel, source["inserts"], ref, archive, remaining, "midi" in source, formats, lane, rate)
    if "pan" in source:
        channel.set("audioChannels", "1")
    elif "balance_points" in source:
        channel.set("audioChannels", "2")
    placement = ("pan", "Pan", None) if "pan" in source else ("balance", "Pan", 0)
    for key, tag, default in [("mute", "Mute", False), placement, ("gain", "Volume", 1)]:
        curve = source.get(key + "_points", [])
        require(isinstance(curve, list), "invalid automation curve")
        if source[key] == default and not curve:
            continue
        target = key + ref
        if tag == "Pan":
            unit = dict(unit="normalized")
            value = source[key]["left"] if key == "pan" else source[key]
            ET.SubElement(channel, tag, id=target, value=normalized(value), min="0", max="1", **unit)
        else:
            unit = dict(unit="linear") if key == "gain" else {}
            ET.SubElement(channel, tag, id=target, value=str(source[key]).lower(), **unit)
        if not curve:
            continue
        points = ET.SubElement(lane, "Points", timeUnit="seconds", **unit)
        ET.SubElement(points, "Target", parameter=target)
        previous = -1
        for point in curve:
            require(isinstance(point, dict) and type(point.get("frame")) is int
                    and previous < point["frame"] <= 1 << 53, "invalid automation position")
            previous = point["frame"]
            time = str(previous / rate)
            require(sample(time, rate) == previous, "cannot represent point in seconds")
            if key == "mute":
                require(point.keys() == {"mute", "frame"} and type(point["mute"]) is bool,
                        "invalid mute point")
                ET.SubElement(points, "BoolPoint", time=time, value=str(point["mute"]).lower())
            elif key == "pan":
                require(not point.keys() - {"left", "frame", "step"}
                        and type(point.get("step", False)) is bool, "invalid mono pan point")
                ET.SubElement(points, "RealPoint", time=time, value=normalized(point["left"]),
                              interpolation="hold" if point.get("step") else "linear")
            else:
                limit = 1 if key == "balance" else 4
                require(not point.keys() - {"gain", "frame", "step"}
                        and type(point.get("gain")) in (float, int) and 0 <= point["gain"] <= limit
                        and type(point.get("step", False)) is bool, f"invalid {key} point")
                if key == "balance":
                    signed(point["gain"])
                ET.SubElement(points, "RealPoint", time=time, value=str(point["gain"]),
                              interpolation="hold" if point.get("step") else "linear")
        require(curve[0]["frame"] == 0, "start automation at zero")
    if len(channel):
        track.append(channel)


def boolean(text):
    require(text in ("true", "false", "0", "1"), "invalid mute value")
    return text in ("true", "1")


def vst_state(payload, class_id):
    """Decode the component and optional controller accepted by the native host."""
    require(len(payload) >= 76 and payload[:8] == b"VST3\x01\0\0\0"
            and payload[8:40].upper() == class_id.encode(), "VST3 preset class mismatch")
    table, = struct.unpack_from("<q", payload, 40)
    require(48 <= table <= len(payload) - 8 and payload[table:table + 4] == b"List",
            "invalid preset table")
    count, = struct.unpack_from("<i", payload, table + 4)
    require(count in (1, 2) and table + 8 + 20 * count == len(payload),
            "expected only VST3 component and optional controller")
    pos = 48
    for i, expected in enumerate((b"Comp", b"Cont")[:count]):
        tag, offset, size = struct.unpack_from("<4sqq", payload, table + 8 + i * 20)
        require(tag == expected and offset == pos and 0 < size <= table - pos,
                "unsupported or overlapping VST3 chunks")
        if i == 0:
            component = size
        pos += size
    require(pos == table, "extra VST3 preset data")
    return (b"VST3" + struct.pack("<I", component) + payload[48:table]).hex()


def read_devices(devices, archive, entries, remaining, instances, formats, notes, track_id, device_targets):
    node(devices, "Devices")
    require(1 <= len(devices) <= 10, "expected one to ten devices")
    inserts = []
    for device in devices:
        if device.tag == "BuiltinDevice" and device.get("deviceID") in STEREO_PROFILES:
            require_stereo_profile(device.get("deviceID"), formats, notes)
            inserts.append(read_stereo_device(device, track_id, len(inserts) + 1, formats, device_targets))
            continue
        if device.tag == "BuiltinDevice":
            require(device.get("deviceID") == "trim", "unrecognized built-in device")
            require(("trim", False) in formats and not (notes and not inserts),
                    "Bro Trim needs --bro-trim and an audio effect slot")
            inserts.append(read_trim(device, track_id, len(inserts) + 1, formats, device_targets))
            continue
        clap = device.tag == "ClapPlugin"
        has_state = any(child.tag == "State" for child in device)
        require(("clap" if clap else "vst3", has_state) in formats,
                "allow each trusted device with --vst3, --vst3-defaults, --clap-state or --clap-defaults")
        attrs = node(device, "ClapPlugin" if clap else "Vst3Plugin",
                     "id deviceName deviceID deviceRole deviceVendor pluginVersion loaded"
                     + (" comment" if clap and has_state else ""))
        if clap and has_state:
            require(attrs.get("comment") == CLAP_PROFILE, "expected this helper's own CLAP state")
        name = attrs["deviceName"]
        instrument = notes and not inserts
        role = "instrument" if instrument else "audioFX"
        require(attrs["deviceRole"] == role and name.strip()
                and attrs.get("loaded", "true") == "true", "expected a leading instrument on note tracks and effects elsewhere")
        if clap:
            kept = dict(format="clap", id=clap_id(attrs["deviceID"]), name=name)
        else:
            identity = uuid.UUID(attrs["deviceID"])
            require(str(identity) == attrs["deviceID"].lower(), "expected a hyphenated VST3 UUID")
            kept = dict(format="vst3", id=identity.hex.upper(), name=name)
        if has_state:
            enabled, state = device
            ref = node(state, "State", "path external")
            path = ref["path"]
            require(not len(state) and ref.get("external") == "false"
                    and path in entries and (re.fullmatch(r"plugins/[0-9a-f]{64}\.clapstate", path)
                                             if clap else path.lower().endswith(".vstpreset")),
                    "expected one embedded state file per device")
            remaining[0] -= archive.getinfo(path).file_size
            require(remaining[0] >= 0, "combined presets exceed 3 MiB")
            entries.remove(path)
            payload = archive.read(path)
            if clap:
                require(path == clap_path(track_id, len(inserts) + 1, attrs, payload),
                        "CLAP state differs from its device, track or slot")
                kept["state"] = payload.hex()
            else:
                kept["state"] = vst_state(payload, kept["id"])
        else:
            require(len(device) == 1 and device[0].tag == "Enabled",
                    "default devices require only Enabled, without presets or parameters")
            enabled, = device
        active = node(enabled, "Enabled", "id value")["value"]
        require(not len(enabled), "expected a plain device switch")
        if instrument:
            kept["instrument"] = True
        identifier = attrs.get("id", "")
        if identifier in instances:
            kept["instance"] = instances[identifier]
        for attr, field in [("deviceVendor", "vendor"), ("pluginVersion", "version")]:
            if attr in attrs:
                kept[field] = attrs[attr]
        require(all(all(ch.isprintable() for ch in kept[k]) for k in ("name", "vendor", "version")
                    if k in kept), "invalid device text")
        inserts.append(dict(plugin="", foreign=kept, bypass=not boolean(active)))
    return inserts


def read_controls(track, lane, rate, devices=None, mono_pan=False, split_balance=False):
    channel, = track
    needs_stereo = any(d.get("deviceID") in STEREO_PROFILES for d in channel.findall("Devices/BuiltinDevice"))
    fields = node(channel, "Channel", "audioChannels" if mono_pan or split_balance or needs_stereo else "")
    width = fields.get("audioChannels")
    mono = width == "1" and mono_pan
    stereo = (split_balance and track.get("contentType") == "audio"
              and all(c[0].get("channels") == "2" for c in lane[0]))
    if needs_stereo:
        require(width == "2" and track.get("contentType") == "audio"
                and all(c[0].get("channels") == "2" for c in lane[0]), "expected stereo recordings for this insert")
    else:
        require(width is None or mono or (width == "2" and stereo), "unsupported channel width")
    if mono:
        require(fields["audioChannels"] == "1" and track.get("contentType") == "audio"
                and all(c[0].get("channels") == "1" for c in lane[0]),
                "expected mono recordings on a mono track")
    controls = {}
    targets = {}
    device_targets = {}
    for item in channel:
        if item.tag == "Devices":
            require(not mono and devices is not None and not controls,
                    "expected an eligible channel and explicit consent for devices")
            controls["inserts"] = read_devices(item, *devices, track.get("contentType") == "notes",
                                               track.get("id"), device_targets)
            continue
        require(not len(item), "unexpected parameter content")
        if item.tag == "Mute":
            v = node(item, "Mute", "value id")
            key, value = "mute", boolean(v["value"])
        elif item.tag == "Pan":
            v = node(item, "Pan", "value unit min max id")
            require(v["unit"] == "normalized" and float(v.get("min", 0)) == 0
                    and float(v.get("max", 1)) == 1, "expected normalized pan")
            key, value = "balance", signed(v["value"])
            if mono:
                key, value = "pan", dict(left=value, center=-3)
        else:
            v = node(item, "Volume", "unit value id")
            key, value = "gain", float(v["value"])
            require(v["unit"] == "linear" and 0 <= value <= 4, "unsupported track volume")
        require(v["id"] and key not in controls, "missing ID or duplicate control")
        controls[key] = value
        if key != "balance" or stereo:
            targets[v["id"]] = key
    require(controls and (not mono or "pan" in controls), "expected explicit channel controls")
    for points in lane[1:]:
        require(len(points) >= 2, "empty curve")
        target = points[0]
        ref = node(target, "Target", "parameter")["parameter"]
        require(not len(target), "unexpected automation target data")
        if ref in device_targets:
            insert, name = device_targets.pop(ref)
            insert.setdefault("moves", {})[name] = read_device_lane(points, rate, ref, (insert["plugin"], name))
            continue
        require(ref in targets, "unexpected or repeated automation target")
        key = targets.pop(ref)
        attrs = node(points, "Points", "timeUnit unit id")
        unit = {"gain": "linear", "pan": "normalized", "balance": "normalized"}.get(key)
        require(attrs.get("unit") == unit and attrs.get("timeUnit", "seconds") == "seconds",
                "unsupported automation units")
        curve = []
        for point in points[1:]:
            if key == "mute":
                p = node(point, "BoolPoint", "time value")
                data = dict(mute=boolean(p["value"]))
            else:
                p = node(point, "RealPoint", "time value interpolation")
                value = float(p["value"])
                method = p.get("interpolation", "hold")
                require(method in ("hold", "linear"), "invalid interpolation")
                if key == "balance":
                    data = dict(balance=signed(p["value"]), step=method == "hold")
                elif key == "pan":
                    data = dict(left=signed(p["value"]), step=method == "hold")
                else:
                    require(0 <= value <= 4, "invalid gain point")
                    data = dict(gain=value, step=method == "hold")
            frame = sample(p["time"], rate)
            require(not len(point) and (frame > curve[-1]["frame"] if curve else frame == 0),
                    "expected ascending point times starting at zero")
            curve.append(dict(frame=frame, **data))
        controls[key + "_points"] = curve
    require(not device_targets, "missing insert automation lane")
    return controls


def write_project(dest, timeline, expected=None, sources=None, formats=()):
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
            remaining = [3 << 20]
            stored = {}
            for i, (name, events) in enumerate(timeline, 1):
                unique(name, names)
                ref = f"t{i}"
                kind = "notes" if isinstance(events, ET.Element) else "audio"
                track = ET.SubElement(tracks, "Track", id=ref, name=name, contentType=kind)
                lane = ET.SubElement(lanes, "Lanes", track=ref)
                clips = ET.SubElement(lane, "Clips")
                if sources:
                    write_controls(track, lane, sources[i - 1], expected, str(i), archive, remaining, formats)
                if kind == "notes":
                    clips.append(events)
                    continue
                previous = 0
                for path, event in events:
                    if path not in stored:
                        require(len(stored) < MAX_TRACKS, "too many audio files")
                        entry = f"audio/{len(stored) + 1}.wav"
                        with path.open("rb") as source:
                            before = os.fstat(source.fileno())
                            total += before.st_size
                            require(total <= MAX_TOTAL, "too much audio")
                            channels, rate, frames = audio(source, before.st_size)
                            rates.add(rate)
                            require(len(rates) == 1 and expected in (None, rate), "mixed sample rates")
                            source.seek(0)
                            digest = hashlib.sha256()
                            with archive.open(entry, "w", force_zip64=before.st_size >= (1 << 31)) as out:
                                for block in iter(lambda: source.read(1 << 20), b""):
                                    digest.update(block)
                                    out.write(block)
                            after = os.fstat(source.fileno())
                            require((before.st_size, before.st_mtime_ns) ==
                                    (after.st_size, after.st_mtime_ns), "source changed")
                        stored[path] = entry, channels, rate, frames, digest.hexdigest()
                    entry, channels, rate, frames, digest_hex = stored[path]
                    start, offset, length = 0, 0, frames
                    if event is not None:
                        start, offset, length = event["start"], event["offset"], event["frames"]
                        require(event.get("sha256", digest_hex) == digest_hex, "recording changed")
                        if sources and "pan" in sources[i - 1]:
                            require(channels == 1, "mono pan requires mono recordings")
                        if track.find("Channel[@audioChannels='2']") is not None:
                            require(channels == 2, "stereo processing requires stereo recordings")
                        require(start >= previous and offset + length <= frames
                                and start + length <= 1 << 53, "overlap or invalid extent")
                        previous = start + length
                    times = [str(n / rate) for n in (start, offset, length)]
                    require([sample(t, rate) for t in times] == [start, offset, length],
                            "cannot represent edit in seconds")
                    clip = ET.SubElement(clips, "Clip", time=times[0], duration=times[2],
                                         playStart=times[1], contentTimeUnit="seconds")
                    item = ET.SubElement(clip, "Audio", duration=str(frames / rate),
                                         channels=str(channels), sampleRate=str(rate))
                    ET.SubElement(item, "File", path=entry)
            project_instances(root, allow_native=True)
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


def note_window(clip):
    # At the session default of 120 BPM, 960 PPQ gives 1920 ticks per second.
    c = node(clip, "Clip", "time duration playStart contentTimeUnit id")
    require(c["contentTimeUnit"] == "seconds" and float(c.get("playStart", 0)) == 0,
            "expected an untrimmed seconds-based note clip")
    start = sample(c["time"], 1920)
    length = sample(c["duration"], 1920)
    require(length and start + length <= 1 << 40, "unsupported note extent")
    notes, = clip
    attrs = node(notes, "Notes", "timeUnit id")
    require(attrs.get("timeUnit", "seconds") == "seconds" and len(notes),
            "expected note times in seconds")
    events = []
    for note in notes:
        n = node(note, "Note", "time duration key channel vel rel")
        key, channel = int(n["key"]), int(n["channel"])
        require(not len(note) and 0 <= key < 128 and 0 <= channel < 16,
                "unsupported key, channel or expression")
        on = sample(n["time"], 1920)
        off = on + sample(n["duration"], 1920)
        require(on < off <= length, "note crosses clip edge")
        for tick, status, value in [(on, 144, n["vel"]), (off, 128, n["rel"])]:
            velocity = sample(value, 127)
            require(velocity <= 127 and (velocity or status == 128), "invalid MIDI velocity")
            events.append(dict(tick=start + tick, status=status + channel, data=[key, velocity]))
    events.sort(key=lambda e: (e["tick"], e["status"] >> 4))
    held = set()
    for event in events:
        voice = event["status"] % 16, event["data"][0]
        if event["status"] >= 144:
            require(voice not in held, "overlapping notes on the same key and channel")
            held.add(voice)
        else:
            held.remove(voice)
    return start, start + length, events


def note_track(name, clips, join=False):
    require(len(clips) > 0, "expected a note clip")
    require(join or len(clips) == 1,
            "multiple note clips need --join-notes to discard their clip boundaries")
    windows = sorted((note_window(c) for c in clips), key=lambda window: window[0])
    events = [dict(tick=0, status=255, meta=3, data=list(name.encode()))]
    end = 0
    for start, stop, notes in windows:
        require(start >= end, "overlapping note clips cannot be joined")
        events.extend(notes)
        end = stop
    events.append(dict(tick=end, status=255, meta=47, data=[]))
    return dict(name=name, gain=1, balance=0, mute=False, clips=[],
                midi=dict(format=1, ppq=960, events=events))


def side_levels(curve, volume, side, budget=None):
    """Represent volume times side attenuation on the sample grid."""
    times = sorted({point["frame"] for points in (curve, volume) for point in points})
    pan = level = 0
    out = []

    def push(frame, gain, step):
        if budget is not None:
            require(budget[0] > 0, "sampled stereo curves exceed 250000 points")
            budget[0] -= 1
        out.append(dict(frame=frame, gain=gain, step=step))

    def value(points, index, key, frame):
        a = points[index]
        if a["step"] or index + 1 == len(points):
            return a[key]
        b = points[index + 1]
        fraction = (frame - a["frame"]) / (b["frame"] - a["frame"])
        return a[key] + fraction * (b[key] - a[key])

    def factors(frame):
        balance = value(curve, pan, "balance", frame)
        return 1 + min(0, side * balance), value(volume, level, "gain", frame)

    def product(frame):
        scale, gain = factors(frame)
        return scale * gain

    for i, frame in enumerate(times):
        if pan + 1 < len(curve) and curve[pan + 1]["frame"] == frame:
            pan += 1
        if level + 1 < len(volume) and volume[level + 1]["frame"] == frame:
            level += 1
        start = product(frame)
        if i + 1 == len(times):
            push(frame, start, True)
            break
        end = times[i + 1]
        # Hold both controls on their old segments until the next sample
        # boundary. A jump there may need an extra point one frame earlier.
        last = end - 1
        a, b = factors(frame)
        c, d = factors(last)
        if last - frame >= 2 and a != c and b != d:
            require(budget is not None, "overlapping ramps require --sample-balance")
            require(end - frame <= budget[0], "sampled stereo curves exceed 250000 points")
            for sample_frame in range(frame, end):
                push(sample_frame, product(sample_frame), True)
            continue
        if frame == last or (a == c and b == d):
            push(frame, start, True)
        else:
            push(frame, start, False)
            if curve[pan]["step"] or volume[level]["step"] or end - frame == 2:
                push(last, c * d, True)
    return out


def print_balance_clips(tracks, work):
    """Apply only balance. Volume and mute remain native track controls."""
    printed = []
    layouts = {}
    remaining = MAX_TOTAL
    for track in tracks:
        curve = track.pop("balance_points", None)
        if not curve:
            continue
        require("inserts" not in track, "print devices before printing balance")
        track["balance"] = 0
        index = 0
        for clip in track["clips"]:
            frames = clip["frames"]
            size = frames * 8
            remaining -= size + 44
            require(remaining >= 0 and size <= 0xFFFFFFFF - 36, "printed audio exceeds WAV limits")
            path = work / f"Balance-{len(printed) + 1:04}.wav"
            digest = hashlib.sha256()
            with (work / clip["media"]).open("rb") as source, path.open("xb") as out:
                if clip["media"] not in layouts:
                    layouts[clip["media"]] = audio(source, os.fstat(source.fileno()).st_size, layout=True)
                channels, rate, total, start, kind, stride = layouts[clip["media"]]
                require(channels == 2 and clip["offset"] + frames <= total, "expected stereo clip")
                source.seek(start + clip["offset"] * stride)
                header = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + size, b"WAVE",
                                     b"fmt ", 16, 3, 2, rate, rate * 8, 8, 32, b"data", size)
                out.write(header)
                digest.update(header)
                for offset in range(0, frames, 16384):
                    count = min(16384, frames - offset)
                    raw = source.read(count * stride)
                    require(len(raw) == count * stride, "short stereo clip")
                    block = bytearray(count * 8)
                    for i in range(count):
                        frame = clip["start"] + offset + i
                        while index + 1 < len(curve) and curve[index + 1]["frame"] <= frame:
                            index += 1
                        point = curve[index]
                        pan = point["balance"]
                        if not point["step"] and index + 1 < len(curve):
                            after = curve[index + 1]
                            t = (frame - point["frame"]) / (after["frame"] - point["frame"])
                            pan += (after["balance"] - pan) * t
                        at = i * stride
                        if kind == 3:
                            left, right = struct.unpack_from("<ff", raw, at)
                            require(math.isfinite(left) and math.isfinite(right), "nonfinite float sample")
                        elif stride == 4:
                            a, b = struct.unpack_from("<hh", raw, at)
                            left, right = a / 32768, b / 32768
                        else:
                            left = int.from_bytes(raw[at:at + 3], "little", signed=True) / 8388608
                            right = int.from_bytes(raw[at + 3:at + 6], "little", signed=True) / 8388608
                        struct.pack_into("<ff", block, i * 8, left * (1 - max(0, pan)),
                                         right * (1 + min(0, pan)))
                    out.write(block)
                    digest.update(block)
            clip.update(media=path.name, sha256=digest.hexdigest(), offset=0)
            printed.append(path)
    return printed


def split_sides(tracks, sample_balance=False):
    """Expand a stereo balance into isolated sides without altering the WAV."""
    out, names = [], set()
    budget = [250000] if sample_balance else None
    for track in tracks:
        if "balance_points" not in track:
            unique(track["name"], names)
            out.append(track)
            continue
        require("inserts" not in track, "print devices before splitting stereo balance")
        curve = []
        for point in track.pop("balance_points"):
            if curve and not curve[-1]["step"]:
                prev = curve[-1]
                a, b = Fraction(str(prev["balance"])), Fraction(str(point["balance"]))
                if a * b < 0:
                    # Both gains have a corner at the crossing, even when
                    # neither endpoint is centered.
                    frame = prev["frame"] + (point["frame"] - prev["frame"]) * a / (a - b)
                    if frame.denominator == 1:
                        curve.append(dict(frame=int(frame), balance=0, step=False))
                    else:
                        require(sample_balance, "balance crosses center between samples")
                        for at in (math.floor(frame), math.ceil(frame)):
                            if prev["frame"] < at < point["frame"]:
                                ratio = Fraction(at - prev["frame"], point["frame"] - prev["frame"])
                                curve.append(dict(frame=at, balance=float(a + ratio * (b - a)), step=False))
            curve.append(point)
        for channel, suffix in enumerate((" L", " R")):
            name = track["name"] + suffix
            unique(name, names)
            side = 1 if channel else -1
            # The native fader multiplies its automation. Keep that fader
            # untouched and use only the active curve for each side's balance.
            if "gain_points" in track or sample_balance:
                volume = track.get("gain_points", [dict(frame=0, gain=1, step=True)])
                points = side_levels(curve, volume, side, budget)
            else:
                points = [dict(frame=p["frame"], step=p["step"],
                               gain=1 + min(0, side * p["balance"])) for p in curve]
            clips = [dict(c, props=dict(channel=channel)) for c in track["clips"]]
            out.append(dict(track, name=name, clips=clips, gain_points=points, balance=side))
    require(len(out) <= MAX_TRACKS, "too many tracks after splitting balance")
    return out


def join_panned_tracks(tracks, requested):
    """Only join user-selected adjacent mono pairs with identical shared controls."""
    pending = set(requested)
    require(len(pending) == len(requested), "duplicate panner selection")
    names, out = set(), []
    items = iter(tracks)
    for left in items:
        name = left["name"]
        if not name.endswith(" L") or name[:-2] not in pending:
            unique(name, names)
            out.append(left)
            continue
        base = name[:-2]
        unique(base, names)
        pending.remove(base)
        right = next(items, None)
        require(right and right["name"] == base + " R" and "pan" in left and "pan" in right,
                "expected adjacent L and R mono panners")
        separate = {"name", "pan", "pan_points", "clips"}
        shared = [{k: v for k, v in t.items() if k not in separate} for t in (left, right)]
        require(shared[0] == shared[1], "different volume or mute on panner sides")
        clips = []
        for a, b in zip(left["clips"], right["clips"], strict=True):
            require(all(a[k] == b[k] for k in ("start", "offset", "frames", "gain")),
                    "different edits on panner sides")
            clips.append(dict(a, right=dict(media=b["media"], sha256=b["sha256"])))
        points = []
        for a, b in zip(left.get("pan_points", []), right.get("pan_points", []), strict=True):
            require(a["frame"] == b["frame"] and a.get("step", False) == b.get("step", False),
                    "different pan automation timing or interpolation")
            points.append(dict(a, right=b["left"]))
        pan = dict(left["pan"], right=right["pan"]["left"])
        out.append(dict(left, name=base, clips=clips, pan=pan, pan_points=points))
    require(not pending, "missing selected panner pair")
    return out


def unpack(src, dest, timeline=False, join_notes=False, vst3=False, mono_pan=False,
           split_balance=False, native_ids=False, join_panners=(), sample_balance=False, print_balance=False,
           clap_defaults=False, balance_lane=False, vst3_defaults=False, bro_trim=False, clap_state=False,
           bro_trim_gain=False, bro_trim_switches=False, bro_width=False, bro_width_automation=False,
           bro_warmth=False, bro_warmth_automation=False, bro_comp=False, bro_comp_threshold=False,
           bro_comp_automation=False):
    """Only create a new directory. Never extract archive paths directly."""
    split_balance = split_balance or sample_balance
    require(sum((split_balance, print_balance, balance_lane)) <= 1,
            "choose one stereo balance mode: split, print or editable lane")
    with ZipFile(src) as archive:
        entries = set(archive.namelist())
        require(len(entries) == len(archive.infolist()) <= MAX_TRACKS * (11 if vst3 or clap_state else 1) + 2, "unexpected entries")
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
        formats = device_formats(vst3, clap_defaults, vst3_defaults, bro_trim, clap_state,
                                 bro_trim_gain, bro_trim_switches, bro_width, bro_width_automation,
                                 bro_warmth, bro_warmth_automation, bro_comp, bro_comp_threshold, bro_comp_automation)
        own = timeline and app == {"name": "Bro Tools", "version": "1"}
        require(not (bro_trim or clap_state or bro_width or bro_warmth or bro_comp) or own,
                "use built-in inserts and --clap-state only with this helper's own exports")
        require(not native_ids or ((vst3 or vst3_defaults or clap_defaults or clap_state)
                                   and timeline and app["name"] == "Bro Tools"),
                "native instance IDs require a trusted device option and your own Bro Tools export")
        require(app["name"].strip() and app["version"].strip(), "missing application details")
        require(not len(application), "unexpected application data")
        node(structure, "Structure")
        node(arrangement, "Arrangement", "id")
        lanes, = arrangement
        require(node(lanes, "Lanes", "id timeUnit")["timeUnit"] == "seconds",
                "only seconds-based timelines are supported")
        instances = project_instances(root, allow_native=native_ids)
        names, refs, rates = set(), set(), set()
        require(0 < len(structure) == len(lanes) <= MAX_TRACKS, "expected one lane per track")
        with tempfile.TemporaryDirectory(dir=dest.parent) as work:
            files, tracks, assets = [], [], {}
            for i, (track, lane) in enumerate(zip(structure, lanes), 1):
                t = node(track, "Track", "id name contentType")
                require((timeline or not len(track)) and (t["contentType"] == "audio" or
                        (timeline and t["contentType"] == "notes")), "expected plain tracks")
                unique(t["name"], names)
                require(t["id"] not in refs and node(lane, "Lanes", "track id")["track"] == t["id"],
                        "track reference mismatch")
                refs.add(t["id"])
                trim_lanes = int(bro_trim_gain) + (len(TRIM_SWITCHES) if bro_trim_switches else 0)
                comp_lanes = len(COMP_CONTROLS) + 1 if bro_comp_automation else int(bro_comp_threshold)
                per_insert = max(trim_lanes, comp_lanes, len(WIDTH_CONTROLS) + 1 if bro_width_automation else 0,
                                 len(WARMTH_CONTROLS) + 1 if bro_warmth_automation else 0)
                require(len(lane) == 1 or (len(track) and 2 <= len(lane) <= 4 + 10 * per_insert),
                        "unexpected track lanes")
                clips = lane[0]
                node(clips, "Clips", "id")
                if timeline and t["contentType"] == "notes":
                    tracks.append(note_track(t["name"], clips, join_notes))
                    continue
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
            if timeline:
                project = Path(work) / "Session.brotools"
                doc = dict(version=1, sample_rate=next(iter(rates), 48000), tracks=tracks)
                devices = (archive, entries, [3 << 20], instances, formats) if formats else None
                for item, track, lane in zip(tracks, structure, lanes):
                    if len(track):
                        item.update(read_controls(track, lane, doc["sample_rate"], devices,
                                                  mono_pan or bool(join_panners),
                                                  split_balance or print_balance or balance_lane))
                        if balance_lane:
                            import_balance(item)
                if join_panners:
                    tracks = doc["tracks"] = join_panned_tracks(tracks, join_panners)
                if split_balance:
                    doc["tracks"] = split_sides(tracks, sample_balance)
                printed = print_balance_clips(tracks, Path(work)) if print_balance else []
                project.write_text(json.dumps(doc, ensure_ascii=False), encoding="utf-8")
                files = [asset[0] for asset in assets.values()] + printed + [project]
            require(not entries, "unexpected media or data")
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
    timeline = commands.add_parser("timeline", help="import whole-sample WAV edits and plain note tracks into a new session")
    timeline.add_argument("project", type=Path)
    timeline.add_argument("folder", type=Path)
    timeline.add_argument("--vst3", action="store_true",
                          help="restore embedded VST3 effects and instruments from trusted projects only")
    timeline.add_argument("--native-ids", action="store_true",
                          help="restore instance numbers only from your own unmodified CLAP or VST3 export")
    timeline.add_argument("--split-balance", action="store_true",
                          help="convert stereo Pan curves into separate left and right gain lanes")
    timeline.add_argument("--print-balance", action="store_true",
                          help="print balance moves into new stereo WAVs on a single track")
    timeline.add_argument("--sample-balance", action="store_true",
                          help="split balance with sample-accurate overlapping volume ramps (250000 points total)")
    timeline.add_argument("--join-panners", action="append", metavar="NAME", default=[],
                          help="join adjacent NAME L and NAME R mono panners into NAME (repeatable)")
    timeline.add_argument("--join-notes", action="store_true",
                          help="combine disjoint note clips per track, discarding clip boundaries")
    edits = commands.add_parser("export", help="write plain native WAV edits to DAWproject")
    edits.add_argument("--vst3", action="store_true", help="include plain VST3 effect and instrument presets")
    edits.add_argument("--split-panners", action="store_true",
                       help="export dual panners as separate mono WAVs and panned tracks")
    edits.add_argument("session", type=Path)
    edits.add_argument("project", type=Path)
    for command in (timeline, edits):
        command.add_argument("--bro-comp", action="store_true",
                             help="transfer static Bro Comp settings only between this helper's stereo projects")
        command.add_argument("--bro-comp-threshold", action="store_true",
                             help="also transfer threshold automation for --bro-comp")
        command.add_argument("--bro-comp-automation", action="store_true",
                             help="transfer all Bro Comp control curves and held switches, including bypass")
        command.add_argument("--bro-warmth", action="store_true",
                             help="transfer static Bro Warmth settings only between this helper's stereo projects")
        command.add_argument("--bro-warmth-automation", action="store_true",
                             help="also transfer Drive, Tone and held bypass points for --bro-warmth")
        command.add_argument("--bro-width", action="store_true",
                             help="transfer static Bro Width settings only between this helper's stereo projects")
        command.add_argument("--bro-width-automation", action="store_true",
                             help="also transfer control curves, held modes and held bypass points for --bro-width")
        command.add_argument("--bro-trim", action="store_true",
                             help="transfer static Bro Trim settings only between this helper's own projects")
        command.add_argument("--bro-trim-gain", action="store_true",
                             help="also transfer gain automation for --bro-trim")
        command.add_argument("--bro-trim-switches", action="store_true",
                             help="transfer held range, polarity, mute and bypass points for --bro-trim")
        command.add_argument("--balance-lane", action="store_true",
                             help="exchange stereo Pan automation as one editable Bro Balance insert")
        command.add_argument("--vst3-defaults", action="store_true",
                             help="transfer trusted VST3 devices without any saved settings or automation")
        command.add_argument("--clap-state", action="store_true",
                             help="transfer opaque CLAP state only between trusted exports from this helper")
        command.add_argument("--clap-defaults", action="store_true",
                             help="transfer trusted CLAP devices with default settings only, no state or automation")
        command.add_argument("--mono-pan", action="store_true",
                             help="transfer mono pan with -3 dB at center")
    args = parser.parse_args()
    try:
        if args.action == "pack":
            pack(args.project, args.wavs)
        elif args.action == "export":
            export(args.session, args.project, args.vst3, args.mono_pan, args.split_panners,
                   args.clap_defaults, args.balance_lane, args.vst3_defaults, args.bro_trim, args.clap_state,
                   args.bro_trim_gain, args.bro_trim_switches, args.bro_width, args.bro_width_automation,
                   args.bro_warmth, args.bro_warmth_automation, args.bro_comp, args.bro_comp_threshold,
                   args.bro_comp_automation)
        else:
            for file in unpack(args.project, args.folder, args.action == "timeline",
                               getattr(args, "join_notes", False), getattr(args, "vst3", False),
                               getattr(args, "mono_pan", False), getattr(args, "split_balance", False), getattr(args, "native_ids", False),
                               getattr(args, "join_panners", ()), getattr(args, "sample_balance", False), getattr(args, "print_balance", False),
                               getattr(args, "clap_defaults", False), getattr(args, "balance_lane", False),
                               getattr(args, "vst3_defaults", False), getattr(args, "bro_trim", False),
                               getattr(args, "clap_state", False), getattr(args, "bro_trim_gain", False),
                               getattr(args, "bro_trim_switches", False), getattr(args, "bro_width", False),
                               getattr(args, "bro_width_automation", False), getattr(args, "bro_warmth", False),
                               getattr(args, "bro_warmth_automation", False), getattr(args, "bro_comp", False),
                               getattr(args, "bro_comp_threshold", False), getattr(args, "bro_comp_automation", False)):
                print(file)
    except (OSError, ValueError, TypeError, AttributeError, RecursionError, KeyError, ET.ParseError, struct.error, BadZipFile, RuntimeError) as error:
        parser.error(f"cannot transfer these stems ({error})")
