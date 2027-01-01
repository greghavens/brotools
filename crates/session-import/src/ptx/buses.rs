//! Aux Inputs, buses, outputs and sends of a new session. All of it is laid out as real
//! sessions have it, byte for byte. What was not seen in one is not written.
use super::{
    Clock, Place, add,
    desk::CENTER,
    document::Document,
    lanes,
    mixer::{Id, Kind, Strip, TAG},
    save,
    tree::{self, Node, Part},
};
use brotools_engine::{Pan, Result, Send, Session, Track, sha256};
use std::{collections::BTreeSet, path::Path};

const TRACKS: u16 = 0x2624;
const AUX: u16 = 0x261e;
const BODY: u16 = 0x261b;
const FEED: u16 = 0x260d;
const TO: u16 = 0x260e;
/// How many sends a strip has room for.
const SENDS: usize = 10;
/// The pan of a control that leaves both sides in place.
const WIDE: [i32; 2] = [-100, 100];

/// A bus or the main output, and where it is in the list that strips go by.
#[derive(Clone)]
pub(super) struct Bus {
    pub row: u16,
    pub id: Id,
    pub name: String,
}
pub(super) fn node(kind: u16, version: u16, parts: Vec<Part>) -> Node {
    let mut out = Node::new(kind, version, vec![]);
    out.parts = parts;
    out
}
pub(super) fn bytes(all: impl Into<Vec<u8>>) -> Part {
    Part::Bytes(all.into())
}
pub(super) fn text(name: &str) -> Vec<u8> {
    [&(name.len() as u32).to_le_bytes()[..], name.as_bytes()].concat()
}
fn tagged(id: &Id) -> Vec<u8> {
    [&TAG.to_le_bytes()[..], id].concat()
}

/// A lane that rests at this value.
pub(super) fn lane(value: i32, musical: bool) -> Node {
    let mut out = vec![1, 0x46, 1, 0, 20, 0, 0, 0, u8::from(musical), 0];
    out.extend([1, 0, 0, 0, 2, 0, 0, 0]);
    let first = if musical {
        super::document::TICK_ORIGIN
    } else {
        0
    };
    out.extend(first.to_le_bytes());
    out.extend((value as i16).to_le_bytes());
    out.extend([0; 2]);
    Node::new(0x260a, 1, out)
}
/// Where the output of a strip or a send leads.
pub(super) fn to(bus: &Bus) -> Node {
    let mut out = bus.row.to_le_bytes().to_vec();
    out.extend([1, 1, 0, 0, 0, 0]);
    out.extend(tagged(&bus.id));
    out.extend([0; 16]);
    out.extend(text(&bus.name));
    out.extend([1, 1]);
    out.extend([0xff; 8]);
    out.push(0);
    out.extend([0xff; 4]);
    out.extend([0, 12, 1, 0]);
    Node::new(TO, 9, out)
}
/// How a send leaves its strip.
#[derive(Clone, Copy)]
pub(super) struct Way {
    pub post: bool,
    /// It takes the pan of the strip.
    pub follows: bool,
    pub stereo: bool,
    pub musical: bool,
}
/// A main output or a send at 0 dB, with both sides in place.
pub(super) fn feed(bus: &Bus, way: Way) -> Node {
    let mut values = vec![0; 271];
    for at in [0, 86] {
        if way.stereo {
            values[at + 13..at + 17].copy_from_slice(&WIDE[0].to_le_bytes());
            values[at + 41..at + 45].copy_from_slice(&WIDE[1].to_le_bytes());
        }
    }
    (values[0], values[78]) = (u8::from(way.post), u8::from(way.follows));
    values.extend([50u32.to_le_bytes(); 2].concat());
    let rest = |value| Part::Node(lane(value, way.musical));
    let side = |value: Option<i32>| {
        let own = value.map(|v| vec![bytes([1]), rest(v)]);
        let size = if own.is_some() { 13 } else { 14 };
        let mut parts = own.unwrap_or_default();
        parts.push(bytes(vec![0; size]));
        Part::Node(node(0x260c, 2, parts))
    };
    let [left, right] = match way.stereo {
        true => WIDE.map(Some),
        false => [Some(0), None],
    };
    let parts = vec![
        Part::Node(Node::new(0x1029, 13, values)),
        bytes([1, 0]),
        Part::Node(to(bus)),
        bytes([1]),
        rest(0),
        bytes([1]),
        rest(0),
        bytes([0]),
        side(left),
        side(right),
        bytes([1]),
        rest(0),
        bytes([0; 8]),
    ];
    node(FEED, 5, parts)
}
/// A stereo Aux Input without inserts and sends. `place` is that of its track, from 1,
/// and `first` the first of ten numbers that only its sends have.
pub(super) fn aux(
    (name, id): (&str, &Id),
    (place, first): (u32, u32),
    ids: &[[u8; 16]; SENDS],
    [input, output]: [&Bus; 2],
) -> Node {
    let own = tagged(id);
    let mut head = text(name);
    head.extend([1, 0, 1, 0, 0, 0, 0]);
    head.extend(&own);
    head.extend([0; 4]);
    head.extend(&own);
    head.extend([0, 0, 0, 0, 0, 0, 0, 0, 1]);
    head.extend([0; 36]);
    let tail = [&[0; 4][..], &own, &[0; 2]].concat();
    let title = vec![
        bytes(head),
        Part::Node(Node::new(0x4301, 1, vec![0; 32])),
        bytes(tail),
    ];
    let title = vec![
        Part::Node(node(0x2619, 9, title)),
        bytes([0, 1, 0, 0, 0, 1, 0]),
    ];
    let empty = || {
        let inner = Part::Node(node(0x2626, 1, vec![]));
        Part::Node(node(0x2625, 1, vec![inner]))
    };
    let slots = [bytes([11, 0])].into_iter();
    let slots = slots.chain((0..11).map(|_| empty())).collect();
    let way = Way {
        post: true,
        follows: false,
        stereo: true,
        musical: true,
    };
    let mut rest = vec![0, 0, 1, 1, 10, 0];
    rest.extend((first..).take(SENDS).flat_map(u32::to_le_bytes));
    rest.extend([0, 0, 0, 0, 8, 0, 0, 0, 0]);
    rest.extend(text(&input.name));
    rest.extend([0; 4]);
    rest.extend(tagged(&input.id));
    rest.extend([0, 2, 0, 0, 0, 0, 0]);
    rest.extend([0xff, 0xff, 0xff, 0xff, 0, 0xff, 0x7f, 10, 0]);
    rest.extend(ids.concat());
    rest.extend([0, 1, 0, 0, 1, 0, 1]);
    rest.extend([0; 20]);
    let [low, high] = input.row.to_le_bytes();
    let body = vec![
        Part::Node(node(0x102d, 3, title)),
        bytes([1, low, high, 1]),
        Part::Node(node(0x2627, 1, slots)),
        Part::Node(feed(output, way)),
        bytes(rest),
    ];
    node(
        AUX,
        1,
        vec![Part::Node(node(BODY, 13, body)), Part::Node(view(place))],
    )
}
/// How its track shows in the Edit window, without a color and comments.
fn view(place: u32) -> Node {
    let none = || Part::Node(node(0x2037, 1, vec![]));
    let one = || Part::Node(node(0x203b, 1, vec![none(), bytes([1, 0, 0, 0])]));
    let other = || Part::Node(node(0x2038, 1, vec![none(), bytes([0])]));
    let mut own = vec![0, 1, 0, 1, 0, 0, 36, 0, 0, 0, 0, 0, 0];
    own.extend(0.5f64.to_le_bytes());
    own.extend([0, 2, 0xfe, 0xff, 1, 0, 0xd4, 0x30, 0, 0, 1, 43, 0, 0, 0, 3]);
    own.extend([0, 0, 0, 0xd4, 0x30]);
    own.extend([0; 11]);
    own.extend([7, 0, 0, 0, 0, 0, 0, 0, 1]);
    let inner = vec![
        bytes([0]),
        one(),
        bytes([
            0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff,
        ]),
        one(),
    ];
    let lines = vec![
        one(),
        bytes(own),
        Part::Node(Node::new(0x2434, 1, vec![4, 0, 0, 0, 0, 0, 0, 60, 0])),
        bytes(place.to_le_bytes()),
        one(),
        bytes([0, 1, 0, 0, 0]),
        Part::Node(node(0x2580, 3, inner)),
        bytes([0; 8]),
    ];
    let all = vec![
        Part::Node(node(0x2015, 21, lines)),
        bytes([1, 0]),
        one(),
        bytes([19, 0, 0, 0xd4, 0x30, 0, 23, 0, 0xff, 0xff, 0xff, 0xff]),
        other(),
        bytes([2, 0, 0, 0]),
        one(),
        other(),
    ];
    node(0x200d, 1, vec![Part::Node(node(0x200a, 10, all))])
}

/// The row of a stereo bus in the list that the mixer has of all paths. `first` is the
/// left one of its channels.
pub(super) fn path(name: &str, id: &Id, first: u16) -> Node {
    let mut head = channels(name, first);
    head.extend([1, 0, 0, 0, 0, 0]);
    head.extend(tagged(id));
    head.extend([0; 16]);
    let tail = [
        0xff, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0,
        0, 0xfe, 0xff,
    ];
    let real = Part::Node(Node::new(0x2601, 1, vec![0; 4]));
    node(0x2602, 14, vec![bytes(head), real, bytes(tail)])
}
fn channels(name: &str, first: u16) -> Vec<u8> {
    let mut out = vec![2, 1];
    out.extend(text(name));
    out.extend(2u32.to_le_bytes());
    out.extend(first.to_le_bytes());
    out.extend((first + 1).to_le_bytes());
    out.extend([0xff; 2]);
    out
}
/// Its row in the list that numbers all paths.
pub(super) fn listed(name: &str, id: &Id, first: u16) -> Node {
    let mut out = channels(name, first);
    out.extend([1, 0, 0, 0, 0]);
    out.extend(tagged(id));
    out.extend([0, 0, 0, 0xff, 0xff, 0]);
    out.extend(text(name));
    out.extend([1, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
    out.extend(text(name));
    out.extend([1, 2, 0, 0, 0]);
    out.extend(first.to_le_bytes());
    out.extend((first + 1).to_le_bytes());
    out.extend([0xfe, 0xff]);
    Node::new(0x1021, 16, out)
}

/// The list that numbers all paths. Each is in there twice, one list after the other.
pub(super) fn numbered(rows: Vec<Node>) -> Result<Node> {
    let count = u32::try_from(rows.len())?.to_le_bytes();
    let rows = rows.into_iter().map(Part::Node).collect::<Vec<_>>();
    let list = [
        vec![bytes(count)],
        rows.clone(),
        vec![bytes([&[0; 4][..], &count].concat())],
        rows,
    ];
    Ok(node(0x1022, 3, list.concat()))
}

fn strips(doc: &Document) -> Result<&[Strip]> {
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    Ok(&mixer.ok_or("the file has no mixer")?.strips)
}
fn hashed<const N: usize>(seed: &str) -> [u8; N] {
    let hash = sha256(seed.as_bytes());
    std::array::from_fn(|n| u8::from_str_radix(&hash[2 * n..2 * n + 2], 16).unwrap_or_default())
}
/// The document with an Aux Input for each of these names, and its bus if it has one, in
/// place of the one that it was made with. Their names still have to be written. Returns where their
/// strips are, and every bus with the main output first.
pub(super) fn places(
    raw: &[u8],
    names: &[(String, bool)],
    now: &Session,
) -> Result<(Vec<u8>, Vec<usize>, Vec<Bus>)> {
    let opened = sha256(raw);
    let doc = Document::decode(raw)?;
    let blank = strips(&doc)?.iter().position(|s| s.kind == Kind::Auxiliary);
    let blank = blank.ok_or("there is no Aux Input to go by")?;
    let mut out = raw.to_vec();
    for n in 1..names.len() {
        let doc = Document::decode(&out)?;
        let seed = sha256(format!("{opened} aux {n}").as_bytes());
        out = add::placed(&out, &doc, blank, &seed, now)?;
    }
    let doc = Document::decode(&out)?;
    let all = strips(&doc)?;
    let own = (0..all.len()).filter(|n| all[*n].kind == Kind::Auxiliary);
    let own = own.collect::<Vec<_>>();
    let mixer = doc
        .mixer
        .iter()
        .flatten()
        .next()
        .ok_or("the file has no mixer")?;
    let main = all.iter().flat_map(|s| &s.main).flat_map(|m| &m.to).next();
    let main = main.ok_or("the file has no main output")?;
    let main = (main.name.clone(), main.id);
    let mut buses = vec![Bus {
        row: 0,
        id: main.1,
        name: main.0,
    }];
    let highest = mixer.paths.values().flat_map(|p| &p.channels).max();
    let mut next = highest.copied().unwrap_or(0) + 1;
    let mut tree = tree::Document::read(&out)?;
    let mut rows = vec![listed(&buses[0].name, &buses[0].id, 1)];
    let mut paths = vec![];
    let mut used = mixer.paths.keys().copied().collect::<BTreeSet<_>>();
    used.extend([main.1, Id::default()]);
    for (name, _) in names.iter().filter(|n| n.1) {
        // In aux(), the ID is followed by 00 02 00 00 00 00 00. An ID
        // ending in 5A xx makes those nine bytes look like a block header.
        // Keep the original ID when possible. Only new buses get IDs here.
        let seed = format!("{opened} bus {name}");
        let alternatives =
            (1..=32).map(|n| hashed::<8>(&format!("{opened} alternate bus {n} {name}")));
        let id = std::iter::once(hashed(&seed))
            .chain(alternatives)
            .find(|id| id[6] != 0x5a && used.insert(*id))
            .ok_or("could not assign a distinct bus identifier")?;
        let bus = Bus {
            row: u16::try_from(buses.len())?,
            id,
            name: name.clone(),
        };
        rows.push(listed(name, &bus.id, next));
        paths.push(path(name, &bus.id, next));
        next = next.checked_add(2).ok_or("there are too many buses")?;
        buses.push(bus);
    }
    tree.table(0x2603)?.refill(0, 0x2602, paths, false)?;
    *tree.table(0x1022)? = numbered(rows)?;
    let ids = doc
        .mixer
        .iter()
        .flatten()
        .flat_map(|m| &m.strips)
        .map(|s| s.id);
    let ids = ids.collect::<Vec<_>>();
    // The numbers of their sends go on behind those of all strips there are.
    let mut first = 1_000;
    let none = Bus {
        row: u16::MAX,
        id: Id::default(),
        name: String::new(),
    };
    let mut with = buses[1..].iter().peekable();
    for ((n, name), &at) in (0..).zip(names).zip(&own) {
        let bus = with.next_if(|_| name.1).unwrap_or(&none);
        let sends = std::array::from_fn(|k| {
            let mut id = hashed::<16>(&format!("{opened} aux {n} send {k}"));
            (id[6], id[8]) = (id[6] & 15 | 0x40, id[8] & 63 | 0x80);
            id
        });
        let place = (u32::try_from(at + 1)?, first);
        let strip = aux((&all[at].name, &ids[at]), place, &sends, [bus, &buses[0]]);
        let row = tree.table(TRACKS)?.nodes().nth(at);
        *row.ok_or("a strip is missing")? = strip;
        first += SENDS as u32;
    }
    Ok((tree.write()?, own, buses))
}

/// Where a track leads, by the name of its strip in the file.
pub(super) struct Lead {
    pub strip: String,
    /// None is the main output.
    pub output: Option<String>,
    pub sends: Vec<Send>,
}
/// The pan with the level in the center that the format has, and how much louder it was.
/// None if that is not the same for both sides, or changes as it moves.
fn centered(pan: Pan, rests: bool) -> Option<(f32, Pan)> {
    let new = Pan {
        center: CENTER,
        ..pan
    };
    if pan.center == CENTER {
        return Some((1., new));
    }
    let sides = |p: Pan| p.spread().concat();
    let both = sides(pan).into_iter().zip(sides(new));
    let more = both.filter(|b| b.0.max(b.1) > 1e-3).map(|(a, b)| a / b);
    let more = more.collect::<Vec<_>>();
    let first = *more.first()?;
    let even = more.iter().all(|m| (m / first - 1.).abs() < 1e-3);
    (rests && even).then_some((first, new))
}
/// A send as a track, which has the same controls.
fn level(send: &Send, stereo: bool) -> Option<Track> {
    let mut out = super::track(String::new(), 0., vec![]);
    (out.gain, out.mute) = (send.gain, send.mute);
    let center = CENTER;
    out.pan = match (send.pan, stereo) {
        (Some(pan), _) if pan.right.is_some() == stereo => {
            let (more, pan) = centered(pan, send.pan_points.is_empty())?;
            out.gain *= more;
            Some(pan)
        }
        (Some(_), _) => return None,
        // It follows the strip, or leaves both sides in place ahead of the fader.
        (None, true) => Some(Pan {
            left: -1.,
            right: Some(1.),
            center,
        }),
        (None, false) => {
            if send.pre_fader {
                // A pan in the center makes it quieter.
                out.gain *= 10f32.powf(-center / 20.);
            }
            Some(Pan {
                left: 0.,
                right: None,
                center,
            })
        }
    };
    (out.gain_points, out.mute_points) = (send.gain_points.clone(), send.mute_points.clone());
    out.pan_points = send.pan_points.clone();
    let plain = send.surround.is_none() && out.gain >= 0. && save::tenths(out.gain).is_some();
    plain.then_some(out)
}
fn follows(send: &Send) -> bool {
    send.pan.is_none() && !send.pre_fader
}
/// Whether this is what a file has for it, as far as the format goes.
fn same(own: &Send, file: &Send, stereo: bool) -> bool {
    let (Some(a), Some(b)) = (level(own, stereo), level(file, stereo)) else {
        return false;
    };
    let heard = match a.gain_points.is_empty() && b.gain_points.is_empty() {
        true => save::tenths(a.gain) == save::tenths(b.gain),
        false => lanes::alike(&a, &b),
    };
    let near = |x: Option<Pan>, y: Option<Pan>| {
        let sides = |p: Option<Pan>| p.map(|p| [p.left, p.right.unwrap_or(0.)]);
        let (x, y) = (sides(x).unwrap_or_default(), sides(y).unwrap_or_default());
        x.iter().zip(y).all(|(x, y)| (x - y).abs() <= 0.0051)
    };
    own.pre_fader == file.pre_fader
        && follows(own) == follows(file)
        && heard
        && lanes::switches(&a) == lanes::switches(&b)
        && match a.pan_points.is_empty() && b.pan_points.is_empty() {
            true => near(a.pan, b.pan),
            false => lanes::alike_pans(&a, &b),
        }
}
/// Puts outputs and sends into the document. All buses are in there, so nothing leads
/// nowhere.
fn lead(raw: &[u8], leads: &[Lead], buses: &[Bus]) -> Result<Vec<u8>> {
    let doc = Document::decode(raw)?;
    let all = strips(&doc)?;
    let clock = Clock::new(doc.rate, &doc.tempos);
    let bus = |name: Option<&String>| match name {
        None => buses.first(),
        Some(name) => buses[1..].iter().find(|b| b.name == *name),
    };
    let mut tree = tree::Document::read(raw)?;
    let place = |lead: &Lead| {
        let mut own = all.iter().enumerate().filter(|(_, s)| s.name == lead.strip);
        match (own.next(), own.next()) {
            (Some((n, strip)), None) => Ok((n, strip)),
            _ => Err("a strip has no name of its own"),
        }
    };
    for lead in leads {
        let (n, strip) = place(lead)?;
        let row = tree
            .table(TRACKS)?
            .nodes()
            .nth(n)
            .ok_or("a strip is missing")?;
        let body = row.child(BODY)?;
        let out = bus(lead.output.as_ref()).ok_or("a bus is missing")?;
        *body.child(FEED)?.child(TO)? = to(out);
        let main = body.parts.iter().position(|p| p.is(FEED));
        let behind = main.ok_or("a strip has no main output")? + 1;
        let Some(Part::Bytes(rest)) = body.parts.get(behind).cloned() else {
            return Err("a strip has an unknown layout".into());
        };
        // No send yet, and a mark that all real strips have here.
        if rest.get(..2) != Some(&[0; 2]) || rest.get(4..6) != Some(&[SENDS as u8, 0]) {
            return Err("a strip has an unknown layout".into());
        }
        let mut parts = vec![bytes(u16::try_from(lead.sends.len())?.to_le_bytes())];
        for (slot, send) in (0u16..).zip(&lead.sends) {
            // Ahead of each is the number of its slot.
            parts.push(bytes(slot.to_le_bytes()));
            let way = Way {
                post: !send.pre_fader,
                follows: follows(send),
                stereo: !strip.mono,
                musical: strip.kind == Kind::Auxiliary,
            };
            let to = bus(Some(&send.bus)).ok_or("a bus is missing")?;
            parts.push(Part::Node(feed(to, way)));
        }
        parts.push(bytes([&[1, 1][..], &rest[4..]].concat()));
        body.parts.splice(behind..=behind, parts);
    }
    let raw = tree.write()?;
    // Their levels are written like those of any strip.
    let doc = Document::decode(&raw)?;
    let all = strips(&doc)?;
    for lead in leads {
        let (n, _) = place(lead)?;
        let strip = &all[n];
        let row = tree
            .table(TRACKS)?
            .nodes()
            .nth(n)
            .ok_or("a strip is missing")?;
        let nodes = row.child(BODY)?.nodes().filter(|n| n.kind == FEED).skip(1);
        for ((node, feed), send) in nodes.zip(&strip.sends).zip(&lead.sends) {
            let now = level(send, !strip.mono).ok_or("a send has an unknown level")?;
            let plain = Send {
                gain: 1.,
                ..Default::default()
            };
            let mut before = level(&plain, !strip.mono).ok_or("a send has an unknown level")?;
            if follows(send) {
                before.pan = now.pan;
            }
            save::feed(node, (strip, feed), (&before, &now), &clock)?;
        }
    }
    tree.write()
}
/// What of these tracks does not go along.
pub(super) type Lost = Vec<(usize, String)>;
/// The document with all outputs and those sends that open again as they were, and the
/// sends that do not.
pub(super) fn write(
    raw: &[u8],
    leads: &mut [Lead],
    buses: &[Bus],
    place: (&Path, &Path),
) -> Result<(Vec<u8>, Lost)> {
    let mut lost = Vec::new();
    let mono = {
        let doc = Document::decode(raw)?;
        let own = strips(&doc)?.iter().filter(|s| s.mono);
        own.map(|s| s.name.clone()).collect::<BTreeSet<_>>()
    };
    for (n, lead) in leads.iter_mut().enumerate() {
        let stereo = !mono.contains(&lead.strip);
        let mut room = SENDS;
        lead.sends.retain(|send| {
            let fits = room > 0 && level(send, stereo).is_some();
            room -= usize::from(fits);
            if !fits {
                lost.push((n, format!("send to {}", send.bus)));
            }
            fits
        });
    }
    // What does not open as it was goes, and the rest is written again.
    for _ in 0..4 {
        let out = lead(raw, leads, buses)?;
        let doc = Document::decode(&out)?;
        let there = super::assemble(&doc, place.0, true, Place::Keep(place.1))?;
        if there.homes.is_empty() {
            return Err("the mixer would not open again".into());
        }
        let mut there = there.session;
        there.join_sides();
        let before = lost.len();
        for (n, lead) in leads.iter_mut().enumerate() {
            let file = there.tracks.iter().find(|t| t.name == lead.strip);
            let file = file.ok_or("a track does not open again")?;
            if file.routing.output != lead.output {
                let bus = lead
                    .output
                    .take()
                    .ok_or("an output does not open as it was")?;
                let what = format!("output to {bus}. It plays into the main output");
                lost.push((n, what));
            }
            let sends = &file.routing.sends;
            if sends.len() != lead.sends.len() {
                return Err("the sends do not open as they were".into());
            }
            let stereo = !mono.contains(&lead.strip);
            let mut file = sends.iter();
            lead.sends.retain(|send| {
                let fine = file
                    .next()
                    .is_some_and(|f| f.bus == send.bus && same(send, f, stereo));
                if !fine {
                    lost.push((n, format!("send to {}", send.bus)));
                }
                fine
            });
        }
        if lost.len() == before {
            return Ok((out, lost));
        }
    }
    Err("the sends do not open as they were".into())
}
