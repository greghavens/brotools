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
    pan: Pan,
    volume: Points,
    mute: Points,
}
struct Strip {
    kind: Kind,
    name: String,
    on: bool,
    mono: bool,
    input: Option<Id>,
    main: Feed,
    sends: Vec<Feed>,
    inserts: Vec<Plugin>,
}
#[derive(PartialEq, Debug)]
struct Plugin {
    name: String,
    maker: String,
    product: String,
    bypass: bool,
    state: String,
}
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
    let place = |p: u64| s.frame(if ticks { p | MUSICAL } else { p }).max(0.);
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
        let listed = sides.next().is_some_and(|x| !s.kids(x, 0x260a).is_empty());
        listed.then(|| f64::from(s.i32(values + at)) / 100.)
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
            let (_, key) = s.kids(core, 0x260e)[0];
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
            Plugin {
                name,
                maker,
                product,
                bypass: bypass || s.d[key] == 0,
                state: state.iter().map(|b| format!("{b:02x}")).collect(),
            }
        });
        let inserts = inserts.collect();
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
            let tenths = f64::from(x) + f64::from(y - x) * part;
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
            pan: main.pan,
            level,
            pair,
        };
        let mut out = self.deliver(&main.to, &signal, at, depth);
        // A mute that never moves also silences the sends ahead of the fader.
        let open = main.mute.len() > 1 || main.mute[0].1 == 0;
        for send in &strip.sends {
            signal.pan = if send.follows { main.pan } else { send.pan };
            signal.level = match (send.mute[0].1, send.post) {
                (0, true) => level,
                (0, false) if open => 1.,
                _ => 0.,
            } * ratio(f64::from(send.volume[0].1));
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
    fn run(&self, index: usize, pair: Pair, at: f64, depth: usize) -> Pair {
        assert!(depth < 60, "feedback in the project");
        let t = &self.tracks[index];
        if t["mute"] == true {
            return [0.; 2];
        }
        let number = |v: &Value| v.as_f64().unwrap();
        let pan = |v: &Value| {
            let right = v["right"].as_f64();
            v.is_object()
                .then(|| (Some((number(&v["left"]), right)), number(&v["center"])))
        };
        let level = number(&t["gain"]) * curve(list(t, "gain_points"), at);
        let balance = number(&t["balance"]);
        let placed = match pan(&t["pan"]) {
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
            Some(bus) => self.run(self.buses[bus], placed, at, depth + 1),
            None => placed,
        };
        for send in list(route, "sends") {
            let pre = send["pre_fader"] == true;
            let into = match pan(&send["pan"]) {
                Some((pan, center)) => {
                    let level = if pre { 1. } else { level };
                    spread(pair, pan, center).map(|x| x * level)
                }
                None if pre => pair,
                None => placed,
            };
            let into = into.map(|x| x * number(&send["gain"]));
            let bus = self.buses[send["bus"].as_str().unwrap()];
            add(&mut out, self.run(bus, into, at, depth + 1));
        }
        out
    }
}
fn curve(points: &[Value], at: f64) -> f64 {
    let frame = |p: &Value| p["frame"].as_f64().unwrap();
    let gain = |p: &Value| p["gain"].as_f64().unwrap();
    let after = points.partition_point(|p| frame(p) <= at);
    let Some(a) = after.checked_sub(1).map(|n| &points[n]) else {
        return points.first().map_or(1., gain);
    };
    match points.get(after) {
        Some(b) if a["step"] != true => {
            let part = (at - frame(a)) / (frame(b) - frame(a));
            gain(a) + (gain(b) - gain(a)) * part
        }
        _ => gain(a),
    }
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
/// The converted strip that has to hold these inserts, taken off the list.
fn behind_fader<'a>(
    strip: &Strip,
    home: &'a Value,
    order: &mut impl Iterator<Item = &'a Value>,
) -> &'a Value {
    let still = |points: &Points| points[..] == [(0., 0)];
    let resting = strip.on && still(&strip.main.volume) && still(&strip.main.mute);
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

pub fn levels(s: &Source, doc: &Value, report: &Value, counts: &mut Counts) {
    let warnings = list(report, "warnings");
    let refused = warnings
        .iter()
        .any(|w| w.get("mixer_not_applied").is_some());
    if refused || s.top(0x2624).is_none() || s.top(0x2519).is_none() {
        return;
    }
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
        .map(|(_, s)| &s.main);
    let shared = shared.collect::<Vec<_>>();
    // Converted strips follow the source order, so racks compare in place.
    let mut order = tracks.iter();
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
        let drawn = list(home, "gain_points");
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
        let mut moments = BTreeSet::from([0, 48_000, 3_000_001]);
        for line in shared
            .iter()
            .chain([&&strip.main])
            .flat_map(|f| [&f.volume, &f.mute])
        {
            for (at, _) in line.iter().step_by((line.len() / 40).max(1)) {
                // Steps are one sample wide, so stay clear of their edges.
                moments.extend([3, 997].map(|n| at.round() as i64 + n));
            }
        }
        // The project draws ramps with points of its own, which count too.
        for point in drawn.iter().step_by((drawn.len() / 40).max(1)) {
            moments.insert(point["frame"].as_i64().unwrap() + 3);
        }
        moments.retain(|&m| {
            let mut edges = strip.main.volume.iter();
            m == 0 || edges.all(|p| (p.0 - m as f64).abs() > 2.)
        });
        for (track, into, pair) in sources {
            for at in moments.iter().map(|&m| m as f64) {
                let want = desk.run(strip, into, at, 0);
                let got = project.run(index(track), pair, at, 0);
                for (a, b) in want.into_iter().zip(got) {
                    let close = (a - b).abs() <= 0.004 * a.max(b) + 2e-4;
                    assert!(close, "{}: level {b} is not {a} at {at}", strip.name);
                    *counts.entry("levels").or_default() += 1;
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
        }
    }
    fn fader(inserts: Value) -> Value {
        json!({"name":"Top","inserts":inserts,"routing":{"output":"Top inserts"}})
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
