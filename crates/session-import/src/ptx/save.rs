//! Writes edits back into the session they came from. Only the records of
//! what changed are touched, and the result is read again before it counts.
use super::notice::{Notice, Owner, What};
use super::{
    Clock, Placed, Position,
    clips::{self, Changes, Heard, Unit, Written},
    desk::level,
    document, grouped, lanes,
    listed::List,
    looks, markers, marks,
    mixer::{Feed, Mixer, Strip},
    names,
    order::{self, Arranged, Order},
    recordings::{self, Limits, New, Shelf},
    remove,
    seen::{self, Unseen},
    tree::{Document, Node},
};
use brotools_engine::{
    Clip, Group, Pan, Result, Send, Session, Track, TrackProps,
    midi::{self, MidiTrack},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

/// What a track of ours is in the original document.
#[derive(Clone, Copy)]
pub(super) enum Origin {
    Strip,
    /// Numbered by channel of the track list. Tracks can share a playlist.
    Audio,
    Midi,
    /// The inserts of a master fader.
    Rack,
}
pub(super) fn origin(kind: Origin, place: usize) -> u64 {
    place as u64 * 4 + kind as u64
}
/// Which track shows a strip of the mixer.
pub(super) struct Home {
    pub strip: usize,
    pub origin: u64,
    /// The track pans the way the strip does.
    pub pans: bool,
}
pub(super) type Homes = Vec<Home>;

pub(super) fn find(tracks: &[Track], origin: u64) -> Option<&Track> {
    tracks.iter().find(|t| t.origin == Some(origin))
}
/// Tracks by what they were. Copies of one track cannot both be it.
pub(super) struct Tracks<'a>(BTreeMap<u64, Option<&'a Track>>);
impl<'a> Tracks<'a> {
    pub fn of(session: &'a Session) -> Self {
        let mut out = BTreeMap::new();
        for track in &session.tracks {
            if let Some(origin) = track.origin {
                out.entry(origin)
                    .and_modify(|t| *t = None)
                    .or_insert(Some(track));
            }
        }
        Self(out)
    }
    pub fn get(&self, origin: u64) -> Option<&'a Track> {
        self.0.get(&origin).copied().flatten()
    }
}

/// The event that names a MIDI track.
const TITLE: u8 = 3;
/// Faders move in tenths of a decibel and stop here.
const SILENT: i32 = -1440;
pub(super) const LOUDEST: i32 = 120;

/// None for a level the original faders cannot reach.
pub(super) fn tenths(gain: f32) -> Option<i32> {
    if gain == 0. {
        return Some(SILENT);
    }
    let at = (200. * f64::from(gain).log10()).round();
    (at > f64::from(SILENT) && gain <= level(LOUDEST)).then_some(at as i32)
}
fn hundredths(at: f32) -> i32 {
    (at * 100.).round() as i32
}

/// Rests a lane at one value. Lanes that move belong to automation.
fn rest(lane: &mut Node, value: i32) -> Result<()> {
    let wrong = || "a resting control has an unknown layout";
    let head = lane.flat()?;
    if head.len() < 18 {
        return Err(wrong().into());
    }
    let count = u32::from_le_bytes(head[10..14].try_into()?);
    let width = usize::from(u16::from_le_bytes(head[14..16].try_into()?));
    let mut more = u16::from_le_bytes(head[16..18].try_into()?);
    if !matches!(width, 2 | 4) {
        return Err(wrong().into());
    }
    let value = &value.to_le_bytes()[..width];
    // Several points can hold one value. Runs start with a full position and
    // go on with short ones, then say how long the next run is.
    let (mut at, mut left) = (18, count);
    while left > 0 {
        for place in std::iter::once(8).chain((0..more).map(|_| 4)) {
            let spot = head.get_mut(at + place..at + place + width);
            spot.ok_or_else(wrong)?.copy_from_slice(value);
            at += place + width;
            left = left.checked_sub(1).ok_or_else(wrong)?;
        }
        let next = head.get(at..at + 2).ok_or_else(wrong)?;
        more = u16::from_le_bytes(next.try_into()?);
        at += 2;
    }
    Ok(())
}
/// Every control has its value twice, this far apart. In 145 main outputs and 157 sends
/// of five real sessions only volumes differ, on 31 outputs of one session. On 30 of
/// them the first is lower by just what the one VCA master is set to, and they are the
/// members of its group. The last one is lower by 3 dB, and why is unknown. A lane at
/// rest has the second value.
const AGAIN: usize = 86;
fn set(values: &mut Node, at: usize, [first, own]: [i32; 2]) -> Result<()> {
    let head = values.head(2 * AGAIN)?;
    for (at, value) in [(at, first), (at + AGAIN, own)] {
        head[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    Ok(())
}
/// What the first volume of a strip has on top of the second one, like the share of a
/// VCA master. None if its values do not tell. An earlier version left the second one
/// as it was, and then the first one is that of the lane. Silence hides what is on
/// top of it, which matters below a master.
fn offset(feed: &Feed, master: bool) -> Option<i32> {
    let own = feed.own?;
    if master && [own, feed.volume] == [SILENT; 2] {
        return None;
    }
    match feed.volumes.points.first().map(|p| p.1) {
        None => (own == feed.volume).then_some(0),
        // The earlier version left the second one behind, and the share of the master
        // cannot be told.
        Some(at) if at == feed.volume && at != own && master => None,
        Some(at) if at == feed.volume => Some(0),
        Some(at) if at != own && !feed.volumes.moves() => None,
        _ => feed.volume.checked_sub(own),
    }
}
/// A level with this much on top. None beyond the range of the faders, and for silence,
/// which would lose what is on top.
fn raised(level: i32, by: i64) -> Option<i32> {
    match level {
        SILENT => (by == 0).then_some(SILENT),
        _ => i32::try_from(i64::from(level) + by)
            .ok()
            .filter(|l| (SILENT + 1..=LOUDEST).contains(l)),
    }
}

/// Drawn points of a volume and the two values they start with. Points that move
/// leave the offset of VCA masters out, as they were shown. Those that rest have it.
/// A strip that rested was shown with it, so new moves have no place there.
type Shared = (Vec<(Position, i32)>, [i32; 2]);
fn shared(mut points: Vec<(Position, i32)>, more: Option<i32>, moved: bool) -> Option<Shared> {
    let (more, first) = (i64::from(more?), points.first()?.1);
    if points.iter().all(|p| p.1 == first) {
        let own = raised(first, -more)?;
        points.iter_mut().for_each(|p| p.1 = own);
        return Some((points, [first, own]));
    }
    match more == 0 || moved {
        true => Some((points, [raised(first, more)?, first])),
        false => None,
    }
}

/// What changed about the main output of a strip.
#[derive(Default)]
struct Main {
    /// With and without the offset of VCA masters.
    volume: Option<[i32; 2]>,
    mute: Option<bool>,
    left: Option<i32>,
    right: Option<i32>,
    /// Volume and both sides of the panner, where they move or used to.
    drawn: [Option<Vec<(Position, i32)>>; 3],
    /// The volume that goes with the drawn one.
    start: [i32; 2],
    /// The mute, where it moves or used to.
    switched: Option<Vec<(Position, i32)>>,
    /// The button that goes with it.
    button: Option<bool>,
}
impl Main {
    fn between(
        before: &Track,
        now: &Track,
        strip: &Strip,
        feed: &Feed,
        (pans, master, folded): (bool, bool, bool),
        clock: &Clock,
    ) -> (Self, Vec<&'static str>) {
        let mut refused = Vec::new();
        let side = |pan: Option<Pan>, right: bool| {
            let pan = pan?;
            let at = if right { pan.right? } else { pan.left };
            (at.abs() <= 1.).then(|| hundredths(at))
        };
        let moves = feed.lefts.moves() || feed.rights.moves();
        let twice = feed.own.is_some();
        let odd = feed.lefts.odd || feed.rights.odd;
        let resting = pans && twice && !moves && !odd && now.pan_points.is_empty();
        let moved =
            |right| side(now.pan, right).filter(|p| resting && Some(*p) != side(before.pan, right));
        let mut drawn = [None, None, None];
        let mut start = [0; 2];
        let more = offset(feed, master);
        let line = feed.volumes.moves() || !now.gain_points.is_empty();
        // Which part of such a volume is the mute cannot be told, so both lanes stay.
        let mixed = folded && feed.mutes.moves();
        let moved_volume =
            !mixed && (before.gain, &before.gain_points) != (now.gain, &now.gain_points);
        if moved_volume && line {
            match lanes::volume(&feed.volumes, clock, before, now) {
                Ok(None) => {}
                Ok(Some(points)) => match shared(points, more, feed.volumes.moves()) {
                    Some((points, both)) => (drawn[0], start) = (Some(points), both),
                    None => refused.push("volume automation"),
                },
                Err(_) => refused.push("volume automation"),
            }
        }
        let volume = tenths(now.gain)
            .filter(|_| !mixed && !line && !feed.volumes.odd && before.gain != now.gain)
            .and_then(|v| Some([v, raised(v, -i64::from(more?))?]));
        if moved_volume && !line && volume.is_none() {
            refused.push("fader");
        }
        let changed = (before.pan, &before.pan_points) != (now.pan, &now.pan_points);
        if changed && !resting {
            let left = lanes::pan(&feed.lefts, clock, before, now, false);
            let right = match feed.right {
                Some(_) => lanes::pan(&feed.rights, clock, before, now, true),
                None => Ok(None),
            };
            // Both sides are written, or neither.
            match (left, right) {
                (Ok(left), Ok(right)) if pans && twice => (drawn[1], drawn[2]) = (left, right),
                _ if moves || !now.pan_points.is_empty() => refused.push("pan automation"),
                _ => refused.push("pan"),
            }
        }
        let (was, is) = (lanes::switches(before), lanes::switches(now));
        let mut switched = None;
        if mixed {
            if (before.gain, &before.gain_points) != (now.gain, &now.gain_points)
                || (before.mute, &before.mute_points) != (now.mute, &now.mute_points)
            {
                refused.extend(["volume automation", "mute automation"]);
            }
        } else if was != is && (feed.mutes.moves() || !is.1.is_empty()) {
            // What does not fit is missed when the file is opened again.
            let drawn = lanes::mute(&feed.mutes, clock, &was.1, (is.0, &is.1));
            switched = drawn.ok().flatten().filter(|_| twice && strip.active);
        }
        let resting = !feed.mutes.moves() && !feed.mutes.odd && is.1.is_empty();
        // The button of a mute that moves only counts for live inputs.
        // Some moves are all at one place, and their lane stays as it is.
        let still = is.1.is_empty() && (switched.is_some() || !feed.mutes.moves());
        let button = if still { is.0 } else { now.mute };
        let pressed = !mixed && twice && strip.active && was == is && !still;
        let main = Self {
            volume,
            button: (switched.is_some() || pressed && button != before.mute).then_some(button),
            switched,
            // An inactive strip is silent whatever its mute says.
            mute: (twice && strip.active && !mixed && resting && was.0 != is.0).then_some(is.0),
            left: moved(false),
            right: moved(true),
            drawn,
            start,
        };
        (main, refused)
    }
    fn write(&self, feed: &mut Node) -> Result<()> {
        self.draw(feed)?;
        let values = feed.child(0x1029)?;
        let both = |v: i32| [v; 2];
        for (at, value) in [
            (1, self.volume),
            (5, self.mute.map(i32::from).map(both)),
            (13, self.left.map(both)),
            (41, self.right.map(both)),
        ] {
            if let Some(value) = value {
                set(values, at, value)?;
            }
        }
        let mut lanes = feed.nodes().filter(|n| n.kind == 0x260a);
        for value in [self.volume.map(|v| v[1]), self.mute.map(i32::from)] {
            if let (Some(lane), Some(value)) = (lanes.next(), value) {
                rest(lane, value)?;
            }
        }
        drop(lanes);
        let sides = feed.nodes().filter(|n| n.kind == 0x260c);
        for (side, value) in sides.zip([self.left, self.right]) {
            if let Some(value) = value {
                rest(side.child(0x260a)?, value)?;
            }
        }
        Ok(())
    }
}

impl Main {
    /// Replaces whole lanes. The stored value is the one they start with.
    fn draw(&self, feed: &mut Node) -> Result<()> {
        let [volume, sides @ ..] = &self.drawn;
        if let Some(points) = volume {
            lanes::write(feed.child(0x260a)?, points)?;
        }
        if let Some(points) = &self.switched {
            // It comes right behind the volume.
            let mut nodes = feed.nodes().filter(|n| n.kind == 0x260a);
            let lane = nodes.nth(1).ok_or("a strip has no lane for its mute")?;
            lanes::write(lane, points)?;
        }
        let nodes = feed.nodes().filter(|n| n.kind == 0x260c);
        for (node, points) in nodes.zip(sides) {
            if let Some(points) = points {
                lanes::write(node.child(0x260a)?, points)?;
            }
        }
        let values = feed.child(0x1029)?;
        if volume.is_some() {
            set(values, 1, self.start)?;
        }
        if let Some(button) = self.button {
            set(values, 5, [i32::from(button); 2])?;
        }
        for (at, points) in [13, 41].into_iter().zip(sides) {
            if let Some((_, first)) = points.as_ref().and_then(|p| p.first()) {
                set(values, at, [*first; 2])?;
            }
        }
        Ok(())
    }
}

/// Gives a feed that rests the levels, the mute and the pan of a track, with their moves.
pub(super) fn feed(
    node: &mut Node,
    (strip, feed): (&Strip, &Feed),
    (before, now): (&Track, &Track),
    clock: &Clock,
) -> Result<()> {
    let own = (true, false, false);
    Main::between(before, now, strip, feed, own, clock)
        .0
        .write(node)
}

/// The session with these edits in it. Whatever has no record yet stays as it
/// was, so compare the result with `unwritten`. Moves that were not written
/// although they changed come back by name. They can be too small to notice in
/// a comparison that allows for rounding. The last value says why the tracks
/// could not get their order, if so. They have the one of the original then.
pub(super) fn rewrite(
    raw: &[u8],
    doc: &document::Document,
    clock: &Clock,
    (homes, lanes): (&Homes, &[Placed]),
    before: &Session,
    (now, order, locked): (&Session, &Order, &BTreeSet<u64>),
    shelf: &Shelf,
) -> Result<(Vec<u8>, Vec<Lost>, Option<Stuck>)> {
    let mut refused = Vec::new();
    let mut tree = Document::read(raw)?;
    tree.most = shelf.most;
    let tracks = Tracks::of(now);
    let mut reached = BTreeSet::new();
    if let Ok(Some(mixer)) = &doc.mixer {
        (refused, reached) = {
            let below = order::below_master(raw, doc);
            let now = (&tracks, shelf.folded);
            faders(&mut tree, mixer, below, homes, clock, before, now)
        }?;
    }
    if let Ok(Some(mixer)) = &doc.mixer {
        for home in homes {
            let old = find(&before.tracks, home.origin);
            let (Some(a), Some(b)) = (old, tracks.get(home.origin)) else {
                continue;
            };
            let strip = mixer.strips.get(home.strip).ok_or("unknown strip")?;
            let comments = (a.props.comments != b.props.comments).then_some(&*b.props.comments);
            let color = b
                .props
                .file_color
                .filter(|_| a.props.file_color != b.props.file_color);
            // What nobody could read is not replaced. Whatever a strip cannot take is
            // named like any other edit.
            let known = comments.is_none() || strip.look.unread.is_none();
            if known && (comments.is_some() || color.is_some()) {
                _ = looks::write(&mut tree, (home.strip, strip), (comments, color));
            }
        }
    }
    refused.extend(stranded(before, now, &reached));
    names::rename(&mut tree, doc, homes, before, &tracks)?;
    if let Ok(Some(mixer)) = &doc.mixer {
        // One wish that cannot be written is named like any other edit, and a table that
        // cannot be written at all is told.
        if grouped::write(&mut tree, mixer, homes, now, &tracks).is_err() {
            refused.push(GROUPS.into());
        }
    }
    let changes = Changes::between(lanes, before, &tracks, locked);
    let units = changes.units();
    let mut new = changes.recordings(&units, before);
    let attempt = |units: &[Unit], new: &BTreeMap<PathBuf, New>| -> Result<Round> {
        let mut trial = tree.clone();
        let room = trial.room().unwrap_or(0);
        let (added, files) = recordings::add(&mut trial, doc, new, shelf, room);
        // The new rows count like those that were there.
        let longer = match added.is_empty() {
            true => None,
            false => Some(document::Document::decode(&trial.write()?)?.read_before(shelf.bare)),
        };
        let doc = longer.as_ref().unwrap_or(doc);
        let from = (lanes, before);
        let files_of = (&added, &shelf.held);
        let mut written = clips::relay(&mut trial, doc, from, clock, &changes, units, files_of)?;
        written.short |= files.iter().any(|f| f.1 == recordings::LARGE);
        // Whatever is tried next, the save has met a limit.
        if written.short || written.limited {
            shelf.limits.met.set(true);
        }
        Ok(Round {
            tree: trial,
            files,
            written,
        })
    };
    // The document without any of these edits, which needs no attempt.
    let plain = || Round {
        tree: tree.clone(),
        files: vec![],
        written: Written::default(),
    };
    // A recording has no place in the list if its track cannot be written. Only
    // the last round counts, as one that goes can make way for another of the
    // same name.
    let mut left = shelf.limits.most();
    let last = loop {
        if !shelf.limits.take() {
            shelf.limits.met.set(true);
            break plain();
        }
        left -= 1;
        if left == 0 {
            // Tracks with new recordings stay as they are then.
            new.clear();
            shelf.limits.met.set(true);
        }
        let round = attempt(&units, &new)?;
        if round.written.short {
            break fit(units, plain(), &shelf.limits, |units| {
                attempt(units, &changes.recordings(units, before))
            })?;
        }
        if round.written.unused.is_empty() {
            break round;
        }
        new.retain(|media, _| !round.written.unused.contains(media));
    };
    tree = last.tree;
    let files = last.files;
    refused.extend(
        files
            .into_iter()
            .map(|(media, what)| Lost::file(media, what)),
    );
    markers::write(&mut tree, clock, before, now);
    let full = tree.write()?;
    let stay = order::rows_stay() && !shelf.limits.ours;
    let shorter = remove::tracks(&full, doc, homes, now, stay)?;
    // Tracks that cannot move stay, and the comparison afterwards says so.
    let moved = match &shorter {
        Some((bytes, doc, homes)) => order::arrange(bytes, Some(&full), doc, homes, (order, stay)),
        None => order::arrange(&full, None, doc, homes, (order, stay)),
    };
    let bytes = shorter.map_or(full, |s| s.0);
    Ok(match moved {
        Ok(Arranged::New(bytes)) => (bytes, refused, None),
        Ok(Arranged::Already) => (bytes, refused, None),
        Ok(Arranged::Held) => (bytes, refused, Some(Stuck::Held)),
        Err(_) => (bytes, refused, Some(Stuck::Other)),
    })
}
/// Why tracks could not get their order.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Stuck {
    /// A row that may be a name for its track.
    Held,
    Other,
}
/// The document after one attempt.
struct Round {
    tree: Document,
    files: recordings::Refused,
    written: Written,
}
/// Takes in tracks as long as there is room. A group of them comes in if all of
/// it is written next to those that are in already, and is split otherwise. So
/// only tracks stay out that cannot be written next to those, or that are not
/// reached within the limit. The comparison afterwards names them all.
fn fit(
    units: Vec<Unit>,
    mut best: Round,
    limits: &Limits,
    attempt: impl Fn(&[Unit]) -> Result<Round>,
) -> Result<Round> {
    let mut taken = Vec::new();
    let mut files = Vec::new();
    let mut groups = vec![units];
    for _ in 1..limits.most() {
        let Some(mut group) = groups.pop() else {
            break;
        };
        if !limits.take() {
            break;
        }
        let all = [&taken[..], &group].concat();
        let round = attempt(&all)?;
        if all.iter().all(|unit| round.written.units.contains(unit)) {
            (taken, best) = (all, round);
        } else if group.len() > 1 {
            let rest = group.split_off(group.len().div_ceil(2));
            groups.extend([rest, group]);
        } else {
            files.extend(round.files);
        }
    }
    files.sort();
    files.dedup();
    best.files = files;
    Ok(best)
}
/// Only a known, unchanged insert may receive newly drawn points. A lane
/// we could not read must survive, including when another control changes.
fn write_controls(
    body: &mut Node,
    strip: &Strip,
    a: &Track,
    b: &Track,
    clock: &Clock,
) -> Result<()> {
    use super::{mixer::BYPASS, settings};
    if a.inserts == b.inserts
        || a.inserts.len() != b.inserts.len()
        || a.inserts.len() != strip.inserts.len()
    {
        return Ok(());
    }
    let rack = body.child(0x2627)?;
    let slots = rack.nodes().filter(|n| n.kind == 0x2616);
    for ((node, slot), (old, new)) in slots
        .zip(&strip.inserts)
        .zip(a.inserts.iter().zip(&b.inserts))
    {
        if !slot.active || old.moves == new.moves {
            continue;
        }
        let mut same = new.clone();
        same.moves.clone_from(&old.moves);
        if &same != old {
            continue;
        }
        let mut controls: Vec<_> = node
            .nodes()
            .filter(|n| n.kind == 0x2614)
            .flat_map(|n| n.nodes().filter(|c| c.kind == 0x260f))
            .collect();
        for (name, points) in &new.moves {
            let previous = old.moves.get(name);
            if previous == Some(points) || points.len() < 2 {
                continue;
            }
            let switch = name == brotools_engine::plugins::BYPASS;
            let scale = settings::scale(old, |s| s.to == name);
            let id = if switch {
                BYPASS
            } else if let Some(s) = &scale {
                s.id
            } else {
                continue;
            };
            let Some(lane) = slot.controls.get(id) else {
                continue;
            };
            if lane.odd
                || !lane.present
                || !switch && !lane.long
                || previous.is_none() && lane.moves()
            {
                continue;
            }
            let Some(index) = lane.control else { continue };
            let encode = |p: &brotools_engine::GainPoint| {
                let at = lanes::place(lane, clock, p.frame)?;
                if super::desk::frame(at, clock).ok()? != p.frame {
                    return None;
                }
                let value = if switch && p.step && matches!(p.gain, 0.0 | 1.0) {
                    p.gain as i32
                } else if !switch && !p.step {
                    scale.as_ref()?.position(p.gain)?
                } else {
                    return None;
                };
                Some((at, value))
            };
            let Some(draw) = points.iter().map(encode).collect::<Option<Vec<_>>>() else {
                continue;
            };
            if !draw.windows(2).any(|w| w[0].1 != w[1].1) {
                continue;
            }
            let control = controls
                .get_mut(index)
                .ok_or("plug-in control record missing")?;
            lanes::write(control.child(0x260b)?, &draw)?;
        }
    }
    Ok(())
}
fn faders(
    tree: &mut Document,
    mixer: &Mixer,
    below: impl Fn(usize) -> bool,
    homes: &Homes,
    clock: &Clock,
    before: &Session,
    (now, folded): (&Tracks, bool),
) -> Result<(Vec<Lost>, BTreeSet<u64>)> {
    let mut refused = Vec::new();
    let mut reached = BTreeSet::new();
    let mut edits = BTreeMap::new();
    for home in homes {
        let old = find(&before.tracks, home.origin);
        let (Some(a), Some(b)) = (old, now.get(home.origin)) else {
            continue;
        };
        let strip = mixer.strips.get(home.strip).ok_or("unknown strip")?;
        if let Some(feed) = strip.main.as_ref().filter(|_| a != b) {
            reached.insert(home.origin);
            let (edit, not) = Main::between(
                a,
                b,
                strip,
                feed,
                (home.pans, below(home.strip), folded),
                clock,
            );
            refused.extend(not.into_iter().map(|what| Lost::of(b, what)));
            edits.insert(home.strip, (edit, &strip.name, a, b));
        }
    }
    if edits.is_empty() {
        return Ok((refused, reached));
    }
    for (n, row) in tree.table(0x2624)?.nodes().enumerate() {
        let Some((edit, name, a, b)) = edits.get(&n) else {
            continue;
        };
        let body = match row.kind {
            0x2621 => row,
            _ => row.child(0x261b)?,
        };
        write_controls(body, &mixer.strips[n], a, b, clock)?;
        let feed = body.child(0x260d)?;
        edit.write(feed).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok((refused, reached))
}
/// Edits of faders and panners that have no strip to go to. They can be too
/// small to notice in a comparison that allows for rounding.
fn stranded(before: &Session, now: &Session, reached: &BTreeSet<u64>) -> Vec<Lost> {
    let mut out = Vec::new();
    for b in &now.tracks {
        let place = b.origin.filter(|o| !reached.contains(o));
        let Some(a) = place.and_then(|o| find(&before.tracks, o)) else {
            continue;
        };
        for (what, same) in [
            ("fader", a.gain == b.gain),
            ("volume automation", a.gain_points == b.gain_points),
            ("pan", (a.pan, a.balance) == (b.pan, b.balance)),
            ("pan automation", a.pan_points == b.pan_points),
        ] {
            if !same {
                out.push(Lost::of(b, what));
            }
        }
    }
    out
}

/// Clips by what they sound like, in the order they play.
fn heard(clips: &[Clip]) -> Vec<(u64, u64, Option<Heard>, &Clip)> {
    let mut out = clips
        .iter()
        .map(|c| (c.start, c.offset, Heard::of(c), c))
        .collect::<Vec<_>>();
    out.sort_by_key(|c| (c.0, c.1));
    out
}
/// Whether the clips `b` of a file are what `a` asks for.
pub(super) fn same_clips(a: &[Clip], b: &[Clip]) -> bool {
    let like = |a: &Option<Heard>, b: &Option<Heard>| {
        let both = a.as_ref().zip(b.as_ref());
        both.is_some_and(|(a, b)| a.is_in(b))
    };
    // A file can be swapped for another recording under the same name.
    let source = |a: &Clip, b: &Clip| {
        let known = |a: Option<&str>, b| a.is_none() || a == b;
        a.right.is_some() == b.right.is_some()
            && a.files()
                .zip(b.files())
                .all(|(a, b)| a.0 == b.0 && known(a.1, b.1))
    };
    a == b
        || a.len() == b.len()
            && heard(a).iter().zip(heard(b)).all(|(a, b)| {
                let color = a.3.props.file_color == b.3.props.file_color;
                a.3 == b.3 || color && source(a.3, b.3) && like(&a.2, &b.2)
            })
}

/// Said of a track that the file does not have.
const NEW: &str = "new track";
/// An edit that a reopened session does not show.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lost {
    /// The track, or None for the session.
    track: Option<(Option<u64>, String)>,
    /// The recording, if this is about one.
    pub file: Option<PathBuf>,
    what: &'static str,
}
impl Lost {
    pub fn of(track: &Track, what: &'static str) -> Self {
        Self {
            track: Some((track.origin, track.name.clone())),
            file: None,
            what,
        }
    }
    fn file(media: PathBuf, what: &'static str) -> Self {
        let name = media.file_name().unwrap_or_default();
        Self {
            track: Some((None, name.to_string_lossy().into_owned())),
            file: Some(media),
            what,
        }
    }
    /// The same thing on the same track, whatever that is called by now.
    fn meets(&self, other: &Self) -> bool {
        let place = |l: &Self| l.track.as_ref().map(|t| t.0);
        let named = place(self) != Some(None);
        named && self.what == other.what && place(self) == place(other)
    }
}
impl From<&'static str> for Lost {
    fn from(what: &'static str) -> Self {
        Self {
            track: None,
            file: None,
            what,
        }
    }
}
impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match &self.track {
            Some((_, name)) => write!(f, "{name}: {}", self.what),
            None => f.write_str(self.what),
        }
    }
}
/// All groups of the session.
pub(super) const GROUPS: &str = "Groups";
/// What a track has beside its sound, and whether two tracks agree in it. Every
/// part has a name of its own, so that the user reads exactly what gets lost.
/// The mark only lives while the program runs.
fn states(a: &TrackProps, b: &TrackProps) -> [(&'static str, bool); 21] {
    let TrackProps {
        recording_id,
        saturation,
        folder,
        within,
        vca,
        groups,
        inactive,
        hidden,
        over,
        color,
        file_color,
        comments,
        // They are still in the file.
        comments_unread: _,
        delay,
        listen,
        outlets,
        program,
        automation,
        elastic,
        real_time,
        notation,
        midi_properties,
        surround,
        timebase,
        // Its places are as it has them now.
        home: _,
        clips_home: _,
        placed: _,
        // Takes and their mutes are told apart from this.
        chosen: _,
        // Other playlists are taken out ahead of a save, and named.
        aside: _,
        playlist: _,
        // It stays with the session that is shared.
        shared: _,
        // As before, this is not written, and is no edit.
        input_only: _,
        // Taken out ahead of a save, with the clips.
        note_clips: _,
        notes_end: _,
        sheet_rules: _,
        mark: _,
    } = a;
    [
        (
            "Mixer Saturation placement and bypass",
            *saturation == b.saturation,
        ),
        ("Native recording track ID", *recording_id == b.recording_id),
        ("folder", *folder == b.folder),
        ("place in a folder", *within == b.within),
        ("VCA", *vca == b.vca),
        ("groups", *groups == b.groups),
        ("active or inactive", *inactive == b.inactive),
        ("shown or hidden", *hidden == b.hidden),
        ("grouped controls beyond their ends", *over == b.over),
        ("color", *color == b.color),
        ("number of a color", *file_color == b.file_color),
        ("comments", *comments == b.comments),
        ("delay compensation", *delay == b.delay),
        ("MIDI input", *listen == b.listen),
        (
            "MIDI output",
            (outlets, program) == (&b.outlets, &b.program),
        ),
        ("automation mode", *automation == b.automation),
        (
            "Elastic Audio",
            (*elastic, *real_time) == (b.elastic, b.real_time),
        ),
        ("notation display", *notation == b.notation),
        (
            "MIDI Real-Time Properties",
            *midi_properties == b.midi_properties,
        ),
        ("surround position", *surround == b.surround),
        ("timebase", *timebase == b.timebase),
    ]
}
/// The name and state of a stereo track and its clips is one loss, not one per side.
/// `whole` holds the tracks the user sees, with the origins of their sides.
pub(super) fn unite(lost: Vec<Lost>, whole: &[(&Track, [Option<u64>; 2])]) -> Vec<Lost> {
    let plain = TrackProps::default();
    let states = states(&plain, &plain).map(|s| s.0);
    let mut out = Vec::<Lost>::new();
    for mut one in lost {
        let whole_track = [
            "clip colors",
            "input",
            "name",
            "performance to restore",
            "Automation Safe",
        ];
        if (whole_track.contains(&one.what) || states.contains(&one.what))
            && let Some((Some(origin), _)) = one.track
            && let Some((track, _)) = whole.iter().find(|w| w.1.contains(&Some(origin)))
        {
            one = Lost::of(track, one.what);
        }
        if !out.contains(&one) {
            out.push(one);
        }
    }
    out
}
/// One notice for each. `undone` is what an earlier save had put in the file
/// and this one takes out again.
pub(super) fn notices(lost: &[Lost], undone: &[Lost]) -> Vec<Notice> {
    let notice = |l: &Lost| {
        let back = match undone.iter().any(|u| u.meets(l)) {
            true => ", and what was saved of it before goes back to how it was opened",
            false => "",
        };
        // A recording is no track.
        let track = l.track.as_ref().filter(|_| l.file.is_none());
        let Some((origin, name)) = track else {
            return format!("{l}{back}").into();
        };
        Notice {
            owner: Some(Owner {
                at: None,
                origin: *origin,
                name: name.clone(),
            }),
            what: match l.what {
                NEW if back.is_empty() => What::Whole(NEW),
                what => What::Detail(format!("{what}{back}")),
            },
        }
    };
    lost.iter().map(notice).collect()
}

/// The extra track with the inserts of a master fader is named after it, so
/// it follows when the master gets a new name.
pub(super) fn follow(now: &mut Session, before: &Session) {
    let mut names = Vec::new();
    for rack in &before.tracks {
        let Some(place) = rack.origin.filter(|o| o % 4 == Origin::Rack as u64) else {
            continue;
        };
        let master = origin(Origin::Strip, (place / 4) as usize);
        let (Some(old), Some(new)) = (find(&before.tracks, master), find(&now.tracks, master))
        else {
            continue;
        };
        if old.name != new.name && rack.name == format!("{} inserts", old.name) {
            names.push((rack.name.clone(), format!("{} inserts", new.name)));
        }
    }
    for (from, to) in names {
        if now.tracks.iter().any(|t| t.name == to) {
            continue;
        }
        for track in &mut now.tracks {
            let sends = track.routing.sends.iter_mut().map(|s| &mut s.bus);
            let keys = track.inserts.iter_mut().filter_map(|i| i.key.as_mut());
            let output = track.routing.output.iter_mut();
            let all = output.chain(sends).chain(keys).chain([&mut track.name]);
            all.filter(|n| **n == from).for_each(|n| n.clone_from(&to));
        }
    }
}

/// The session with the last saved state wherever an edit cannot be written,
/// so that a save never undoes the one before it.
pub(super) fn fall_back(now: &Session, last: &Session, lost: &[Lost], homes: &Homes) -> Session {
    let mut out = now.clone();
    if lost.contains(&Lost::from("Markers")) {
        out.locations.clone_from(&last.locations);
    }
    let mut used = BTreeMap::<u64, usize>::new();
    for origin in now.tracks.iter().filter_map(|t| t.origin) {
        *used.entry(origin).or_default() += 1;
    }
    for old in &last.tracks {
        let Some(origin) = old.origin else { continue };
        let gone = |l: &Lost| l.meets(&Lost::of(old, "removed track"));
        if !used.contains_key(&origin) && !lost.iter().any(gone) {
            continue;
        }
        if used.get(&origin) != Some(&1) {
            // Removed, or copied so that none of them is the original. `Order`
            // says where it goes.
            let copies = out.tracks.iter_mut().filter(|t| t.origin == Some(origin));
            copies.for_each(|t| t.origin = None);
            out.tracks.push(old.clone());
            continue;
        }
        let mut tracks = out.tracks.iter_mut();
        let Some(track) = tracks.find(|t| t.origin == Some(origin)) else {
            continue;
        };
        let here = |l: &&Lost| matches!(&l.track, Some((Some(o), _)) if *o == origin);
        for lost in lost.iter().filter(here) {
            match lost.what {
                "name" => track.name.clone_from(&old.name),
                "fader" | "volume automation" => {
                    (track.gain, track.gain_points) = (old.gain, old.gain_points.clone());
                }
                "mute" | "mute automation" => {
                    (track.mute, track.mute_points) = (old.mute, old.mute_points.clone());
                }
                "pan" | "pan automation" => {
                    (track.pan, track.balance) = (old.pan, old.balance);
                    track.pan_points = old.pan_points.clone();
                }
                // Links go by where the clips are in the file, and are settled after that.
                "clips" => track.clips.clone_from(&old.clips),
                "notes" => track.midi.clone_from(&old.midi),
                "mute automation of sends" | "output and sends" => {
                    track.routing.clone_from(&old.routing)
                }
                "plug-ins" => track.inserts.clone_from(&old.inserts),
                _ => {}
            }
        }
    }
    keep_names(&mut out, last, homes);
    out
}
/// Recordings that only the last save has.
pub(super) fn only_saved(now: &Session, last: &Session, opened: &Session) -> BTreeSet<PathBuf> {
    let files = |s: &Session| {
        let clips = s.tracks.iter().flat_map(|t| &t.clips);
        let files = clips.flat_map(|c| c.files()).map(|f| f.0.to_owned());
        files.collect::<BTreeSet<_>>()
    };
    let (now, opened) = (files(now), files(opened));
    let own = files(last).into_iter();
    own.filter(|f| !now.contains(f) && !opened.contains(f))
        .collect()
}
/// The same with no clips but those of the last save, or as they were opened if it
/// has none of the track. So no new edit takes the place of a saved one.
pub(super) fn without_new_clips(now: &Session, last: &Session, opened: &Session) -> Session {
    let mut out = now.clone();
    for track in &mut out.tracks {
        let Some(origin) = track.origin else { continue };
        let old = find(&last.tracks, origin).or_else(|| find(&opened.tracks, origin));
        if let Some(old) = old {
            track.clips.clone_from(&old.clips);
        }
    }
    out
}
/// The same without the clips of these recordings.
pub(super) fn without_files(mut now: Session, files: &BTreeSet<PathBuf>) -> Session {
    let gone = |c: &Clip| c.files().any(|f| files.contains(f.0));
    let tracks = now.tracks.iter_mut();
    tracks.for_each(|t| t.clips.retain(|c| !gone(c)));
    now
}
/// Whether this is about a track that the session does not have any more.
pub(super) fn is_removed(lost: &Lost) -> bool {
    lost.what == "removed track"
}
/// How many tracks lose edits of clips and do not even have the `saved` ones in the file.
pub(super) fn clips_undone(lost: &[Lost], file: &Session, saved: &Session) -> usize {
    let clips = lost.iter().filter(|l| l.what == "clips");
    let origins = clips.filter_map(|l| l.track.as_ref()?.0);
    let gone = origins.filter(|&o| {
        let both = find(&file.tracks, o).zip(find(&saved.tracks, o));
        both.is_some_and(|(a, b)| {
            !same_clips(&clips::uncolored(&b.clips), &clips::uncolored(&a.clips))
        })
    });
    gone.count()
}
/// Tracks that got their saved name back have it alone. One that wanted the same
/// gets its own back as well, and so on. Only names of strips are in the file.
fn keep_names(session: &mut Session, last: &Session, homes: &Homes) {
    let strips = homes.iter().map(|h| h.origin).collect::<BTreeSet<_>>();
    let strip = |t: &&Track| t.origin.is_some_and(|o| strips.contains(&o));
    let saved = Tracks::of(last);
    let saved = |t: &Track| Some(&saved.get(t.origin?)?.name);
    loop {
        let mut uses = BTreeMap::<&str, usize>::new();
        for track in session.tracks.iter().filter(strip) {
            *uses.entry(&track.name).or_default() += 1;
        }
        let mut tracks = session.tracks.iter();
        let place = tracks.position(|t| {
            let own = saved(t).is_some_and(|name| *name != t.name);
            own && strip(&t) && uses[&*t.name] > 1
        });
        let Some(place) = place else { return };
        let track = &mut session.tracks[place];
        if let Some(name) = saved(track).cloned() {
            track.name = name;
        }
    }
}
/// What the edits of a save are compared with.
#[derive(Clone, Copy)]
pub(super) struct Was<'a> {
    pub opened: &'a Session,
    /// The last save, if it is known as the user had it.
    pub last: Option<&'a Session>,
}
/// Gives a reopened session the exact values it was written from, where the
/// original format rounds them.
pub(super) fn settle(reopened: &mut Session, written: &Session, was: Was, refused: &[Lost]) {
    let before = was.opened;
    let tracks = Tracks::of(written);
    let kept = kept_links(written, reopened, was);
    for track in &mut reopened.tracks {
        let Some(from) = track.origin.and_then(|o| tracks.get(o)) else {
            continue;
        };
        let stored = track.clone();
        align(
            from,
            track,
            track.origin.and_then(|o| find(&before.tracks, o)),
        );
        let not = |what| refused.iter().any(|r| r.meets(&Lost::of(&stored, what)));
        if not("volume automation") || not("fader") {
            (track.gain, track.gain_points) = (stored.gain, stored.gain_points.clone());
        }
        if not("pan automation") || not("pan") {
            (track.pan, track.pan_points) = (stored.pan, stored.pan_points.clone());
        }
        // They can sound the same without the gain that the file has for them.
        if not("clips") {
            track.clips = stored.clips;
        }
    }
    relink(reopened, &tracks, &kept);
}
/// Everything each track is linked with, itself included, whatever the numbers are.
fn links(session: &Session) -> BTreeMap<u64, Vec<(Option<u64>, u32, u8)>> {
    let mut groups = BTreeMap::<u32, Vec<_>>::new();
    for track in &session.tracks {
        if let Some(take) = track.take {
            let own = (track.origin, take.lane, take.side);
            groups.entry(take.group).or_default().push(own);
        }
    }
    groups.values_mut().for_each(|g| g.sort_unstable());
    let own = session.tracks.iter().filter_map(|t| {
        let group = t.take.map(|take| groups[&take.group].clone());
        Some((t.origin?, group.unwrap_or_default()))
    });
    own.collect()
}
/// The tracks whose link is no loss. Opening links the sides of a track by where their
/// clips are, so an edit of clips can end or make a link. That is a loss only if the
/// user changed the link since the last save, or since the file was opened if that
/// save is not known. The sides of a track always get the same answer.
fn kept_links(now: &Session, file: &Session, was: Was) -> BTreeSet<u64> {
    let (now, file, opened) = (links(now), links(file), links(was.opened));
    let last = was.last.map(links).unwrap_or_default();
    let kept = now.into_iter().filter(|(origin, link)| {
        let was = last.get(origin).or_else(|| opened.get(origin));
        Some(link) == file.get(origin) || Some(link) == was
    });
    kept.map(|(origin, _)| origin).collect()
}
/// Gives kept links the numbers the user has them by. No other link may share one of
/// those, and none may stay that lacks a side or its main lane.
fn relink(session: &mut Session, from: &Tracks, kept: &BTreeSet<u64>) {
    let is_kept = |t: &Track| t.origin.is_some_and(|o| kept.contains(&o));
    let mut used = BTreeSet::new();
    for track in session.tracks.iter_mut().filter(|t| is_kept(t)) {
        if let Some(user) = track.origin.and_then(|o| from.get(o)) {
            track.take = user.take;
        }
        used.extend(track.take.map(|t| t.group));
    }
    let all = session.tracks.iter().filter_map(|t| t.take);
    let mut taken = all.map(|t| t.group).collect::<BTreeSet<_>>();
    let mut fresh = BTreeMap::new();
    for track in session.tracks.iter_mut().filter(|t| !is_kept(t)) {
        if let Some(take) = track.take.as_mut().filter(|t| used.contains(&t.group)) {
            take.group = *fresh.entry(take.group).or_insert_with(|| {
                let free = (1..=u32::MAX).find(|n| !taken.contains(n));
                let free = free.unwrap_or_default();
                taken.insert(free);
                free
            });
        }
    }
    let mut lanes = BTreeMap::<u32, BTreeMap<u32, Vec<u8>>>::new();
    for take in session.tracks.iter().filter_map(|t| t.take) {
        let lane = lanes.entry(take.group).or_default().entry(take.lane);
        lane.or_default().push(take.side);
    }
    lanes.retain(|_, lanes| {
        lanes.values_mut().for_each(|l| l.sort_unstable());
        lanes.contains_key(&0) && lanes.values().all(|l| matches!(l[..], [0] | [1, 2]))
    });
    for track in &mut session.tracks {
        track.take = track.take.filter(|t| lanes.contains_key(&t.group));
    }
}
/// Adds what the writer refused, unless the comparison found it as well.
pub(super) fn with_refused(mut lost: Vec<Lost>, refused: &[Lost]) -> Vec<Lost> {
    for one in refused {
        if !lost.iter().any(|l| l.meets(one)) {
            lost.push(one.clone());
        }
    }
    lost
}

/// Edits that a reopened session does not show.
pub(super) fn unwritten(now: &Session, (reopened, list): (&Session, &List), was: Was) -> Vec<Lost> {
    let before = was.opened;
    let kept = kept_links(now, reopened, was);
    let mut out = Vec::new();
    if now.sample_rate != reopened.sample_rate {
        out.push("Sample rate".into());
    }
    let sorted = |s: &Session| {
        let mut all = s.locations.clone();
        all.sort_by_key(|l| l.number);
        all
    };
    if sorted(now) != sorted(reopened) {
        out.push("Markers".into());
    }
    if now.minimum_frames != reopened.minimum_frames {
        out.push("Session length".into());
    }
    let named = |s: &Session| {
        let mut all = s.grouping.uncolored();
        let rows = all.groups.iter_mut();
        rows.for_each(|g| *g = Group::new(g.id, &g.name));
        all
    };
    if named(now) != named(reopened) {
        out.push(GROUPS.into());
    }
    // Nobody knows where the file has this, so a new group is without it too.
    let odd = |g: &&Group| {
        let there = reopened.group(g.id).filter(|_| g.id > 0);
        let new = before.group(g.id).is_none();
        there.is_some_and(|t| {
            new || Group {
                name: t.name.clone(),
                ..(*g).clone()
            } != t
        })
    };
    if now.grouping.groups.iter().any(|g| odd(&g)) {
        out.push("What groups are for and link, and whether they are on".into());
    }
    if now.grouping.coding != reopened.grouping.coding {
        out.push("Color coding of tracks and clips".into());
    }
    if now.timecode != reopened.timecode {
        out.push("Timecode rate and session start".into());
    }
    if now.song != reopened.song {
        out.push("Tempo map and song start".into());
    }
    if now.bar_offset != reopened.bar_offset {
        out.push("Bar numbers".into());
    }
    if now.pan_depth != reopened.pan_depth {
        out.push("Pan depth".into());
    }
    if now.bit_depth != reopened.bit_depth {
        out.push("Bit depth of new recordings".into());
    }
    if now.container != reopened.container {
        out.push("Audio format of new recordings".into());
    }
    if now.split_stereo != reopened.split_stereo {
        out.push("Interleaving of new recordings".into());
    }
    if now.outputs != reopened.outputs {
        out.push("Outputs".into());
    }
    if now.video.is_some() {
        out.push("Video track".into());
    }
    if !now.loose.iter().all(|c| list.holds(c)) {
        out.push("Clips without a track".into());
    }
    let mut left = (0..reopened.tracks.len()).collect::<BTreeSet<_>>();
    let mut last = None;
    let mut sorted = true;
    for a in &now.tracks {
        // Tracks made up on opening have a name and nothing else to go by.
        let twin = left.iter().copied().find(|&n| {
            let b = &reopened.tracks[n];
            a.origin == b.origin && (a.origin.is_some() || a.name == b.name)
        });
        let Some(twin) = twin else {
            out.push(Lost::of(a, NEW));
            continue;
        };
        left.remove(&twin);
        sorted &= last.replace(twin).is_none_or(|l| l < twin);
        let was = a.origin.and_then(|o| find(&before.tracks, o));
        let mut b = reopened.tracks[twin].clone();
        if a.origin.is_some_and(|o| kept.contains(&o)) {
            b.take = a.take;
        }
        differences(a, &b, was, &mut out);
    }
    if !sorted {
        out.push("Track order".into());
    }
    let masters = now.tracks.iter().filter_map(|t| t.origin);
    let racks = masters
        .filter(|o| o % 4 == Origin::Strip as u64)
        .map(|o| origin(Origin::Rack, (o / 4) as usize))
        .collect::<BTreeSet<_>>();
    for track in left.into_iter().map(|n| &reopened.tracks[n]) {
        // A master fader that left unity gets a second track for its inserts.
        // Buses are made up for tracks that lead nowhere now, and those tracks
        // are named. Either is missed if it was there before.
        let made = match track.origin {
            Some(o) => racks.contains(&o) && find(&before.tracks, o).is_none(),
            None => {
                let same = |t: &Track| t.origin.is_none() && t.name == track.name;
                track.routing.auxiliary && !before.tracks.iter().any(same)
            }
        };
        if !made {
            out.push(Lost::of(track, "removed track"));
        }
    }
    out
}
/// The title a MIDI track got when it was opened, and what follows it.
fn titled(midi: &MidiTrack) -> Option<(&[u8], &[midi::Event])> {
    let (first, rest) = midi.events.split_first()?;
    let title = first.tick == 0 && first.meta == Some(TITLE);
    title.then_some((&*first.data, rest))
}
/// The notes without how they were played, which is reported on its own.
fn unmarked(midi: &MidiTrack) -> MidiTrack {
    let mut midi = midi.clone();
    if midi.events.iter().any(|e| e.was.is_some()) {
        for e in std::sync::Arc::make_mut(&mut midi.events) {
            e.was = None;
        }
    }
    midi
}
/// Gives `b` the values of `a` that the original format cannot tell apart.
fn align(a: &Track, b: &mut Track, was: Option<&Track>) {
    // The original format is coarser than ours. Half a step is no loss.
    if tenths(a.gain).is_some_and(|g| tenths(b.gain) == Some(g)) {
        b.gain = a.gain;
    }
    if let (Some(x), Some(y)) = (a.pan, &mut b.pan) {
        let same = |x: f32, y: f32| x.abs() <= 1. && hundredths(x) == hundredths(y);
        let both = match (x.right, y.right) {
            (Some(p), Some(q)) => same(p, q),
            (p, q) => p == q,
        };
        if same(x.left, y.left) && both && x.center == y.center {
            *y = x;
        }
    }
    // Drawn moves are compared by what is heard.
    if !(a.gain_points.is_empty() && b.gain_points.is_empty()) && lanes::alike(a, b) {
        (b.gain, b.gain_points) = (a.gain, a.gain_points.clone());
    }
    // Points that change nothing are left out on opening.
    let (x, y) = (lanes::switches(a), lanes::switches(b));
    if x == y {
        b.mute_points = a.mute_points.clone();
    }
    let center = |t: &Track| t.pan.map(|p| p.center);
    if !(a.pan_points.is_empty() && b.pan_points.is_empty())
        && center(a) == center(b)
        && lanes::alike_pans(a, b)
    {
        (b.pan, b.pan_points) = (a.pan, a.pan_points.clone());
    }
    if same_clips(&clips::uncolored(&a.clips), &clips::uncolored(&b.clips)) {
        // The file has no place for the colors, so they are not taken along.
        let kept = b.clips.iter().map(|c| (c.props.color, c.props.moved));
        let kept = kept.collect::<Vec<_>>();
        b.clips.clone_from(&a.clips);
        for (clip, own) in b.clips.iter_mut().zip(kept) {
            (clip.props.color, clip.props.moved) = own;
        }
    }
    if let (Some(x), Some(y)) = (&a.midi, &mut b.midi) {
        // Our notes start with the name the track had when it was opened. The
        // original has it only once, so that one follows a new name.
        let old = was.and_then(|t| titled(t.midi.as_ref()?)).map(|t| t.0);
        let same = match (titled(x), titled(y)) {
            (Some((name, x)), Some((_, y))) => {
                (Some(name) == old || name == a.name.as_bytes()) && x == y
            }
            _ => false,
        };
        let set = |m: &MidiTrack| (m.patch, m.format, m.ppq);
        if same && set(x) == set(y) {
            y.clone_from(x);
        }
    }
}
fn differences(a: &Track, b: &Track, was: Option<&Track>, out: &mut Vec<Lost>) {
    // Whatever a track has is compared below. This stops the build when it gets
    // something new, which would be lost without a word.
    let Track {
        origin: _,
        take: _,
        routing: _,
        gain_points: _,
        mute_points: _,
        inserts: _,
        midi: _,
        name: _,
        gain: _,
        balance: _,
        pan: _,
        pan_points: _,
        input: _,
        mute: _,
        clips: _,
        props: _,
        frozen: _,
    } = a;
    // The format has no place for them.
    let painted = a.clips.iter().any(|c| c.props.color.is_some());
    let muted = a
        .midi
        .as_ref()
        .is_some_and(|m| m.events.iter().any(|e| e.muted()));
    let changed = |m: &MidiTrack| m.events.iter().any(|e| e.has_performance());
    let changed =
        a.midi.as_ref().is_some_and(changed) || a.clips.iter().any(|c| c.props.moved != 0);
    let (mut plain, mut b) = (a.clone(), b.clone());
    plain.midi = a.midi.as_ref().map(unmarked);
    b.midi = b.midi.as_ref().map(unmarked);
    plain.clips = clips::uncolored(&a.clips);
    b.clips = clips::uncolored(&b.clips);
    // Nothing is safe in a session that was read from the format.
    let safe = plain.unguard() | b.unguard();
    let a = &plain;
    // Tracks made up on opening have no place in the file, so nothing of them is
    // rounded there.
    if a.origin.is_some() {
        align(a, &mut b, was);
    }
    // Sends change places when others go, and those without moves have none to lose.
    let open = |t: &Track| {
        let mut routing = t.routing.clone();
        for send in &mut routing.sends {
            send.mute_points = Default::default();
        }
        routing
    };
    let routed = open(a) == open(&b);
    let mutes = {
        let sends = |t: &Track| t.routing.sends.clone();
        let (all, mut there) = (sends(a), sends(&b));
        if routed {
            // The same sends in the same order, so each has to have its own moves.
            let mut pairs = all.iter().zip(&there);
            pairs.all(|(x, y)| x.mute_points == y.mute_points)
        } else {
            let moving = |s: &&Send| !s.mute_points.is_empty();
            let found = all.iter().filter(moving).all(|x| {
                let twin = there.iter().position(|y| x == y);
                twin.map(|n| there.remove(n)).is_some()
            });
            found && there.iter().all(|s| s.mute_points.is_empty())
        }
    };
    for (what, same) in [
        ("name", a.name == b.name),
        ("fader", a.gain == b.gain),
        ("mute", a.mute == b.mute),
        ("pan", (a.pan, a.balance) == (b.pan, b.balance)),
        ("volume automation", a.gain_points == b.gain_points),
        ("mute automation", a.mute_points == b.mute_points),
        ("pan automation", a.pan_points == b.pan_points),
        ("clips", (&a.clips, a.take) == (&b.clips, b.take)),
        ("notes", a.midi == b.midi),
        ("frozen audio", a.frozen == b.frozen),
        ("input", a.input == b.input),
        ("mute automation of sends", mutes),
        ("output and sends", routed),
        ("plug-ins", a.inserts == b.inserts),
        ("clip colors", !painted),
        ("Automation Safe", !safe),
        ("performance to restore", !changed),
        ("individual MIDI note mutes", !muted),
    ]
    .into_iter()
    .chain(states(&a.props, &b.props))
    {
        if !same {
            out.push(Lost::of(a, what));
        }
    }
}
/// The reason why tracks could not move or go, if that is among what got lost.
/// Without the general rule there is none if the file is too unfamiliar to tell.
pub(super) fn why_tracks_stay(
    raw: &[u8],
    doc: &super::Document,
    homes: &Homes,
    now: &Session,
    lost: &[Lost],
    stuck: Option<Stuck>,
) -> Option<String> {
    let stay = |l: &Lost| l.what == "removed track" || *l == Lost::from("Track order");
    if !lost.iter().any(stay) {
        return None;
    }
    if order::rows_stay() {
        return Some("Tracks cannot be moved or removed yet in a PTX file".into());
    }
    let c = super::container::Container::parse(raw).ok()?;
    if !matches!(doc.mixer, Ok(Some(_))) {
        return None;
    }
    let all = "Tracks cannot be moved or removed in this PTX file, because";
    match order::known_groups(&c, doc) {
        Err(_) => return Some(format!("{all} its groups have an unknown layout")),
        Ok(groups) if !order::masters_match(doc, &groups) => {
            return Some(format!("{all} its VCA master does not match its groups"));
        }
        Ok(_) => {}
    }
    if order::ports(&c).is_err() {
        let what = "its lists of MIDI inputs and outputs have an unknown layout";
        return Some(format!("{all} {what}"));
    }
    if marks::owners(&c).is_err() {
        return Some(format!("{all} its paths have an unknown layout"));
    }
    let gone = super::remove::missing(doc, homes, now).ok()?;
    let Ok(held) = order::held_rows(&c) else {
        return Some(format!("{all} its tracks have an unknown layout"));
    };
    if let Some(what) = seen::unseen(&c) {
        let why = match what {
            Unseen::Surface => "its layout for a control surface has places of tracks",
            Unseen::Other => "windows or plug-ins in it have an unknown layout",
        };
        return Some(format!("{all} {why}"));
    }
    let last = held.last().copied();
    let order = lost.contains(&Lost::from("Track order")) && stuck == Some(Stuck::Held);
    if order || last.is_some_and(|last| gone.iter().any(|n| *n <= last)) {
        let why = "Some tracks have to keep their place in this PTX file, because it may \
                   name them by their number";
        return Some(why.into());
    }
    let named = super::remove::with_ports(&c).ok()?;
    let why = "Tracks that a list of MIDI inputs or outputs names cannot be removed yet in a \
               PTX file";
    if gone.iter().any(|n| named.contains(n)) {
        return Some(why.into());
    }
    let owners = super::remove::with_paths(&c, doc).ok()?;
    let why = "Tracks that own paths of the session cannot be removed yet in a PTX file";
    gone.iter().any(|n| owners.contains(n)).then(|| why.into())
}
