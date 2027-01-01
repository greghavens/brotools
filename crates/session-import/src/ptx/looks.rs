//! The comments of a track, and the number of its color. What a number looks like cannot be
//! told from a file, so it is kept and goes back as it is.
use super::{
    container::{Block, Container, Cursor, MAX_NAME},
    mixer::Strip,
    tree::{self, Node, Part},
};
use brotools_engine::{Result, Track};

/// The number for no color of its own.
pub(super) const NONE: i16 = -2;
const VIEW: u16 = 0x2015;
/// Tracks with clips have this behind their comments, and the color behind that.
const LANES: u16 = 0x2104;
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Look {
    pub comments: String,
    pub color: Option<i16>,
}
/// Where the comments end in what is ahead of them and of other blocks.
fn end(head: &[u8]) -> Result<usize> {
    let mut r = Cursor::new(head);
    r.skip(8)?;
    let size = r.u32()? as usize;
    r.skip(size)?;
    Ok(head.len() - r.rest().len())
}
/// Where the color is in the bytes ahead of other blocks or behind them.
fn place(head: &[u8], lanes: bool) -> Result<usize> {
    // One byte tells if the track counts in samples or ticks.
    Ok(if lanes { 1 } else { end(head)? + 11 })
}
fn number(bytes: &[u8], at: usize) -> Result<i16> {
    let own = bytes.get(at..at + 2).ok_or("a track has no color")?;
    Ok(i16::from_le_bytes(own.try_into()?))
}
/// What a strip of the mixer says. Nothing if it is laid out in another way.
pub(super) fn read(c: &Container, strip: &Block) -> Look {
    let own = || -> Result<Look> {
        let view = strip.children.iter().find_map(|b| {
            let inner = b.of(0x200a).next()?;
            inner.of(VIEW).next()
        });
        let view = view.ok_or("a track has no view")?;
        let [first, second, ..] = &view.children[..] else {
            return Err("a track has an unknown view".into());
        };
        let head = c.between(first, second)?.rest();
        let end = end(head)?;
        let lanes = view.children.iter().position(|b| b.kind == LANES);
        let color = match lanes {
            Some(n) => {
                let next = view.children.get(n + 1).ok_or("a view ends early")?;
                number(c.between(&view.children[n], next)?.rest(), 1)?
            }
            None => number(head, place(head, false)?)?,
        };
        // Anything else would not go back as it was.
        let comments = head.get(12..end).filter(|b| b.len() <= MAX_NAME);
        let comments = comments.and_then(|b| str::from_utf8(b).ok());
        Ok(Look {
            comments: comments.unwrap_or_default().into(),
            color: Some(color).filter(|n| *n != NONE),
        })
    };
    own().unwrap_or_default()
}
/// Gives a strip other comments or the number of another color.
pub(super) fn put(strip: &mut Node, comments: Option<&str>, color: Option<i16>) -> Result<()> {
    let unknown = "a track has an unknown view";
    let holds = |n: &Node| n.of(0x200a).any(|n| n.of(VIEW).next().is_some());
    let view = strip.nodes().find(|n| holds(n)).ok_or(unknown)?;
    let view = view.child(0x200a)?.child(VIEW)?;
    let lanes = view.parts.iter().position(|p| p.is(LANES));
    let Some(Part::Bytes(head)) = view.parts.get_mut(1) else {
        return Err(unknown.into());
    };
    if let Some(comments) = comments.filter(|c| c.len() <= MAX_NAME) {
        let to = end(head)?;
        let size = u32::try_from(comments.len())?.to_le_bytes();
        head.splice(8..to, [&size[..], comments.as_bytes()].concat());
    }
    if let Some(color) = color {
        let Some(Part::Bytes(own)) = view.parts.get_mut(lanes.map_or(1, |n| n + 1)) else {
            return Err(unknown.into());
        };
        let at = place(own, lanes.is_some())?;
        number(own, at)?;
        own[at..at + 2].copy_from_slice(&color.to_le_bytes());
    }
    Ok(())
}
/// Writes what changed about a track. The list of all tracks has its color once more.
pub(super) fn write(
    tree: &mut tree::Document,
    (place, strip): (usize, &Strip),
    (before, now): (&Track, &Track),
) -> Result<()> {
    let (old, new) = (&before.props, &now.props);
    let comments = (old.comments != new.comments).then_some(new.comments.as_str());
    let color = new.file_color;
    let color = color.filter(|n| old.file_color.unwrap_or(NONE) != *n);
    if comments.is_none() && color.is_none() {
        return Ok(());
    }
    let row = tree.table(0x2624)?.nodes().nth(place);
    put(row.ok_or("a strip is missing")?, comments, color)?;
    let Some(color) = color else {
        return Ok(());
    };
    let old = strip.look.color.unwrap_or(NONE).to_le_bytes();
    for row in tree.table(0x2519)?.nodes().filter(|n| n.kind == 0x251a) {
        let own = row.head(0)?.windows(8).any(|w| w == strip.id);
        // Older sessions have no color here.
        if let Some(Part::Bytes(end)) = row.parts.last_mut().filter(|_| own)
            && let Some(at) = end.len().checked_sub(2).filter(|n| *n >= 9)
            && end[at..] == old
        {
            end[at..].copy_from_slice(&color.to_le_bytes());
        }
    }
    Ok(())
}
