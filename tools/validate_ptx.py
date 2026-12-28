"""Compare a converted PTX project against a separate reading of the source document.

Usage: validate_ptx.py SOURCE.ptx PROJECT_FOLDER AUDIO_FOLDER
Shares no code with the Rust importer. Prints counts only, never session names.
"""
import collections
import hashlib
import json
import math
import struct
import sys
from fractions import Fraction
from pathlib import Path

import validate_ptx_mixer

ORIGIN, QUARTER, MUSICAL = 10**12, 960_000, 1 << 62


def unmask(raw):
    step = -raw[19] * pow(11, -1, 256) % 256
    out = bytearray()
    for n in range(0, len(raw), 4096):
        key = (n // 4096) * step % 256
        out += raw[n:n+4096].translate(bytes(b ^ key for b in range(256)))
    return bytes(out)


def blocks(d, at, end):
    while at < end:
        if d[at] == 0x5A and at + 9 <= end:
            version, size, kind = struct.unpack_from("<HIH", d, at+1)
            if version < 256 and size >= 2 and at + 7 + size <= end:
                yield kind, at+9, at+7+size
                at += 7 + size
                continue
        at += 1


class Source:
    def __init__(self, raw):
        d = self.d = unmask(raw)
        self.top = {}
        for kind, a, z in blocks(d, 20, len(d)):
            self.top.setdefault(kind, (a, z))
        self.rate = struct.unpack_from("<I", d, self.top[0x1028][0]+2)[0]
        self.tempo = []
        a, z = self.top[0x2028]
        text = d[a:z]
        at = text.find(b"TMS\x01\0")
        while at >= 0:
            tick = struct.unpack_from("<Q", text, at+19)[0] - ORIGIN
            self.tempo.append((tick, Fraction(struct.unpack_from("<d", text, at+29)[0])))
            at = text.find(b"TMS\x01\0", at+5)

    def kids(self, span, kind):
        return [(a, z) for k, a, z in blocks(self.d, *span) if k == kind]

    def rows(self, outer, inner):
        return self.kids(self.top[outer], inner) if outer in self.top else []

    def u32(self, at):
        return struct.unpack_from("<I", self.d, at)[0]

    def text(self, at):
        n = self.u32(at)
        return self.d[at+4:at+4+n].decode("utf-8", "replace"), at+4+n

    def clip(self, span):
        core = self.kids(span, 0x2628)[0]
        name, at = self.text(core[0])
        a, b = self.d[at+1] >> 4, self.d[at+2] >> 4
        at += 5
        offset = int.from_bytes(self.d[at:at+a], "little")
        length = int.from_bytes(self.d[at+a:at+a+b], "little")
        return offset, length, self.u32(core[1]), self.u32(core[1]+4)

    def clip_at(self, clips, core):
        return clips[self.u32(core[0]+2)]

    def frame(self, raw):
        if not raw & MUSICAL:
            return raw
        tick, at, last, bpm = (raw & ~MUSICAL) - ORIGIN, Fraction(0), 0, self.tempo[0][1]
        for start, value in self.tempo[1:]:
            if start > tick:
                break
            at += Fraction(start-last, QUARTER) * 60 / bpm
            last, bpm = start, value
        return float((at + Fraction(tick-last, QUARTER) * 60 / bpm) * self.rate)


    def anchor(self, raw):
        """The sample a fade is attached to. Follows the importer's own double
        precision steps, because ties and near ties decide which clip it finds."""
        if not raw & MUSICAL:
            return raw
        tick, last = (raw & ~MUSICAL) - ORIGIN, (0, 0.0, 0.5)
        chosen = None
        for n, (start, bpm) in enumerate(self.tempo):
            base, seconds, quarter = last if n else (0, 0.0, 60.0 / float(bpm))
            if n:
                seconds += float(start - base) / float(QUARTER) * quarter
                base = start
            last = (base, seconds, 60.0 / float(bpm))
            if chosen is None or base <= tick:
                chosen = last
        base, seconds, quarter = chosen or last
        frame = max((seconds + (float(tick) - float(base)) / float(QUARTER) * quarter) * float(self.rate), 0.0)
        # Python rounds ties to even. Rust rounds them away from zero.
        low = math.floor(frame)
        return low + (frame - low >= 0.5)

    def names(self):
        a, _ = self.kids(self.top[0x1004], 0x103A)[0]
        at, out = a + 4, []
        for _ in range(self.u32(a)):
            kind = self.d[at]
            name, at = self.text(at+5)
            at += 4
            if kind == 2:
                out.append(name)
        return out

    def notes(self):
        """Per chunk (tick, length, key, velocity)."""
        a, _ = self.top[0x2000]
        at, out = a + 4, []
        for _ in range(self.u32(a)):
            size = self.u32(at+8)
            n, first = self.u32(at+23), at + 27
            rows = [struct.unpack_from("<QBQB", self.d, first+35*i) for i in range(n)]
            out.append([((p & ~MUSICAL)-ORIGIN, d & ~MUSICAL, k, v) for p, k, d, v in rows])
            at += 12 + size
        return out


def samples(x):
    """Whole samples a position may round to. Both only for an exact half."""
    low = math.floor(x)
    return {low} if x-low < 0.5-1e-6 else {low+1} if x-low > 0.5+1e-6 else {low, low+1}


def nearest(edges, at):
    """The one clip a fade at this sample anchors to: closest edge, then earliest, then first."""
    near = [(abs(e-at), e, n) for n, e in enumerate(edges) if abs(e-at) <= 2]
    return min(near)[2] if near else None


def total(report, key):
    """Edits of one kind, including any the report counts without listing."""
    return sum(w.get(key, 0) + (w.get("affected", 0) if w.get("unlisted") == key else 0) for w in report["warnings"])


def round_tick(x):
    return (2*x + 1) // 2


def check_notes(s, doc, report, count):
    lists = s.rows(0x1058, 0x1057)
    chunks = s.notes() if lists else []
    clips = [s.clip(r) for r in s.rows(0x2634, 0x2633)]
    tracks = [t for t in doc["tracks"] if "midi" in t]
    if not lists and tracks:
        assert [t["name"] for t in tracks] == ["Tempo"], "unexpected MIDI track"
        assert not any(e["status"] & 0xF0 == 0x90 for e in tracks[0]["midi"]["events"])
        return
    names = [s.text(a)[0] for a, _ in lists]
    assert names == [t["name"] for t in tracks], "MIDI tracks"
    slivers = lengthened = dropped = 0
    unit = Fraction(tracks[0]["midi"]["ppq"], QUARTER) if tracks else 1
    for span, track in zip(lists, tracks):
        want = []
        for row in s.kids(span, 0x1056):
            core = s.kids(row, 0x104F)[0]
            offset, length, chunk, _ = s.clip_at(clips, core)
            at = (struct.unpack_from("<Q", s.d, core[0]+7)[0] & ~MUSICAL) - ORIGIN
            for tick, ticks, key, velocity in chunks[chunk]:
                if 0 <= tick - (offset-ORIGIN) < length:
                    on = at + tick - (offset-ORIGIN)
                    off = min(on+ticks, at+length)
                    # Slivers under one native tick at a clip edge are omitted.
                    if on < 0 or not velocity or not ticks:
                        dropped += 1
                    elif round_tick(on*unit) == round_tick((at+length)*unit):
                        slivers += 1
                    else:
                        want.append((key, velocity, on*unit, off*unit))
        held, got = collections.defaultdict(list), []
        for e in track["midi"]["events"]:
            if e["status"] & 0xF0 == 0x90:
                held[e["status"] & 15, e["data"][0]].append((e["tick"], e["data"][1]))
            elif e["status"] & 0xF0 == 0x80:
                on, velocity = held[e["status"] & 15, e["data"][0]].pop(0)
                got.append((e["data"][0], velocity, on, e["tick"]))
        assert not any(held.values()), "hanging note"
        assert len(want) == len(got), "note count"
        for a, b in zip(sorted(want), sorted(got)):
            assert a[:2] == b[:2] and abs(a[2]-b[2]) <= 0.5, "note"
            if round_tick(a[3]) == round_tick(a[2]):
                lengthened += 1
                assert b[3] == b[2] + 1, "short note"
            else:
                assert abs(a[3]-b[3]) <= 0.5, "note length"
        count["notes"] += len(got)
    assert dropped == total(report, "omitted_notes") and slivers == total(report, "clip_edge_slivers"), "omitted notes"
    assert lengthened == total(report, "lengthened_notes"), "lengthened notes"
    count["note_slivers_reported"] = slivers
    count["notes_lengthened"] = lengthened
    count["midi_tracks"] = len(lists)


def check_markers(s, doc, count):
    want = []
    for a, _ in s.rows(0x2030, 0x2077):
        if s.d[a+3] == 9:
            name, at = s.text(a+6)
            want.append((struct.unpack_from("<H", s.d, a)[0], name, s.frame(struct.unpack_from("<Q", s.d, at)[0])))
    got = [(m["number"], m["name"], m["start"]) for m in doc.get("locations", [])]
    assert len(want) == len(got), "marker count"
    for a, b in zip(sorted(want), sorted(got)):
        assert a[:2] == b[:2] and abs(a[2]-b[2]) <= 0.5001, "marker"
    count["markers"] = len(got)


def main(source, folder, recordings):
    raw = Path(source).read_bytes()
    folder = Path(folder)
    doc = json.loads((folder/"Session.brotools").read_text("utf-8"))
    report = json.loads((folder/"Import.json").read_text("utf-8"))
    assert (folder/"Source.ptx").read_bytes() == raw, "retained source differs"
    assert report["source_sha256"] == hashlib.sha256(raw).hexdigest()
    s = Source(raw)
    assert doc["sample_rate"] == s.rate
    clips = [s.clip(r) for r in s.rows(0x262A, 0x2629)]
    fades = []
    for a, _ in s.rows(0x2630, 0x262F):
        w = s.d[a+5]
        lo, hi = w & 15, w >> 4
        before = int.from_bytes(s.d[a+8:a+8+lo], "little")
        length = int.from_bytes(s.d[a+8+lo:a+8+lo+hi], "little")
        fades.append((s.d[a+8+lo+hi], before, length))
    lists = s.rows(0x1054, 0x1052)
    count = collections.Counter()
    audio = [t for t in doc["tracks"] if "midi" not in t and not t.get("routing", {}).get("auxiliary")]
    index = 0
    media = {}
    # Refusals beyond the listing limit are known by number only.
    unlisted = total({"warnings": [w for w in report["warnings"] if "unlisted" in w]}, "fade_no")
    refusals = [w for w in report["warnings"] if w.get("applied") == "no"]
    for span in s.rows(0x1015, 0x1014):
        _, at = s.text(span[0])
        channels = struct.unpack_from(f"<{s.u32(at+1)}H", s.d, at+5)
        for side, channel in enumerate(channels):
            native = audio[index]
            index += 1
            events, ramps = [], []
            for row in s.kids(lists[channel], 0x1050):
                core = s.kids(row, 0x104F)[0]
                item = s.u32(core[0]+2)
                raw_at = struct.unpack_from("<Q", s.d, core[0]+7)[0]
                where = s.frame(raw_at)
                flags = s.d[core[1]:row[1]]
                if flags[0] == 1 and flags[1] == 0:
                    count["inactive_fades"] += 1
                elif flags[0] == 1:
                    ramps.append((s.anchor(raw_at), *fades[item]))
                elif clips[item][1]:
                    events.append((where, clips[item], flags[1] == 0))
            assert len(events) == len(native["clips"]), "clip count"
            crossed, edits, ramped = {}, [], [[False, False] for _ in events]
            explained = [[False, False] for _ in events]
            for (where, (offset, length, src, _), muted), c in zip(events, native["clips"]):
                head = offset - c["offset"]
                tail = c["frames"] - length - head
                edits.append((head, tail))
                assert c["start"] + head in samples(where), "placement"
                assert c.get("muted", False) == muted and c["gain"] == 1
                assert media.setdefault(src, c["media"]) == c["media"], "media identity"
                count["clips"] += 1
                count["muted"] += muted
            # Edges as placed, before any crossfade moved them.
            starts = [c["start"] + h for c, (h, _) in zip(native["clips"], edits)]
            stops = [c["start"] + c["frames"] - t for c, (_, t) in zip(native["clips"], edits)]

            def found(at, kind, before, length):
                """Clips carrying this fade if it was anchored to sample `at`."""
                begins, ends = {}, {}
                n = nearest(starts, at) if kind in (1, 3) else None
                if n is not None:
                    c = native["clips"][n]
                    f = c.get("fades") or {}
                    # Playback anchors ramps to source frames, so use those.
                    left = c["start"] + f.get("first", c["offset"]) - c["offset"]
                    if f.get("fade_in") == length and (left+before == at if kind == 1 else abs(left-at+before) <= 2):
                        begins[n] = left
                n = nearest(stops, at) if kind in (1, 2) else None
                if n is not None:
                    c = native["clips"][n]
                    f = c.get("fades") or {}
                    right = c["start"] + f.get("end", c["offset"] + c["frames"]) - c["offset"]
                    if f.get("fade_out") == length \
                            and (right-length+before == at if kind == 1 else abs(right-length+before-at) <= 2):
                        ends[n] = right - length
                return begins, ends

            def complete(kind, begins, ends):
                return {1: begins and ends and len(begins | ends) > 1, 2: ends, 3: begins}[kind]

            for at, kind, before, length in ramps:
                begins, ends = found(at, kind, before, length)
                good = complete(kind, begins, ends)
                if kind == 1:
                    crossed.setdefault((at, before), set()).update([*begins.values(), *ends.values()])
                reported = [w for w in refusals if (w["track"], w["channel"], w["fade"], w["length"])
                            == (s.text(lists[channel][0])[0], side, {1: "cross", 2: "out", 3: "in"}[kind], length)
                            and w["at"] == at]
                if reported:
                    refusals.remove(reported[0])
                    assert not begins and not ends, "refused fade partly applied"
                elif not begins and not ends and unlisted:
                    unlisted -= 1
                    count["fades_unlisted"] += 1
                    continue
                else:
                    assert good, "missing fade without a report"
                    for n in begins:
                        explained[n][0] = True
                        ramped[n][0] |= kind == 1
                    for n in ends:
                        explained[n][1] = True
                        ramped[n][1] |= kind == 1
                count["fades"] += not reported
                count["fades_reported"] += bool(reported)
            for spots in crossed.values():
                assert len(spots) <= 1, "crossfade halves cover different samples"
            # Only an applied crossfade may move an edge.
            for c, (head, tail), (left, right), known in zip(native["clips"], edits, ramped, explained):
                f = c.get("fades")
                assert not f or all(k or not f[side] for k, side in zip(known, ("fade_in", "fade_out"))), "unexplained fade"
                assert not f or (f["first"], f["end"]) == (c["offset"], c["offset"]+c["frames"]), "envelope off its clip"
                assert (left or head == 0) and (right or tail == 0), "unexplained clip edge"
    assert index == len(audio), "track count"
    assert len(set(media.values())) == len(media), "merged media"
    names = s.names()
    for index, path in media.items():
        found = [f for f in Path(recordings).rglob("*") if f.name == names[index]]
        want = {hashlib.sha256(f.read_bytes()).digest() for f in found}
        assert want == {hashlib.sha256((folder/path).read_bytes()).digest()}, "recording differs"
    assert not refusals and not unlisted, "refusal without a source fade"
    check_notes(s, doc, report, count)
    check_markers(s, doc, count)
    validate_ptx_mixer.check(s, doc, report, count)
    count["tracks"], count["media"] = len(audio), len(media)
    print(json.dumps(dict(sorted(count.items()))))


if __name__ == "__main__":
    main(*sys.argv[1:])
