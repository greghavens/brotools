//! The last table says where the blocks of the document start, and the first
//! block says where that table is. Both follow every change of a size.
//!
//! The table is a list of entries `levels u32, levels, items u32, items`. A level
//! is `kind u16, start of the block around it u32, list u8, row u32`, an item
//! `1u8, bytes u16, count u16, starts u32.., 6 zeros`. The entry of a list has
//! the list itself as its first item and then one for each row. The levels lead
//! to the last block of an entry. Others can have a neighbour around them.
use super::container::{Block, Container, Cursor, HEADER, unmask};
use brotools_engine::Result;
use std::collections::{BTreeMap, BTreeSet};

const TABLE: u16 = 2;
/// Start of the block around one that is in no other.
const NOWHERE: u32 = u32::MAX;
const MAX_LEVELS: u32 = 24;
/// Tag, version, size and kind of a block.
const AHEAD: usize = 9;
/// Its number lies behind tag, version and size, where others have a kind.
const POINTER: std::ops::Range<usize> = HEADER + 7..HEADER + 11;

/// The kinds of the blocks around a block, and its own.
type Path = Vec<u16>;
/// A number in the table that says where a block starts.
#[derive(Clone, Copy)]
pub(super) struct Spot {
    /// Place in the document.
    pub at: usize,
    old: u32,
}
pub(super) struct Entry {
    path: Path,
    /// The last level is a list, with one block for itself and one for each row.
    list: bool,
    /// All levels but the last, from the outside in.
    around: Vec<Spot>,
    blocks: Vec<Spot>,
}
impl Entry {
    pub fn spots(&self) -> impl Iterator<Item = &Spot> {
        self.around.iter().chain(&self.blocks)
    }
}
fn unknown() -> Box<dyn std::error::Error> {
    "the block index of this session has an unknown layout, so it cannot be saved".into()
}

/// The whole table, read to its last byte.
pub(super) fn entries(data: &[u8], table: &Block) -> Result<Vec<Entry>> {
    let mut r = Cursor::new(&data[table.body.clone()]);
    let spot = |r: &mut Cursor| -> Result<Spot> {
        let at = table.body.end - r.rest().len();
        Ok(Spot { at, old: r.u32()? })
    };
    let mut out = Vec::new();
    for _ in 0..r.u32()? {
        let levels = r.u32()?;
        if !(1..=MAX_LEVELS).contains(&levels) {
            return Err(unknown());
        }
        let mut entry = Entry {
            path: vec![],
            list: false,
            around: vec![],
            blocks: vec![],
        };
        for level in 0..levels {
            entry.path.push(r.u16()?);
            let start = spot(&mut r)?;
            if (level == 0) != (start.old == NOWHERE) {
                return Err(unknown());
            }
            if level > 0 {
                entry.around.push(start);
            }
            let (list, row) = (r.u8()?, r.u32()?);
            if list > 1 {
                return Err(unknown());
            }
            entry.list = list == 1 && row == 0;
        }
        for _ in 0..r.u32()? {
            let (tag, bytes, count) = (r.u8()?, r.u16()?, r.u16()?);
            let odd = tag != 1 || usize::from(bytes) != 4 * usize::from(count);
            if odd || entry.list && count != 1 {
                return Err(unknown());
            }
            for _ in 0..count {
                entry.blocks.push(spot(&mut r)?);
            }
            if r.take(6)? != [0; 6] {
                return Err(unknown());
            }
        }
        if entry.blocks.is_empty() {
            return Err(unknown());
        }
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
/// A block behind those around it, from the outside in.
type Chain<'a> = Vec<&'a Block>;
fn sort<'a>(
    blocks: &'a [Block],
    around: &mut (Path, Chain<'a>),
    out: &mut BTreeMap<Path, Vec<Chain<'a>>>,
) {
    for block in blocks {
        around.0.push(block.kind);
        around.1.push(block);
        let all = out.entry(around.0.clone()).or_default();
        all.push(around.1.clone());
        sort(&block.children, around, out);
        around.0.pop();
        around.1.pop();
    }
}
/// The rows of a list lie right behind their number. Blocks ahead of that, and
/// those that follow the rows, have entries of their own. The number comes from the
/// document, not from the index, so a row without an entry shows.
fn rows<'a>(data: &[u8], list: &'a Block, count: usize) -> Result<&'a [Block]> {
    let all = &list.children;
    let said = |n: usize| -> Option<usize> {
        let end = start(&all[n]);
        let ahead = end.checked_sub(4).filter(|a| *a >= list.body.start)?;
        Some(u32::from_le_bytes(data[ahead..end].try_into().ok()?) as usize)
    };
    let rows = match (0..all.len()).rfind(|&n| said(n) == Some(count)) {
        Some(n) => n.checked_add(count).and_then(|end| all.get(n..end)),
        None if count == 0 && all.is_empty() => Some(&all[..]),
        None => None,
    };
    let adjoin = |r: &&[Block]| r.windows(2).all(|w| w[0].body.end == start(&w[1]));
    rows.filter(adjoin).ok_or_else(|| {
        "the block index does not have all tracks and lists of this session, so it cannot be saved"
            .into()
    })
}

/// Where the blocks that the table names are now. Old numbers only tell which
/// are the same and in what order, so they can be out of date. Every one of them
/// has to find its block, or nothing is written.
fn renewed(data: &[u8], blocks: &[Block], entries: &[Entry]) -> Result<Vec<(Spot, usize)>> {
    let mut all = BTreeMap::new();
    sort(blocks, &mut Default::default(), &mut all);
    let mut in_list = BTreeSet::new();
    let mut lists = Vec::new();
    for entry in entries.iter().filter(|e| e.list) {
        let Some([list]) = all.get(&entry.path).map(Vec::as_slice) else {
            return Err(unknown());
        };
        let own = *list.last().ok_or_else(unknown)?;
        let rows = rows(data, own, entry.blocks.len() - 1)?;
        in_list.extend(rows.iter().map(start));
        lists.push((entry, list, rows));
    }
    let mut out = Vec::new();
    // The levels lead to this block.
    let lead = |out: &mut Vec<_>, entry: &Entry, chain: &Chain| {
        let around = entry.around.iter().zip(chain);
        out.extend(around.map(|(spot, block)| (*spot, start(block))));
    };
    for (entry, list, rows) in lists {
        lead(&mut out, entry, list);
        let blocks = list.last().copied().into_iter().chain(rows);
        out.extend(entry.blocks.iter().copied().zip(blocks.map(start)));
    }
    // Several entries can share the blocks of one kind.
    let mut wanted = BTreeMap::<&Path, BTreeMap<u32, Option<&Chain>>>::new();
    let others = || entries.iter().filter(|e| !e.list);
    for entry in others() {
        let olds = entry.blocks.iter().map(|s| (s.old, None));
        wanted.entry(&entry.path).or_default().extend(olds);
    }
    for (path, olds) in &mut wanted {
        let found = all.get(*path).map_or(&[][..], Vec::as_slice);
        // Rows can have blocks of their kind next to them.
        let apart = found.iter().filter(|c| {
            let own = c.last().map(|b| start(b));
            own.is_some_and(|b| !in_list.contains(&b))
        });
        let apart = apart.collect::<Vec<_>>();
        let found = match found.len() == olds.len() {
            true => found.iter().collect(),
            false => apart,
        };
        if found.len() != olds.len() {
            return Err(unknown());
        }
        for (old, chain) in olds.values_mut().zip(found) {
            *old = Some(chain);
        }
    }
    for entry in others() {
        let mut last = None;
        for spot in &entry.blocks {
            let chain = wanted[&entry.path][&spot.old].ok_or_else(unknown)?;
            out.push((*spot, chain.last().map_or(0, |b| start(b))));
            last = Some(chain);
        }
        lead(&mut out, entry, last.ok_or_else(unknown)?);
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
pub(super) fn refresh(data: &mut [u8], pointed: Option<u32>) -> Result<()> {
    let c = Container::parse(&unmask(data))?;
    let (Some(first), Some(table)) = (c.blocks.first(), c.top(TABLE)?) else {
        return Err("this session has no block index, so it cannot be saved".into());
    };
    if first.body.end != POINTER.end || table.body.end != data.len() {
        return Err(unknown());
    }
    let entries = entries(data, table).map_err(|_| unknown())?;
    // The table comes last.
    let mut spots = entries.iter().flat_map(Entry::spots);
    if spots.any(|s| Some(s.old) >= pointed) {
        return Err(unknown());
    }
    for (spot, new) in renewed(data, &c.blocks, &entries)? {
        let new = u32::try_from(new)?;
        data[spot.at..spot.at + 4].copy_from_slice(&new.to_le_bytes());
    }
    data[POINTER].copy_from_slice(&u32::try_from(start(table))?.to_le_bytes());
    Ok(())
}
