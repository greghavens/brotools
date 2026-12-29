//! Puts tracks in another order. That changes no size, so it is done last, on the
//! finished document.
//!
//! Tracks are in the same order in the list of tracks, which has them three
//! times, in the list of all tracks, in the mixer, in each marker and in window
//! layouts. Audio and MIDI tracks have lists of their own. Groups have the
//! places of their tracks, and folders the identifiers. This is how five real
//! sessions are. Any other layout keeps its order, and the comparison after a
//! save names it.
//!
//! Each track has a number in a window layout. It is another one for each and
//! follows nothing known, so it is taken to belong to the track and moves along.
use super::{
    container::{Block, Container, Cursor, unmask},
    desk,
    document::Document,
    index,
    mixer::{Id, Kind, Mixer, TAG},
    save::Homes,
};
use brotools_engine::{Result, Session};
use std::{collections::BTreeMap, ops::Range};

/// Tag, version, size and kind of a block.
const AHEAD: usize = 9;

fn unknown() -> Box<dyn std::error::Error> {
    "the order of the tracks has an unknown layout".into()
}
fn whole(block: &Block) -> Range<usize> {
    block.body.start - AHEAD..block.body.end
}
/// Old places in their new order, turned into the new place of each.
fn places(order: &[usize]) -> Vec<usize> {
    let mut out = vec![0; order.len()];
    for (new, &old) in order.iter().enumerate() {
        out[old] = new;
    }
    out
}

/// The tracks of a session in the order to save them.
pub(super) struct Order(Vec<Place>);
struct Place {
    origin: u64,
    /// It was removed, which cannot be saved. It stays behind the track that it
    /// followed, but keeps no other from its place.
    kept: bool,
}
impl Order {
    /// Copies of a track do not say where it goes.
    pub fn of(session: &Session) -> Self {
        let origins = session.tracks.iter().filter_map(|t| t.origin);
        let mut count = BTreeMap::<u64, usize>::new();
        origins
            .clone()
            .for_each(|o| *count.entry(o).or_default() += 1);
        let single = origins.filter(|o| count[o] == 1);
        let place = |origin| Place {
            origin,
            kept: false,
        };
        Self(single.map(place).collect())
    }
    /// The same after an earlier save, which had some tracks that are gone now.
    pub fn after(now: &Session, last: &Session) -> Self {
        let mut out = Self::of(now).0;
        let mut ahead = None;
        for Place { origin, .. } in Self::of(last).0 {
            if out.iter().all(|p| p.origin != origin) {
                let at = out.iter().position(|p| Some(p.origin) == ahead);
                let place = Place { origin, kept: true };
                out.insert(at.map_or(0, |n| n + 1), place);
            }
            ahead = Some(origin);
        }
        Self(out)
    }
}

/// A folder and the tracks right inside.
type Folder = (usize, Vec<usize>);

/// The strips so that their tracks are in this order. Strips
/// without a track, like empty folders, stay behind the one they followed. None
/// if a track would leave its folder.
fn wanted(mixer: &Mixer, folders: &[Folder], homes: &Homes, order: &Order) -> Option<Vec<usize>> {
    let count = mixer.strips.len();
    let places = order.0.iter().zip(0..);
    let places = places.map(|(p, n)| (p.origin, (p.kept, n)));
    let places = places.collect::<BTreeMap<u64, (bool, usize)>>();
    let mut own = vec![None; count];
    for home in homes {
        *own.get_mut(home.strip)? = places.get(&home.origin).copied();
    }
    let mut inside = vec![vec![]; count];
    let mut top = vec![true; count];
    for (folder, tracks) in folders {
        for &track in tracks {
            // Folders lie ahead of what they hold, so there are no circles.
            if track <= *folder || !std::mem::replace(&mut top[track], false) {
                return None;
            }
        }
        inside[*folder].clone_from(tracks);
    }
    let top = (0..count).filter(|&n| top[n]).collect::<Vec<_>>();
    // A folder goes where the first of its tracks goes. Tracks that are only kept
    // count if there is no other.
    let mut first = own.clone();
    for n in (0..count).rev() {
        let of = inside[n].iter().filter_map(|&t| first[t]);
        first[n] = of.chain(first[n]).min();
    }
    let sorted = |tracks: &[usize]| {
        let mut sets = Vec::<(Option<usize>, Vec<usize>)>::new();
        for &track in tracks {
            match (first[track].map(|f| f.1), sets.last_mut()) {
                (None, Some(set)) => set.1.push(track),
                (at, _) => sets.push((at, vec![track])),
            }
        }
        sets.sort_by_key(|s| s.0);
        sets.into_iter().flat_map(|s| s.1).collect::<Vec<_>>()
    };
    let flat = |sort: bool| {
        let next = |tracks: &[usize]| match sort {
            true => sorted(tracks),
            false => tracks.to_vec(),
        };
        let mut left = next(&top);
        left.reverse();
        let mut out = Vec::with_capacity(count);
        while let Some(n) = left.pop() {
            out.push(n);
            left.extend(next(&inside[n]).into_iter().rev());
        }
        out
    };
    let order = flat(true);
    let shown = order.iter().filter_map(|&n| own[n].filter(|o| !o.0));
    (flat(false).is_sorted() && shown.is_sorted()).then_some(order)
}

/// The document with everything that has moved in it.
struct Moves {
    data: Vec<u8>,
    /// Where bytes were, and where they are now.
    spans: BTreeMap<usize, (usize, usize)>,
    /// New numbers of the rows of lists, by where they started.
    rows: BTreeMap<u32, u32>,
}
impl Moves {
    /// Puts neighbours in another order. The others keep their places.
    fn shuffle(&mut self, blocks: &[&Block], order: &[usize], list: bool) -> Result<()> {
        let spans = blocks.iter().map(|b| whole(b)).collect::<Vec<_>>();
        let adjoin = spans.windows(2).all(|w| w[0].end == w[1].start);
        if !adjoin || spans.len() < order.len() {
            return Err(unknown());
        }
        let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
            return Ok(());
        };
        // What moved already is not where it was.
        let near = self.spans.range(..last.end).next_back();
        if near.is_some_and(|(_, (end, _))| *end > first.start) {
            return Err(unknown());
        }
        let mut at = first.start;
        let old = self.data[at..last.end].to_vec();
        let base = at;
        for (new, &row) in order.iter().enumerate() {
            let from = &spans[row];
            let own = from.start - base..from.end - base;
            self.data[at..at + from.len()].copy_from_slice(&old[own]);
            self.spans.insert(from.start, (from.end, at));
            if list {
                let number = u32::try_from(new + 1)?;
                self.rows.insert(u32::try_from(from.start)?, number);
            }
            at += from.len();
        }
        Ok(())
    }
    fn place(&self, old: u32) -> Result<u32> {
        let at = old as usize;
        let near = self.spans.range(..=at).next_back();
        let moved = near.filter(|(_, (end, _))| at < *end);
        let new = moved.map_or(at, |(start, (_, to))| to + at - start);
        Ok(u32::try_from(new)?)
    }
}

/// A track in one of the lists that name it.
struct Named {
    id: Id,
    /// Behind the identifier.
    end: usize,
}
fn named(r: &mut Cursor, end: usize) -> Result<Named> {
    r.skip(2)?;
    r.text()?;
    r.skip(6)?;
    if r.u32()? != TAG {
        return Err(unknown());
    }
    let id = r.take(8)?.try_into()?;
    let end = end - r.rest().len();
    Ok(Named { id, end })
}
/// The number that shows next to a track counts those in sight. Others have none.
fn numbered(old: &[u32], order: &[usize]) -> Result<Vec<u32>> {
    let count = |numbers: &mut dyn Iterator<Item = u32>| {
        let mut last = 0;
        let next = |n| {
            last += u32::from(n > 0);
            if n > 0 { last } else { 0 }
        };
        numbers.map(next).collect::<Vec<_>>()
    };
    if count(&mut old.iter().copied()) != old {
        return Err(unknown());
    }
    Ok(count(&mut order.iter().map(|&n| old[n])))
}

fn track_list(c: &Container, ids: &[Id], order: &[usize], out: &mut Moves) -> Result<()> {
    const ROW: u16 = 0x251a;
    let list = c.top(0x2519)?.ok_or_else(unknown)?;
    let rows = list.of(ROW).collect::<Vec<_>>();
    let all = ids.len();
    if rows.len() != 2 * all || list.children[..2 * all].iter().any(|b| b.kind != ROW) {
        return Err(unknown());
    }
    // A short form of the list comes first.
    let end = whole(rows[0]).start;
    let mut r = c.cursor(list.body.start..end);
    r.skip(16)?;
    if r.u32()? as usize != all {
        return Err(unknown());
    }
    let mut short = Vec::new();
    let mut shown = Vec::new();
    for id in ids {
        let start = end - r.rest().len();
        let track = named(&mut r, end)?;
        shown.push(u32::from(r.u16()?));
        if track.id != *id || r.u8()? != 0 {
            return Err(unknown());
        }
        short.push((start..end - r.rest().len(), track.end));
    }
    if !r.rest().is_empty() {
        return Err(unknown());
    }
    let numbers = numbered(&shown, order)?;
    let mut at = short.first().map_or(end, |s| s.0.start);
    let base = at;
    let old = out.data[base..end].to_vec();
    for (&track, number) in order.iter().zip(&numbers) {
        let (from, end) = &short[track];
        let spot = at + end - from.start;
        let own = from.start - base..from.end - base;
        out.data[at..at + from.len()].copy_from_slice(&old[own]);
        out.data[spot..spot + 2].copy_from_slice(&u16::try_from(*number)?.to_le_bytes());
        at += from.len();
    }
    for (half, listed) in [(&rows[..all], false), (&rows[all..], true)] {
        for (n, row) in half.iter().enumerate() {
            let track = named(&mut c.read(row), row.body.end)?;
            let said = c.cursor(track.end..row.body.end).u32()?;
            if track.id != ids[n] || said != shown[n] {
                return Err(unknown());
            }
            let number = numbers[order.iter().position(|&o| o == n).ok_or_else(unknown)?];
            out.data[track.end..track.end + 4].copy_from_slice(&number.to_le_bytes());
        }
        out.shuffle(half, order, listed)?;
    }
    Ok(())
}
/// Newer sessions list all tracks once more.
fn all_tracks(c: &Container, ids: &[Id], order: &[usize], out: &mut Moves) -> Result<()> {
    let Some(list) = c.top(0x2107)? else {
        return Ok(());
    };
    let rows = list.children.iter().collect::<Vec<_>>();
    if rows.len() != ids.len() {
        return Err(unknown());
    }
    for (row, id) in rows.iter().zip(ids) {
        let mut r = c.read(row);
        r.skip(4)?;
        r.text()?;
        r.skip(4)?;
        if row.kind != 0x210b || r.u32()? != TAG || r.take(8)? != id {
            return Err(unknown());
        }
    }
    out.shuffle(&rows, order, false)
}
/// The rows of tracks of one kind. Playlists without a track can follow them.
fn own_lists(c: &Container, doc: &Document, order: &[usize], out: &mut Moves) -> Result<()> {
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let strips = &mixer.ok_or_else(unknown)?.strips;
    let of = |kind: Kind| {
        let old = (0..strips.len()).filter(|&n| strips[n].kind == kind);
        let old = old.collect::<Vec<_>>();
        let new = order.iter().filter_map(|n| old.iter().position(|o| o == n));
        new.collect::<Vec<_>>()
    };
    for (kind, table, row, list) in [
        (Kind::Audio, 0x1015, 0x1014, true),
        (Kind::Instrument, 0x1058, 0x1057, true),
        (Kind::Instrument, 0x2004, 0x2005, false),
    ] {
        let order = of(kind);
        if order.is_sorted() {
            continue;
        }
        let Some(table) = c.top(table)? else {
            // Only the last one is not in every session.
            match list {
                true => return Err(unknown()),
                false => continue,
            }
        };
        let rows = c.list(table, row)?;
        let count = match kind {
            Kind::Audio => doc.tracks.len(),
            _ => doc.midi_playlists.len(),
        };
        if rows.len() != count {
            return Err(unknown());
        }
        out.shuffle(&rows, &order, list)?;
    }
    Ok(())
}
/// Lists that can have one block for each track, by the blocks around them.
const LISTS: [&[u16]; 3] = [
    &[0x2030, 0x2077, 0x2506],
    &[0x271a, 0x2030, 0x2077, 0x2506],
    &[0x2587, 0x2551, 0x258b, 0x258a, 0x2589],
];
fn along<'a>(blocks: &'a [Block], path: &[u16], out: &mut Vec<&'a Block>) {
    for block in blocks.iter().filter(|b| b.kind == path[0]) {
        match &path[1..] {
            [_] => out.push(block),
            path => along(&block.children, path, out),
        }
    }
}
/// How many such lists there are, wherever they are.
fn lists(blocks: &[Block]) -> usize {
    let own = |b: &&Block| {
        let row = LISTS.iter().find(|p| p[p.len() - 2] == b.kind);
        row.is_some_and(|p| b.of(p[p.len() - 1]).next().is_some())
    };
    let inside = blocks.iter().map(|b| lists(&b.children)).sum::<usize>();
    blocks.iter().filter(own).count() + inside
}
fn marks_and_layouts(c: &Container, order: &[usize], out: &mut Moves) -> Result<()> {
    let mut known = 0;
    for path in LISTS {
        let mut found = Vec::new();
        along(&c.blocks, path, &mut found);
        for list in found {
            let rows = list.of(path[path.len() - 1]).collect::<Vec<_>>();
            if rows.is_empty() {
                continue;
            }
            if rows.len() != order.len() {
                return Err(unknown());
            }
            out.shuffle(&rows, order, false)?;
            known += 1;
        }
    }
    // Settings of plug-ins can hold anything, and go along with their strip.
    let others = c.blocks.iter().filter(|b| b.kind != 0x2624);
    let all = others
        .map(|b| lists(std::slice::from_ref(b)))
        .sum::<usize>();
    match all == known {
        true => Ok(()),
        false => Err(unknown()),
    }
}
/// Groups count tracks by their places, in order.
fn groups(c: &Container, order: &[usize], out: &mut Moves) -> Result<()> {
    let Some(list) = c.top(0x202b)? else {
        return Ok(());
    };
    let new = places(order);
    for group in &list.children {
        if group.kind != 0x202a {
            return Err(unknown());
        }
        let mut r = c.read(group);
        r.text()?;
        r.skip(7)?;
        let count = r.u32()? as usize;
        let start = group.body.end - r.rest().len();
        let mut r = Cursor::new(r.take(2 * count)?);
        let old = (0..count).map(|_| r.u16()).collect::<Result<Vec<_>>>()?;
        let to = old.iter().map(|&n| new.get(usize::from(n)).copied());
        let mut to = to.collect::<Option<Vec<_>>>().ok_or_else(unknown)?;
        if !old.is_sorted_by(|a, b| a < b) {
            return Err(unknown());
        }
        to.sort_unstable();
        for (n, to) in to.into_iter().enumerate() {
            let at = start + 2 * n;
            out.data[at..at + 2].copy_from_slice(&u16::try_from(to)?.to_le_bytes());
        }
    }
    Ok(())
}

/// Folders in the order of their tracks, each `0u8, 0u32, tag, identifier`, a
/// count, and the tracks right inside in the same form.
fn folders(c: &Container, ids: &[Id]) -> Result<Vec<Folder>> {
    let Some(list) = c.top(0x210c)? else {
        return Ok(vec![]);
    };
    let known = ids.iter().zip(0..).collect::<BTreeMap<_, usize>>();
    let mut r = c.read(list);
    let track = |r: &mut Cursor| -> Result<usize> {
        if r.u8()? != 0 || r.u32()? != 0 || r.u32()? != TAG {
            return Err(unknown());
        }
        let id: Id = r.take(8)?.try_into()?;
        known.get(&id).copied().ok_or_else(unknown)
    };
    let mut out = Vec::<Folder>::new();
    for _ in 0..r.u32()? {
        let folder = track(&mut r)?;
        let count = r.u32()?;
        let inside = (0..count).map(|_| track(&mut r));
        let inside = inside.collect::<Result<Vec<_>>>()?;
        out.push((folder, inside));
    }
    let sorted = out.is_sorted_by(|a, b| a.0 < b.0);
    let inside = out.iter().all(|f| f.1.is_sorted_by(|a, b| a < b));
    // Bytes behind them show when the list is written.
    match sorted && inside {
        true => Ok(out),
        false => Err(unknown()),
    }
}
fn put_folders(
    c: &Container,
    ids: &[Id],
    mut folders: Vec<Folder>,
    order: &[usize],
    out: &mut Moves,
) -> Result<()> {
    let Some(list) = c.top(0x210c)? else {
        return Ok(());
    };
    let new = places(order);
    folders.sort_by_key(|f| new[f.0]);
    let mut bytes = u32::try_from(folders.len())?.to_le_bytes().to_vec();
    let track = |n: usize| [&[0; 5], &TAG.to_le_bytes()[..], &ids[n]].concat();
    for (folder, mut inside) in folders {
        inside.sort_by_key(|&n| new[n]);
        bytes.extend(track(folder));
        bytes.extend(u32::try_from(inside.len())?.to_le_bytes());
        inside.iter().for_each(|&n| bytes.extend(track(n)));
    }
    if bytes.len() != list.body.len() {
        return Err(unknown());
    }
    out.data[list.body.clone()].copy_from_slice(&bytes);
    Ok(())
}

/// The document with its tracks in the order of the session. None if they are,
/// or if they cannot be put there.
pub(super) fn arrange(
    raw: &[u8],
    doc: &Document,
    homes: &Homes,
    wish: &Order,
) -> Result<Option<Vec<u8>>> {
    let Some(mixer) = doc.mixer.as_ref().ok().and_then(|m| m.as_ref()) else {
        return Ok(None);
    };
    let c = Container::parse(raw)?;
    let ids = mixer.strips.iter().map(|s| s.id).collect::<Vec<_>>();
    let mut single = ids.clone();
    single.sort_unstable();
    // Only the identifier says who is in a folder.
    if !desk::matches(mixer, doc) || !single.is_sorted_by(|a, b| a < b) {
        return Ok(None);
    }
    let folders = folders(&c, &ids)?;
    let order = match wanted(mixer, &folders, homes, wish) {
        Some(order) if !order.is_sorted() => order,
        _ => return Ok(None),
    };
    let mut out = Moves {
        data: c.data().to_vec(),
        spans: BTreeMap::new(),
        rows: BTreeMap::new(),
    };
    track_list(&c, &ids, &order, &mut out)?;
    all_tracks(&c, &ids, &order, &mut out)?;
    let strips = c.top(0x2624)?.ok_or_else(unknown)?;
    let rows = strips.children.iter().collect::<Vec<_>>();
    if rows.len() != ids.len() {
        return Err(unknown());
    }
    out.shuffle(&rows, &order, true)?;
    own_lists(&c, doc, &order, &mut out)?;
    marks_and_layouts(&c, &order, &mut out)?;
    groups(&c, &order, &mut out)?;
    put_folders(&c, &ids, folders, &order, &mut out)?;
    let table = c.blocks.last().ok_or_else(unknown)?;
    let mut data = std::mem::take(&mut out.data);
    index::follow(&mut data, table, |old| out.place(old), &out.rows)?;
    // The index leads to the same blocks as one that is made from the document.
    let pointer = index::pointer(&data);
    if index::refresh(data.clone(), pointer)? != data {
        return Err(unknown());
    }
    Ok(Some(unmask(&data)))
}
