//! The last table says where the blocks of the document start, and the first
//! block says where that table is. Both follow every change of a size.
//!
//! The table is a list of entries `levels u32, levels, items u32, items`. A level
//! is `kind u16, start of the block around it u32, list u8, row u32`, an item
//! `1u8, bytes u16, count u16, starts u32.., 6 zeros`. The entry of a list has
//! the list itself as its first item and then one for each row. The levels lead
//! to the last block of an entry. Others can have a neighbour around them.
//!
//! A level that is a list has the row around the next block, from 1. Blocks that
//! follow the rows have none there, or the last. All other levels have none.
use super::container::{Block, Container, Cursor, HEADER};
use brotools_engine::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

const TABLE: u16 = 2;
/// The list with all tracks. It has them twice, and the second ones are its rows.
const TRACKS: u16 = 0x2519;
const TRACK: u16 = 0x251a;
/// Start of the block around one that is in no other.
const NOWHERE: u32 = u32::MAX;
const MAX_LEVELS: u32 = 24;
/// Levels and starts in one index. Local sessions have less than a hundredth.
const MAX_PLACES: usize = 200_000;
/// Tag, version, size and kind of a block.
const AHEAD: usize = 9;
/// Its number lies behind tag, version and size, where others have a kind.
const POINTER: Range<usize> = HEADER + 7..HEADER + 11;

/// A number in the table that says where a block starts.
#[derive(Clone, Copy)]
pub(super) struct Spot {
    /// Place in the document.
    pub at: usize,
    old: u32,
}
struct Level {
    kind: u16,
    /// The block around it. The first level has none.
    around: Option<Spot>,
    /// The row that the next level is in.
    row: Option<u32>,
    /// Place of its number in the document.
    row_at: usize,
}
pub(super) struct Entry {
    levels: Vec<Level>,
    /// The last level is a list, with one block for itself and one for each row.
    list: bool,
    blocks: Vec<Spot>,
    /// How many of the blocks are in each item.
    items: Vec<usize>,
    /// Its bytes in the document.
    span: Range<usize>,
}
impl Entry {
    pub fn spots(&self) -> impl Iterator<Item = &Spot> {
        let around = self.levels.iter().filter_map(|l| l.around.as_ref());
        around.chain(&self.blocks)
    }
}
fn unknown() -> Box<dyn std::error::Error> {
    "the block index of this session has an unknown layout, so it cannot be saved".into()
}
fn incomplete() -> Box<dyn std::error::Error> {
    "the block index does not have all tracks and lists of this session, so it cannot be saved"
        .into()
}

/// The whole table, read to its last byte.
pub(super) fn entries(data: &[u8], table: &Block) -> Result<Vec<Entry>> {
    let mut r = Cursor::new(&data[table.body.clone()]);
    let mut left = MAX_PLACES;
    let mut spot = |r: &mut Cursor| -> Result<Spot> {
        left = left.checked_sub(1).ok_or_else(unknown)?;
        let at = table.body.end - r.rest().len();
        Ok(Spot { at, old: r.u32()? })
    };
    let mut out = Vec::new();
    for _ in 0..r.u32()? {
        let first = table.body.end - r.rest().len();
        let levels = r.u32()?;
        if !(1..=MAX_LEVELS).contains(&levels) {
            return Err(unknown());
        }
        let mut entry = Entry {
            levels: vec![],
            list: false,
            blocks: vec![],
            items: vec![],
            span: first..first,
        };
        for level in 1..=levels {
            let kind = r.u16()?;
            let around = spot(&mut r)?;
            if (level == 1) != (around.old == NOWHERE) {
                return Err(unknown());
            }
            let row_at = table.body.end - r.rest().len() + 1;
            let row = match (r.u8()?, r.u32()?) {
                (0, 0) => None,
                (1, row) => Some(row),
                _ => return Err(unknown()),
            };
            if level == levels {
                entry.list = row.is_some();
                if row.is_some_and(|r| r > 0) {
                    return Err(unknown());
                }
            }
            entry.levels.push(Level {
                kind,
                around: (level > 1).then_some(around),
                row,
                row_at,
            });
        }
        for _ in 0..r.u32()? {
            let (tag, bytes, count) = (r.u8()?, r.u16()?, r.u16()?);
            let odd = tag != 1 || usize::from(bytes) != 4 * usize::from(count);
            if odd || count == 0 || entry.list && count != 1 {
                return Err(unknown());
            }
            for _ in 0..count {
                entry.blocks.push(spot(&mut r)?);
            }
            entry.items.push(count.into());
            if r.take(6)? != [0; 6] {
                return Err(unknown());
            }
        }
        if entry.blocks.is_empty() {
            return Err(unknown());
        }
        entry.span.end = table.body.end - r.rest().len();
        out.push(entry);
    }
    match r.rest() {
        [] => Ok(out),
        _ => Err(unknown()),
    }
}

fn start(block: &Block) -> usize {
    block.body.start - AHEAD
}
/// Every block of the document with the one around it, in the order they start.
#[derive(Default)]
struct Map<'a> {
    all: Vec<(&'a Block, usize)>,
    /// Numbers for the kinds from the outermost block to a block.
    paths: BTreeMap<(usize, u16), usize>,
    /// The blocks on each path.
    on: Vec<Vec<usize>>,
}
/// Stands for no block around, and for the path that leads to none.
const TOP: usize = usize::MAX;
impl<'a> Map<'a> {
    fn add(&mut self, blocks: &'a [Block], around: usize, path: usize) {
        for block in blocks {
            let next = self.on.len();
            let own = *self.paths.entry((path, block.kind)).or_insert(next);
            if own == next {
                self.on.push(vec![]);
            }
            let place = self.all.len();
            self.on[own].push(place);
            self.all.push((block, around));
            self.add(&block.children, place, own);
        }
    }
    fn path(&self, entry: &Entry) -> Result<usize> {
        let step = |path, level: &Level| self.paths.get(&(path, level.kind)).copied();
        let path = entry.levels.iter().try_fold(TOP, step);
        path.ok_or_else(unknown)
    }
    fn block(&self, place: usize) -> &'a Block {
        self.all[place].0
    }
}

/// Which children of a list are its rows. The list starts with their number, and
/// they lie right behind it. Some lists can have other blocks behind the rows. It
/// all comes from the document, not from the index, so a row without an entry shows.
fn rows(data: &[u8], list: &Block, count: usize) -> Result<Range<usize>> {
    let kids = &list.children;
    let first = if list.kind == TRACKS { count } else { 0 };
    let rows = first..first + count;
    let kind = match list.kind {
        TRACKS => Some(TRACK),
        0x1015 => Some(0x1014),
        0x1054 => Some(0x1052),
        _ => None,
    };
    let is = |k: &&Block| kind.is_none_or(|kind| k.kind == kind);
    let all = kids.iter().filter(is).count();
    if all != rows.end || !kids.iter().take(all).all(|k| is(&k)) {
        return Err(incomplete());
    }
    let number = match first {
        // Without tracks their list has no known place for the number.
        0 if list.kind == TRACKS => return Ok(rows),
        0 => list.body.start,
        n => kids[n - 1].body.end,
    };
    let said = data[number..list.body.end].first_chunk::<4>();
    let mut at = number + 4;
    let adjoin = kids[rows.clone()].iter().all(|row| {
        let is = start(row) == at;
        at = row.body.end;
        is
    });
    if !adjoin || said.is_none_or(|n| u32::from_le_bytes(*n) as usize != count) {
        return Err(incomplete());
    }
    Ok(rows)
}

/// Where the blocks that the table names are now. Old numbers only tell which
/// are the same and in what order, so they can be out of date. Every one of them
/// has to find its block, or nothing is written.
fn renewed(data: &[u8], blocks: &[Block], entries: &[Entry]) -> Result<Vec<(Spot, usize)>> {
    // The pointer and the index itself are not in it.
    let tables = blocks.get(1..blocks.len() - 1).ok_or_else(unknown)?;
    let mut map = Map::default();
    map.add(tables, TOP, TOP);
    // The rows of each list, by its place.
    let mut lists = BTreeMap::new();
    let mut in_list = BTreeSet::new();
    let mut out = Vec::new();
    let mut last = Vec::new();
    // Several entries can share the blocks on one path.
    let mut wanted = BTreeMap::<usize, BTreeMap<u32, usize>>::new();
    for entry in entries {
        let path = map.path(entry)?;
        if !entry.list {
            let olds = entry.blocks.iter().map(|s| (s.old, TOP));
            wanted.entry(path).or_default().extend(olds);
            continue;
        }
        let [place] = map.on[path][..] else {
            return Err(unknown());
        };
        // Reading the same list again and again would take forever.
        if lists.contains_key(&place) {
            return Err(unknown());
        }
        let list = map.block(place);
        let rows = rows(data, list, entry.blocks.len() - 1)?;
        let starts = list.children[rows.clone()].iter().map(start);
        in_list.extend(starts.clone());
        let own = [start(list)].into_iter().chain(starts);
        out.extend(entry.blocks.iter().copied().zip(own));
        lists.insert(place, rows);
        last.push((entry, place));
    }
    for (path, olds) in &mut wanted {
        let found = &map.on[*path];
        // Rows can have blocks of their kind next to them.
        let apart = found
            .iter()
            .filter(|p| !in_list.contains(&start(map.block(**p))));
        let found = match found.len() == olds.len() {
            true => found.clone(),
            false => apart.copied().collect(),
        };
        if found.len() != olds.len() {
            return Err(unknown());
        }
        olds.values_mut().zip(found).for_each(|(o, p)| *o = p);
    }
    for entry in entries.iter().filter(|e| !e.list) {
        let places = &wanted[&map.path(entry)?];
        // The levels lead to one block, so a row says nothing about others.
        let picks = entry.levels.iter().any(|l| l.row.is_some());
        if picks && entry.blocks.len() > 1 {
            return Err(unknown());
        }
        let mut own = entry.blocks.iter().map(|s| places[&s.old]);
        let new = own.clone().map(|p| start(map.block(p)));
        out.extend(entry.blocks.iter().copied().zip(new));
        last.push((entry, own.next_back().ok_or_else(unknown)?));
    }
    for (entry, mut place) in last {
        for pair in entry.levels.windows(2).rev() {
            let next = start(map.block(place));
            place = map.all[place].1;
            let list = map.block(place);
            out.extend(pair[1].around.map(|spot| (spot, start(list))));
            let right = match (lists.get(&place), pair[0].row) {
                (None, row) => row.is_none(),
                (Some(rows), row) => {
                    let kid = list.children.partition_point(|k| start(k) < next);
                    match row {
                        // Ahead of the rows are only the other half of the tracks.
                        None => kid < rows.start,
                        Some(row) if kid < rows.end => {
                            kid >= rows.start && kid - rows.start + 1 == row as usize
                        }
                        Some(row) => row == 0 || row as usize == rows.len(),
                    }
                }
            };
            if !right {
                return Err(unknown());
            }
        }
    }
    // Every table has one entry.
    let single = entries.iter().filter(|e| e.levels.len() == 1);
    let named = single.flat_map(|e| &e.blocks[..if e.list { 1 } else { e.blocks.len() }]);
    let mut named = named.map(|s| s.old).collect::<Vec<_>>();
    named.sort_unstable();
    let once = named.is_sorted_by(|a, b| a < b);
    if !once || named.len() != tables.len() {
        return Err(incomplete());
    }
    // One old number is one block, and blocks do not change places.
    let mut order = BTreeMap::new();
    for (spot, new) in &out {
        if order.entry(spot.old).or_insert(new) != &new {
            return Err(unknown());
        }
    }
    match order.values().is_sorted_by(|a, b| a < b) {
        true => Ok(out),
        false => Err(unknown()),
    }
}

/// Where a document without its mask says that its index is.
pub(super) fn pointer(data: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(POINTER)?.try_into().ok()?))
}
/// Brings the index of a document without its mask up to date. `pointed` is what
/// the original had for its place.
pub(super) fn refresh(data: Vec<u8>, pointed: Option<u32>) -> Result<Vec<u8>> {
    let c = Container::plain(data)?;
    let (Some(first), Some(table)) = (c.blocks.first(), c.top(TABLE)?) else {
        return Err("this session has no block index, so it cannot be saved".into());
    };
    if first.body.end != POINTER.end || table.body.end != c.data().len() {
        return Err(unknown());
    }
    let entries = entries(c.data(), table).map_err(|_| unknown())?;
    // The table comes last.
    let mut spots = entries.iter().flat_map(Entry::spots);
    if spots.any(|s| Some(s.old) >= pointed) {
        return Err(unknown());
    }
    let own = u32::try_from(start(table))?;
    let new = renewed(c.data(), &c.blocks, &entries)?;
    let mut data = c.into_data();
    for (spot, new) in new {
        data[spot.at..spot.at + 4].copy_from_slice(&u32::try_from(new)?.to_le_bytes());
    }
    data[POINTER].copy_from_slice(&own.to_le_bytes());
    Ok(data)
}

/// Follows rows that moved in a document of the same size. `place` says where a
/// block is that started somewhere else, and `rows` has the new number of each
/// row by its old start.
pub(super) fn follow(
    data: &mut [u8],
    table: &Block,
    place: impl Fn(u32) -> Result<u32>,
    rows: &BTreeMap<u32, u32>,
) -> Result<()> {
    let entries = entries(data, table)?;
    let mut new = Vec::new();
    for entry in &entries {
        let mut bytes = data[entry.span.clone()].to_vec();
        let mut put = |at: usize, value: u32| {
            let at = at - entry.span.start;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        let last = entry.blocks.last().ok_or_else(unknown)?.old;
        let mut numbers = Vec::new();
        let mut moves = false;
        for (n, level) in entry.levels.iter().enumerate() {
            if let Some(around) = &level.around {
                put(around.at, place(around.old)?);
            }
            let Some(row) = level.row.filter(|_| n + 1 < entry.levels.len()) else {
                continue;
            };
            // Blocks behind the rows have the number of the last one.
            let inner = entry.levels.get(n + 2).and_then(|l| l.around);
            let moved = rows.get(&inner.map_or(last, |s| s.old));
            let to = moved.copied().unwrap_or(row);
            moves |= moved.is_some();
            put(level.row_at, to);
            numbers.push((row, to));
        }
        // A list has its rows in their order, and so do other entries.
        let blocks = entry.blocks.iter().map(|s| place(s.old));
        let mut blocks = blocks.collect::<Result<Vec<_>>>()?;
        blocks.sort_unstable();
        for (spot, to) in entry.blocks.iter().zip(blocks) {
            put(spot.at, to);
        }
        new.push((entry, moves.then_some(numbers), bytes));
    }
    // The entries of all rows of a table are in the order of the rows, whatever
    // kind they are and whatever lies between them. The others keep their places.
    let mut tables = BTreeMap::<u16, Vec<usize>>::new();
    for (n, (entry, _, _)) in new.iter().enumerate().filter(|(_, e)| e.1.is_some()) {
        tables.entry(entry.levels[0].kind).or_default().push(n);
    }
    for slots in tables.into_values() {
        let key = |n: &usize, moved: bool| {
            let all = new[*n].1.iter().flatten();
            all.map(|r| if moved { r.1 } else { r.0 })
                .collect::<Vec<_>>()
        };
        if !slots.is_sorted_by_key(|n| key(n, false)) {
            return Err(unknown());
        }
        let mut order = slots.clone();
        order.sort_by_cached_key(|n| key(n, true));
        let bytes = order.iter().map(|&n| new[n].2.clone());
        let bytes = bytes.collect::<Vec<_>>();
        for (slot, bytes) in slots.into_iter().zip(bytes) {
            new[slot].2 = bytes;
        }
    }
    let all = new.into_iter().flat_map(|e| e.2).collect::<Vec<_>>();
    data[table.body.start + 4..table.body.end].copy_from_slice(&all);
    Ok(())
}

/// The whole table for a document that some rows are gone from. `place` says
/// where a block is now, and `rows` how many of the first rows of a list are left.
pub(super) fn shorten(
    data: &[u8],
    table: &Block,
    gone: impl Fn(u32) -> bool,
    place: impl Fn(u32) -> Result<u32>,
    rows: impl Fn(u32, u32) -> u32,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut count = 0u32;
    for entry in entries(data, table)? {
        let around = entry.levels.iter().filter_map(|l| l.around);
        if around.clone().any(|s| gone(s.old)) {
            // All of it was in the same row.
            match entry.blocks.iter().all(|s| gone(s.old)) {
                true => continue,
                false => return Err(unknown()),
            }
        }
        let mut items = Vec::new();
        let mut left = &entry.blocks[..];
        for size in &entry.items {
            let (own, rest) = left.split_at(*size);
            left = rest;
            let own = own.iter().filter(|s| !gone(s.old)).map(|s| place(s.old));
            let own = own.collect::<Result<Vec<_>>>()?;
            if !own.is_empty() {
                items.push(own);
            }
        }
        if items.is_empty() {
            continue;
        }
        count += 1;
        out.extend(u32::try_from(entry.levels.len())?.to_le_bytes());
        for (n, level) in entry.levels.iter().enumerate() {
            out.extend(level.kind.to_le_bytes());
            let start = level.around.map_or(Ok(NOWHERE), |s| place(s.old))?;
            out.extend(start.to_le_bytes());
            // The next level knows where this list starts.
            let list = entry.levels.get(n + 1).and_then(|l| l.around);
            let row = level.row.map(|row| list.map_or(row, |s| rows(s.old, row)));
            out.push(u8::from(row.is_some()));
            out.extend(row.unwrap_or(0).to_le_bytes());
        }
        out.extend(u32::try_from(items.len())?.to_le_bytes());
        for own in items {
            let number = u16::try_from(own.len())?;
            out.push(1);
            out.extend(number.checked_mul(4).ok_or_else(unknown)?.to_le_bytes());
            out.extend(number.to_le_bytes());
            own.iter().for_each(|start| out.extend(start.to_le_bytes()));
            out.extend([0; 6]);
        }
    }
    let mut all = data[start(table)..table.body.start].to_vec();
    let size = u32::try_from(out.len() + 4 + 2)?;
    all[3..7].copy_from_slice(&size.to_le_bytes());
    all.extend(count.to_le_bytes());
    all.extend(out);
    Ok(all)
}

/// A row that is put behind the others of its list, made from one of them.
pub(super) struct Copied {
    /// Where the row is that it was made from.
    pub from: Range<u32>,
    /// Where the new one starts in the new document.
    pub to: u32,
    /// Its number in the list, from 1.
    pub row: u32,
    /// Where that list starts in the old document. None for the first set of tracks,
    /// which no row number counts.
    pub list: Option<u32>,
}
impl Copied {
    fn has(&self, old: u32) -> bool {
        self.from.contains(&old)
    }
    fn place(&self, old: u32) -> u32 {
        self.to + (old - self.from.start)
    }
}

/// The parts of one entry in a new table.
fn put_entry(
    out: &mut Vec<u8>,
    levels: &[(u16, u32, Option<u32>)],
    items: &[Vec<u32>],
) -> Result<()> {
    out.extend(u32::try_from(levels.len())?.to_le_bytes());
    for (kind, around, row) in levels {
        out.extend(kind.to_le_bytes());
        out.extend(around.to_le_bytes());
        out.push(u8::from(row.is_some()));
        out.extend(row.unwrap_or(0).to_le_bytes());
    }
    out.extend(u32::try_from(items.len())?.to_le_bytes());
    for own in items {
        let number = u16::try_from(own.len())?;
        out.push(1);
        out.extend(number.checked_mul(4).ok_or_else(unknown)?.to_le_bytes());
        out.extend(number.to_le_bytes());
        own.iter().for_each(|start| out.extend(start.to_le_bytes()));
        out.extend([0; 6]);
    }
    Ok(())
}

/// A document without an index, with one that has the entries that real ones have for the
/// blocks of our own documents. They are sorted by kinds.
pub(super) fn anew(data: Vec<u8>) -> Result<Vec<u8>> {
    let c = Container::plain(data)?;
    let at = |b: &Block| start(b) as u32;
    let each = |own: &Block, rows: &[&Block]| {
        let rows = rows.iter().map(|b| vec![at(b)]);
        std::iter::once(vec![at(own)])
            .chain(rows)
            .collect::<Vec<_>>()
    };
    let (mut all, mut count) = (Vec::new(), 0u32);
    let mut add = |levels: &[(u16, u32, Option<u32>)], items: &[Vec<u32>]| {
        count += 1;
        put_entry(&mut all, levels, items)
    };
    let mut tables = c.blocks.iter().skip(1).collect::<Vec<_>>();
    tables.sort_by_key(|t| t.kind);
    for table in tables {
        let (kind, own) = (table.kind, at(table));
        let top = |row| (kind, NOWHERE, row);
        let of = |kind| table.of(kind).collect::<Vec<_>>();
        match kind {
            0x1015 | 0x1054 | 0x1055 | 0x1058 => {
                let (row, behind) = match kind {
                    0x1015 => (0x1014, 0x4829),
                    0x1058 => (0x1057, 0),
                    _ => (0x1052, 0x4828),
                };
                add(&[top(Some(0))], &each(table, &of(row)))?;
                for last in of(behind) {
                    add(&[top(Some(0)), (behind, own, Some(0))], &[vec![at(last)]])?;
                }
            }
            TRACKS => {
                let twice = of(TRACK);
                let (first, second) = twice.split_at(twice.len() / 2);
                add(&[top(Some(0))], &each(table, second))?;
                let row = |row| [top(row), (TRACK, own, None)];
                add(&row(None), &[first.iter().map(|b| at(b)).collect()])?;
                for (n, b) in (1..).zip(second) {
                    add(&row(Some(n)), &[vec![at(b)]])?;
                }
                let last = top(Some(u32::try_from(second.len())?));
                let set = table.only(0x251b)?;
                let sets = set.of(0x251c).collect::<Vec<_>>();
                let around = |row| [last, (0x251b, own, Some(row))];
                add(&around(0), &each(set, &sets))?;
                for (n, b) in (1..).zip(&sets) {
                    let levels = [&around(n)[..], &[(0x251c, at(set), None)]].concat();
                    add(&levels, &[vec![at(b)]])?;
                }
                let other = table.only(0x2716)?;
                add(&[last, (0x2716, own, None)], &[vec![at(other)]])?;
            }
            0x2624 => {
                add(
                    &[top(Some(0))],
                    &each(table, &table.children.iter().collect::<Vec<_>>()),
                )?;
                for (n, strip) in (1..).zip(&table.children) {
                    let mut levels = vec![top(Some(n)), (strip.kind, own, None)];
                    // Instrument tracks have their rack without a block around it.
                    let body = strip.of(0x261b).next();
                    levels.extend(body.map(|_| (0x261b, at(strip), None)));
                    let body = body.unwrap_or(strip);
                    levels.push((0x2627, at(body), None));
                    add(&levels, &[vec![at(body.only(0x2627)?)]])?;
                }
            }
            _ => add(&[top(None)], &[vec![own]])?,
        }
        if let (0x242e | 0x2430, [b]) = (kind, &*table.children) {
            add(&[top(None), (b.kind, own, Some(0))], &[vec![at(b)]])?;
        }
    }
    let size = u32::try_from(all.len())?
        .checked_add(6)
        .ok_or_else(unknown)?;
    let mut data = c.into_data();
    let own = u32::try_from(data.len())?;
    let pointer = data.get_mut(POINTER).ok_or_else(unknown)?;
    pointer.copy_from_slice(&own.to_le_bytes());
    data.extend([0x5a, 2, 0]);
    data.extend(size.to_le_bytes());
    data.extend(TABLE.to_le_bytes());
    data.extend(count.to_le_bytes());
    data.extend(all);
    Ok(data)
}

/// The whole table for a document with new rows, which are in the order of their
/// places. `place` says where a block of the old one is now, and `rows` how many
/// rows a list had and has.
pub(super) fn lengthen(
    data: &[u8],
    table: &Block,
    copies: &[Copied],
    place: impl Fn(u32) -> Result<u32>,
    rows: impl Fn(u32) -> Option<(u32, u32)>,
) -> Result<Vec<u8>> {
    let entries = entries(data, table)?;
    // Entries of the new rows, by the entry that they go behind.
    let mut more = BTreeMap::<usize, Vec<(u32, Vec<u8>)>>::new();
    // The last entry of a row in each table.
    let mut ends = BTreeMap::<u16, usize>::new();
    let inner = |entry: &Entry, n: usize| -> Option<u32> {
        let next = entry.levels.get(n + 2).and_then(|l| l.around);
        next.or(entry.blocks.last().copied()).map(|s| s.old)
    };
    for (at, entry) in entries.iter().enumerate() {
        let picks = |n: usize| entry.levels[n].row.is_some() && n + 1 < entry.levels.len();
        if (0..entry.levels.len()).any(picks) {
            ends.insert(entry.levels[0].kind, at);
        }
    }
    let mut own = Vec::new();
    for entry in &entries {
        let around = |c: &Copied| {
            let mut all = entry.levels.iter().filter_map(|l| l.around);
            // An entry can lead to the row itself, by its number.
            let itself = |n: usize| {
                let list = entry.levels.get(n + 1).and_then(|l| l.around);
                let own = list.is_some_and(|s| Some(s.old) == c.list);
                own && entry.levels[n].row.is_some() && inner(entry, n) == Some(c.from.start)
            };
            all.any(|s| c.has(s.old)) || (0..entry.levels.len()).any(itself)
        };
        for copy in copies.iter().filter(|c| around(c)) {
            if entry.list || !entry.blocks.iter().all(|s| copy.has(s.old)) {
                return Err(unknown());
            }
            let mut numbered = false;
            let mut levels = Vec::new();
            for (n, level) in entry.levels.iter().enumerate() {
                let start = match level.around {
                    None => NOWHERE,
                    Some(s) if copy.has(s.old) => copy.place(s.old),
                    Some(s) => place(s.old)?,
                };
                let is = inner(entry, n) == Some(copy.from.start);
                let row = match level.row {
                    Some(_) if is => Some(copy.row),
                    row => row,
                };
                numbered |= level.row.is_some() && is;
                levels.push((level.kind, start, row));
            }
            // A row without a number has no known place among the others.
            let end = ends.get(&entry.levels[0].kind).filter(|_| numbered);
            let end = *end.ok_or_else(unknown)?;
            let mut blocks = entry.blocks.iter().map(|s| copy.place(s.old));
            let items = entry.items.iter();
            let items = items.map(|n| blocks.by_ref().take(*n).collect::<Vec<_>>());
            let mut bytes = Vec::new();
            put_entry(&mut bytes, &levels, &items.collect::<Vec<_>>())?;
            more.entry(end).or_default().push((copy.row, bytes));
        }

        let mut levels = Vec::new();
        for (n, level) in entry.levels.iter().enumerate() {
            let start = level.around.map_or(Ok(NOWHERE), |s| place(s.old))?;
            // Blocks behind the rows can have the number of the last one.
            let list = entry.levels.get(n + 1).and_then(|l| l.around);
            let list = list.map(|s| s.old);
            let last = inner(entry, n).map(&place).transpose()?;
            let mut own = copies.iter().filter(|c| c.list.is_some() && c.list == list);
            let behind = own.any(|c| last > Some(c.to));
            let row = match (level.row, list.and_then(&rows)) {
                (Some(row), Some((old, new))) if row == old && behind => Some(new),
                (row, _) => row,
            };
            levels.push((level.kind, start, row));
        }
        let mut items = Vec::new();
        let mut left = &entry.blocks[..];
        for size in &entry.items {
            let (blocks, rest) = left.split_at(*size);
            left = rest;
            let starts = blocks.iter().map(|s| place(s.old));
            items.push(starts.collect::<Result<Vec<_>>>()?);
        }
        // Rows that are blocks of this entry themselves.
        let outside = |c: &&Copied| !around(c);
        for copy in copies.iter().filter(outside) {
            let of = entry.blocks.iter().filter(|s| copy.has(s.old));
            let news = of.map(|s| copy.place(s.old)).collect::<Vec<_>>();
            if news.is_empty() {
                continue;
            }
            match &mut items[..] {
                // They have one item each, or share one.
                all if entry.items.iter().all(|n| *n == 1) => {
                    let mut all = all.to_vec();
                    all.extend(news.into_iter().map(|n| vec![n]));
                    items = all;
                }
                [one] => one.extend(news),
                _ => return Err(unknown()),
            }
        }
        // Starts are in their order, but a list has itself first anyway.
        items.iter_mut().for_each(|i| i.sort_unstable());
        items.sort_unstable();
        own.push((levels, items));
    }

    let mut out = Vec::new();
    let mut count = 0usize;
    for (at, (levels, items)) in own.iter().enumerate() {
        put_entry(&mut out, levels, items)?;
        count += 1;
        let mut news = more.remove(&at).unwrap_or_default();
        news.sort_by_key(|n| n.0);
        count += news.len();
        news.into_iter().for_each(|n| out.extend(n.1));
    }
    let mut all = data[start(table)..table.body.start].to_vec();
    let size = u32::try_from(out.len() + 4 + 2)?;
    all[3..7].copy_from_slice(&size.to_le_bytes());
    all.extend(u32::try_from(count)?.to_le_bytes());
    all.extend(out);
    Ok(all)
}
