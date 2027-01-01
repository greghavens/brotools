//! Follows every recording from its track to the speakers through faders, pans,
//! buses, sends and master faders, on both sides and at many moments, once in
//! the source and once in the converted project. Plug-ins are compared by
//! identity, order, bypass and saved state.
use super::{
    Counts, auxiliary, list,
    source::{MUSICAL, Source, Span, blocks},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const PTX_MAKER: &str = match str::from_utf8(&[65, 86, 73, 68]) {
    Ok(id) => id,
    Err(_) => panic!("invalid manufacturer code"),
};
const PTX_MAKER_MIXED: &str = match str::from_utf8(&[65, 118, 105, 100]) {
    Ok(id) => id,
    Err(_) => panic!("invalid manufacturer code"),
};
type Id = [u8; 8];
type Pair = [f64; 2];
/// Position of the left input and, on a stereo strip, of the right one.
type Pan = Option<(f64, Option<f64>)>;
type Points = Vec<(f64, i32)>;
const SILENT: i32 = -1440;
const CENTER: f64 = -3.;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Audio,
    Auxiliary,
    Master,
    Instrument,
}
#[derive(Clone)]
struct Feed {
    to: Vec<Id>,
    post: bool,
    follows: bool,
    /// Hundredths over time for the left input and the right one.
    pan: Option<(Points, Option<Points>)>,
    volume: Points,
    mute: Points,
}
#[derive(Clone)]
struct Strip {
    kind: Kind,
    name: String,
    on: bool,
    mono: bool,
    input: Option<Id>,
    main: Feed,
    sends: Vec<Feed>,
    inserts: Vec<Plugin>,
    /// Path each insert listens to beside its own signal.
    keys: Vec<Option<Id>>,
}
#[derive(Clone, PartialEq, Debug)]
struct Plugin {
    name: String,
    maker: String,
    product: String,
    bypass: bool,
    state: String,
}
/// An insert of the source and the path its detector listens to.
type Slot = (Plugin, Option<Id>);
#[derive(Default)]
struct Desk {
    /// Channel numbers of each path.
    paths: BTreeMap<Id, Vec<u16>>,
    speakers: BTreeSet<u16>,
    strips: Vec<Strip>,
    /// Strips fed by something other than a path.
    foreign: Vec<String>,
}

fn id(s: &Source, at: usize) -> Id {
    s.d[at..at + 8].try_into().unwrap()
}
fn lane(s: &Source, (a, z): Span) -> Points {
    let ticks = s.u16(a + 8) != 0;
    let count = s.u32(a + 10) as usize;
    let width = usize::from(s.u16(a + 14));
    let mut more = s.u16(a + 16);
    let mut at = a + 18;
    let value = |at: usize| match width {
        2 => i32::from(s.u16(at) as i16),
        _ => s.i32(at),
    };
    // Lanes keep ticks without the flag that clips carry.
    let place = |p: u64| s.frame(if ticks { p | MUSICAL } else { p }).max(0.).round();
    let mut out = Vec::new();
    while out.len() < count {
        let base = s.u64(at);
        out.push((place(base), value(at + 8)));
        at += 8 + width;
        for _ in 0..more {
            out.push((place(base + u64::from(s.u32(at))), value(at + 4)));
            at += 4 + width;
        }
        more = s.u16(at);
        at += 2;
    }
    assert_eq!(at, z, "automation lane");
    out
}
fn moves(points: &Points) -> bool {
    points.iter().any(|p| p.1 != points[0].1)
}
fn feed(s: &Source, span: Span) -> Feed {
    let values = s.kids(span, 0x1029)[0].0;
    let lanes = s.kids(span, 0x260a);
    // Every value is there twice. Only the volume may differ, by what VCA masters add,
    // and a lane that rests holds the second one.
    for at in [5, 13, 41] {
        let both = [at, at + 86].map(|at| s.i32(values + at));
        assert_eq!(both[0], both[1], "second value at {at}");
    }
    let first = lanes.first().map(|&l| lane(s, l)).unwrap_or_default();
    if !first.is_empty() && !moves(&first) {
        assert_eq!(first[0].1, s.i32(values + 87), "second volume");
    }
    let still = |n: usize, stored: i32| {
        let lane = lanes.get(n).map(|&l| lane(s, l)).unwrap_or_default();
        if moves(&lane) {
            lane
        } else {
            vec![(0., stored)]
        }
    };
    let mut sides = s.kids(span, 0x260c).into_iter();
    let mut side = |at: usize| {
        let lane = lane(s, *s.kids(sides.next()?, 0x260a).first()?);
        Some(if moves(&lane) {
            lane
        } else {
            vec![(0., s.i32(values + at))]
        })
    };
    let (left, right) = (side(13), side(41));
    let to = s.kids(span, 0x260e).into_iter();
    let to = to.filter(|&(a, _)| s.u16(a) != 0xffff && s.d[a + 3] != 0);
    Feed {
        to: to.map(|(a, _)| id(s, a + 12)).collect(),
        post: s.d[values] != 0,
        follows: s.d[values + 78] != 0,
        pan: left.map(|l| (l, right)),
        volume: still(0, s.i32(values + 1)),
        mute: still(1, s.i32(values + 5)),
    }
}
impl Desk {
    fn read(s: &Source) -> Self {
        let mut out = Self::default();
        for span in s.rows(0x2603, 0x2602) {
            let (_, at) = s.text(span.0 + 2);
            let count = s.u32(at) as usize;
            let channels = (0..count)
                .map(|n| s.u16(at + 4 + 2 * n))
                .collect::<Vec<_>>();
            if !s.kids(s.kids(span, 0x2601)[0], 0x2600).is_empty() {
                out.speakers.extend(&channels);
            }
            out.paths.insert(id(s, at + 4 + 2 * count + 12), channels);
        }
        let rows = s.rows(0x1018, 0x1017).into_iter();
        let plugins = rows.map(|(a, _)| {
            let (name, at) = s.text(a + 1);
            let code = |at: usize| {
                s.d[at..at + 4]
                    .iter()
                    .rev()
                    .map(|&b| char::from(b))
                    .collect()
            };
            (name, code(at), code(at + 4))
        });
        let plugins = plugins.collect::<Vec<(String, String, String)>>();
        let count = s.u32(s.top(0x2519).unwrap().0 + 16) as usize;
        let names = s.rows(0x2519, 0x251a);
        let rows = blocks(&s.d, s.top(0x2624).unwrap());
        assert_eq!(rows.len(), count);
        for ((row, _), (code, span)) in names.into_iter().zip(rows) {
            let kind = match code {
                0x261c => Kind::Audio,
                0x261e => Kind::Auxiliary,
                0x261d => Kind::Master,
                0x2621 => Kind::Instrument,
                _ => continue,
            };
            let body = match kind {
                Kind::Instrument => span,
                _ => s.kids(span, 0x261b)[0],
            };
            let strip = out.strip(s, kind, s.text(row + 2).0, body, &plugins);
            out.strips.push(strip);
        }
        out
    }
    fn strip(
        &mut self,
        s: &Source,
        kind: Kind,
        name: String,
        body: Span,
        plugins: &[(String, String, String)],
    ) -> Strip {
        let (_, title) = s.kids(body, 0x102d)[0];
        let feeds = s.kids(body, 0x260d);
        let mut input = None;
        if kind == Kind::Auxiliary && s.u16(title + 1) != 0xffff {
            // The input's name ends with a tag and its identifier.
            let tail = &s.d[feeds.last().unwrap().1..body.1];
            let named = |u: &&Id| {
                let mark = [&[0x2a, 0, 0, 0][..], &u[..]].concat();
                tail.windows(12).any(|w| w == mark)
            };
            input = self.paths.keys().find(named).copied();
            if input.is_none() {
                // Other inputs are extra outputs of an instrument plug-in.
                self.foreign.push(name.clone());
            }
        }
        let rack = s.kids(s.kids(body, 0x2627)[0], 0x2616).into_iter();
        let inserts = rack.map(|slot| {
            let core = s.kids(s.kids(slot, 0x2615)[0], 0x2613)[0];
            let (tap, key) = s.kids(core, 0x260e)[0];
            let wired = s.u16(tap) != 0xffff && s.d[tap + 3] != 0;
            let (name, maker, product) = plugins[usize::from(s.u16(core.0 - 11))].clone();
            let sets = s.kids(slot, 0x2614).into_iter();
            let bypass = sets.flat_map(|set| s.kids(set, 0x260f)).any(|control| {
                let points = s.kids(control, 0x260b)[0];
                let label = s.text(points.1).1;
                s.text(label + 12).0 == "MasterBypassID" && lane(s, points)[0].1 != 0
            });
            let state = s
                .kids(core, 0x1038)
                .first()
                .map_or(&[][..], |x| &s.d[x.0..x.1]);
            let plugin = Plugin {
                name,
                maker,
                product,
                bypass: bypass || s.d[key] == 0,
                state: state.iter().map(|b| format!("{b:02x}")).collect(),
            };
            (plugin, wired.then(|| id(s, tap + 12)))
        });
        let (inserts, keys) = inserts.collect::<Vec<Slot>>().into_iter().unzip();
        let mut feeds = feeds.into_iter().map(|f| feed(s, f));
        Strip {
            kind,
            name,
            on: s.d[title + 3] != 0,
            mono: s.d[title] == 0,
            input,
            main: feeds.next().unwrap(),
            sends: feeds.filter(|f| !f.to.is_empty()).collect(),
            inserts,
            keys,
        }
    }
}

/// Value of a breakpoint list at a sample. The last of several at one place
/// wins. Ramps are straight in what `value` returns, or in decibels.
fn between(points: &Points, at: f64, value: fn(i32) -> f64, ramps: bool) -> f64 {
    let after = points.partition_point(|p| p.0 <= at);
    let Some((a, x)) = after.checked_sub(1).map(|n| points[n]) else {
        return value(points[0].1);
    };
    match points.get(after) {
        Some(&(b, y)) if ramps => {
            let part = (at - a) / (b - a);
            let tenths = f64::from(x) + (f64::from(y) - f64::from(x)) * part;
            // Rounding would show on long ramps, so stay exact in between.
            ratio(tenths)
        }
        _ => value(x),
    }
}
fn ratio(tenths: f64) -> f64 {
    if tenths <= f64::from(SILENT) {
        0.
    } else {
        10f64.powf(tenths / 200.).min(4.)
    }
}
/// Pan moves in straight lines from point to point.
fn spot(feed: &Feed, at: f64) -> Pan {
    let place = |points: &Points| {
        let after = points.partition_point(|p| p.0 <= at);
        let value = |n: usize| f64::from(points[n].1) / 100.;
        match (after.checked_sub(1), points.get(after)) {
            (Some(n), Some(next)) => {
                let part = (at - points[n].0) / (next.0 - points[n].0);
                value(n) + (value(after) - value(n)) * part
            }
            (Some(n), None) => value(n),
            (None, _) => value(0),
        }
    };
    let (left, right) = feed.pan.as_ref()?;
    Some((place(left), right.as_ref().map(place)))
}
fn gain(feed: &Feed, at: f64) -> f64 {
    if between(&feed.mute, at, f64::from, false) != 0. {
        return 0.;
    }
    between(&feed.volume, at, |v| ratio(f64::from(v)), true)
}
/// Equal power with the given center level, exact at both ends.
fn place(at: f64, center: f64) -> Pair {
    if at.abs() >= 1. {
        return if at < 0. { [1., 0.] } else { [0., 1.] };
    }
    let shape = center / (10. * 0.5f64.log10()) / 2.;
    let angle = (at * std::f64::consts::FRAC_PI_2).sin();
    [
        ((1. - angle) / 2.).powf(shape),
        ((1. + angle) / 2.).powf(shape),
    ]
}
fn spread(pair: Pair, pan: Pan, center: f64) -> Pair {
    let Some((left, right)) = pan else {
        return pair;
    };
    let a = place(left, center);
    let b = right.map_or([0.; 2], |r| place(r, center));
    [0, 1].map(|n| pair[0] * a[n] + pair[1] * b[n])
}
fn add(to: &mut Pair, x: Pair) {
    to[0] += x[0];
    to[1] += x[1];
}

/// What one strip sends through one kind of connection.
struct Signal<'a> {
    from: &'a Strip,
    pan: Pan,
    level: f64,
    pair: Pair,
}
impl Desk {
    /// The same desk with nothing but a detector to hear it.
    fn listening(&self, tap: Id) -> Self {
        const EAR: Id = [0xff; 8];
        let ear = Feed {
            to: vec![EAR],
            post: true,
            follows: false,
            pan: None,
            volume: vec![(0., 0)],
            mute: vec![(0., 0)],
        };
        let mut paths = self.paths.clone();
        paths.insert(EAR, vec![0xfffe, 0xffff]);
        let mut strips = self.strips.clone();
        strips.push(Strip {
            kind: Kind::Auxiliary,
            name: "Detector".into(),
            on: true,
            mono: false,
            input: Some(tap),
            main: ear,
            sends: vec![],
            inserts: vec![],
            keys: vec![],
        });
        Self {
            paths,
            speakers: [0xfffe, 0xffff].into(),
            strips,
            foreign: vec![],
        }
    }
    fn meet(&self, a: &Id, b: &Id) -> bool {
        a == b || self.paths[a].iter().any(|c| self.paths[b].contains(c))
    }
    fn active(&self, kind: Kind) -> impl Iterator<Item = (usize, &Strip)> {
        let all = self.strips.iter().enumerate();
        all.filter(move |(_, s)| s.kind == kind && s.on)
    }
    /// The master fader in charge of one channel of a path.
    fn owner(&self, path: &Id, channel: Option<&u16>) -> Option<usize> {
        let covers = |p: &Id| p == path || channel.is_some_and(|c| self.paths[p].contains(c));
        let mut found = self.active(Kind::Master);
        found
            .find(|(_, m)| m.main.to.iter().any(covers))
            .map(|m| m.0)
    }
    fn deliver(&self, paths: &[Id], signal: &Signal, at: f64, depth: usize) -> Pair {
        let mut out = [0.; 2];
        let mut reached = BTreeSet::new();
        for path in paths {
            let mine = &self.paths[path];
            let Signal {
                from, pair, level, ..
            } = *signal;
            let sent = if mine.len() == 1 {
                // A mono path has no panner.
                let x = pair[0] + if from.mono { 0. } else { pair[1] };
                [x * level; 2]
            } else {
                spread(pair, signal.pan, CENTER).map(|x| x * level)
            };
            // Each side of a wider path can run through a master of its own.
            let past = from.kind == Kind::Master;
            let mut owners = mine.iter().take(2).map(|c| self.owner(path, Some(c)));
            let first = owners.next().unwrap_or_else(|| self.owner(path, None));
            let second = owners.next().unwrap_or(first);
            let parts = if past {
                vec![(None, [true; 2])]
            } else if first == second {
                vec![(first, [true; 2])]
            } else {
                vec![(first, [true, false]), (second, [false, true])]
            };
            for (master, open) in parts {
                let part = [0, 1].map(|n| if open[n] { sent[n] } else { 0. });
                let listeners = self
                    .active(Kind::Auxiliary)
                    .filter(|(_, s)| s.input.is_some_and(|i| self.meet(&i, path)))
                    .map(|(n, _)| n);
                let hears = match master {
                    Some(n) => vec![n],
                    None => listeners.collect(),
                };
                for n in hears {
                    let other = &self.strips[n];
                    let bus = &self.paths[&other.input.unwrap_or_else(|| other.main.to[0])];
                    let into = match (&mine[..], &bus[..]) {
                        ([c], [left, _, ..]) if c == left => [part[0], 0.],
                        ([c], [_, right, ..]) if c == right => [0., part[0]],
                        ([_, _, ..], [c]) => {
                            let side = mine.iter().position(|m| m == c).unwrap() % 2;
                            if !open[side] {
                                continue;
                            }
                            [part[side]; 2]
                        }
                        _ => part,
                    };
                    if reached.insert((Some(n), into.map(f64::to_bits))) {
                        add(&mut out, self.run(other, into, at, depth + 1));
                    }
                }
                let real = mine.iter().any(|c| self.speakers.contains(c));
                let once = [0, 1].map(|n| u64::from(open[n]));
                if real && master.is_none() && reached.insert((None, once)) {
                    add(&mut out, part);
                }
            }
        }
        out
    }
    /// Levels at the speakers when both sides of a strip hold this pair.
    fn run(&self, strip: &Strip, pair: Pair, at: f64, depth: usize) -> Pair {
        assert!(depth < 50, "feedback in the source");
        if !strip.on {
            return [0.; 2];
        }
        let main = &strip.main;
        let level = gain(main, at);
        let mut signal = Signal {
            from: strip,
            pan: spot(main, at),
            level,
            pair,
        };
        let mut out = self.deliver(&main.to, &signal, at, depth);
        // Sends ahead of the fader go on when their strip is muted.
        for send in &strip.sends {
            signal.pan = spot(if send.follows { main } else { send }, at);
            signal.level = match send.post {
                true => level,
                false => 1.,
            } * gain(send, at);
            add(&mut out, self.deliver(&send.to, &signal, at, depth));
        }
        out
    }
}

/// The converted project.
struct Project<'a> {
    tracks: &'a [Value],
    buses: HashMap<&'a str, usize>,
}
impl Project<'_> {
    /// Levels at the speakers, or going into the track `goal`.
    fn run(&self, index: usize, pair: Pair, at: f64, goal: Option<usize>, depth: usize) -> Pair {
        assert!(depth < 60, "feedback in the project");
        if goal == Some(index) {
            return pair;
        }
        let t = &self.tracks[index];
        if t["props"]["inactive"] == true {
            return [0.; 2];
        }
        let number = |v: &Value| v.as_f64().unwrap();
        let pan = |holder: &Value| {
            let v = &holder["pan"];
            let drawn = list(holder, "pan_points");
            let side = |key: &str| {
                let rest = v[key].as_f64()?;
                Some(curve(drawn, key, at).unwrap_or(rest))
            };
            v.is_object().then(|| {
                (
                    side("left").map(|l| (l, side("right"))),
                    number(&v["center"]),
                )
            })
        };
        let drawn = |holder: &Value| curve(list(holder, "gain_points"), "gain", at).unwrap_or(1.);
        // Its points count instead of the button. The first one holds ahead of it too.
        let muted = |holder: &Value| {
            let points = list(holder, "mute_points");
            let after = points.partition_point(|p| p["frame"].as_f64().unwrap() <= at);
            let now = points.get(after.saturating_sub(1)).unwrap_or(holder);
            now["mute"] == true
        };
        // A mute lets sends ahead of the fader through.
        let open = f64::from(!muted(t));
        let level = number(&t["gain"]) * drawn(t) * open;
        let balance = number(&t["balance"]);
        let placed = match pan(t) {
            Some((pan, center)) => {
                assert_eq!(balance, 0.);
                spread(pair, pan, center)
            }
            None => [
                pair[0] * (1. - balance.max(0.)),
                pair[1] * (1. + balance.min(0.)),
            ],
        };
        let placed = placed.map(|x| x * level);
        let route = &t["routing"];
        let mut out = match route["output"].as_str() {
            Some(bus) => self.run(self.buses[bus], placed, at, goal, depth + 1),
            None if goal.is_some() => [0.; 2],
            None if route["master"].is_null() => match self
                .tracks
                .iter()
                .position(|row| row["routing"]["master"]["path"] == "main")
            {
                Some(master) => self.run(master, placed, at, goal, depth + 1),
                None => placed,
            },
            None => placed,
        };
        for send in list(route, "sends") {
            if muted(send) {
                continue;
            }
            let pre = send["pre_fader"] == true;
            let into = match pan(send) {
                Some((pan, center)) => {
                    let level = if pre { 1. } else { level };
                    spread(pair, pan, center).map(|x| x * level)
                }
                None if pre => pair,
                None => placed,
            };
            let into = into.map(|x| x * number(&send["gain"]) * drawn(send));
            let bus = self.buses[send["bus"].as_str().unwrap()];
            add(&mut out, self.run(bus, into, at, goal, depth + 1));
        }
        out
    }
}
/// None without any points.
fn curve(points: &[Value], key: &str, at: f64) -> Option<f64> {
    let frame = |p: &Value| p["frame"].as_f64().unwrap();
    let value = |p: &Value| p[key].as_f64().unwrap();
    let after = points.partition_point(|p| frame(p) <= at);
    let Some(a) = after.checked_sub(1).map(|n| &points[n]) else {
        return points.first().map(value);
    };
    Some(match points.get(after) {
        Some(b) if a["step"] != true => {
            let part = (at - frame(a)) / (frame(b) - frame(a));
            value(a) + (value(b) - value(a)) * part
        }
        _ => value(a),
    })
}

fn rack(track: &Value) -> Vec<Plugin> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let inserts = list(track, "inserts").iter();
    let read = inserts.map(|p| Plugin {
        name: text(&p["compatibility"]["name"]),
        maker: text(&p["compatibility"]["manufacturer"]),
        product: text(&p["compatibility"]["product"]),
        bypass: p["bypass"] == true,
        state: text(&p["original_state"]),
    });
    read.collect()
}
/// Products with a processor of ours, listed here a second time on purpose.
const STANDS_IN: [(&str, &str, &str); 46] = [
    (PTX_MAKER, "ChSt", "strip"),
    ("Digi", "47e3", "eq7"),
    ("Digi", "1be3", "eq1"),
    ("Digi", "dn3c", "comp"),
    (PTX_MAKER, "PrCm", "procomp"),
    ("BFD ", "1176", "fet"),
    ("BFD ", "MC77", "fet"),
    ("BFD ", "LA2A", "opto"),
    ("BFD ", "LA3A", "opto"),
    ("BFD ", "EQP1", "program"),
    ("Digi", "dn3e", "gate"),
    ("Digi", "dn3d", "deesser"),
    ("Digi", "Rvrb", "verb"),
    ("Digi", "SRvb", "verb"),
    (PTX_MAKER_MIXED, "mdl3", "moddelay"),
    ("Digi", "Chor", "chorus"),
    ("Digi", "Flng", "flanger"),
    ("Digi", "EcPl", "tapeecho"),
    ("Digi", "GJRC", "drive"),
    ("Digi", "BkOp", "drive"),
    ("Digi", "LoFi", "lofi"),
    ("Digi", "Trim", "trim"),
    ("Digi", "TpSt", "tape"),
    ("BFD ", "PSA1", "preamp"),
    ("Digi", "Elmk", "amp"),
    ("Digi", "pcok", "warmth"),
    ("Wzoo", "Chor", "ensemble"),
    ("Wzoo", "FrqS", "shifter"),
    ("Wzoo", "Wdth", "width"),
    ("TrLn", "APan", "autopan"),
    ("Digi", "SciF", "modular"),
    ("BFD ", "LOWP", "ladder"),
    ("Wzoo", "VFlt", "ladder"),
    ("Digi", "mpct", "bus"),
    ("Digi", "rvb1", "hall"),
    ("Digi", "svrb", "hall"),
    ("Digi", "clik", "click"),
    ("Wzoo", "MiGr", "grand"),
    ("Wzoo", "WSL1", "layers"),
    (PTX_MAKER, "AVPC", "layers"),
    ("Wzoo", "Vacu", "solo"),
    (PTX_MAKER_MIXED, "GVCL", "drums"),
    ("Wzoo", "DB33", "organ"),
    (PTX_MAKER, "NtSt", "notestack"),
    (PTX_MAKER, "PtCt", "pitchcontrol"),
    (PTX_MAKER, "VlCr", "velocitycontrol"),
];
/// Bundled plug-ins known by name alone, also listed a second time.
const NAMED: [(&str, &[&str]); 24] = [
    ("flanger", &["AIR Flanger"]),
    ("verb", &["AIR Reverb"]),
    ("lofi", &["AIR Lo-Fi"]),
    ("drive", &["AIR Distortion"]),
    ("ensemble", &["AIR Ensemble", "AIR Multi-Chorus"]),
    (
        "moddelay",
        &[
            "Mod Delay II",
            "AIR Dynamic Delay",
            "moogerfooger Analog Delay",
        ],
    ),
    (
        "modular",
        &["moogerfooger Ring Mod", "moogerfooger Ring Modulator"],
    ),
    ("layers", &["SynthCell"]),
    ("amp", &["Eleven", "Eleven Lite", "Eleven Free"]),
    ("rectifier", &["Recti-Fi"]),
    (
        "phaser",
        &[
            "AIR Phaser",
            "moogerfooger 12-Stage Phaser",
            "moogerfooger Phaser",
        ],
    ),
    ("rotor", &["Voce Spin"]),
    ("expander", &["Pro Expander"]),
    ("limiter", &["Pro Limiter", "Maxim"]),
    ("bus", &["Impact"]),
    ("multiband", &["Pro Multiband Dynamics"]),
    ("hall", &["Reverb One", "ReVibe", "ReVibe II"]),
    ("space", &["Space"]),
    (
        "adjuster",
        &[
            "Time Adjuster",
            "TimeAdjuster",
            "Time Adjuster Short",
            "Time Adjuster Medium",
            "Time Adjuster Long",
        ],
    ),
    ("signal", &["Signal Generator"]),
    ("dither", &["Dither", "POW-r Dither", "POWr Dither"]),
    ("fold", &["Down Mixer"]),
    ("pitch", &["Pitch II", "Pitch"]),
    ("click", &["Click II", "Click", "TL Metro"]),
];
/// Codes decide first, then names of the makers behind the bundle.
fn expected(name: &str, maker: &str, product: &str) -> &'static str {
    if let Some(own) = STANDS_IN.iter().find(|p| (p.0, p.1) == (maker, product)) {
        return own.2;
    }
    let bundled = [PTX_MAKER, PTX_MAKER_MIXED, "Digi", "Wzoo", "BFD ", "TrLn"].contains(&maker);
    if bundled && name.eq_ignore_ascii_case(&format!("{PTX_MAKER_MIXED} Down Mixer")) {
        return "fold";
    }
    let same = |n: &&str| n.eq_ignore_ascii_case(name);
    let named = NAMED.iter().find(|(_, names)| names.iter().any(same));
    named.filter(|_| bundled).map_or("", |n| n.0)
}
/// A number or switch in a saved plug-in state, found by its name alone.
fn saved(state: &str, id: &str) -> Option<f64> {
    let byte = |n: usize| u8::from_str_radix(&state[n..n + 2], 16).unwrap();
    let state = (0..state.len()).step_by(2).map(byte).collect::<Vec<_>>();
    let mut name = id.as_bytes().to_vec();
    name.resize(id.len() + 4 - id.len() % 4, 0);
    let found = state.windows(name.len()).position(|w| w == name)?;
    let at = found + name.len();
    Some(if id.starts_with("d_") {
        f64::from_be_bytes(state.get(at..at + 8)?.try_into().unwrap())
    } else {
        i32::from_be_bytes(state.get(at..at + 4)?.try_into().unwrap()).into()
    })
}
/// What the first chunk with a code holds, and nothing of the chunk behind it.
fn within<'a>(state: &'a [u8], code: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 8;
    loop {
        let size = u32::from_be_bytes(state.get(at..at + 4)?.try_into().unwrap()) as usize;
        if size < 56 {
            return None;
        }
        let own = state.get(at..at.checked_add(size)?)?;
        if own[20..24] == *code {
            return Some(&own[56..]);
        }
        at += size;
    }
}
#[test]
fn a_short_chunk_describes_nothing() {
    let chunk = |code: &[u8; 4], data: &[u8]| {
        let size = (56 + data.len() as u32).to_be_bytes();
        [&size[..], &[0; 16], code, &[0; 32], data].concat()
    };
    let state = |chunks: &[Vec<u8>]| {
        let bytes = [&[0; 8][..], &chunks.concat(), &[0; 4]].concat();
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let words = |len: usize| {
        let mut data = vec![0; len];
        data.extend(b"Grand Piano.\0");
        data
    };
    assert_eq!(described(&state(&[chunk(b"Wzoo", &words(626))])), Some(6.));
    // The name is where it would be if the first chunk went on into the second.
    let next = chunk(b"midi", &words(626 - 500 - 56));
    for behind in [vec![], next] {
        let short = chunk(b"Wzoo", &[0; 500]);
        assert_eq!(described(&state(&[short, behind])), None);
    }
}
/// The sound that a saved description names, for the clear ones among them.
fn described(state: &str) -> Option<f64> {
    let byte = |n: usize| u8::from_str_radix(&state[n..n + 2], 16).unwrap();
    let state = (0..state.len()).step_by(2).map(byte).collect::<Vec<_>>();
    let until = |text: &[u8], ends: &[u8]| {
        let text = text.iter().take_while(|b| !ends.contains(b));
        text.map(|b| char::from(*b)).collect::<String>()
    };
    let text = match within(&state, b"Wzoo") {
        Some(data) => until(data.get(626..)?, b"\0."),
        None => {
            let (data, what) = (within(&state, b"juce")?, b"\"blob\":\"");
            let at = data.windows(what.len()).position(|w| w == what)? + what.len();
            until(&data[at..], b"\"").replace("_part1.blob", "")
        }
    };
    let sounds = [
        ("Piano", 6.),
        ("Bass", 4.),
        ("Vibraphone", 7.),
        ("Dulcimer", 5.),
        ("Pluck", 5.),
        ("Pad", 0.),
    ];
    sounds.iter().find(|s| text.ends_with(s.0)).map(|s| s.1)
}
/// The processor that plays, and the settings that change its character.
fn native(insert: &Value, wired: bool) {
    let identity = &insert["compatibility"];
    let product = identity["product"].as_str().unwrap();
    let maker = identity["manufacturer"].as_str().unwrap();
    let name = identity["name"].as_str().unwrap_or_default();
    let plugin = expected(name, maker, product);
    assert_eq!(insert["plugin"], plugin, "processor for {product}");
    let keyed = matches!(
        plugin,
        "strip" | "comp" | "procomp" | "gate" | "autopan" | "bus" | "expander"
    );
    let heard = insert["key"].is_string();
    assert_eq!(heard, keyed && wired, "key input of {product}");
    let set = |id: &str| insert["params"][id].as_f64();
    match (plugin, maker, product) {
        ("drive", "Digi", "BkOp") => assert_eq!(set("voice"), Some(1.), "voice of {product}"),
        ("opto", "BFD ", "LA3A") => assert_eq!(set("speed"), Some(1.), "speed of {product}"),
        _ => {}
    }
    let state = insert["original_state"].as_str().unwrap_or_default();
    if plugin == "layers"
        && let Some(sound) = described(state)
    {
        println!("sound {sound} as described for {product}");
        assert_eq!(set("a_sound").unwrap_or(0.), sound, "sound of {product}");
    }
    // Controls that mean the same on both sides, up to their unit.
    let same: &[(&str, &str, f64)] = match (plugin, maker, product) {
        ("bus", "Digi", "mpct") => &[
            ("d_sldC", "threshold", 1.),
            ("d_sld1", "attack", 1000.),
            ("d_sld3", "release", 1000.),
            ("d_sldD", "makeup", 1.),
        ],
        ("tape", "Digi", "TpSt") => &[("d_sld3", "noise", 1.)],
        ("amp", "Digi", "Elmk") => &[
            ("d_sld4", "gate_release", 1000.),
            ("d_sld7", "gain1", 1.),
            ("d_sldA", "treble", 1.),
            ("d_sldC", "bass", 1.),
        ],
        ("autopan", "TrLn", "APan") => &[("d_temp", "tempo", 1.), ("d_wdth", "width", 1.)],
        ("notestack", PTX_MAKER, "NtSt") => &[
            ("l_Note_Control_2_NoteOffset", "note_2_offset", 1.),
            ("l_Note_Control_4_Enabled", "note_4", 1.),
            ("l_Note_Control_9_Enabled", "note_9", 1.),
        ],
        ("pitchcontrol", PTX_MAKER, "PtCt") => &[("l_PitchTrans_Type_ID", "mode", 1.)],
        ("velocitycontrol", PTX_MAKER, "VlCr") => &[
            ("l_VelCtrl_Type_ID", "mode", 1.),
            ("l_VelSelByPitch_RangeMin_ID", "key_low", 1.),
            ("d_VelCtrl_Randomize_ID", "amount", 100.),
        ],
        _ => &[],
    };
    for &(id, control, scale) in same {
        let want = saved(state, id).map(|v| v * scale);
        let want = want.unwrap_or_else(|| panic!("{product} has no {id}"));
        // A control at rest is left out.
        let rest = brotools_engine::plugins::spec(plugin)
            .and_then(|s| s.params.iter().find(|p| p.id == control))
            .map(|p| f64::from(p.default));
        let got = set(control).or(rest).unwrap_or(f64::NAN);
        let close = (got - want).abs() <= 0.001 * want.abs().max(1.);
        assert!(close, "{control} of {product}: {got} is not {want}");
    }
    // One switch and frequency for each side, or one for both and a type.
    let filters: &[(_, _, _, Option<f64>)] = match (plugin, maker, product) {
        ("comp", "Digi", "dn3c") | ("gate", "Digi", "dn3e") => &[
            ("l_HiFE", "d_HiFF", "key_lp", None),
            ("l_LoFE", "d_LoFF", "key_hp", None),
        ],
        ("procomp", PTX_MAKER, "PrCm") => &[
            (
                "l_Sc Filter In/Out",
                "d_Sc Filter Frequency",
                "key_hp",
                Some(0.),
            ),
            (
                "l_Sc Filter In/Out",
                "d_Sc Filter Frequency",
                "key_lp",
                Some(1.),
            ),
        ],
        _ => &[],
    };
    for (on, freq, control, kind) in filters {
        let chosen = kind.is_none_or(|k| saved(state, "l_Sc Filter Type") == Some(k));
        let want = saved(state, freq).filter(|_| chosen && saved(state, on) == Some(1.));
        let want = want.map(|hz| hz.clamp(20.01, 19_999.));
        let got = set(control);
        let close = match (want, got) {
            // At either end of its range the filter would be off.
            (Some(a), Some(b)) => b > 20. && b < 20_000. && (a - b).abs() <= 0.001 * a,
            (None, None) => true,
            _ => false,
        };
        assert!(close, "{control} of {product}: {got:?} is not {want:?}");
    }
}
/// The converted strip that has to hold these inserts, taken off the list.
fn behind_fader<'a>(
    strip: &Strip,
    home: &'a Value,
    order: &mut impl Iterator<Item = &'a Value>,
) -> &'a Value {
    let still = |points: &Points| points[..] == [(0., 0)];
    let resting = strip.on && still(&strip.main.volume) && still(&strip.main.mute);
    if home["routing"]["master"].is_object() {
        assert!(strip.kind == Kind::Master);
        return home;
    }
    if strip.kind != Kind::Master || strip.inserts.is_empty() || resting {
        return home;
    }
    // Inserts of a master sit behind its fader, so the fader's own rack stays empty.
    assert!(
        rack(home).is_empty(),
        "inserts of {} ahead of its fader",
        strip.name
    );
    let after = order.next().expect("no strip for the inserts of a master");
    assert_eq!(home["routing"]["output"], after["name"]);
    after
}

/// Everything about a connection that can move.
fn lines(feed: &Feed) -> impl Iterator<Item = &Points> {
    let sides = feed.pan.iter().flat_map(|(l, r)| [l].into_iter().chain(r));
    [&feed.volume, &feed.mute].into_iter().chain(sides)
}

pub fn levels(s: &Source, doc: &Value, report: &Value, counts: &mut Counts) {
    let warnings = list(report, "warnings");
    if s.top(0x2624).is_none() || s.top(0x2519).is_none() {
        return;
    }
    let refused = |w: &Value| w.get("mixer_not_applied").is_some();
    assert!(!warnings.iter().any(refused), "the mixer was refused");
    let desk = Desk::read(s);
    let told = warnings.iter().flat_map(|w| list(w, "inputs_from_plugins"));
    assert!(
        told.eq(desk.foreign.iter().map(String::as_str)),
        "aux inputs"
    );
    let tracks = list(doc, "tracks");
    let buses = tracks.iter().enumerate().filter(|(_, t)| auxiliary(t));
    let project = Project {
        tracks,
        buses: buses
            .map(|(n, t)| (t["name"].as_str().unwrap(), n))
            .collect(),
    };
    let index = |t: &Value| tracks.iter().position(|x| std::ptr::eq(x, t)).unwrap();
    let widths = s.rows(0x1015, 0x1014).into_iter();
    let mut widths = widths.map(|(a, _)| s.u32(s.text(a).1 + 1) as usize);
    let feeds = [Kind::Auxiliary, Kind::Master];
    let shared = feeds
        .iter()
        .flat_map(|k| desk.active(*k))
        .flat_map(|(_, s)| s.sends.iter().chain([&s.main]));
    let shared = shared.collect::<Vec<_>>();
    // Converted strips follow the source order, so racks compare in place.
    let mut order = tracks.iter();
    let mut taps = BTreeSet::new();
    let mut all = Vec::new();
    for strip in &desk.strips {
        let home = order.next().expect("a strip is missing");
        let width = match strip.kind {
            Kind::Audio => widths.next().unwrap(),
            _ => 1,
        };
        let group = matches!(strip.kind, Kind::Auxiliary | Kind::Master) || width > 1;
        assert_eq!(auxiliary(home), group, "strip order at {}", strip.name);
        let instrument = strip.kind == Kind::Instrument;
        assert_eq!(home.get("midi").is_some(), instrument, "{}", strip.name);
        let mut sources = Vec::new();
        for side in (0..width).filter(|_| width > 1) {
            let lane = order.next().expect("a lane is missing");
            assert!(
                !auxiliary(lane) && rack(lane).is_empty(),
                "lanes of {}",
                strip.name
            );
            assert_eq!(lane["routing"]["output"], home["name"]);
            let into = [[1., 0.], [0., 1.], [1., 1.]][side.min(2)];
            sources.push((lane, into, [1.; 2]));
        }
        let sends = list(&home["routing"], "sends");
        let holders = sends.iter().chain([home]);
        let drawn = holders
            .flat_map(|h| ["gain_points", "mute_points", "pan_points"].map(|key| list(h, key)));
        let drawn = drawn.collect::<Vec<_>>();
        let home = behind_fader(strip, home, &mut order);
        assert_eq!(rack(home), strip.inserts, "inserts of {}", strip.name);
        *counts.entry("inserts").or_default() += strip.inserts.len();
        *counts.entry("strips").or_default() += 1;
        match strip.kind {
            // Mono recordings reach both inputs of a track.
            Kind::Audio if width == 1 => sources.push((home, [1.; 2], [1.; 2])),
            Kind::Instrument => {
                sources.extend([[1., 0.], [0., 1.]].map(|x| (home, x, x)));
            }
            _ => {}
        }
        for (insert, tap) in list(home, "inserts").iter().zip(&strip.keys) {
            native(insert, tap.is_some());
            let (Some(tap), Some(name)) = (tap, insert["key"].as_str()) else {
                continue;
            };
            *counts.entry("keys").or_default() += 1;
            let named = |t: &Value| t["name"] == name;
            let goal = tracks.iter().position(named).expect("a key has no source");
            taps.insert((*tap, goal));
        }
        let mut moments = BTreeSet::from([0, 48_000, 3_000_001]);
        for line in shared
            .iter()
            .copied()
            .chain([&strip.main])
            .chain(&strip.sends)
            .flat_map(lines)
        {
            for (at, _) in line.iter().step_by((line.len() / 40).max(1)) {
                moments.extend([-1, 0, 1, 997].map(|n| *at as i64 + n));
            }
            for pair in line.windows(2).step_by((line.len() / 40).max(1)) {
                let [from, to] = [pair[0].0, pair[1].0].map(|at| at as i64);
                moments.extend([from + (to - from) / 3, from + (to - from) / 2]);
            }
        }
        // The project draws ramps with points of its own, which count too.
        for line in drawn {
            for point in line.iter().step_by((line.len() / 40).max(1)) {
                moments.insert(point["frame"].as_i64().unwrap() + 3);
            }
        }
        moments.retain(|&m| m >= 0);
        for &(track, into, pair) in &sources {
            for at in moments.iter().map(|&m| m as f64) {
                let want = desk.run(strip, into, at, 0);
                let got = project.run(index(track), pair, at, None, 0);
                for (a, b) in want.into_iter().zip(got) {
                    let close = (a - b).abs() <= 0.004 * a.max(b) + 2e-4;
                    assert!(close, "{}: level {b} is not {a} at {at}", strip.name);
                    *counts.entry("levels").or_default() += 1;
                }
            }
        }
        let heard = sources.into_iter();
        let moments = std::rc::Rc::new(moments);
        all.extend(heard.map(|(t, into, pair)| (strip, index(t), into, pair, moments.clone())));
    }
    // What a detector hears never reaches the speakers, so follow it there.
    for (tap, goal) in taps {
        let desk = desk.listening(tap);
        for (strip, track, into, pair, moments) in &all {
            for at in moments.iter().map(|&m| m as f64) {
                let want = desk.run(strip, *into, at, 0);
                let got = project.run(*track, *pair, at, Some(goal), 0);
                for (a, b) in want.into_iter().zip(got) {
                    let close = (a - b).abs() <= 0.004 * a.max(b) + 2e-4;
                    assert!(close, "{}: a key hears {b}, not {a}", strip.name);
                }
            }
        }
    }
    // Whatever is left are helpers, and playlists the session keeps aside.
    for t in order {
        assert!(rack(t).is_empty(), "stray inserts on {}", t["name"]);
        let quiet = auxiliary(t) || t["mute"] == true || t["name"] == "Tempo";
        assert!(quiet, "alternate playlist {} is audible", t["name"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn master(volume: i32, on: bool) -> Strip {
        let main = Feed {
            to: vec![],
            post: true,
            follows: false,
            pan: None,
            volume: vec![(0., volume)],
            mute: vec![(0., 0)],
        };
        Strip {
            kind: Kind::Master,
            name: "Top".into(),
            on,
            mono: false,
            input: None,
            main,
            sends: vec![],
            inserts: rack(&json!({"inserts":[{}]})),
            keys: vec![None],
        }
    }
    fn fader(inserts: Value) -> Value {
        json!({"name":"Top","inserts":inserts,"routing":{"output":"Top inserts"}})
    }
    #[test]
    fn names_and_codes_lead_to_the_same_processor_twice() {
        use brotools_engine::plugins::{Identity, Insert};
        let plugin = |name: &str, maker: &str, product: &str| {
            Insert::standing_in(Identity {
                name: name.into(),
                manufacturer: maker.into(),
                product: product.into(),
                ..Default::default()
            })
            .plugin
        };
        let mut cases = vec![
            ("cLiCk iI", "Digi", "????"),
            ("Click", "Digi", "LA3A"),
            ("Click", "BFD ", "LA3A"),
            ("Click", "Else", "????"),
            ("Mystery", "Digi", "????"),
            // The engine folds the case of plain letters alone.
            ("Clic\u{212a}", "Digi", "????"),
        ];
        cases.extend(STANDS_IN.iter().map(|p| ("any", p.0, p.1)));
        let names = NAMED.iter().flat_map(|n| n.1);
        cases.extend(names.map(|n| (*n, "Wzoo", "????")));
        for (name, maker, product) in cases {
            let want = expected(name, maker, product);
            assert_eq!(
                plugin(name, maker, product),
                want,
                "{name} {maker} {product}"
            );
        }
        assert_eq!(plugin("cLiCk iI", "Digi", "????"), "click");
        assert_eq!(plugin("Click", "BFD ", "LA3A"), "opto");
        assert_eq!(plugin("Clic\u{212a}", "Digi", "????"), "");
        // Another maker's codes bring none of our expectations along.
        for product in [
            "mpct", "TpSt", "Elmk", "APan", "NtSt", "PtCt", "VlCr", "dn3c", "PrCm",
        ] {
            let identity = json!({"name":"Click","manufacturer":"Wzoo","product":product});
            native(
                &json!({"plugin":"click","params":{},"compatibility":identity}),
                false,
            );
        }
    }
    #[test]
    fn a_moved_or_inactive_master_needs_its_inserts_behind_it() {
        let (top, after) = (
            fader(json!([])),
            json!({"name":"Top inserts","inserts":[{}]}),
        );
        for strip in [master(-60, true), master(0, false)] {
            let found = behind_fader(&strip, &top, &mut [&after].into_iter());
            assert!(std::ptr::eq(found, &after));
        }
        let top = fader(json!([{}]));
        let found = behind_fader(&master(0, true), &top, &mut std::iter::empty());
        assert!(std::ptr::eq(found, &top));
    }
    #[test]
    fn a_master_controls_a_path_without_channels_by_its_identity() {
        let bare = [7; 8];
        let mut track = master(0, true);
        track.kind = Kind::Audio;
        track.main.to = vec![bare];
        let mut desk = Desk {
            paths: [(bare, vec![])].into(),
            ..Default::default()
        };
        assert_eq!(desk.owner(&bare, None), None);
        assert_eq!(desk.run(&track, [1.; 2], 0., 0), [0.; 2]);
        let mut top = master(-60, true);
        top.main.to = vec![bare];
        desk.strips.push(top);
        assert_eq!(desk.owner(&bare, None), Some(0));
        assert_eq!(desk.run(&track, [1.; 2], 0., 0), [0.; 2]);
    }
    #[test]
    #[should_panic(expected = "ahead of its fader")]
    fn inserts_ahead_of_a_moved_master_are_refused() {
        let (top, after) = (fader(json!([{}])), json!({"name":"Top inserts"}));
        behind_fader(&master(-60, true), &top, &mut [&after].into_iter());
    }
}
