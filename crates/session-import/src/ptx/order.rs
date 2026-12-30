//! Puts tracks in another order. That changes no size, so it is done last, on the
//! finished document.
//!
//! Tracks are in the same order in the list of tracks, which has them three
//! times, in the list of all tracks, in the mixer, in each marker and in window
//! layouts. Audio and MIDI tracks have lists of their own. Groups and strips have
//! the places of their tracks, and folders the identifiers. This is how five real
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
    numbers::{Numbers, Of},
    save::Homes,
    seen,
};
use brotools_engine::{Result, Session};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Tag, version, size and kind of a block.
const AHEAD: usize = 9;

pub(super) fn unknown() -> Box<dyn std::error::Error> {
    "the order of the tracks has an unknown layout".into()
}
pub(super) fn whole(block: &Block) -> Range<usize> {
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
pub(super) struct Order {
    now: Vec<u64>,
    /// How the last save had them. Tracks that were removed since, which cannot be
    /// saved, stay behind the one that they followed in their folder.
    last: Vec<u64>,
}
impl Order {
    pub fn of(session: &Session) -> Self {
        let (now, last) = (single(session), vec![]);
        Self { now, last }
    }
    pub fn after(now: &Session, last: &Session) -> Self {
        let (now, last) = (single(now), single(last));
        Self { now, last }
    }
}
/// Copies of a track do not say where it goes.
fn single(session: &Session) -> Vec<u64> {
    let origins = session.tracks.iter().filter_map(|t| t.origin);
    let mut count = BTreeMap::<u64, usize>::new();
    origins
        .clone()
        .for_each(|o| *count.entry(o).or_default() += 1);
    origins.filter(|o| count[o] == 1).collect()
}

/// A folder and the tracks right inside.
pub(super) type Folder = (usize, Vec<usize>);

/// The place of each strip in a list of tracks. None for those not in it.
fn ranks(homes: &Homes, count: usize, tracks: &[u64]) -> Option<Vec<Option<usize>>> {
    let places = tracks.iter().copied().zip(0..);
    let places = places.collect::<BTreeMap<_, _>>();
    let mut out = vec![None; count];
    for home in homes {
        *out.get_mut(home.strip)? = places.get(&home.origin).copied();
    }
    Some(out)
}
/// Neighbours in the order of their places. Those without one stay behind the
/// one ahead of them.
fn sorted(tracks: &[usize], places: &[Option<usize>]) -> Vec<usize> {
    let mut sets = Vec::<(Option<usize>, Vec<usize>)>::new();
    for &track in tracks {
        match (places[track], sets.last_mut()) {
            (None, Some(set)) => set.1.push(track),
            (at, _) => sets.push((at, vec![track])),
        }
    }
    sets.sort_by_key(|s| s.0);
    sets.into_iter().flat_map(|s| s.1).collect()
}
/// The strips so that their tracks are in this order. Strips without a track in
/// it, like empty folders, stay behind the one they followed. None if a track
/// would leave its folder.
fn wanted(mixer: &Mixer, folders: &[Folder], homes: &Homes, order: &Order) -> Option<Vec<usize>> {
    let count = mixer.strips.len();
    let mut inside = nested(count, folders)?;
    // First as they were saved, then as they are now.
    for tracks in [&order.last, &order.now] {
        let mut first = ranks(homes, count, tracks)?;
        // A folder goes where the first of its tracks goes.
        for n in (0..count).rev() {
            let of = inside[n].iter().filter_map(|&t| first[t]);
            first[n] = of.chain(first[n]).min();
        }
        for tracks in &mut inside {
            *tracks = sorted(tracks, &first);
        }
    }
    let own = ranks(homes, count, &order.now)?;
    let order = flat(&inside);
    let shown = order.iter().filter_map(|&n| own[n]);
    shown.is_sorted().then_some(order)
}
/// What is right inside of each track. The last one holds those that are in no
/// folder. None if folders do not lie around their tracks.
pub(super) fn nested(count: usize, folders: &[Folder]) -> Option<Vec<Vec<usize>>> {
    let mut inside = vec![vec![]; count + 1];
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
    inside[count] = (0..count).filter(|&n| top[n]).collect();
    flat(&inside).is_sorted().then_some(inside)
}
fn flat(inside: &[Vec<usize>]) -> Vec<usize> {
    let mut left = inside.last().cloned().unwrap_or_default();
    left.reverse();
    let mut out = Vec::with_capacity(inside.len());
    while let Some(n) = left.pop() {
        out.push(n);
        left.extend(inside[n].iter().rev());
    }
    out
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
pub(super) fn numbered(old: &[u32], order: &[usize]) -> Result<Vec<u32>> {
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

/// A track in the short form of the list.
pub(super) struct Short {
    pub span: Range<usize>,
    /// Place of its number, which has two bytes here.
    pub at: usize,
    pub number: u32,
}
const ROW: u16 = 0x251a;
/// What a window layout has for each track.
pub(super) const LAYOUT: u16 = 0x2589;
/// The short form comes ahead of both sets of rows.
pub(super) fn short_list(
    c: &Container,
    list: &Block,
    rows: &[&Block],
    ids: &[Id],
) -> Result<Vec<Short>> {
    let all = ids.len();
    let sets = list.children.get(..2 * all).ok_or_else(unknown)?;
    if all == 0 || rows.len() != 2 * all || sets.iter().any(|b| b.kind != ROW) {
        return Err(unknown());
    }
    let end = whole(rows[0]).start;
    let mut r = c.cursor(list.body.start..end);
    r.skip(16)?;
    if r.u32()? as usize != all {
        return Err(unknown());
    }
    let mut out = Vec::new();
    for id in ids {
        let start = end - r.rest().len();
        let track = named(&mut r, end)?;
        let number = u32::from(r.u16()?);
        if track.id != *id || r.u8()? != 0 {
            return Err(unknown());
        }
        out.push(Short {
            span: start..end - r.rest().len(),
            at: track.end,
            number,
        });
    }
    match r.rest() {
        [] => Ok(out),
        _ => Err(unknown()),
    }
}
/// Where a row of the list has the number of its track, which has four bytes here.
pub(super) fn number_in(c: &Container, row: &Block, id: &Id, number: u32) -> Result<usize> {
    let track = named(&mut c.read(row), row.body.end)?;
    let said = c.cursor(track.end..row.body.end).u32()?;
    match track.id == *id && said == number {
        true => Ok(track.end),
        false => Err(unknown()),
    }
}
fn track_list(c: &Container, ids: &[Id], order: &[usize], out: &mut Moves) -> Result<()> {
    let list = c.top(0x2519)?.ok_or_else(unknown)?;
    let rows = list.of(ROW).collect::<Vec<_>>();
    let short = short_list(c, list, &rows, ids)?;
    let shown = short.iter().map(|s| s.number).collect::<Vec<_>>();
    let numbers = numbered(&shown, order)?;
    let base = short[0].span.start;
    let end = short[short.len() - 1].span.end;
    let old = out.data[base..end].to_vec();
    let mut at = base;
    for (&track, number) in order.iter().zip(&numbers) {
        let Short { span, at: own, .. } = &short[track];
        let spot = at + own - span.start;
        let bytes = &old[span.start - base..span.end - base];
        out.data[at..at + bytes.len()].copy_from_slice(bytes);
        out.data[spot..spot + 2].copy_from_slice(&u16::try_from(*number)?.to_le_bytes());
        at += span.len();
    }
    let new = places(order);
    let (first, second) = rows.split_at(ids.len());
    for (half, listed) in [(first, false), (second, true)] {
        for (n, row) in half.iter().enumerate() {
            let at = number_in(c, row, &ids[n], shown[n])?;
            out.data[at..at + 4].copy_from_slice(&numbers[new[n]].to_le_bytes());
        }
        out.shuffle(half, order, listed)?;
    }
    Ok(())
}
/// A list with one row for each track.
pub(super) type Listed<'a> = (&'a Block, Vec<&'a Block>);
/// Newer sessions list all tracks once more.
pub(super) fn all_tracks<'a>(c: &'a Container, ids: &[Id]) -> Result<Option<Listed<'a>>> {
    let Some(list) = c.top(0x2107)? else {
        return Ok(None);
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
    Ok(Some((list, rows)))
}
/// The rows of tracks of one kind in their new order.
fn own_rows(mixer: &Mixer, order: &[usize], kind: Kind) -> Vec<usize> {
    let strips = &mixer.strips;
    let old = (0..strips.len()).filter(|&n| strips[n].kind == kind);
    let old = old.collect::<Vec<_>>();
    let new = order.iter().filter_map(|n| old.iter().position(|o| o == n));
    new.collect()
}
/// The rows of tracks of one kind. Their other playlists follow them, and stay.
fn own_lists(c: &Container, doc: &Document, order: &[usize], out: &mut Moves) -> Result<()> {
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let mixer = mixer.ok_or_else(unknown)?;
    for (kind, table, row) in [
        (Kind::Audio, 0x1015, 0x1014),
        (Kind::Instrument, 0x1058, 0x1057),
    ] {
        let order = own_rows(mixer, order, kind);
        if order.is_sorted() {
            continue;
        }
        let table = c.top(table)?.ok_or_else(unknown)?;
        let rows = c.list(table, row)?;
        let count = match kind {
            Kind::Audio => doc.tracks.len(),
            _ => doc.midi_playlists.len(),
        };
        if rows.len() != count {
            return Err(unknown());
        }
        out.shuffle(&rows, &order, true)?;
    }
    Ok(())
}
/// Lists that can have one block for each track, by the blocks around them.
const LISTS: [&[u16]; 3] = [
    &[0x2030, 0x2077, 0x2506],
    &[0x271a, 0x2030, 0x2077, 0x2506],
    &[0x2587, 0x2551, 0x258b, 0x258a, LAYOUT],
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
pub(super) fn marks_and_layouts(c: &Container, count: usize) -> Result<Vec<Listed<'_>>> {
    let mut out = Vec::new();
    for path in LISTS {
        let mut found = Vec::new();
        along(&c.blocks, path, &mut found);
        for list in found {
            let rows = list.of(path[path.len() - 1]).collect::<Vec<_>>();
            match rows.len() {
                0 => {}
                n if n == count => out.push((list, rows)),
                _ => return Err(unknown()),
            }
        }
    }
    // Settings of plug-ins can hold anything, and go along with their strip.
    let others = c.blocks.iter().filter(|b| b.kind != 0x2624);
    let all = others
        .map(|b| lists(std::slice::from_ref(b)))
        .sum::<usize>();
    match all == out.len() {
        true => Ok(out),
        false => Err(unknown()),
    }
}
/// Where markers have a byte for each track, right behind the number of tracks. What they
/// mean is unknown. They are taken to belong to the track at their place, and go along
/// with it. Every marker has to be as those of five real sessions are, down to its last
/// byte.
pub(super) fn marked(c: &Container, count: usize) -> Result<Vec<usize>> {
    // Saved layouts of windows, which markers can recall by their numbers.
    let windows = c.top(0x2550)?.map(|t| t.of(0x2551));
    let windows = windows.into_iter().flatten().map(|b| c.read(b).u16());
    let windows = windows.collect::<Result<BTreeSet<_>>>()?;
    let mut out = Vec::new();
    for path in &LISTS[..2] {
        // The list may have none of the rows for tracks.
        let (list, row) = (&path[..path.len() - 1], path[path.len() - 2]);
        let mut lists = Vec::new();
        along(&c.blocks, list, &mut lists);
        for row in lists.iter().flat_map(|l| l.of(row)) {
            let first = row.children.first().ok_or_else(unknown)?;
            let end = whole(first).start;
            let mut r = c.cursor(row.body.start..end);
            r.skip(6)?;
            r.text()?;
            r.skip(46)?;
            let ahead = r.take(16)? == [2f64.to_le_bytes(); 2].concat();
            // None, or millions. A row is never as high.
            let ahead = ahead && r.u32()? > u32::from(u16::MAX);
            let own = r.u32()? as usize;
            let at = end - r.rest().len();
            r.skip(own)?;
            let known = ahead && own == count && marked_middle(r.rest(), own);
            if !known || !marked_end(c, row, count, &windows)? {
                return Err(unknown());
            }
            out.push(at);
        }
    }
    Ok(out)
}
/// Whether this is all that real markers have between the bytes for this many tracks and
/// their rows. The first byte tells if eight more are there, which are a position.
fn marked_middle(b: &[u8], count: usize) -> bool {
    const FIXED: [&[u8]; 4] = [&[0xff; 4], &[0; 12], &[0xff; 4], &[0; 12]];
    let rest = match b.split_first() {
        Some((1, rest)) => rest.strip_prefix(&[0; 16]),
        Some((9, rest)) => rest.strip_prefix(&[0; 16]).and_then(|r| r.get(8..)),
        _ => None,
    };
    let rest = rest.and_then(|r| r.strip_prefix(&FIXED.concat()[..]));
    let Some(([low, high], rows)) = rest.and_then(|r| r.split_first_chunk()) else {
        return false;
    };
    // A small number below zero, or none.
    let number = *high == 0xff || (*low, *high) == (0, 0);
    number && u32::try_from(count).is_ok_and(|n| rows == n.to_le_bytes())
}
/// Whether a marker has a row for each track and then what real ones have: the number of
/// a layout of windows, an identifier, and three blocks more in older sessions.
fn marked_end(c: &Container, row: &Block, count: usize, windows: &BTreeSet<u16>) -> Result<bool> {
    let Some((tracks, more)) = row.children.split_at_checked(count) else {
        return Ok(false);
    };
    let last = tracks.last().ok_or_else(unknown)?;
    let mut r = match more.first() {
        Some(next) => c.between(last, next)?,
        None => c.after(row, last),
    };
    let window = r.u32()?;
    let fixed = r.take(17)? == [0; 17] && r.take(2)? == [0xff; 2];
    r.skip(16)?;
    let shown = window == 0 || u16::try_from(window).is_ok_and(|n| windows.contains(&n));
    let sizes = more.iter().map(|b| (b.kind, b.body.len()));
    let end = match sizes.collect::<Vec<_>>()[..] {
        [] => r.rest() == [0xff; 8],
        [(0x4826, 7), (0x4826, 7), (0x4827, 28)] => {
            let near = more.windows(2).all(|w| w[0].body.end == whole(&w[1]).start);
            near && r.rest() == [0xff; 12] && c.after(row, &more[2]).rest().len() == 8
        }
        _ => false,
    };
    // What moves and takes them needs them next to each other.
    let rows = tracks
        .iter()
        .all(|b| b.kind == 0x2506 && b.children.is_empty());
    Ok(fixed && shown && end && rows)
}
/// An identifier of a MIDI input or output.
pub(super) type Port = [u8; 16];
/// What groups have ahead of the row of their VCA master: one with a master, others,
/// and the one of all tracks. The meaning is unknown.
const LED: [u8; 10] = [0xfe, 0xff, 0x19, 0x80, 1, 0, 0, 0, 0, 0];
const OTHER: [u8; 10] = [0xfe, 0xff, 0, 0, 0, 0, 0, 0, 0, 0];
const EVERY: [u8; 10] = [0xfe, 0xff, 0x10, 0x80, 1, 0, 0, 0, 0, 0];
/// The tracks of a group by their places, which are in order.
pub(super) struct Group {
    pub tracks: Vec<usize>,
    /// Where the first of them is, right behind their number.
    pub start: usize,
    /// The row of its VCA master.
    pub master: Option<usize>,
    /// Where that row is, or what says that there is none.
    master_at: usize,
    /// The bytes ahead of that are as they are in real sessions.
    known: bool,
}
impl Group {
    /// The place to write the row of the master, with that of the old one.
    pub fn link(&self) -> Option<(usize, usize)> {
        self.master.map(|row| (self.master_at, row))
    }
}
/// The groups of a document whose tracks can move or go. Every VCA master in the mixer
/// is in charge of a group there, and nothing else is. That is how the one real session
/// with a master has it, and anything else keeps the tracks.
pub(super) fn linked_groups(c: &Container, doc: &Document) -> Result<Vec<Group>> {
    let groups = known_groups(c, doc)?;
    match masters_match(doc, &groups) {
        true => Ok(groups),
        false => Err(unknown()),
    }
}
/// The groups if all that they have is known.
pub(super) fn known_groups(c: &Container, doc: &Document) -> Result<Vec<Group>> {
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let groups = group_tracks(c, mixer.ok_or_else(unknown)?.strips.len())?;
    match groups.iter().all(|g| g.known) {
        true => Ok(groups),
        false => Err(unknown()),
    }
}
pub(super) fn masters_match(doc: &Document, groups: &[Group]) -> bool {
    let Ok(Some(mixer)) = &doc.mixer else {
        return false;
    };
    let strips = mixer.strips.iter().enumerate();
    let vca = strips.filter(|s| s.1.kind == Kind::Vca).map(|s| s.0);
    let named = groups.iter().filter_map(|g| g.master);
    vca.collect::<BTreeSet<_>>() == named.collect()
}
/// Whether a strip can have the share of a VCA master in its volume. That goes by the
/// groups. Any strip can if they cannot be read, or if none of them has the master that
/// is in the mixer.
pub(super) fn below_master(raw: &[u8], doc: &Document) -> impl Fn(usize) -> bool {
    let read = || {
        let c = Container::parse(raw)?;
        let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
        let strips = &mixer.ok_or_else(unknown)?.strips;
        let groups = group_tracks(&c, strips.len())?;
        let vca = strips.iter().any(|s| s.kind == Kind::Vca);
        match vca && !groups.iter().any(|g| g.master.is_some()) {
            true => Err(unknown()),
            false => Ok(groups),
        }
    };
    let groups = read().ok();
    move |strip| match &groups {
        Some(all) => all
            .iter()
            .any(|g| g.master.is_some() && g.tracks.contains(&strip)),
        None => true,
    }
}
/// The blocks in another one, if these numbers of bytes are ahead of the first of them,
/// none are between the others, and this many are behind the last.
fn framed<'a>(list: &'a Block, ahead: &[usize], behind: usize) -> Option<&'a [Block]> {
    let mut at = list.body.start;
    for (n, block) in list.children.iter().enumerate() {
        if whole(block).start != at + ahead.get(n).unwrap_or(&0) {
            return None;
        }
        at = block.body.end;
    }
    let first = if list.children.is_empty() {
        ahead[0]
    } else {
        0
    };
    (at + first + behind == list.body.end).then_some(&list.children)
}
/// The number and identifier of a port. Those of hardware have neither, but something
/// else that no strip has.
fn read_port(c: &Container, port: &Block, output: bool) -> Result<Option<(u32, Port)>> {
    let mut last = port;
    // Ahead of the next block is the name of the port, with these bytes around it. Each
    // of them ends with the next one, but for four zeros behind the first.
    let out = u8::from(output);
    for (kind, [first, end, behind]) in [
        (Some(0x2086), [&[0xff; 2][..], &[0xff * out], &[0; 4]]),
        (Some(0x208c), [&[0], &[out, 0, 0, 0], &[]]),
        (None, [&[0; 2], &[1], &[]]),
    ] {
        let [inner] = last.children.as_slice() else {
            return Err(unknown());
        };
        let mut ahead = c.cursor(last.body.start..whole(inner).start);
        let first = ahead.take(first.len())? == first;
        ahead.text()?;
        let known = first && ahead.rest() == end && c.after(last, inner).rest() == behind;
        if !known || kind.is_some_and(|k| k != inner.kind) {
            return Err(unknown());
        }
        last = inner;
    }
    let mut r = c.read(last);
    match (last.kind, last.body.len()) {
        (0x2097, 29) => {
            r.skip(1)?;
            let number = r.u32()?;
            r.skip(8)?;
            Ok(Some((number, r.take(size_of::<Port>())?.try_into()?)))
        }
        (0x208e, 8) => Ok(None),
        _ => Err(unknown()),
    }
}
/// The identifiers in the lists of MIDI inputs and outputs. In five real sessions
/// almost all are in one strip too, which is that of the plug-in, and the rows are in
/// the order of their own numbers. So the lists do not follow the tracks, and stay as
/// they are when those move.
pub(super) fn ports(c: &Container) -> Result<BTreeSet<Port>> {
    let mut out = BTreeSet::new();
    for table in [0x2004, 0x2023] {
        let Some(list) = c.top(table)? else {
            continue;
        };
        let rows = match table {
            0x2004 => {
                let count = c.read(list).u32()? as usize;
                framed(list, &[4], 0).filter(|rows| rows.len() == count)
            }
            // Two others are ahead of the rows, which are always three.
            _ => framed(list, &[111, 1, 2], 4)
                .and_then(|all| all.split_first_chunk())
                .filter(|(ahead, rows)| {
                    ahead.each_ref().map(|b: &Block| b.kind) == [0x2434, 0x2435] && rows.len() == 3
                })
                .map(|(_, rows)| rows),
        };
        let mut all = Vec::new();
        for row in rows.ok_or_else(unknown)? {
            // No name, and the number of ports.
            let mut r = c.read(row);
            let (name, count) = (r.u32()?, r.u32()? as usize);
            let ports = framed(row, &[8], 0).filter(|p| p.len() == count);
            let ports = ports.ok_or_else(unknown)?;
            if row.kind != 0x2005 || name != 0 || ports.iter().any(|b| b.kind != 0x2006) {
                return Err(unknown());
            }
            for port in ports {
                all.extend(read_port(c, port, table == 0x2023)?);
            }
        }
        if !all.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(unknown());
        }
        out.extend(all.into_iter().map(|p| p.1));
    }
    Ok(out)
}
/// The identifiers of tracks that paths of the session belong to. In the one real session
/// with such paths they are the outputs of a plug-in with many of them.
pub(super) fn owners(c: &Container) -> Result<BTreeSet<Id>> {
    let mut out = BTreeSet::new();
    let mut owners = Vec::new();
    let mut next = c.blocks.iter().map(|b| (b, [0; 2])).collect::<Vec<_>>();
    while let Some((block, around)) = next.pop() {
        match block.kind {
            // Anywhere else it is not known what they are for.
            0x1059 if around != [0x1022, 0x1021] => return Err(unknown()),
            0x1059 => owners.push(block),
            // What looks like blocks in there is data of a plug-in.
            0x1038 => continue,
            _ => {}
        }
        // Only a path right in the list at the top is one of these.
        let around = match (block.kind, around) {
            (0x1022, [0, 0]) => [0x1022, 0],
            (0x1021, [0x1022, 0]) => [0x1022, 0x1021],
            _ => [u16::MAX; 2],
        };
        next.extend(block.children.iter().map(|b| (b, around)));
    }
    for owner in owners {
        let mut r = c.read(owner);
        if r.u32()? != 0 || r.u32()? != TAG {
            return Err(unknown());
        }
        out.insert(r.take(size_of::<Id>())?.try_into()?);
        r.text()?;
        if !r.rest().is_empty() {
            return Err(unknown());
        }
    }
    Ok(out)
}
/// Whether a strip has one of these identifiers anywhere.
pub(super) fn has_port(c: &Container, strip: &Block, ports: &BTreeSet<Port>) -> bool {
    let bytes = &c.data()[strip.body.clone()];
    !ports.is_empty() && bytes.windows(size_of::<Port>()).any(|w| ports.contains(w))
}
/// The groups are there twice, each time behind their number, and two zeros follow.
pub(super) fn group_tracks(c: &Container, count: usize) -> Result<Vec<Group>> {
    let Some(list) = c.top(0x202b)? else {
        return Ok(vec![]);
    };
    let mut rows = list.children.iter();
    let mut at = list.body.start;
    let mut number = None;
    for _ in 0..2 {
        let all = c.cursor(at..list.body.end).u32()?;
        if *number.get_or_insert(all) != all {
            return Err(unknown());
        }
        at += 4;
        for _ in 0..all {
            // The kind and the size of a block are nine bytes.
            let row = rows.next().filter(|r| r.body.start == at + 9);
            at = row.ok_or_else(unknown)?.body.end;
        }
    }
    if c.cursor(at..list.body.end).rest() != [0; 2] {
        return Err(unknown());
    }
    let mut out = Vec::new();
    for group in &list.children {
        if group.kind != 0x202a {
            return Err(unknown());
        }
        let mut r = c.read(group);
        r.text()?;
        r.skip(7)?;
        let all = r.u32()? as usize;
        let start = group.body.end - r.rest().len();
        let bytes = r.take(all.checked_mul(2).ok_or_else(unknown)?)?;
        let tracks = bytes.as_chunks().0.iter();
        let tracks = tracks.map(|n| usize::from(u16::from_le_bytes(*n)));
        let tracks = tracks.collect::<Vec<_>>();
        if !tracks.is_sorted_by(|a, b| a < b) || tracks.last().is_some_and(|n| *n >= count) {
            return Err(unknown());
        }
        // Behind the tracks are ten bytes, the row of the master or none, and a block.
        let ahead = r.take(10)?;
        let master_at = group.body.end - r.rest().len();
        let master = Some(r.u16()?).filter(|n| *n != u16::MAX).map(usize::from);
        let known = match master {
            Some(_) => ahead == LED,
            None => ahead == OTHER || ahead == EVERY,
        };
        let last = match group.children.as_slice() {
            [last] if last.kind == 0x258e && last.body.end == group.body.end => last,
            _ => return Err(unknown()),
        };
        // The kind and the size of that block are nine bytes.
        if group.body.end - r.rest().len() + 9 != last.body.start {
            return Err(unknown());
        }
        out.push(Group {
            tracks,
            start,
            master,
            master_at,
            known,
        });
    }
    Ok(out)
}
/// The row of a VCA master as a group has it. The last number says that there is none.
pub(super) fn master_row(row: usize) -> Result<[u8; 2]> {
    match u16::try_from(row)? {
        u16::MAX => Err(unknown()),
        row => Ok(row.to_le_bytes()),
    }
}
fn put_groups(groups: &[Group], order: &[usize], out: &mut Moves) -> Result<()> {
    let new = places(order);
    for group in groups {
        if let Some((at, row)) = group.link() {
            out.data[at..at + 2].copy_from_slice(&master_row(new[row])?);
        }
        let mut to = group.tracks.iter().map(|&n| new[n]).collect::<Vec<_>>();
        to.sort_unstable();
        for (n, to) in to.into_iter().enumerate() {
            let at = group.start + 2 * n;
            out.data[at..at + 2].copy_from_slice(&u16::try_from(to)?.to_le_bytes());
        }
    }
    Ok(())
}

/// Folders in the order of their tracks, each `0u8, 0u32, tag, identifier`, a
/// count, and the tracks right inside in the same form.
pub(super) fn folders(c: &Container, ids: &[Id]) -> Result<Vec<Folder>> {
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

/// How high window layouts of five real sessions have tracks.
const HEIGHTS: [u16; 5] = [23, 43, 61, 79, 97];
/// Rows in blocks that strips and window layouts have, where two numbers can be. The
/// first is there in one real session only, for a track in the row of that number. What
/// it means is not known, so the track in such a row has to stay in it. The second is 43
/// or 61, the latter with 53 tracks, so it is taken for a height.
pub(super) fn held_rows(c: &Container) -> Result<BTreeSet<usize>> {
    let count = c.top(0x2624)?.ok_or_else(unknown)?.children.len();
    let mut out = BTreeSet::new();
    let mut next = c.blocks.iter().collect::<Vec<_>>();
    while let Some(block) = next.pop() {
        if block.kind != 0x2580 {
            // Plug-ins have settings of their own form.
            next.extend(block.children.iter().filter(|b| b.kind != 0x1038));
            continue;
        }
        let ends = [0, 1].map(|end| framed(block, &[1, 14], end));
        let [first, second] = ends.into_iter().flatten().next().ok_or_else(unknown)? else {
            return Err(unknown());
        };
        let mut r = c.cursor(first.body.end..whole(second).start);
        let rows = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
        let [row, 0, height, 0] = rows else {
            return Err(unknown());
        };
        let known = height == u16::MAX || HEIGHTS.contains(&height);
        if !known || r.rest() != [0, 0, 0xff, 0xff, 0xff, 0xff] {
            return Err(unknown());
        }
        match usize::from(row) {
            _ if row == u16::MAX => {}
            row if row < count => {
                out.insert(row);
            }
            _ => return Err(unknown()),
        }
    }
    Ok(out)
}

/// Blocks all over a file can name tracks by their rows. Some of them came to
/// light only after saves had left them as they were, and the search for others is
/// not finished. So no row moves or goes in a build, and all that writes such a
/// change is behind this. Tests can lift it.
pub(super) fn rows_stay() -> bool {
    #[cfg(test)]
    return super::tests::rows_stay();
    #[cfg(not(test))]
    true
}

/// What became of an order. An error says that something else keeps the old one.
pub(super) enum Arranged {
    Already,
    New(Vec<u8>),
    /// A track would leave a row that may be a name for it.
    Held,
}
/// The document with its tracks in this order. `full` is the one before tracks went,
/// if some did, as they can take along what named a row.
pub(super) fn arrange(
    raw: &[u8],
    full: Option<&[u8]>,
    doc: &Document,
    homes: &Homes,
    wish: &Order,
) -> Result<Arranged> {
    let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
    let mixer = mixer.ok_or_else(unknown)?;
    let c = Container::parse(raw)?;
    let ids = mixer.strips.iter().map(|s| s.id).collect::<Vec<_>>();
    let mut single = ids.clone();
    single.sort_unstable();
    // Only the identifier says who is in a folder.
    if !desk::matches(mixer, doc) || !single.is_sorted_by(|a, b| a < b) {
        return Err(unknown());
    }
    let folders = folders(&c, &ids)?;
    let order = wanted(mixer, &folders, homes, wish).ok_or_else(unknown)?;
    if order.is_sorted() {
        return Ok(Arranged::Already);
    }
    if rows_stay() {
        return Err(unknown());
    }
    let groups = linked_groups(&c, doc)?;
    // They stay as they are, but one that cannot be read could name any track.
    ports(&c)?;
    owners(&c)?;
    let mut held = held_rows(&c)?;
    if let Some(full) = full {
        // Tracks only go from behind these rows, so they are still the same.
        held.extend(held_rows(&Container::parse(full)?)?);
    }
    if held.iter().any(|&n| order.get(n) != Some(&n)) {
        return Ok(Arranged::Held);
    }
    if seen::unseen(&c).is_some() {
        return Err(unknown());
    }
    let numbers = Numbers::read(&c, doc)?;
    let mut out = Moves {
        data: c.data().to_vec(),
        spans: BTreeMap::new(),
        rows: BTreeMap::new(),
    };
    track_list(&c, &ids, &order, &mut out)?;
    if let Some((_, rows)) = all_tracks(&c, &ids)? {
        out.shuffle(&rows, &order, false)?;
    }
    let strips = c.top(0x2624)?.ok_or_else(unknown)?;
    let rows = strips.children.iter().collect::<Vec<_>>();
    if rows.len() != ids.len() {
        return Err(unknown());
    }
    out.shuffle(&rows, &order, true)?;
    own_lists(&c, doc, &order, &mut out)?;
    for at in marked(&c, ids.len())? {
        let old = out.data[at..at + order.len()].to_vec();
        order
            .iter()
            .enumerate()
            .for_each(|(new, &n)| out.data[at + new] = old[n]);
    }
    for (_, rows) in marks_and_layouts(&c, ids.len())? {
        out.shuffle(&rows, &order, false)?;
    }
    put_groups(&groups, &order, &mut out)?;
    put_folders(&c, &ids, folders, &order, &mut out)?;
    let tracks = places(&order);
    let audio = places(&own_rows(mixer, &order, Kind::Audio));
    let midi = places(&own_rows(mixer, &order, Kind::Instrument));
    let new = |of, old: usize| {
        let all = match of {
            Of::Tracks => &tracks,
            Of::Audio => &audio,
            Of::Midi => &midi,
        };
        all.get(old).copied().unwrap_or(old)
    };
    for (at, bytes) in numbers.renewed(new)? {
        let at = out.place(u32::try_from(at)?)? as usize;
        out.data[at..at + 4].copy_from_slice(&bytes);
    }
    let table = c.blocks.last().ok_or_else(unknown)?;
    let mut data = std::mem::take(&mut out.data);
    index::follow(&mut data, table, |old| out.place(old), &out.rows)?;
    // The index leads to the same blocks as one that is made from the document.
    let pointer = index::pointer(&data);
    if index::refresh(data.clone(), pointer)? != data {
        return Err(unknown());
    }
    Ok(Arranged::New(unmask(&data)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_master_is_not_written_where_the_row_says_none() {
        let group = Group {
            tracks: vec![],
            start: 0,
            master: Some(0),
            master_at: 0,
            known: true,
        };
        // The first of all rows goes to the end.
        let put = |count: usize| {
            let mut out = Moves {
                data: vec![0; 2],
                spans: BTreeMap::new(),
                rows: BTreeMap::new(),
            };
            let order = (1..count).chain([0]).collect::<Vec<_>>();
            put_groups(std::slice::from_ref(&group), &order, &mut out).map(|_| out.data)
        };
        assert_eq!(put(65_535).unwrap(), [0xfe, 0xff]);
        assert!(put(65_536).is_err());
    }
}
