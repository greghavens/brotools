//! Puts moved, trimmed, split and faded clips back into their playlists.
//! Clips nobody touched keep their own records. A track that asks for
//! something the format or this writer cannot say stays as it was.
use super::{
    Clock, Placed,
    document::{Document, Fade, FadeKind, Position},
    save::{Tracks, find},
    tree::{self, Node, Part},
};
use brotools_engine::{Clip, FadeShape, Result, Session};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};

/// A linear ramp, as the original format knows it.
const EQUAL: u8 = 2;
/// Fades carry no colour of their own.
const UNCOLOURED: [u8; 2] = [0xfe, 0xff];

/// What a listener hears of a clip, however its fades were noted down.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Heard {
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
    pub fade_in: u64,
    pub fade_out: u64,
    muted: bool,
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
        (clip.gain == 1. && clip.frames > 0 && fits).then_some(Self {
            start: clip.start,
            offset: clip.offset,
            frames: clip.frames,
            fade_in,
            fade_out,
            muted: clip.muted,
        })
    }
    fn end(&self) -> u64 {
        self.start + self.frames
    }
}

enum Row {
    /// An event of the playlist, unchanged.
    Kept(usize),
    /// A clip record, and the event whose look it takes over.
    Clip(usize, Option<usize>, bool),
    Fade(usize),
}
struct Event {
    at: u64,
    row: Row,
}

/// Records added so far, behind those the session came with.
struct Book<'a> {
    doc: &'a Document,
    clips: Vec<Node>,
    /// Media, channel, offset and length of every clip record.
    spans: Vec<(usize, u32, u64, u64)>,
    names: BTreeSet<String>,
    fades: Vec<Node>,
    fade_rows: usize,
    clip_rows: Vec<Node>,
}
impl Book<'_> {
    /// A record for this part of a recording, based on the clip it was cut from.
    fn clip(&mut self, base: usize, offset: u64, frames: u64) -> Option<usize> {
        let (media, channel, ..) = *self.spans.get(base)?;
        let wanted = (media, channel, offset, frames);
        if self.spans[base] == wanted {
            return Some(base);
        }
        // Copies that were cut alike share one record.
        let known = self.spans.iter().rposition(|s| *s == wanted);
        if let Some(known) = known.filter(|&n| n >= self.clip_rows.len()) {
            return Some(known);
        }
        let old = match base.checked_sub(self.clip_rows.len()) {
            None => &self.clip_rows[base],
            Some(n) => &self.clips[n],
        };
        let name = self.name(base)?;
        let row = cut(old, &name, offset, frames)?;
        self.names.insert(name);
        self.clips.push(row);
        self.spans.push(wanted);
        Some(self.spans.len() - 1)
    }
    fn name(&self, base: usize) -> Option<String> {
        let old = &self.doc.clips.get(base)?.name;
        // Both sides of a stereo clip share a name up to the side.
        let (stem, side) = match old.rsplit_once('.') {
            Some((stem, side @ ("L" | "R"))) => (stem, format!(".{side}")),
            _ => (old.as_str(), String::new()),
        };
        (1..10_000)
            .map(|n| format!("{stem}-{n:02}{side}"))
            .find(|n| !self.names.contains(n))
    }
    fn fade(&mut self, kind: FadeKind, before: u64, length: u64) -> usize {
        self.fades.push(fade(kind, before, length));
        self.fade_rows + self.fades.len() - 1
    }
}

/// The fewest bytes that hold a number.
fn packed(n: u64) -> Vec<u8> {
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

/// A copy of a clip record for another part of the same recording.
fn cut(old: &Node, name: &str, offset: u64, frames: u64) -> Option<Node> {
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
    let moved = |stamp: u64| Some(stamp.checked_add(offset)?.saturating_sub(old_offset));
    let [first, second] = [moved(stamps[0])?, moved(stamps[1])?].map(packed);
    let rest = head[at..].to_vec();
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
    let id = tail.get_mut(25..41)?;
    for (half, bytes) in id.chunks_mut(8).enumerate() {
        let mut hash = DefaultHasher::new();
        (half, name, offset, frames, &*bytes).hash(&mut hash);
        bytes.copy_from_slice(&hash.finish().to_le_bytes());
    }
    // Marks a random identity, which is what these are.
    id[7] = id[7] & 0x0f | 0x40;
    id[8] = id[8] & 0x3f | 0x80;
    Some(row)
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
        let mut free = vec![true; self.now.len()];
        let mut kept = Vec::with_capacity(self.before.len());
        for clip in self.before {
            let same = (0..self.now.len()).find(|&n| free[n] && self.now[n] == *clip);
            same.into_iter().for_each(|n| free[n] = false);
            kept.push(same);
        }
        loop {
            let mut settled = true;
            for held in &self.placed.ramps {
                let gone = held.clips.iter().filter(|&&c| kept[c].is_none()).count();
                if gone == 0 {
                    continue;
                }
                // It was reported when the session opened. Do not lose it now.
                if !held.applied {
                    return None;
                }
                if gone < held.clips.len() {
                    held.clips.iter().for_each(|&c| kept[c] = None);
                    settled = false;
                }
            }
            if settled {
                return Some(kept);
            }
        }
    }
    /// The clip a new one was most likely cut from.
    fn parent(&self, clip: &Clip) -> Option<usize> {
        let same = |c: &(usize, &Clip)| c.1.media == clip.media;
        let shared = |c: &Clip| {
            let end = (c.offset + c.frames).min(clip.offset + clip.frames);
            end.saturating_sub(c.offset.max(clip.offset))
        };
        let near = |c: &Clip| std::cmp::Reverse(c.start.abs_diff(clip.start));
        let clips = self.before.iter().enumerate();
        let best = clips.filter(same).max_by_key(|c| (shared(c.1), near(c.1)));
        best.map(|c| c.0)
    }

    /// The events of the changed playlist, in order.
    fn events(&self, book: &mut Book, media: &BTreeMap<&Path, usize>) -> Option<Vec<Event>> {
        let kept = self.kept()?;
        let list = &book.doc.playlists[self.placed.list];
        let stays = kept.iter().flatten().copied().collect::<BTreeSet<_>>();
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
                    let twin = |f: &&Fade| f.kind == FadeKind::Cross && f.length == shared;
                    let before = old.iter().find(twin).map_or(shared / 2, |f| f.before);
                    cross.insert(n, (before, shared));
                    cross.insert(p | NEXT, (before, shared));
                }
            }
            if let Some(p) = prior {
                reach = reach.max(self.now[p].start + self.now[p].frames);
            }
        }

        let mut out = Vec::new();
        for (n, &at) in self.placed.starts.iter().enumerate() {
            if !dropped.contains(&n) {
                let row = Row::Kept(n);
                out.push(Event { at, row });
            }
        }
        for &n in order.iter().filter(|&&n| fresh(n)) {
            let clip = Heard::of(&self.now[n])?;
            let parent = self.parent(&self.now[n]);
            let look = parent.map(|p| self.placed.events[p]);
            let base = match look {
                Some(event) => list.events[event].index,
                None => {
                    let media = *media.get(self.now[n].media.as_path())?;
                    let wide = book.doc.media[media].channels > 1;
                    let side = |c: u32| !wide || c as usize == self.placed.channel;
                    let mut spans = book.spans.iter();
                    spans.position(|s| s.0 == media && side(s.1))?
                }
            };
            let (mut start, mut offset) = (clip.start, clip.offset);
            let (mut end, mut plain_in, mut plain_out) = (clip.end(), true, true);
            if let Some((before, length)) = cross.get(&n) {
                start += before;
                offset += before;
                plain_in = false;
                let row = Row::Fade(book.fade(FadeKind::Cross, *before, *length));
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
                let row = Row::Fade(book.fade(FadeKind::In, 0, clip.fade_in));
                out.push(Event { at: start, row });
            }
            if plain_out && clip.fade_out > 0 {
                let row = Row::Fade(book.fade(FadeKind::Out, clip.fade_out, clip.fade_out));
                out.push(Event { at: end, row });
            }
            let record = book.clip(base, offset, end - start)?;
            let row = Row::Clip(record, look, clip.muted);
            out.push(Event { at: start, row });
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
fn row(look: Option<&Node>, index: usize, at: Position, flags: [u8; 3]) -> Option<Node> {
    let raw = at.encode()?.to_le_bytes();
    let index = u32::try_from(index).ok()?.to_le_bytes();
    if let Some(look) = look {
        let mut row = look.clone();
        let core = row.child(0x104f).ok()?.head(15).ok()?;
        core[2..6].copy_from_slice(&index);
        core[7..15].copy_from_slice(&raw);
        let Some(Part::Bytes(tail)) = row.parts.last_mut() else {
            return None;
        };
        *tail.get_mut(1)? = flags[1];
        return Some(row);
    }
    let fade = flags[0] == 1;
    let mut core = [&[0, 0], &index[..], &[0], &raw, &[if fade { 1 } else { 3 }]].concat();
    core.extend(UNCOLOURED);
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

pub(super) fn relay(
    tree: &mut tree::Document,
    doc: &Document,
    lanes: &[Placed],
    clock: &Clock,
    before: &Session,
    now: &Tracks,
) -> Result<()> {
    let rows = |tree: &tree::Document, kind, row| -> Vec<Node> {
        let table = tree.tables.iter().find(|t| t.kind == kind);
        let parts = table.into_iter().flat_map(|t| &t.parts);
        let nodes = parts.filter_map(|p| match p {
            Part::Node(n) if n.kind == row => Some(n.clone()),
            _ => None,
        });
        nodes.collect()
    };
    let changed = lanes
        .iter()
        .filter_map(|placed| {
            let old = find(&before.tracks, placed.origin)?;
            let new = now.get(placed.origin)?;
            (old.clips != new.clips).then_some(Lane {
                placed,
                before: &old.clips,
                now: &new.clips,
            })
        })
        .collect::<Vec<_>>();
    if changed.is_empty() {
        return Ok(());
    }
    let mut media = BTreeMap::new();
    for placed in lanes {
        let Some(track) = find(&before.tracks, placed.origin) else {
            continue;
        };
        for (clip, &event) in track.clips.iter().zip(&placed.events) {
            let index = doc.playlists[placed.list].events[event].index;
            media.insert(clip.media.as_path(), doc.clips[index].media);
        }
    }
    let clip_rows = rows(tree, 0x262a, 0x2629);
    let fade_rows = rows(tree, 0x2630, 0x262f).len();
    if (clip_rows.len(), fade_rows) != (doc.clips.len(), doc.fades.len()) {
        return Err("the session's clip list has an unknown layout".into());
    }
    let mut book = Book {
        doc,
        clips: vec![],
        spans: doc
            .clips
            .iter()
            .map(|c| (c.media, c.channel, c.offset, c.frames))
            .collect(),
        names: doc.clips.iter().map(|c| c.name.clone()).collect(),
        fades: vec![],
        fade_rows,
        clip_rows,
    };
    let ticks = |list: usize| {
        let events = &doc.playlists[list].events;
        events.first().map(|e| matches!(e.at, Position::Ticks(_)))
    };
    let usual = (0..doc.playlists.len()).find_map(ticks).unwrap_or(false);
    for lane in changed {
        let mark = (book.clips.len(), book.fades.len());
        let written = || -> Option<Vec<Node>> {
            let events = lane.events(&mut book, &media)?;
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
                Row::Fade(n) => row(None, n, place(e.at)?, [1, 1, 1]),
                Row::Clip(n, look, muted) => {
                    let look = look.and_then(|l| Some((l, *old.get(l)?)));
                    let before = |l: usize| doc.playlists[lane.placed.list].events[l].index;
                    // Stretch marks belong to exactly the clip they are on.
                    let marked = |r: &Node| r.of(0x104f).any(|c| c.parts.len() > 1);
                    if look.is_some_and(|(l, r)| before(l) != n && marked(r)) {
                        return None;
                    }
                    let flags = [0, u8::from(!muted), 1];
                    row(look.map(|l| l.1), n, place(e.at)?, flags)
                }
            };
            events.iter().map(make).collect()
        }();
        let Some(rows) = written else {
            // Nothing refers to what this track added, so take it back.
            book.clips.truncate(mark.0);
            book.fades.truncate(mark.1);
            book.spans.truncate(book.clip_rows.len() + mark.0);
            continue;
        };
        let table = tree.table(0x1054)?;
        let mut lists = table.nodes().filter(|n| n.kind == 0x1052);
        let list = lists.nth(lane.placed.list).ok_or("unknown list")?;
        let named = number(&list.head(8)?[..4]) as usize;
        let head = 4 + named;
        list.refill(head, 0x1050, rows, true)?;
    }
    if !book.clips.is_empty() {
        tree.table(0x262a)?.refill(0, 0x2629, book.clips, false)?;
    }
    if !book.fades.is_empty() {
        tree.table(0x2630)?.refill(0, 0x262f, book.fades, false)?;
    }
    Ok(())
}
