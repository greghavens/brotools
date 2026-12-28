"""Compare the mixer of a converted PTX project with a separate reading of the source.

Follows every recording from its track to the speakers through faders, pans,
buses, sends and master faders, on both sides, at many moments. Plug-ins are
compared by identity and bypass. Shares no code with the Rust importer.
"""
import bisect
import math
import struct

SILENT = -1440
CENTER = 10 ** (-3 / 20)
AUDIO, AUX, INST, MASTER = 0x261C, 0x261E, 0x2621, 0x261D
SINGLE = {AUDIO, AUX, MASTER}


class Strips:
    """The source mixer, straight from the bytes."""

    def __init__(self, s, blocks):
        self.s, self.d, self.blocks = s, s.d, blocks
        d = self.d
        a, _ = s.top[0x2519]
        count = s.u32(a + 16)
        self.paths = {}
        for span in s.rows(0x2603, 0x2602):
            _, at = s.text(span[0] + 2)
            n = s.u32(at)
            uid = d[at+4+2*n+12:at+4+2*n+20]
            maps = s.kids(span, 0x2601)[0]
            self.paths[uid] = (struct.unpack_from(f"<{n}H", d, at+4), bool(s.kids(maps, 0x2600)))
        speakers = {c for channels, real in self.paths.values() if real for c in channels}
        self.speakers = speakers
        self.strips, self.foreign = [], []
        rows = s.rows(0x2519, 0x251A)[:count]
        for (row, _), (kind, a, z) in zip(rows, blocks(d, *s.top[0x2624]), strict=True):
            if kind in SINGLE or kind == INST:
                self.strips.append(self.strip(kind, s.text(row+2)[0], (a, z)))

    def lane(self, span):
        d = self.d
        a, z = span
        ticks, n, width, more = struct.unpack_from("<HIHH", d, a+8)
        at, out = a + 18, []
        kind = {2: "<h", 4: "<i"}[width]
        while len(out) < n:
            base = struct.unpack_from("<Q", d, at)[0]
            out.append((base, struct.unpack_from(kind, d, at+8)[0]))
            at += 8 + width
            for _ in range(more):
                out.append((base + self.s.u32(at), struct.unpack_from(kind, d, at+4)[0]))
                at += 4 + width
            more = struct.unpack_from("<H", d, at)[0]
            at += 2
        assert at == z, "automation lane"
        # Lanes keep ticks without the flag that clips carry.
        return [(max(self.s.frame(p | 1 << 62 if ticks else p), 0), v) for p, v in out]

    def ref(self, span):
        d = self.d
        a = span[0]
        if d[a:a+2] == b"\xff\xff" or not d[a+3]:
            return None
        return d[a+12:a+20]

    def feed(self, span):
        s, d = self.s, self.d
        values = s.kids(span, 0x1029)[0][0]
        volume, mute = struct.unpack_from("<ii", d, values+1)
        left, right = struct.unpack_from("<i", d, values+13)[0], struct.unpack_from("<i", d, values+41)[0]
        lanes = [self.lane(x) for x in s.kids(span, 0x260A)[:2]]
        sides = [bool(s.kids(x, 0x260A)) for x in s.kids(span, 0x260C)[:2]] + [False, False]
        pan = None if not sides[0] else (left/100, right/100 if sides[1] else None)
        moving = [len({v for _, v in x}) > 1 for x in lanes] + [False, False]
        return {
            "to": [r for r in map(self.ref, s.kids(span, 0x260E)) if r],
            "post": bool(d[values]), "follow": bool(d[values+78]), "pan": pan,
            "volume": lanes[0] if moving[0] else [(0, volume)],
            "mute": lanes[1] if moving[1] else [(0, mute)],
        }

    def strip(self, kind, name, span):
        s, d = self.s, self.d
        body = span if kind == INST else s.kids(span, 0x261B)[0]
        title, rack = s.kids(body, 0x102D)[0], s.kids(body, 0x2627)[0]
        index, active = struct.unpack_from("<HB", d, title[1]+1)
        feeds = s.kids(body, 0x260D)
        source = None
        if kind == AUX and index != 0xFFFF:
            # The input name ends with a tag and its identifier.
            tail = d[feeds[-1][1]:body[1]]
            source = next((u for u in self.paths if tail.find(b"\x2a\0\0\0" + u) >= 0), None)
            # Other inputs are extra outputs of an instrument plug-in.
            if not source:
                self.foreign.append(name)
        inserts = []
        for slot in s.kids(rack, 0x2616):
            holder = s.kids(slot, 0x2615)[0]
            core = s.kids(holder, 0x2613)[0]
            key = s.kids(core, 0x260E)[0]
            row = struct.unpack_from("<H", d, core[0]-11)[0]
            bypass = 0
            for group in s.kids(slot, 0x2614):
                for control in s.kids(group, 0x260F):
                    points = s.kids(control, 0x260B)[0]
                    if s.text(s.text(points[1])[1]+12)[0] == "MasterBypassID":
                        bypass = self.lane(points)[0][1]
            state = s.kids(core, 0x1038)
            inserts.append((row, bool(bypass) or not d[key[1]], d[slice(*state[0])] if state else b""))
        first, *sends = map(self.feed, feeds)
        return {"kind": kind, "name": name, "on": bool(active), "mono": d[title[1]] == 0, "in": source, "main": first,
                "sends": [f for f in sends if f["to"]], "inserts": inserts}


def interpolate(points, at, value, straight):
    """Value of a breakpoint list at a sample. The last of several at one place wins."""
    n = bisect.bisect_right(points, at, key=lambda p: p[0])
    if n == 0:
        return value(points[0][1])
    a, x = points[n-1]
    if n == len(points) or straight is None:
        return value(x)
    b, y = points[n]
    part = (at-a) / (b-a)
    return value(x + (y-x)*part) if straight else value(x) + (value(y)-value(x))*part


def ratio(tenths):
    return 0. if tenths <= SILENT else min(10 ** (tenths/200), 4.)


def place(at, center=CENTER):
    """Equal power with the given center level, exact at both ends."""
    if abs(at) == 1:
        return (1., 0.) if at < 0 else (0., 1.)
    shape = 20 * math.log10(center) / (10 * math.log10(0.5)) / 2
    angle = math.sin(at * math.pi / 2)
    return ((1-angle)/2) ** shape, ((1+angle)/2) ** shape


def spread(pair, pan, center=CENTER):
    if pan is None:
        return pair
    left, right = pan
    a = place(left, center)
    b = place(right, center) if right is not None else (0., 0.)
    return pair[0]*a[0] + pair[1]*b[0], pair[0]*a[1] + pair[1]*b[1]


class Desk:
    """Levels at the speakers according to the source."""

    def __init__(self, strips):
        self.m = strips
        self.aux = [x for x in strips.strips if x["kind"] == AUX and x["in"] and x["on"]]
        self.masters = [x for x in strips.strips if x["kind"] == MASTER and x["on"]]

    def meet(self, a, b):
        return a == b or bool(set(self.m.paths[a][0]) & set(self.m.paths[b][0]))

    def gain(self, feed, at):
        muted = interpolate(feed["mute"], at, bool, None)
        return 0. if muted else interpolate(feed["volume"], at, ratio, True)

    def deliver(self, strip, paths, pan, level, pair, at, depth, past=False):
        """Everything the speakers get from one strip through these paths."""
        out = [0., 0.]
        reached = set()
        for path in paths:
            mine = self.m.paths[path][0]
            if len(mine) == 1:
                # A mono path has no panner.
                x = pair[0] if strip["mono"] else pair[0] + pair[1]
                sent = (x*level, x*level)
            else:
                sent = tuple(x*level for x in spread(pair, pan))
            def owner(channel):
                return next((m for m in self.masters if not past and any(
                    p == path or channel in self.m.paths[p][0] for p in m["main"]["to"])), None)

            # Each side of a wider path can run through a master of its own.
            owners = [owner(c) for c in mine[:2] or [None]]
            if len(owners) == 1 or owners[0] is owners[1]:
                parts = [(owners[0], (1, 1))]
            else:
                parts = [(owners[0], (1, 0)), (owners[1], (0, 1))]
            for fader, open_sides in parts:
                part = (sent[0]*open_sides[0], sent[1]*open_sides[1])
                hears = [fader] if fader else [x for x in self.aux if self.meet(x["in"], path)]
                for other in hears:
                    bus = self.m.paths[other["in"] or other["main"]["to"][0]][0]
                    into = part
                    if len(mine) == 1 and mine[0] in bus[:2] and len(bus) > 1:
                        into = (part[0], 0.) if bus[0] == mine[0] else (0., part[0])
                    elif len(bus) == 1 and len(mine) > 1:
                        side = mine.index(bus[0]) % 2
                        if not open_sides[side]:
                            continue
                        into = (part[side],) * 2
                    if (id(other), into) in reached:
                        continue
                    reached.add((id(other), into))
                    got = self.run(other, into, at, depth+1)
                    out = [out[0]+got[0], out[1]+got[1]]
                if set(mine) & self.m.speakers and not fader and ("speakers", open_sides) not in reached:
                    reached.add(("speakers", open_sides))
                    out = [out[0]+part[0], out[1]+part[1]]
        return out

    def run(self, strip, pair, at, depth=0):
        assert depth < 50, "feedback in the source"
        if not strip["on"]:
            return [0., 0.]
        main = strip["main"]
        level = self.gain(main, at)
        out = self.deliver(strip, main["to"], main["pan"], level, pair, at, depth, strip["kind"] == MASTER)
        # A mute that never moves also silences the sends ahead of the fader.
        gate = 0. if len(main["mute"]) == 1 and main["mute"][0][1] else 1.
        for send in strip["sends"]:
            own = main["pan"] if send["follow"] else send["pan"]
            amount = ratio(send["volume"][0][1]) * (level if send["post"] else gate)
            if send["mute"][0][1]:
                amount = 0.
            got = self.deliver(strip, send["to"], own, amount, pair, at, depth)
            out = [out[0]+got[0], out[1]+got[1]]
        return out


class Session:
    """The same levels according to the converted project."""

    def __init__(self, doc):
        self.tracks = doc["tracks"]
        self.bus = {t["name"]: t for t in self.tracks if t.get("routing", {}).get("auxiliary")}
        self.lines = {id(t): [(p["frame"], p["gain"]) for p in t.get("gain_points", [])] for t in self.tracks}
        self.steps = {id(t): [p.get("step", False) for p in t.get("gain_points", [])] for t in self.tracks}

    def curve(self, t, at):
        points = self.lines[id(t)]
        if not points:
            return 1.
        n = bisect.bisect_right(points, at, key=lambda p: p[0])
        held = n and self.steps[id(t)][n-1]
        return interpolate(points, at, float, None if held else False)

    def run(self, t, pair, at, depth=0):
        assert depth < 50, "feedback in the project"
        if t["mute"]:
            return [0., 0.]
        level = t["gain"] * self.curve(t, at)
        balance = t["balance"]
        pan = t.get("pan")
        if pan:
            assert balance == 0
            placed = spread(pair, (pan["left"], pan.get("right")), 10 ** (pan["center"]/20))
        else:
            placed = pair[0]*(1-max(balance, 0)), pair[1]*(1+min(balance, 0))
        placed = placed[0]*level, placed[1]*level
        route = t.get("routing", {})
        if route.get("output") is None:
            out = list(placed)
        else:
            out = self.run(self.bus[route["output"]], placed, at, depth+1)
        for send in route.get("sends", []):
            if own := send.get("pan"):
                into = spread(pair, (own["left"], own.get("right")), 10 ** (own["center"]/20))
                into = into if send["pre_fader"] else (into[0]*level, into[1]*level)
            else:
                into = pair if send["pre_fader"] else placed
            into = into[0]*send["gain"], into[1]*send["gain"]
            got = self.run(self.bus[send["bus"]], into, at, depth+1)
            out = [out[0]+got[0], out[1]+got[1]]
        return out


def behind_fader(strip, home, order):
    """The converted strip that has to hold these inserts, taken off the list."""
    fader = strip["main"]
    resting = strip["on"] and fader["volume"] == [(0, 0)] and fader["mute"] == [(0, 0)]
    if strip["kind"] != MASTER or not strip["inserts"] or resting:
        return home
    # Inserts of a master sit behind its fader, so the fader's own rack stays empty.
    assert not home.get("inserts"), f"inserts of {strip['name']} ahead of its fader"
    after = order.pop(0)
    assert home["routing"]["output"] == after["name"], "master inserts"
    return after


def check(s, doc, report, count):
    from validate_ptx import blocks
    if 0x2624 not in s.top or 0x2519 not in s.top:
        return
    assert not any("mixer_not_applied" in w for w in report["warnings"]), "mixer refused"
    m = Strips(s, blocks)
    told = [n for w in report["warnings"] for n in w.get("inputs_from_plugins", [])]
    assert told == m.foreign, "aux input"
    count["inputs_from_plugins"] = len(told)
    desk, session = Desk(m), Session(doc)
    plain = [t for t in doc["tracks"] if "midi" not in t and not t.get("routing", {}).get("auxiliary")]
    score = [t for t in doc["tracks"] if "midi" in t]
    widths = [s.u32(s.text(a)[1]+1) for a, _ in s.rows(0x1015, 0x1014)]
    plugins = []
    for a, _ in s.rows(0x1018, 0x1017):
        name, at = s.text(a+1)
        plugins.append((name, s.d[at:at+4][::-1].decode(), s.d[at+4:at+8][::-1].decode()))
    order = list(doc["tracks"])
    for strip in m.strips:
        if strip["kind"] == AUDIO:
            lanes = [plain.pop(0) for _ in range(widths.pop(0))]
        elif strip["kind"] == INST:
            lanes = [score.pop(0)]
        else:
            lanes = []
        # Converted strips follow the source order, so racks compare in place.
        home = lanes[0] if len(lanes) == 1 else order[0]
        assert order.pop(0) is home, f"strip order at {strip['name']}"
        for lane in lanes if len(lanes) > 1 else []:
            assert order.pop(0) is lane and not lane.get("inserts"), "lane order"
            assert lane["routing"]["output"] == home["name"], "lane output"
        home = behind_fader(strip, home, order)
        rack = [((p["compatibility"]["name"], p["compatibility"]["manufacturer"], p["compatibility"]["product"]),
                 p.get("bypass", False), p.get("original_state", "")) for p in home.get("inserts", [])]
        assert rack == [(plugins[row], off, state.hex()) for row, off, state in strip["inserts"]], f"inserts of {strip['name']}"
        count["inserts"] += len(rack)
        moments = {0, 48_000, 3_000_001}
        for feed in [strip["main"], *(x["main"] for x in desk.aux + desk.masters)]:
            for line in (feed["volume"], feed["mute"]):
                for at, _ in line[::max(len(line)//40, 1)]:
                    # Steps are one sample wide, so stay clear of their edges.
                    moments |= {round(at)+3, round(at)+997}
        for side, lane in enumerate(lanes):
            for at in sorted(moments):
                if len(lanes) == 1:
                    # Mono recordings reach both inputs of an engine track.
                    inputs = [(1., 1.)] if strip["kind"] == AUDIO else [(1., 0.), (0., 1.)]
                else:
                    inputs = [(1., 1.)]
                for pair in inputs:
                    into = pair
                    if len(lanes) > 1:
                        into = [(1., 0.), (0., 1.)][side] if side < 2 else (1., 1.)
                    if any(b <= at+2 and b >= at-2 for f in [strip["main"]] for b, _ in f["volume"]):
                        continue
                    want, got = desk.run(strip, into, at), session.run(lane, pair, at)
                    for a, b in zip(want, got):
                        assert abs(a-b) <= 0.004*max(a, b) + 2e-4, f"level {a} {b} at {at}"
                        count["levels"] += 1
    assert not any(t.get("inserts") for t in order), "stray inserts"
    count["strips"] = len(m.strips)
    # Whatever is left are playlists the session keeps aside.
    assert all(t["mute"] for t in plain + score if t.get("name") != "Tempo"), "audible alternate playlist"
