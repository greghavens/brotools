//! Reads what markers have for each track, and the paths that belong to a track. Whatever
//! is not as five real sessions have it is refused.
use super::{
    container::{Block, Container},
    mixer::{Id, TAG},
    order::{LISTS, along, unknown, whole},
};
use brotools_engine::Result;
use std::collections::BTreeSet;

/// How many tracks each marker has bytes for. Earlier versions left these alone when
/// they took tracks out, with all else in the marker right.
pub(super) fn counts(c: &Container, count: usize) -> Result<Vec<usize>> {
    Ok(markers(c, count)?.into_iter().map(|m| m.1).collect())
}
/// Where markers have those bytes and how many, with this many blocks for the tracks.
fn markers(c: &Container, count: usize) -> Result<Vec<(usize, usize)>> {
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
            let known = ahead && marked_middle(r.rest(), own);
            if !known || !marked_end(c, row, count, &windows)? {
                return Err(unknown());
            }
            out.push((at, own));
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
    // A signed number of unknown meaning is ahead of the last four bytes. In all real
    // markers it is below zero or past the last track.
    let last = rest.and_then(|r| r.split_first_chunk::<2>()).map(|r| r.1);
    u32::try_from(count).is_ok_and(|n| last == Some(&n.to_le_bytes()[..]))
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
    let rows = tracks
        .iter()
        .all(|b| b.kind == 0x2506 && b.children.is_empty());
    // Nothing is between them either.
    let rows = rows
        && tracks
            .windows(2)
            .all(|w| w[0].body.end == whole(&w[1]).start);
    Ok(fixed && shown && end && rows)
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
