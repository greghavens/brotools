//! Puts moved, trimmed, split and faded clips back into their playlists.
//! Clips nobody touched keep their own records. A track that asks for
//! something the format or this writer cannot say stays as it was.
use super::{
    Clock, Placed, TOUCH,
    container::MAX_NAME,
    document::{AudioClip, Document, Fade, FadeKind, Position},
    gain, levels, looks,
    recordings::{Added, New},
    save::{Tracks, find},
    tree::{self, Node, Part},
};
use brotools_engine::{Clip, FadeShape, Result, Session};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

/// A linear ramp, as the original format knows it.
const EQUAL: u8 = 2;

/// What a listener hears of a clip, however its fades were noted down.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Heard {
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
    pub fade_in: u64,
    pub fade_out: u64,
    muted: bool,
    gain: levels::Heard,
}
impl Heard {
    /// None if the original format has no words for it.
    pub fn of(clip: &Clip) -> Option<Self> {
        let end = clip.offset.checked_add(clip.frames)?;
        let (mut fade_in, mut fade_out) = (0, 0);
        if let Some(f) = clip.fades {
            // Splits leave ramps behind. Those outside the clip are silent
            // history, those cut in half cannot be told.
            if f.fade_in > 0 && f.first.checked_add(f.fade_in)? > clip.offset {
                (f.first == clip.offset && f.in_shape == FadeShape::Linear).then_some(())?;
                fade_in = f.fade_in;
            }
            if f.fade_out > 0 && f.end.checked_sub(f.fade_out)? < end {
                (f.end == end && f.out_shape == FadeShape::Linear).then_some(())?;
                fade_out = f.fade_out;
            }
        }
        let fits = fade_in.checked_add(fade_out)? <= clip.frames;
        let mut props = clip.props.clone();
        (props.color, props.file_color, props.moved) = (None, None, 0);
        let line = std::mem::take(&mut props.line);
        (props.is_plain() && clip.frames > 0 && fits).then_some(Self {
            start: clip.start,
            offset: clip.offset,
            frames: clip.frames,
            fade_in,
            fade_out,
            muted: clip.muted,
            gain: (clip.gain, line),
        })
    }
    /// Whether a file that says `other` has this one in it. A gain goes through
    /// decibels there. A clip with a line reads as 1, which no other gain becomes.
    pub fn is_in(&self, other: &Self) -> bool {
        let mut a = self.clone();
        if a.gain.0 != other.gain.0 {
            a.gain.0 = levels::kept(a.gain.0).unwrap_or(a.gain.0);
        }
        a == *other
    }
    fn end(&self) -> u64 {
        self.start + self.frames
    }
}

enum Row {
    /// An event of the playlist, unchanged.
    Kept(usize),
    /// A clip record, the event whose look it takes over, whether it is muted, and the
    /// number of its color.
    Clip(usize, Option<usize>, bool, i16),
    Fade(usize),
}
struct Event {
    at: u64,
    row: Row,
}

/// Media, channel, offset, length and the clip gain, if it can be read.
type Record = (usize, u32, u64, u64, Option<u32>);

/// Records added so far, behind those the session came with.
pub(super) struct Book<'a> {
    doc: &'a Document,
    /// Recordings with a clip gain that cannot be read. Their clips stay as they are.
    held: &'a BTreeSet<PathBuf>,
    clips: Vec<Node>,
    /// What every clip record shows.
    spans: Vec<Record>,
    /// The added record for a span. Copies that were cut alike share one.
    known: HashMap<Record, usize>,
    gains: gain::Entries<'a>,
    /// A clip record of every recording and channel.
    first: BTreeMap<(usize, u32), usize>,
    /// The numbers that names of the session have already, with its new recordings.
    taken: Taken<'a>,
    /// How many more clips can be compared to find those that new ones came from.
    looks: usize,
    /// The last number of each name.
    numbers: HashMap<Stem<'a>, u32>,
    /// Names that got a number since the last mark.
    given: Vec<(Stem<'a>, u32)>,
    fades: Vec<Node>,
    fade_rows: usize,
    clip_rows: Vec<Node>,
    /// Bytes that can still be added.
    room: usize,
    /// Whether that was not enough at any time.
    short: bool,
    /// The same for anything else that all tracks share.
    limited: bool,
}
/// A name up to its number, and the side behind that. Both sides of a stereo clip
/// share a name up to there.
type Stem<'a> = (&'a str, &'a str);
fn stem(name: &str) -> Stem<'_> {
    match name.ends_with(".L") || name.ends_with(".R") {
        true => name.split_at(name.len() - 2),
        false => (name, ""),
    }
}
/// Runs of numbers that are in use, by name.
struct Taken<'a>(HashMap<Stem<'a>, Vec<(u32, u32)>>);
impl<'a> Taken<'a> {
    fn of(clips: &'a [AudioClip]) -> Self {
        let mut all = HashMap::<_, Vec<_>>::new();
        for name in clips.iter().map(|c| c.name.as_str()) {
            let (rest, side) = stem(name);
            let Some((stem, digits)) = rest.rsplit_once('-') else {
                continue;
            };
            // Only in the form that new names have.
            let plain = digits.len() == 2 || digits.len() > 2 && !digits.starts_with('0');
            let plain = plain && digits.bytes().all(|b| b.is_ascii_digit());
            if let Some(n) = digits.parse::<u32>().ok().filter(|_| plain) {
                all.entry((stem, side)).or_default().push((n, n));
            }
        }
        for runs in all.values_mut() {
            runs.sort_unstable();
            runs.dedup_by(|next, run| {
                let joined = next.0 <= run.1.saturating_add(1);
                if joined {
                    run.1 = next.1;
                }
                joined
            });
        }
        Self(all)
    }
    /// The first number behind this one that is not in use.
    fn next(&self, stem: Stem, last: u32) -> Option<u32> {
        let next = last.checked_add(1)?;
        let runs = self.0.get(&stem).map_or(&[][..], Vec::as_slice);
        match runs.get(runs.partition_point(|r| r.1 < next)) {
            Some(run) if run.0 <= next => run.1.checked_add(1),
            _ => Some(next),
        }
    }
}
/// How many clips, fades and gains were added, and the room there was.
pub(super) type Mark = (usize, usize, usize, usize);
/// The numbers, identities and frames of a new row take less than this.
const FIELDS: usize = 256;
impl<'a> Book<'a> {
    pub fn new(
        doc: &'a Document,
        held: &'a BTreeSet<PathBuf>,
        clip_rows: Vec<Node>,
        fade_rows: usize,
        room: usize,
    ) -> Self {
        // No part can be cut out of most stretched clips.
        let stretched = |n: usize| {
            let core = clip_rows.get(n).and_then(|r| r.of(0x2628).next());
            core.is_some_and(|c| c.of(0x2636).next().is_some())
        };
        let mut first = BTreeMap::new();
        for (n, c) in doc.clips.iter().enumerate() {
            if doc.heard(n).is_some() {
                let found = first.entry((c.media, c.channel)).or_insert(n);
                if stretched(*found) && !stretched(n) {
                    *found = n;
                }
            }
        }
        let span =
            |(n, c): (usize, &AudioClip)| (c.media, c.channel, c.offset, c.frames, doc.entry(n));
        Self {
            doc,
            held,
            clips: vec![],
            spans: doc.clips.iter().enumerate().map(span).collect(),
            known: HashMap::new(),
            gains: gain::Entries::of(doc),
            first,
            numbers: HashMap::new(),
            given: vec![],
            taken: Taken::of(&doc.clips),
            looks: LOOKS,
            fades: vec![],
            fade_rows,
            clip_rows,
            room,
            short: false,
            limited: false,
        }
    }
    /// Makes sure there is room for a row before it is made.
    fn reserve(&mut self, size: usize) -> Option<()> {
        let left = self.room.checked_sub(size.checked_add(FIELDS)?);
        self.short |= left.is_none();
        self.room = left?;
        Some(())
    }
    fn record(&self, n: usize) -> &Node {
        match n.checked_sub(self.clip_rows.len()) {
            None => &self.clip_rows[n],
            Some(n) => &self.clips[n],
        }
    }
    /// A record for this part of a recording, based on the clip it was cut from.
    fn clip(
        &mut self,
        base: usize,
        (offset, frames): (u64, u64),
        gain: &levels::Heard,
    ) -> Option<usize> {
        let (media, channel, .., own) = *self.spans.get(base)?;
        let had = self.gains.added();
        let entry = self.gains.find((media, offset), own, gain)?;
        if self.gains.added() > had {
            self.reserve(0)?;
        }
        let wanted = (media, channel, offset, frames, Some(entry));
        if self.spans[base] == wanted {
            return Some(base);
        }
        if let Some(&known) = self.known.get(&wanted) {
            return Some(known);
        }
        let name = self.name(base)?;
        self.reserve(self.record(base).size() + name.len())?;
        let row = cut(
            self.record(base),
            &name,
            offset,
            frames,
            (None, self.doc.field(base, entry)?),
        )?;
        self.clips.push(row);
        self.known.insert(wanted, self.spans.len());
        self.spans.push(wanted);
        Some(self.spans.len() - 1)
    }
    /// A name that no clip has yet. None if it is too long to be read again.
    ///
    /// No two numbers or names to start from lead to the same one, so only those
    /// that the session came with can be in the way.
    pub fn name(&mut self, base: usize) -> Option<String> {
        let stem = stem(&self.doc.clips.get(base)?.name);
        let last = self.numbers.entry(stem).or_default();
        let next = self.taken.next(stem, *last);
        let name = next.map(|n| format!("{}-{n:02}{}", stem.0, stem.1));
        // Names of other tracks can have made the number longer.
        let Some((next, name)) = next.zip(name.filter(|n| n.len() <= MAX_NAME)) else {
            self.limited = true;
            return None;
        };
        *last = next;
        self.given.push((stem, next));
        Some(name)
    }
    /// The gain entry that a clip record names, if a clip with it is there after
    /// opening.
    fn names(&self, record: usize) -> Option<u32> {
        let &(.., frames, entry) = self.spans.get(record)?;
        entry.filter(|n| *n != gain::NONE && frames > 0)
    }
    /// Starts the next track. What was added before stays.
    pub fn mark(&mut self) -> Mark {
        self.given.clear();
        let gains = self.gains.added();
        (self.clips.len(), self.fades.len(), gains, self.room)
    }
    /// Forgets the records added since the last mark, which had these counts.
    pub fn rewind(&mut self, (clips, fades, gains, room): Mark) {
        self.room = room;
        for (name, number) in self.given.drain(..).rev() {
            self.numbers.insert(name, number - 1);
        }
        self.gains.rewind(gains);
        self.clips.truncate(clips);
        self.fades.truncate(fades);
        let end = self.clip_rows.len() + clips;
        for span in self.spans.drain(end..) {
            self.known.remove(&span);
        }
    }
    pub fn fade(&mut self, kind: FadeKind, before: u64, length: u64) -> Option<usize> {
        self.reserve(0)?;
        self.fades.push(fade(kind, before, length));
        Some(self.fade_rows + self.fades.len() - 1)
    }
}

/// The fewest bytes that hold a number.
pub(super) fn packed(n: u64) -> Vec<u8> {
    let used = 8 - n.leading_zeros() as usize / 8;
    n.to_le_bytes()[..used].to_vec()
}
fn fade(kind: FadeKind, before: u64, length: u64) -> Node {
    let (before, length) = (packed(before), packed(length));
    let mut body = vec![0; 5];
    body.push((length.len() << 4 | before.len()) as u8);
    body.extend([0; 2]);
    body.extend(before);
    body.extend(length);
    let (code, rest) = match kind {
        FadeKind::Cross => (1, 20),
        FadeKind::Out => (2, 13),
        FadeKind::In => (3, 10),
    };
    body.extend([code, EQUAL]);
    body.extend(vec![0; rest]);
    Node::new(0x262f, 2, body)
}
fn number(bytes: &[u8]) -> u64 {
    let mut all = [0; 8];
    all[..bytes.len()].copy_from_slice(bytes);
    u64::from_le_bytes(all)
}

/// A copy of a clip record for another part of the same recording, or of one
/// that starts at the given time of day. `gain` is the entry it names from then on,
/// or None if it has no place for one that is known.
pub(super) fn cut(
    old: &Node,
    name: &str,
    offset: u64,
    frames: u64,
    (recorded, gain): (Option<u64>, Option<u32>),
) -> Option<Node> {
    let mut row = old.clone();
    let place = row.parts.iter().position(|p| p.is(0x2628))?;
    let Part::Node(core) = &mut row.parts[place] else {
        return None;
    };
    let Part::Bytes(head) = core.parts.first()? else {
        return None;
    };
    let named = number(head.get(..4)?) as usize;
    let mut at = 4usize.checked_add(named)?;
    let widths = head.get(at..at + 5)?.to_vec();
    at += 5;
    // Two more numbers follow with an unknown meaning in the low halves.
    if (widths[1] | widths[2]) & 15 != 0 {
        return None;
    }
    let mut next = |width: u8| {
        let bytes = head.get(at..at + usize::from(width)).filter(|_| width <= 8);
        at += usize::from(width);
        bytes.map(number)
    };
    let old_offset = next(widths[1] >> 4)?;
    let old_frames = next(widths[2] >> 4)?;
    // Where the clip was recorded, and where the user last put it.
    let stamps = [next(widths[3] & 15)?, next(widths[3] >> 4)?];
    // Nothing was recorded ahead of the session start.
    let moved = |stamp: u64| match recorded {
        // Both are this in every untouched clip of five real sessions.
        Some(time) => time.checked_add(offset),
        None => Some(stamp.checked_add(offset)?.saturating_sub(old_offset)),
    };
    let [first, second] = [moved(stamps[0])?, moved(stamps[1])?].map(packed);
    let mut rest = head.get(at..)?.to_vec();
    // Newer sessions end the clip with a second identity. The numbers ahead of
    // the rest can look like one.
    let (end, ahead) = match &mut *core.parts {
        [_] => (
            Some(&mut rest),
            4 + usize::from((widths[4] >> 4) + (widths[4] & 15)),
        ),
        [_, .., Part::Bytes(end)] => (Some(end), 0),
        _ => (None, 0),
    };
    // Older ones have none, and their last bytes say which gain the clip has.
    if let Some(end) = end {
        let size = end.len().saturating_sub(ahead);
        if !gain::PLAIN.contains(&size)
            && let Some(id) = end.last_chunk_mut::<16>().filter(|id| random(id))
        {
            renew(id, (1, name, offset, frames));
        }
        if let Some(gain) = gain {
            gain::ENDS.contains(&size).then_some(())?;
            let at = ahead + gain::FIELD;
            end.get_mut(at..at + 4)?
                .copy_from_slice(&gain.to_le_bytes());
        }
    }
    let (o, l) = (packed(offset), packed(frames));
    let mut body = (name.len() as u32).to_le_bytes().to_vec();
    body.extend(name.as_bytes());
    body.extend([
        widths[0],
        (o.len() << 4) as u8,
        (l.len() << 4) as u8,
        (second.len() << 4 | first.len()) as u8,
        widths[4],
    ]);
    for part in [o, l, first, second, rest] {
        body.extend(part);
    }
    core.parts[0] = Part::Bytes(body);
    for child in core.nodes() {
        conform(child, (old_offset, old_frames), (offset, frames))?;
    }
    let Some(Part::Bytes(tail)) = row.parts.get_mut(place + 1) else {
        return None;
    };
    let id = tail.get_mut(IDENTITY..)?.first_chunk_mut::<16>()?;
    renew(id, (0, name, offset, frames));
    Some(row)
}
/// Where the identity of a clip lies behind its core. All 911 clips of five real
/// sessions have it there.
pub(super) const IDENTITY: usize = 23;
/// Whether an identity is marked as a random one.
pub(super) fn random(id: &[u8; 16]) -> bool {
    id[6] >> 4 == 4 && id[8] >> 6 == 2
}
/// Another random identity. The same edit gets the same one again.
fn renew(id: &mut [u8; 16], from: impl Hash) {
    for (half, bytes) in id.chunks_mut(8).enumerate() {
        let mut hash = DefaultHasher::new();
        (half, &from, &*bytes).hash(&mut hash);
        bytes.copy_from_slice(&hash.finish().to_le_bytes());
    }
    id[6] = id[6] & 0x0f | 0x40;
    id[8] = id[8] & 0x3f | 0x80;
}
/// Clips can note their range in samples and in the ticks of their source.
/// One straight line is easy to extend. Anything longer was stretched.
fn conform(node: &mut Node, old: (u64, u64), new: (u64, u64)) -> Option<()> {
    let [Part::Bytes(b)] = node.parts.as_mut_slice() else {
        return None;
    };
    if node.kind != 0x2636 || b.len() != 62 {
        return None;
    }
    let (from, to) = (number(&b[42..50]), number(&b[54..62]));
    let same = (number(&b[34..42]), number(&b[50..54])) == old;
    if !same || to <= from || old.1 == 0 {
        return None;
    }
    let pace = (to - from) as f64 / old.1 as f64;
    let tick = |frame: u64| {
        let away = (frame as f64 - old.0 as f64) * pace;
        from.checked_add_signed(away.round() as i64)
    };
    let (first, last) = (tick(new.0)?, tick(new.0 + new.1)?);
    b[34..42].copy_from_slice(&new.0.to_le_bytes());
    b[42..50].copy_from_slice(&first.to_le_bytes());
    b[50..54].copy_from_slice(&u32::try_from(new.1).ok()?.to_le_bytes());
    b[54..62].copy_from_slice(&last.to_le_bytes());
    Some(())
}

/// Start and number of the clips that show the same part of a recording.
type Alike<'a> = HashMap<(&'a Path, u64, u64), Vec<(u64, usize)>>;
/// The last ends of clips in the order of the timeline, in a tree that has the
/// highest below each node. The first is unused.
struct Ends(Vec<u64>);
impl Ends {
    fn new(count: usize) -> Self {
        Self(vec![0; 2 * count.next_power_of_two()])
    }
    fn set(&mut self, place: usize, end: u64) {
        let mut node = self.0.len() / 2 + place;
        while node > 0 {
            self.0[node] = self.0[node].max(end);
            node /= 2;
        }
    }
    fn highest(&self) -> u64 {
        self.0[1]
    }
    /// The first from this place on that ends there or later. No end is 0.
    fn first(&self, place: usize, end: u64) -> Option<usize> {
        let size = self.0.len() / 2;
        let mut node = Some(size + place).filter(|n| *n < 2 * size)?;
        while self.0[node] < end {
            // Up to where another branch goes on behind this one.
            node >>= node.trailing_ones();
            if node == 0 {
                return None;
            }
            node += 1;
        }
        while node < size {
            node = 2 * node + usize::from(self.0[2 * node] < end);
        }
        Some(node - size)
    }
    /// The last one ahead of this place that ends there or later.
    fn last(&self, place: usize, end: u64) -> Option<usize> {
        let size = self.0.len() / 2;
        let mut node = size + place.checked_sub(1)?;
        while self.0[node] < end {
            node >>= node.trailing_zeros();
            if node == 1 {
                return None;
            }
            node -= 1;
        }
        while node < size {
            node = 2 * node + usize::from(self.0[2 * node + 1] >= end);
        }
        Some(node - size)
    }
}
/// A session that takes more is refused, as the wrong clip can be one that no part
/// can be cut out of.
const LOOKS: usize = 1_000_000;
/// Recordings by path, with what is known to be in them.
type Media<'a> = BTreeMap<&'a Path, (usize, Option<&'a str>)>;

/// Where the clips of a lane came from.
struct Lane<'a> {
    placed: &'a Placed,
    before: &'a [Clip],
    now: &'a [Clip],
}
impl Lane<'_> {
    /// Which clip of `now` still is which clip of `before`. A clip stays only
    /// together with every fade that touches it.
    fn kept(&self) -> Option<Vec<Option<usize>>> {
        let mut texts = gain::Texts::default();
        let mut free = HashMap::<_, VecDeque<usize>>::new();
        for (n, clip) in self.now.iter().enumerate() {
            free.entry(texts.of(clip)).or_default().push_back(n);
        }
        let mut kept = self
            .before
            .iter()
            .map(|c| free.get_mut(&texts.of(c))?.pop_front())
            .collect::<Vec<_>>();
        let mut touching = vec![vec![]; kept.len()];
        for held in &self.placed.ramps {
            held.clips.iter().for_each(|&c| touching[c].push(held));
        }
        let mut gone = (0..kept.len())
            .filter(|&c| kept[c].is_none())
            .collect::<Vec<_>>();
        while let Some(clip) = gone.pop() {
            for held in &touching[clip] {
                // It was reported when the session opened. Do not lose it now.
                if !held.applied {
                    return None;
                }
                for &c in &held.clips {
                    if kept[c].take().is_some() {
                        gone.push(c);
                    }
                }
            }
        }
        Some(kept)
    }
    /// Whether a fade that stays would find one of these new edges on reading.
    fn caught(&self, dropped: &BTreeSet<usize>, new: &[(u64, u64)]) -> bool {
        let sorted = |edge: fn(&(u64, u64)) -> u64| {
            let mut all = new.iter().map(edge).collect::<Vec<_>>();
            all.sort_unstable();
            all
        };
        let (starts, ends) = (sorted(|e| e.0), sorted(|e| e.1));
        let near = |edges: &[u64], at: u64| {
            let next = edges.partition_point(|&e| e < at.saturating_sub(TOUCH));
            edges.get(next).is_some_and(|&e| e <= at + TOUCH)
        };
        let mut ramps = self.placed.ramps.iter();
        ramps.any(|held| {
            let at = self.placed.starts[held.event];
            !held.inactive
                && !dropped.contains(&held.event)
                && (held.kind != FadeKind::Out && near(&starts, at)
                    || held.kind != FadeKind::In && near(&ends, at))
        })
    }
    /// The clips that new ones were most likely cut from: one that shows the same
    /// part, or else the most of it. Of those, it is the closest. None if there are
    /// too many to compare.
    fn parents(&self, new: &[usize], looks: &mut usize) -> Option<HashMap<usize, usize>> {
        let mut alike = Alike::new();
        let mut shown = HashMap::<_, Vec<_>>::new();
        for (n, c) in self.before.iter().enumerate() {
            let (path, end) = (c.media.as_path(), c.offset + c.frames);
            alike
                .entry((path, c.offset, end))
                .or_default()
                .push((c.start, n));
            shown.entry(path).or_default().push((c.start, n));
        }
        alike.values_mut().for_each(|p| p.sort_unstable());
        let mut cuts = HashMap::<_, Vec<_>>::new();
        for &n in new {
            cuts.entry(self.now[n].media.as_path()).or_default().push(n);
        }
        let mut out = HashMap::new();
        for (path, mut cuts) in cuts {
            let Some(places) = shown.get_mut(path) else {
                continue;
            };
            places.sort_unstable();
            let part = |place: usize| {
                let clip = &self.before[places[place].1];
                (clip.offset, clip.offset + clip.frames)
            };
            let mut parts = (0..places.len()).map(|p| (part(p), p)).collect::<Vec<_>>();
            parts.sort_unstable();
            let mut spans = parts.iter().map(|p| p.0).collect::<Vec<_>>();
            spans.dedup();
            // Those that begin ahead of a cut are in the tree when it is its turn.
            cuts.sort_by_key(|&n| self.now[n].offset);
            let mut ends = Ends::new(places.len());
            let mut parts = parts.into_iter().peekable();
            for n in cuts {
                let clip = &self.now[n];
                let (at, from, to) = (clip.start, clip.offset, clip.offset + clip.frames);
                while let Some(((_, end), place)) = parts.next_if(|p| p.0.0 <= from) {
                    ends.set(place, end);
                }
                let away = |p: &(u64, usize)| (p.0.abs_diff(at), p.1);
                let closest = |(from, end)| {
                    let places = alike.get(&(path, from, end))?;
                    let next = places.partition_point(|p| p.0 < at);
                    let near = &places[next.saturating_sub(1)..(next + 1).min(places.len())];
                    near.iter().map(away).min()
                };
                if let Some((_, same)) = closest((from, to)) {
                    out.insert(n, same);
                    continue;
                }
                // Of those ahead, the ones that end last have the most, or all that
                // end behind the clip.
                let last = ends.highest().min(to);
                let mut most = last.saturating_sub(from);
                let mut best = None;
                if most > 0 {
                    let next = places.partition_point(|p| p.0 < at);
                    let found = [ends.last(next, last), ends.first(next, last)]
                        .into_iter()
                        .flatten();
                    best = found.map(|p| away(&places[p])).min();
                }
                let behind = spans.partition_point(|s| s.0 <= from);
                for &span in &spans[behind..] {
                    *looks = looks.checked_sub(1)?;
                    let shared = span.1.min(to).saturating_sub(span.0);
                    if shared > 0 && shared >= most {
                        let found = closest(span);
                        if shared > most || found < best {
                            (most, best) = (shared, found);
                        }
                    }
                    if to.saturating_sub(span.0) < most.max(1) {
                        break;
                    }
                }
                out.extend(best.map(|b| (n, b.1)));
            }
        }
        Some(out)
    }

    /// The events of the changed playlist, in order.
    fn events(&self, book: &mut Book, media: &Media) -> Option<Vec<Event>> {
        // The same path can hold another recording by now.
        let swapped = |c: &Clip| {
            let found = media.get(c.media.as_path()).and_then(|m| m.1);
            c.sha256.is_some() && found.is_some() && c.sha256.as_deref() != found
        };
        // A playlist holds one channel, so a stereo clip needs a stereo track.
        let wide = |c: &Clip| {
            let index = media.get(c.media.as_path()).map(|m| m.0);
            let both = index.is_some_and(|n| book.doc.media[n].channels > 1);
            c.right.is_some() || both && self.placed.width != 2
        };
        // Recordings that are not in the list cannot be placed.
        let absent = |c: &Clip| !media.contains_key(c.media.as_path());
        if self.now.iter().any(|c| absent(c) || swapped(c) || wide(c)) {
            return None;
        }
        let kept = self.kept()?;
        let list = &book.doc.playlists[self.placed.list];
        let stays = kept.iter().flatten().copied().collect::<BTreeSet<_>>();
        let gone = self.before.iter().zip(&kept);
        let gone = gone.filter(|c| c.1.is_none()).map(|c| c.0);
        let new = self.now.iter().enumerate();
        let new = new.filter(|c| !stays.contains(&c.0)).map(|c| c.1);
        if gone.chain(new).any(|c| book.held.contains(&c.media)) {
            return None;
        }
        let mut dropped = BTreeSet::new();
        for (clip, _) in kept.iter().enumerate().filter(|k| k.1.is_none()) {
            dropped.insert(self.placed.events[clip]);
        }
        let mut old = Vec::new();
        for held in &self.placed.ramps {
            if held.clips.iter().any(|&c| kept[c].is_none()) {
                dropped.insert(held.event);
                old.push(book.doc.fades[list.events[held.event].index]);
            }
        }
        // Curves other than the plain one play as straight lines here. Writing
        // such a fade anew would flatten the original.
        if old.iter().any(|f: &Fade| f.curve != EQUAL) {
            return None;
        }

        let mut order = (0..self.now.len()).collect::<Vec<_>>();
        order.sort_by_key(|&n| self.now[n].start);
        let fresh = |n: usize| !stays.contains(&n);
        // No room is spent on a track that cannot be written anyway.
        let odd = |n: &usize| fresh(*n) && Heard::of(&self.now[*n]).is_none();
        if order.iter().any(odd) {
            return None;
        }
        let mut splices = HashMap::new();
        for f in old.iter().filter(|f| f.kind == FadeKind::Cross) {
            splices.entry(f.length).or_insert(f.before);
        }
        // An overlap hides one clip unless a crossfade spans exactly it.
        let mut cross = BTreeMap::new();
        let mut reach = 0;
        for (i, &n) in order.iter().enumerate() {
            let clip = &self.now[n];
            let end = clip.start.checked_add(clip.frames)?;
            let prior = i.checked_sub(1).map(|p| order[p]);
            if let Some(p) = prior.filter(|&p| fresh(n) || fresh(p)) {
                let stop = self.now[p].start + self.now[p].frames;
                if reach > clip.start {
                    return None;
                }
                if let Some(shared) = stop.checked_sub(clip.start).filter(|s| *s > 0) {
                    let (a, b) = (Heard::of(&self.now[p])?, Heard::of(clip)?);
                    let joined = a.fade_out == shared && b.fade_in == shared;
                    if !(joined && fresh(n) && fresh(p) && stop <= end) {
                        return None;
                    }
                    let before = splices.get(&shared).copied().unwrap_or(shared / 2);
                    cross.insert(n, (before, shared));
                    cross.insert(p | NEXT, (before, shared));
                }
            }
            if let Some(p) = prior {
                reach = reach.max(self.now[p].start + self.now[p].frames);
            }
        }

        let mut out = Vec::new();
        let mut edges = Vec::new();
        for (n, &at) in self.placed.starts.iter().enumerate() {
            if !dropped.contains(&n) {
                let row = Row::Kept(n);
                out.push(Event { at, row });
            }
        }
        order.retain(|&n| fresh(n));
        let parents = self.parents(&order, &mut book.looks);
        book.limited |= parents.is_none();
        let parents = parents?;
        for &n in &order {
            let clip = Heard::of(&self.now[n])?;
            let look = parents.get(&n).map(|&p| self.placed.events[p]);
            let base = match look {
                Some(event) => list.events[event].index,
                None => {
                    let media = media.get(self.now[n].media.as_path())?.0;
                    let side = match book.doc.media[media].channels > 1 {
                        true => u32::try_from(self.placed.channel).ok()?,
                        false => 0,
                    };
                    *book.first.get(&(media, side))?
                }
            };
            let (mut start, mut offset) = (clip.start, clip.offset);
            let (mut end, mut plain_in, mut plain_out) = (clip.end(), true, true);
            if let Some((before, length)) = cross.get(&n) {
                start += before;
                offset += before;
                plain_in = false;
                let row = Row::Fade(book.fade(FadeKind::Cross, *before, *length)?);
                out.push(Event { at: start, row });
            }
            if let Some((before, length)) = cross.get(&(n | NEXT)) {
                end -= length - before;
                plain_out = false;
            }
            if end <= start {
                return None;
            }
            if plain_in && clip.fade_in > 0 {
                let row = Row::Fade(book.fade(FadeKind::In, 0, clip.fade_in)?);
                out.push(Event { at: start, row });
            }
            if plain_out && clip.fade_out > 0 {
                let row = Row::Fade(book.fade(FadeKind::Out, clip.fade_out, clip.fade_out)?);
                out.push(Event { at: end, row });
            }
            edges.push((start, end));
            let record = book.clip(base, (offset, end - start), &clip.gain)?;
            let color = self.now[n].props.file_color.unwrap_or(looks::NONE);
            let row = Row::Clip(record, look, clip.muted, color);
            out.push(Event { at: start, row });
        }
        if self.caught(&dropped, &edges) {
            return None;
        }
        // Fades sit ahead of the clip they share a position with.
        out.sort_by_key(|e| {
            let fade = match e.row {
                Row::Kept(n) => list.events[n].fade,
                Row::Clip(..) => false,
                Row::Fade(_) => true,
            };
            (e.at, !fade)
        });
        Some(out)
    }
}
/// Marks the crossfade behind a clip, next to the one ahead of it.
const NEXT: usize = 1 << (usize::BITS - 1);

/// One row of a playlist, in the timebase the playlist keeps.
fn row(
    look: Option<&Node>,
    index: usize,
    at: Position,
    flags: [u8; 3],
    color: Option<i16>,
) -> Option<Node> {
    let raw = at.encode()?.to_le_bytes();
    let index = u32::try_from(index).ok()?.to_le_bytes();
    if let Some(look) = look {
        let mut row = look.clone();
        let core = row.child(0x104f).ok()?.head(18).ok()?;
        core[2..6].copy_from_slice(&index);
        core[7..15].copy_from_slice(&raw);
        if let Some(color) = color {
            core[16..18].copy_from_slice(&color.to_le_bytes());
        }
        let Some(Part::Bytes(tail)) = row.parts.last_mut() else {
            return None;
        };
        *tail.get_mut(1)? = flags[1];
        return Some(row);
    }
    let fade = flags[0] == 1;
    let mut core = [&[0, 0], &index[..], &[0], &raw, &[if fade { 1 } else { 3 }]].concat();
    core.extend(color.unwrap_or(looks::NONE).to_le_bytes());
    core.extend([0; 4]);
    core.extend([0xff; 8]);
    core.extend([0; 5]);
    let mut row = Node::new(0x1050, 3, vec![]);
    row.parts = vec![
        Part::Node(Node::new(0x104f, 10, core)),
        Part::Bytes(flags.into()),
    ];
    Some(row)
}

/// A track, or both sides of a stereo track. It is written whole or not at all.
pub(super) type Unit = std::result::Result<(u32, u32), usize>;
/// The lanes that are different from what the session has.
pub(super) struct Changes<'a>(BTreeMap<Unit, Vec<Lane<'a>>>);
impl<'a> Changes<'a> {
    /// `locked` has the origins of tracks that keep their clips.
    pub fn between(
        lanes: &'a [Placed],
        before: &'a Session,
        now: &Tracks<'a>,
        locked: &BTreeSet<u64>,
    ) -> Self {
        let mut users = BTreeMap::<_, usize>::new();
        for placed in lanes {
            *users.entry(placed.list).or_default() += 1;
        }
        let mut changed = BTreeMap::<_, Vec<Lane>>::new();
        let mut barred = BTreeSet::new();
        for (n, placed) in lanes.iter().enumerate() {
            let Some(old) = find(&before.tracks, placed.origin) else {
                continue;
            };
            let pair = old.take.filter(|t| t.side != 0);
            let unit = pair.map_or(Err(n), |t| Ok((t.group, t.lane)));
            // An edit to one track would show on every track that shares the
            // list, and a side that is gone or there twice has no list of its own.
            let free = users[&placed.list] == 1 && !locked.contains(&placed.origin);
            let new = now.get(placed.origin).filter(|_| free);
            let Some(new) = new else {
                barred.insert(unit);
                continue;
            };
            if uncolored(&old.clips) == uncolored(&new.clips) {
                continue;
            }
            changed.entry(unit).or_default().push(Lane {
                placed,
                before: &old.clips,
                now: &new.clips,
            });
        }
        changed.retain(|unit, _| !barred.contains(unit));
        Self(changed)
    }
    pub fn units(&self) -> Vec<Unit> {
        self.0.keys().copied().collect()
    }
    /// Recordings that the session did not have, with the time at which their
    /// first sample would play.
    pub fn recordings(&self, units: &[Unit], before: &Session) -> BTreeMap<PathBuf, New> {
        let clips = before.tracks.iter().flat_map(|t| &t.clips);
        let known = clips.map(|c| c.media.as_path()).collect::<BTreeSet<_>>();
        let mut out = BTreeMap::<PathBuf, New>::new();
        let lanes = units.iter().filter_map(|u| self.0.get(u)).flatten();
        for clip in lanes.flat_map(|l| l.now) {
            if known.contains(clip.media.as_path()) || clip.right.is_some() {
                continue;
            }
            let start = clip.start.saturating_sub(clip.offset);
            let found = out.entry(clip.media.clone()).or_insert(New {
                sha256: clip.sha256.clone(),
                start,
            });
            found.start = found.start.min(start);
        }
        out
    }
}
/// What became of the changes.
#[derive(Default)]
pub(super) struct Written {
    pub units: BTreeSet<Unit>,
    /// Whether any of the others lacked room.
    pub short: bool,
    /// Whether any lacked something else that all tracks share.
    pub limited: bool,
    /// New recordings that no playlist took.
    pub unused: BTreeSet<PathBuf>,
}
/// The rows of a playlist, with its number and the gain entries its clips name.
type Listed = (Vec<Node>, (usize, Vec<u32>));
/// Writes these units. `added` holds recordings the document got for them.
pub(super) fn relay(
    tree: &mut tree::Document,
    doc: &Document,
    (lanes, before): (&[Placed], &Session),
    clock: &Clock,
    changes: &Changes,
    units: &[Unit],
    (added, held): (&Added, &BTreeSet<PathBuf>),
) -> Result<Written> {
    let mut out = Written {
        unused: added.keys().cloned().collect(),
        ..Written::default()
    };
    if units.is_empty() {
        return Ok(out);
    }
    let rows = |tree: &tree::Document, kind, row| -> Vec<Node> {
        let table = tree.tables.iter().find(|t| t.kind == kind);
        let parts = table.into_iter().flat_map(|t| &t.parts);
        let nodes = parts.filter_map(|p| match p {
            Part::Node(n) if n.kind == row => Some(n.clone()),
            _ => None,
        });
        nodes.collect()
    };
    let mut media = BTreeMap::new();
    for placed in lanes {
        let Some(track) = find(&before.tracks, placed.origin) else {
            continue;
        };
        for (clip, &event) in track.clips.iter().zip(&placed.events) {
            let index = doc.playlists[placed.list].events[event].index;
            let known = (doc.clips[index].media, clip.sha256.as_deref());
            media.insert(clip.media.as_path(), known);
        }
    }
    for (path, (index, sha256)) in added {
        media.insert(path, (*index, Some(sha256)));
    }
    let clip_rows = rows(tree, 0x262a, 0x2629);
    let fade_rows = rows(tree, 0x2630, 0x262f).len();
    if (clip_rows.len(), fade_rows) != (doc.clips.len(), doc.fades.len()) {
        return Err("the session's clip list has an unknown layout".into());
    }
    let fadeable = tree.tables.iter().any(|t| t.kind == 0x2630);
    let room = tree.room().unwrap_or(0);
    let mut book = Book::new(doc, held, clip_rows, fade_rows, room);
    let ticks = |list: usize| {
        let events = &doc.playlists[list].events;
        events.first().map(|e| matches!(e.at, Position::Ticks(_)))
    };
    let usual = (0..doc.playlists.len()).find_map(ticks).unwrap_or(false);
    for id in units {
        let unit = changes.0.get(id).ok_or("unknown track")?;
        let mark = book.mark();
        let mut write = |lane: &Lane| -> Option<Listed> {
            let events = lane.events(&mut book, &media)?;
            // Sessions without any fades may lack the list for them.
            if !fadeable && book.fades.len() > mark.1 {
                return None;
            }
            let table = tree.tables.iter().find(|t| t.kind == 0x1054)?;
            let list = table.of(0x1052).nth(lane.placed.list)?;
            let old = list.of(0x1050).collect::<Vec<_>>();
            let musical = ticks(lane.placed.list).unwrap_or(usual);
            let place = |frame: u64| match musical {
                true => clock.tick(frame).map(Position::Ticks),
                false => Some(Position::Samples(frame)),
            };
            let make = |e: &Event| match e.row {
                Row::Kept(n) => old.get(n).map(|&n| n.clone()),
                Row::Fade(n) => book
                    .reserve(0)
                    .and_then(|()| row(None, n, place(e.at)?, [1, 1, 1], None)),
                Row::Clip(n, look, muted, color) => {
                    let look = look.and_then(|l| Some((l, *old.get(l)?)));
                    let before = |l: usize| doc.playlists[lane.placed.list].events[l].index;
                    // Stretch marks belong to exactly the clip they are on.
                    let marked = |r: &Node| r.of(0x104f).any(|c| c.parts.len() > 1);
                    if look.is_some_and(|(l, r)| before(l) != n && marked(r)) {
                        return None;
                    }
                    book.reserve(look.map_or(0, |l| l.1.size()))?;
                    // One that an earlier version did not see stays.
                    let old = look.map(|(l, _)| doc.playlists[lane.placed.list].events[l].color);
                    let color = Some(color).filter(|c| old != Some(*c));
                    let flags = [0, u8::from(!muted), 1];
                    row(look.map(|l| l.1), n, place(e.at)?, flags, color)
                }
            };
            let rows = events.iter().map(make).collect::<Option<_>>()?;
            let old = &doc.playlists[lane.placed.list].events;
            let clips = events.iter().filter_map(|e| match e.row {
                Row::Kept(n) => (!old[n].fade).then(|| old[n].index),
                Row::Clip(n, ..) => Some(n),
                Row::Fade(_) => None,
            });
            let entries = clips.filter_map(|n| book.names(n)).collect();
            Some((rows, (lane.placed.list, entries)))
        };
        let Some(written) = unit.iter().map(&mut write).collect::<Option<Vec<_>>>() else {
            // Nothing refers to what this track added, so take it back.
            book.rewind(mark);
            continue;
        };
        let (written, played): (Vec<_>, Vec<_>) = written.into_iter().unzip();
        if !book.gains.play(&played) {
            book.limited |= book.gains.counts();
            book.rewind(mark);
            continue;
        }
        out.units.insert(*id);
        for (lane, rows) in unit.iter().zip(written) {
            let table = tree.table(0x1054)?;
            let mut lists = table.nodes().filter(|n| n.kind == 0x1052);
            let list = lists.nth(lane.placed.list).ok_or("unknown list")?;
            let named = number(&list.head(8)?[..4]) as usize;
            let head = 4 + named;
            list.refill(head, 0x1050, rows, true)?;
            lane.now.iter().for_each(|c| {
                out.unused.remove(&c.media);
            });
        }
    }
    (out.short, out.limited) = (book.short, book.limited);
    book.gains.write(tree)?;
    if !book.clips.is_empty() {
        tree.table(0x262a)?.refill(0, 0x2629, book.clips, false)?;
    }
    if !book.fades.is_empty() {
        tree.table(0x2630)?.refill(0, 0x262f, book.fades, false)?;
    }
    Ok(out)
}

/// Colors and what Quantize did are reported on their own and keep no clip from
/// being written.
pub(super) fn uncolored(clips: &[Clip]) -> Vec<Clip> {
    let mut clips = clips.to_vec();
    for clip in &mut clips {
        (clip.props.color, clip.props.moved) = (None, 0);
    }
    clips
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clips that each new one was cut from, and how many comparisons that took.
    /// Both lanes have a clip of one recording at the same places.
    fn parents(
        old: fn(u64) -> (u64, u64),
        new: fn(u64) -> (u64, u64),
    ) -> (Option<HashMap<usize, usize>>, usize) {
        const MANY: u64 = 20_000;
        let lane = |part: fn(u64) -> (u64, u64)| {
            let clip = |n| Clip {
                muted: false,
                sha256: None,
                media: "Mono.wav".into(),
                right: None,
                start: n * 100_000,
                offset: part(n).0,
                frames: part(n).1,
                gain: 1.,
                fades: None,
                props: Default::default(),
            };
            (0..MANY).map(clip).collect::<Vec<_>>()
        };
        let (before, now) = (lane(old), lane(new));
        let placed = Placed {
            list: 0,
            channel: 0,
            width: 1,
            origin: 0,
            events: vec![],
            starts: vec![],
            ramps: vec![],
        };
        let lane = Lane {
            placed: &placed,
            before: &before,
            now: &now,
        };
        let all = (0..now.len()).collect::<Vec<_>>();
        // Comparing all of them takes 400 million steps, and more than a minute if nobody
        // counts them. The million that are allowed take a fifth of a second, and up to
        // three on a busy machine. That can hold up one try, and not all three.
        let mut took = vec![];
        while took.len() < 3 {
            let mut left = LOOKS;
            let clock = std::time::Instant::now();
            let out = lane.parents(&all, &mut left);
            took.push(clock.elapsed());
            println!("{took:?}");
            if took.last().unwrap().as_secs() < 10 {
                return (out, LOOKS - left);
            }
        }
        panic!("{took:?}");
    }
    #[test]
    fn many_parts_find_what_they_were_cut_from_quickly() {
        // Every old clip shows all of every new one, so the closest is right.
        let (found, looks) = parents(|n| (0, 30_000 + n), |n| (0, 5_000 + n));
        let found = found.unwrap();
        assert_eq!(found.len(), 20_000);
        assert!(found.iter().all(|(new, old)| new == old));
        assert_eq!(looks, 0);
        // Every old clip shows another bit of every new one. That is given up.
        let (found, looks) = parents(|n| (20_000 + n, 1), |n| (n / 2, 60_000 + n % 2));
        assert_eq!((found, looks), (None, LOOKS));
    }
}
