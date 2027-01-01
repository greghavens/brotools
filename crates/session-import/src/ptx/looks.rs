//! The comments of a track, and the number of its color. What a number looks like cannot be
//! told from a file, so it is kept and goes back as it is.
use super::{
    container::{Block, Container, Cursor, MAX_NAME},
    mixer::{Strip, TAG},
    tree::{self, Node, Part},
};
use brotools_engine::Result;

type Error = Box<dyn std::error::Error>;

/// The number for no color of its own.
pub(super) const NONE: i16 = -2;
const VIEW: u16 = 0x2015;
/// Tracks with clips have this behind their comments, and the color behind that.
const LANES: u16 = 0x2104;
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Look {
    pub comments: String,
    /// Why they are not shown, if so. They stay in the file then.
    pub unread: Option<&'static str>,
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
/// How much behind the first block of a view is text, where nothing is a block.
pub(super) fn text(behind: &[u8]) -> usize {
    end(behind).unwrap_or(0)
}
fn number(bytes: &[u8], at: usize) -> Result<i16> {
    let own = bytes.get(at..at + 2).ok_or("a track has no color")?;
    Ok(i16::from_le_bytes(own.try_into()?))
}
/// What a strip of the mixer says.
pub(super) fn read(c: &Container, strip: &Block) -> Look {
    let view = strip.children.iter().find_map(|b| {
        let inner = b.of(0x200a).next()?;
        inner.of(VIEW).next()
    });
    // A strip without any view has nothing to say.
    fn views(b: &Block) -> bool {
        b.kind == VIEW || b.children.iter().any(views)
    }
    if view.is_none() && !strip.children.iter().any(views) {
        return Look::default();
    }
    let kids = view.map_or(&[][..], |v| &v.children);
    let between = |n: usize| -> Result<&[u8]> {
        let (Some(a), Some(b)) = (kids.get(n), kids.get(n + 1)) else {
            return Err("a track has an unknown view".into());
        };
        Ok(c.between(a, b)?.rest())
    };
    let color = || match kids.iter().position(|b| b.kind == LANES) {
        // One byte tells if the track counts in samples or ticks.
        Some(n) => number(between(n)?, 1),
        None => number(between(0)?, end(between(0)?)? + 11),
    };
    let comments = || -> Result<&[u8]> {
        let head = between(0)?;
        Ok(&head[12..end(head)?])
    };
    let (comments, unread) = match comments() {
        Err(_) => (None, Some("cannot be found")),
        Ok(b) if b.len() > MAX_NAME => (None, Some("are too long")),
        Ok(b) => match str::from_utf8(b) {
            Ok(text) => (Some(text), None),
            Err(_) => (None, Some("are not text")),
        },
    };
    Look {
        comments: comments.unwrap_or_default().into(),
        unread,
        color: color().ok().filter(|n| *n != NONE),
    }
}
/// Gives a strip other comments or the number of another color.
pub(super) fn put(strip: &mut Node, comments: Option<&str>, color: Option<i16>) -> Result<()> {
    let unknown = "a track has an unknown view";
    let holds = |n: &Node| n.of(0x200a).any(|n| n.of(VIEW).next().is_some());
    let bare = comments.is_none_or(str::is_empty) && color.is_none_or(|c| c == NONE);
    let Some(view) = strip.nodes().find(|n| holds(n)) else {
        // Nothing is all that a strip without a view says.
        return if bare { Ok(()) } else { Err(unknown.into()) };
    };
    let view = view.child(0x200a)?.child(VIEW)?;
    let lanes = view.parts.iter().position(|p| p.is(LANES));
    let Some(Part::Bytes(head)) = view.parts.get_mut(1) else {
        return Err(unknown.into());
    };
    if let Some(comments) = comments {
        if comments.len() > MAX_NAME {
            return Err("the comments are too long".into());
        }
        let to = end(head)?;
        let size = u32::try_from(comments.len())?.to_le_bytes();
        head.splice(8..to, [&size[..], comments.as_bytes()].concat());
    }
    if let Some(color) = color {
        let at = lanes.map_or_else(|| Ok(end(head)? + 11), |_| Ok::<_, Error>(1))?;
        let Some(Part::Bytes(own)) = view.parts.get_mut(lanes.map_or(1, |n| n + 1)) else {
            return Err(unknown.into());
        };
        number(own, at)?;
        own[at..at + 2].copy_from_slice(&color.to_le_bytes());
    }
    Ok(())
}
/// Where a row of the list of all tracks has the color, in what is behind the one block in
/// it. Older sessions have none there.
fn listed(kind: u16, end: &[u8]) -> Result<Option<usize>> {
    match (kind, end.len()) {
        (0x4420, 1 | 4) => Ok(None),
        (0x4420, 11) => Ok(Some(9)),
        _ => Err("the list of tracks has an unknown layout".into()),
    }
}
/// Whether a row of that list has this color as well, if it has any.
pub(super) fn agrees(c: &Container, row: &Block, color: Option<i16>) -> bool {
    let own = || -> Result<Option<i16>> {
        let [inner] = &row.children[..] else {
            return Err("the list of tracks has an unknown layout".into());
        };
        let end = c.after(row, inner).rest();
        let at = listed(inner.kind, end)?;
        at.map(|at| number(end, at)).transpose()
    };
    let none = row.children.is_empty();
    none || own().is_ok_and(|n| n.is_none_or(|n| n == color.unwrap_or(NONE)))
}
/// Writes these into the strip at this place and the color into both rows that the list of
/// all tracks has of it, or nothing at all.
pub(super) fn write(
    tree: &mut tree::Document,
    (place, strip): (usize, &Strip),
    (comments, color): (Option<&str>, Option<i16>),
) -> Result<()> {
    let row = tree.table(0x2624)?.nodes().nth(place);
    let mut new = row.ok_or("a strip is missing")?.clone();
    put(&mut new, comments, color)?;
    if let Some(color) = color {
        let list = tree.table(0x2519)?;
        let old = strip.look.color.unwrap_or(NONE);
        let mut all = list.clone();
        let mut ends = Vec::new();
        for row in all.nodes().filter(|n| n.kind == 0x251a) {
            // The kind, the name and six bytes are ahead of the identifier and its mark.
            let mut r = Cursor::new(row.head(0)?);
            r.skip(2)?;
            let size = r.u32()? as usize;
            r.skip(size)?;
            r.skip(6)?;
            if r.u32()? != TAG || r.take(strip.id.len())? != strip.id {
                continue;
            }
            ends.push(match &mut *row.parts {
                [_] => None,
                [_, Part::Node(own), Part::Bytes(end)] => match listed(own.kind, end)? {
                    Some(at) if number(end, at)? == old => Some(&mut end[at..]),
                    Some(_) => return Err("a track has two colors".into()),
                    None => None,
                },
                _ => return Err("the list of tracks has an unknown layout".into()),
            });
        }
        // Both rows have one, or neither.
        let [a, b] = &mut ends[..] else {
            return Err("the list of tracks has an unknown layout".into());
        };
        match (a, b) {
            (Some(a), Some(b)) => {
                a.copy_from_slice(&color.to_le_bytes());
                b.copy_from_slice(&color.to_le_bytes());
            }
            (None, None) => {}
            _ => return Err("the list of tracks has an unknown layout".into()),
        }
        *list = all;
    }
    let row = tree.table(0x2624)?.nodes().nth(place);
    *row.ok_or("a strip is missing")? = new;
    Ok(())
}
