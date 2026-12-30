//! Which clip gain a clip has. A save must not give a clip that of another.
//!
//! That the list holds clip gain is inferred: the values fit in five real
//! sessions, and so do the clips that name them.
use super::{
    Placed,
    container::{Block, Container, Cursor},
    document::{AudioClip, Document, Playlist, TrackRow},
    levels::{self, Heard},
    save,
};
use brotools_engine::{Clip, GainPoint, Result, Session, Track};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::Arc,
};

/// What a clip says about its gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Named {
    None,
    Row(u32),
    /// Its end has an unknown layout.
    Unread,
}
/// How long the end of a clip is that has no identity of its own.
pub(super) const PLAIN: [usize; 2] = [34, 35];
/// The gain a clip names, from its core.
pub(super) fn named(c: &Container, core: &Block) -> Named {
    let read = || -> Result<Named> {
        let mut r = c.read(core);
        // A stretched clip has a block ahead of the end.
        let end = match core.of(0x2636).last() {
            Some(child) => c.after(core, child).rest(),
            None => {
                r.text()?;
                let widths = r.take(5)?;
                let sizes = widths[1..].iter().map(|w| (w >> 4) + (w & 15));
                // Two bytes of color and two more follow the numbers.
                r.skip(sizes.map(usize::from).sum::<usize>() + 4)?;
                r.rest()
            }
        };
        // One or two bytes follow, and then an identity in newer sessions.
        if !PLAIN.contains(&end.len()) && end.len() != 51 {
            return Ok(Named::Unread);
        }
        Ok(match Cursor::new(&end[29..]).u32()? {
            u32::MAX => Named::None,
            row => Named::Row(row),
        })
    };
    read().unwrap_or(Named::Unread)
}
/// Whether the session may have any. Only a list that is surely empty says no.
pub(super) fn any(c: &Container) -> bool {
    let empty = || -> Result<bool> {
        let Some(list) = c.top(0x2637)? else {
            return Ok(true);
        };
        let mut r = c.read(list);
        Ok(r.u32()? == 0 && r.rest().is_empty())
    };
    !empty().unwrap_or(false)
}
/// More points than any session needs, in the lines of all placed clips together.
/// Much of what is done with a session goes through those of every clip.
const MOST: u64 = 1 << 20;
/// The entries that clips name, if the whole list can be read. One that cannot be
/// read, or that takes too much, is not there.
pub(super) fn list(
    c: &Container,
    clips: &[AudioClip],
    playlists: &[Playlist],
    tracks: &[TrackRow],
) -> HashMap<u32, Heard> {
    let row = |clip: &AudioClip| match clip.gain {
        Named::Row(row) => Some(row),
        _ => None,
    };
    let mut uses = HashMap::<u32, u64>::new();
    clips.iter().filter_map(row).for_each(|n| {
        uses.entry(n).or_default();
    });
    // Each channel that plays a list has clips of its own.
    let mut heard = vec![0; playlists.len()];
    for &n in tracks.iter().flat_map(|t| &t.channels) {
        if let Some(count) = heard.get_mut(n) {
            *count += 1;
        }
    }
    for (list, count) in playlists.iter().zip(heard) {
        let placed = list.events.iter().filter(|e| !e.fade);
        let placed = placed.filter_map(|e| clips.get(e.index));
        // Opening leaves out those without a length.
        for n in placed.filter(|c| c.frames > 0).filter_map(row) {
            let uses = uses.entry(n).or_default();
            *uses = uses.saturating_add(count);
        }
    }
    let read = || -> Result<HashMap<u32, Heard>> {
        let mut out = HashMap::new();
        let Some(list) = c.top(0x2637)? else {
            return Ok(out);
        };
        let mut r = c.read(list);
        let mut left = MOST;
        for n in 0..r.u32()? {
            let start = r.rest();
            r.skip(4)?;
            let size = r.u32()? as usize;
            r.skip(size)?;
            let Some(&uses) = uses.get(&n) else { continue };
            let mut row = Cursor::new(&start[..8 + size]);
            let Ok(level) = levels::entry(&mut row) else {
                continue;
            };
            let all = level.points().checked_mul(uses.max(1));
            if let Some(rest) = all.and_then(|all| left.checked_sub(all)) {
                left = rest;
                out.insert(n, level.heard());
            }
        }
        match r.rest().is_empty() {
            true => Ok(out),
            false => Err("the list of clip gain goes on".into()),
        }
    };
    read().unwrap_or_default()
}
/// Clips as text that shows every field, for comparing them. The color and what
/// Quantize did are reported on their own. A line is a number in there: many clips
/// can share a long one.
#[derive(Default)]
pub(super) struct Texts<'a> {
    /// By where they are.
    seen: HashMap<*const GainPoint, usize>,
    lines: Vec<&'a [GainPoint]>,
    /// By what is in them.
    alike: HashMap<u64, Vec<usize>>,
}
/// A number for all that a line says. Others have another one, but for rare chance.
fn digest(line: &[GainPoint]) -> u64 {
    let mut hash = DefaultHasher::new();
    for p in line {
        // Both zeros are equal.
        (p.frame, (p.gain + 0.).to_bits(), p.step).hash(&mut hash);
    }
    hash.finish()
}
impl<'a> Texts<'a> {
    pub fn of(&mut self, clip: &'a Clip) -> String {
        let line = &*clip.props.line;
        let mut bare = clip.clone();
        (bare.props.color, bare.props.moved) = (None, 0);
        bare.props.line = Arc::default();
        format!("{} {bare:?}", self.number(line, digest))
    }
    /// Lines with one digest are still compared.
    pub fn number(&mut self, line: &'a [GainPoint], digest: fn(&[GainPoint]) -> u64) -> usize {
        if line.is_empty() {
            return 0;
        }
        // Two that start at one place in memory can still differ in length.
        let same = |n: &usize| self.lines[*n - 1].len() == line.len();
        if let Some(&n) = self.seen.get(&line.as_ptr()).filter(|n| same(n)) {
            return n;
        }
        let alike = self.alike.entry(digest(line)).or_default();
        let equal = |n: &&usize| self.lines[**n - 1] == line;
        let n = alike.iter().find(equal).copied().unwrap_or_else(|| {
            self.lines.push(line);
            alike.push(self.lines.len());
            self.lines.len()
        });
        self.seen.insert(line.as_ptr(), n);
        n
    }
}
/// Some clips of a track, whatever their order.
fn shown<'a>(
    texts: &mut Texts<'a>,
    track: &'a Track,
    some: impl Fn(&&'a Clip) -> bool,
) -> Vec<String> {
    let clips = track.clips.iter().filter(some);
    let mut clips = clips.map(|c| texts.of(c)).collect::<Vec<_>>();
    clips.sort_unstable();
    clips
}
impl Document {
    /// Whether this clip may have a gain.
    pub(super) fn raised(&self, clip: usize) -> bool {
        match self.clips[clip].gain {
            Named::None => false,
            Named::Row(_) => true,
            Named::Unread => self.gains,
        }
    }
    /// The gain this clip plays with. None if it has one that cannot be read.
    pub(super) fn heard(&self, clip: usize) -> Option<Heard> {
        match self.clips[clip].gain {
            Named::Row(row) => Some(self.levels.get(&row)?.clone()),
            Named::Unread if self.gains => None,
            _ => Some((1., Arc::default())),
        }
    }
}
/// What the user has to know of the gain that is not applied, from the clips on
/// the tracks.
pub(super) fn unheard(doc: &Document, lanes: &[Placed]) -> Vec<Value> {
    let mut named = BTreeSet::new();
    let mut held = BTreeSet::new();
    // Where the clips of a lane start, with their numbers.
    let placed = |lane: &Placed| {
        let all = lane.events.iter().map(|&e| (lane.starts[e], e));
        let events = &doc.playlists[lane.list].events;
        all.map(|(at, e)| (at, events[e].index)).collect::<Vec<_>>()
    };
    for (n, lane) in lanes.iter().enumerate() {
        // Both sides of a stereo clip are one to the user, if both are not heard.
        let (other, own, its) = match (lane.width, lane.channel) {
            (2, 0) => (lanes.get(n + 1), ".L", ".R"),
            (2, _) => (lanes.get(n - 1), ".R", ".L"),
            _ => (None, "", ""),
        };
        let other = other.map_or(vec![], placed).into_iter();
        let other = other.filter(|(_, clip)| doc.heard(*clip).is_none());
        let other = other.map(|(at, clip)| (at, doc.clips[clip].name.as_str()));
        let other = other.collect::<HashSet<_>>();
        for (at, clip) in placed(lane) {
            if !doc.raised(clip) {
                continue;
            }
            let c = &doc.clips[clip];
            held.insert(doc.media[c.media].name.as_str());
            if doc.heard(clip).is_some() {
                continue;
            }
            let name = c.name.as_str();
            let bare = name.strip_suffix(own);
            let bare = bare.filter(|b| other.contains(&(at, &*format!("{b}{its}"))));
            named.insert(bare.unwrap_or(name));
        }
    }
    let mut out = Vec::new();
    if !named.is_empty() {
        out.push(json!({"clip_gain_unread":named}));
    }
    if !held.is_empty() {
        out.push(json!({"clip_gain_held":held}));
    }
    out
}
/// So many names go into one line.
const NAMES: usize = 12;
/// The line for one of these.
pub(super) fn describe(v: &Value) -> Option<String> {
    let list = |k: &str, what: &str| {
        let all = v[k].as_array()?;
        let some = all.iter().take(NAMES).filter_map(Value::as_str);
        let some = some.collect::<Vec<_>>().join(", ");
        let more = match all.len().saturating_sub(NAMES) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        Some(format!("{what}: {some}{more}"))
    };
    let clips = "The clip gain of these clips could not be read and is not applied";
    let held = "Because of clip gain, changes to clips of these recordings cannot be saved in the Pro Tools session yet";
    list("clip_gain_unread", clips).or_else(|| list("clip_gain_held", held))
}
/// The recordings that a clip with a gain shows. A save does not write gains yet,
/// so a new clip of them could end up with that of another.
/// All clips of such a recording have to stay as they are.
#[derive(Default)]
pub(super) struct Held {
    pub all: BTreeSet<PathBuf>,
    /// Those with a gain that cannot be read, so that no clip shows it.
    unread: BTreeSet<PathBuf>,
}
pub(super) fn held(doc: &Document, lanes: &[Placed], session: &Session) -> Held {
    let mut out = Held::default();
    for lane in lanes {
        let Some(track) = save::find(&session.tracks, lane.origin) else {
            continue;
        };
        for (clip, &event) in track.clips.iter().zip(&lane.events) {
            let index = doc.playlists[lane.list].events[event].index;
            if doc.raised(index) {
                out.all.insert(clip.media.clone());
            }
            if doc.heard(index).is_none() {
                out.unread.insert(clip.media.clone());
            }
        }
    }
    out
}
/// The mark shows that a clip can have come from elsewhere, though not that it had
/// a gain there which cannot be read. The rest of the track is written, so this is not about its clips.
const REPLACED: &str = "clip gain of colored or quantized clips";
/// Time that clips with a gain take, in order and without overlaps.
pub(super) fn spans<'a>(clips: impl Iterator<Item = &'a Clip>) -> Vec<(u64, u64)> {
    let mut all = clips
        .map(|c| (c.start, c.start.saturating_add(c.frames)))
        .collect::<Vec<_>>();
    all.sort_unstable();
    let mut out = Vec::<(u64, u64)>::new();
    for (start, end) in all {
        match out.last_mut() {
            Some(last) if start < last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}
/// The tracks on which such a clip is not in every field what it was on opening,
/// or anything that plays with it in another channel of the same track. They are
/// named, and keep their clips. `user` has the tracks as the user sees them,
/// with those that `now` has in two sides.
pub(super) fn touched(
    user: &Session,
    whole: &[(&Track, [Option<u64>; 2])],
    now: &Session,
    (before, lanes): (&Session, &[Placed]),
    held: &Held,
) -> (Vec<save::Lost>, BTreeSet<u64>) {
    let (mut lost, mut locked) = (Vec::new(), BTreeSet::new());
    if held.all.is_empty() {
        return (lost, locked);
    }
    let mut joined = before.clone();
    joined.join_sides();
    // Channels that open apart from each other are still one track in the file.
    let mut rows = Vec::<Vec<u64>>::new();
    for lane in lanes {
        match rows.last_mut() {
            Some(row) if lane.channel > 0 => row.push(lane.origin),
            _ => rows.push(vec![lane.origin]),
        }
    }
    let raised = |c: &&Clip| c.files().any(|f| held.all.contains(f.0));
    let unread = |c: &&Clip| c.files().any(|f| held.unread.contains(f.0));
    let beside = |session: &Session, row: &[u64], origin: u64, which: &dyn Fn(&&Clip) -> bool| {
        let others = row.iter().filter(|o| **o != origin);
        let others = others.filter_map(|o| save::find(&session.tracks, *o));
        spans(others.flat_map(|t| &t.clips).filter(|c| which(c)))
    };
    let near = |c: &Clip, beside: &[(u64, u64)]| {
        let n = beside.partition_point(|s| s.0 < c.start.saturating_add(c.frames));
        n > 0 && c.start < beside[n - 1].1
    };
    let mut texts = Texts::default();
    for track in &user.tracks {
        let Some(origin) = track.origin else { continue };
        let pair = whole.iter().find(|w| std::ptr::eq(w.0, track)).map(|w| w.1);
        let opened = if pair.is_some() { &joined } else { before };
        let Some(old) = save::find(&opened.tracks, origin) else {
            continue;
        };
        let sides = match pair {
            Some(sides) => sides.into_iter().flatten().collect(),
            None => {
                let row = rows.iter().find(|r| r.contains(&origin));
                row.cloned().unwrap_or_default()
            }
        };
        let [new, was] = match pair {
            Some(_) => [vec![], vec![]],
            None => [user, before].map(|s| beside(s, &sides, origin, &raised)),
        };
        let silent = match pair {
            Some(_) => vec![],
            None => beside(user, &sides, origin, &unread),
        };
        let clips = shown(&mut texts, track, |c| raised(c) || near(c, &new));
        let before = shown(&mut texts, old, |c| raised(c) || near(c, &was));
        if clips != before {
            for side in sides {
                let there = save::find(&now.tracks, side);
                if locked.insert(side)
                    && let Some(there) = there
                {
                    lost.push(save::Lost::of(there, "clips"));
                }
            }
        }
        let marked = |c: &Clip| c.props.color.is_some() || c.props.moved != 0;
        let mut clips = track.clips.iter();
        if clips.any(|c| marked(c) && (unread(&c) || near(c, &silent))) {
            lost.push(save::Lost::of(track, REPLACED));
        }
    }
    (lost, locked)
}
