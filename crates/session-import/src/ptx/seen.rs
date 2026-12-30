//! Blocks that could name a track in a way that is not known. Tracks move and go only
//! if these are as five real sessions have them.
use super::{
    container::{Block, Container},
    order::unknown,
    settings::chunk,
};
use brotools_engine::Result;

/// Where those sessions have the settings of a window, by the kinds of the blocks.
const WINDOWS: [&[u16]; 6] = [
    &[0x2016, 0x258b, 0x258a, 0x2581],
    &[],
    &[0x2550, 0x2551, 0x2553, 0x2583, 0x2581],
    &[0x2550, 0x2551, 0x2584, 0x2583, 0x2581],
    &[0x2587, 0x2551, 0x258b, 0x258a, 0x2581],
    &[0x2597, 0x2588],
];
/// The name of a number that is zero for all plug-ins that have it.
const INSTANCE: &[u8] = b"l_Instance ID\0";

/// Something that keeps the tracks where they are.
#[derive(Debug, PartialEq)]
pub(super) enum Unseen {
    /// A layout for a control surface gives places of tracks, by numbers that were
    /// out of date already in the one real session with one.
    Surface,
    Other,
}

/// What a document has that could name a track, if anything.
pub(super) fn unseen(c: &Container) -> Option<Unseen> {
    let mut out = None;
    let mut next = c.blocks.iter().map(|b| (b, vec![])).collect::<Vec<_>>();
    while let Some((block, path)) = next.pop() {
        let known = match block.kind {
            0x2056 => window(c, block, &path),
            0x2302 => match surface(c, block) {
                Ok(true) => Ok(()),
                Ok(false) => {
                    out = Some(Unseen::Surface);
                    continue;
                }
                Err(e) => Err(e),
            },
            // What looks like blocks in there is data of a plug-in.
            0x1038 => match settings(&c.data()[block.body.clone()]) {
                Some(()) => continue,
                None => Err(unknown()),
            },
            _ => Ok(()),
        };
        if known.is_err() {
            return Some(Unseen::Other);
        }
        let path = [&path[..], &[block.kind]].concat();
        next.extend(block.children.iter().map(|b| (b, path.clone())));
    }
    out
}

/// One number in there is 2 or 4. It is taken for an option and not for a row, since a
/// copy in another place is 4 in all sessions, whatever tracks they have.
fn window(c: &Container, block: &Block, path: &[u16]) -> Result<()> {
    let mut r = c.cursor(block.body.clone());
    r.skip(13)?;
    let known = matches!(r.u32()?, 2 | 4) && r.rest().len() == 24;
    match known && block.children.is_empty() && WINDOWS.contains(&path) {
        true => Ok(()),
        false => Err(unknown()),
    }
}

/// Whether a layout for control surfaces has no tracks.
fn surface(c: &Container, block: &Block) -> Result<bool> {
    let mut r = c.cursor(block.body.clone());
    match (r.u32()?, block.children.as_slice()) {
        (0, []) if r.rest().is_empty() => Ok(true),
        // Nothing is between the number, the layout with its head of nine bytes, and the end.
        (1, [one])
            if one.kind == 0x2301
                && one.body.start == block.body.start + 4 + 9
                && one.body.end == block.body.end =>
        {
            Ok(one.body.len() == 23)
        }
        _ => Err(unknown()),
    }
}

/// The settings of a plug-in: chunks in its own form, each behind a head of 56 bytes.
/// The host stores them as they are, so nothing in them can follow the tracks.
fn settings(body: &[u8]) -> Option<()> {
    let ([1, 0, 0, 0], rest) = body.split_first_chunk()? else {
        return None;
    };
    let (size, rest) = rest.split_first_chunk()?;
    let (mut rest, [0, 0, 0, 0]) = rest.split_last_chunk()? else {
        return None;
    };
    if rest.is_empty() || rest.len() != u32::from_le_bytes(*size) as usize {
        return None;
    }
    while !rest.is_empty() {
        let (head, data, behind) = chunk(rest)?;
        let end = head[24..].iter().position(|b| *b == 0)?;
        let (name, fill) = head[24..].split_at(end);
        if !matches!(name, b"" | b"Complete Controls State") || fill.iter().any(|b| *b != 0) {
            return None;
        }
        let mut names = data.windows(INSTANCE.len()).enumerate();
        // Behind a name are zeros up to a multiple of four, and the number.
        if names.any(|(at, name)| {
            let at = at + INSTANCE.len().next_multiple_of(4);
            name == INSTANCE && data.get(at..at + 4) != Some(&[0; 4])
        }) {
            return None;
        }
        rest = behind;
    }
    Some(())
}
