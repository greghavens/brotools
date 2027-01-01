//! Faders, mutes and pans with an old second value. Every control of a strip has its
//! value twice, and an earlier version of Bro Tools wrote only the first one and the
//! lane. Which one the original application reads is not known.
use super::{
    container::{Block, Container, unmask},
    document::Document,
    mixer::{Feed, Id, Kind, Lane},
    order,
};
use brotools_engine::Result;
use std::collections::HashMap;

/// How far the second values are behind the first.
const AGAIN: usize = 86;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Control {
    Volume,
    Mute,
    Left,
    Right,
}
/// The strip and its control. Damaged files can have strips with one identifier, so the
/// number of those ahead of it belongs to it. Such strips never change places.
pub(super) type Key = (Id, usize, Control);
/// A control that looks like the earlier version left it. Two are the same if they are
/// the same control, whatever its track is called by then.
#[derive(Clone, Debug)]
pub struct Second {
    /// Track and control, as the user knows them.
    pub name: String,
    key: Key,
    /// The bytes to write and their places.
    fix: Vec<(usize, [u8; 4])>,
}
impl PartialEq for Second {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}
/// What is to be said about second values in a rewritten document.
#[derive(Default)]
pub struct Seconds {
    /// The user has to decide about these.
    pub open: Vec<Second>,
    /// They were put right because of an answer to this save.
    pub repaired: Vec<Second>,
    /// The user wants them as they are.
    pub left: Vec<Second>,
    /// The volumes of these cannot be told, as a VCA master can be part of them.
    pub stuck: Vec<Second>,
}
/// What the user decided about each control: to repair it or not.
pub(super) type Answers = HashMap<Key, bool>;

impl Seconds {
    /// Finds them in a document, and repairs those that the user wanted repaired
    /// in an earlier save.
    pub(super) fn settle(raw: &mut Vec<u8>, answers: &Answers) -> Result<Self> {
        let mut out = Self::default();
        let mut again = vec![];
        for second in find(raw) {
            match answers.get(&second.key) {
                _ if second.fix.is_empty() => out.stuck.push(second),
                Some(true) => again.push(second),
                Some(false) => out.left.push(second),
                None => out.open.push(second),
            }
        }
        mend(raw, &again)?;
        Ok(out)
    }
    /// Does with the open ones what the user wants.
    pub(super) fn answer(&mut self, raw: &mut Vec<u8>, repair: bool) -> Result<()> {
        let open = std::mem::take(&mut self.open);
        if repair {
            mend(raw, &open)?;
            self.repaired.extend(open);
        } else {
            self.left.extend(open);
        }
        Ok(())
    }
    /// The answers in this, to be kept once the save is done.
    pub(super) fn answers(&self) -> Answers {
        let repaired = self.repaired.iter().map(|s| (s.key, true));
        let left = self.left.iter().map(|s| (s.key, false));
        repaired.chain(left).collect()
    }
}
fn mend(raw: &mut Vec<u8>, all: &[Second]) -> Result<()> {
    if all.is_empty() {
        return Ok(());
    }
    let mut data = Container::parse(raw)?.into_data();
    for &(at, bytes) in all.iter().flat_map(|s| &s.fix) {
        data[at..at + 4].copy_from_slice(&bytes);
    }
    *raw = unmask(&data);
    Ok(())
}
/// None in a document that cannot be read this far.
fn find(raw: &[u8]) -> Vec<Second> {
    let read = || -> Result<_> {
        let doc = Document::decode(raw)?;
        let c = Container::parse(raw)?;
        let mixer = doc.mixer.as_ref().ok().and_then(|m| m.as_ref());
        let (Some(mixer), Some(tree)) = (mixer, c.top(0x2624)?) else {
            return Ok(vec![]);
        };
        let below = order::below_master(raw, &doc);
        let mut out = vec![];
        let mut same = HashMap::<Id, usize>::new();
        for (n, (strip, block)) in mixer.strips.iter().zip(&tree.children).enumerate() {
            let before = same.entry(strip.id).or_default();
            let place = *before;
            *before += 1;
            let Some(feed) = &strip.main else { continue };
            let body = match strip.kind {
                Kind::Instrument => block,
                _ => block.only(0x261b)?,
            };
            let main = body.of(0x260d).next().ok_or("strip has no main output")?;
            for (control, what, mut fix) in olds(&c, main.only(0x1029)?, feed)? {
                if control == Control::Volume && below(n) {
                    fix.clear();
                }
                out.push(Second {
                    name: format!("{}: {what}", strip.name),
                    key: (strip.id, place, control),
                    fix,
                });
            }
        }
        Ok(out)
    };
    read().unwrap_or_default()
}
type Old = (Control, &'static str, Vec<(usize, [u8; 4])>);
fn olds(c: &Container, values: &Block, feed: &Feed) -> Result<Vec<Old>> {
    if feed.own.is_none() {
        return Ok(vec![]);
    }
    // The earlier version wrote the first value and began the lane with it. No other
    // difference can come from there.
    let old = |at: usize, lane: &Lane| -> Result<Option<(usize, [u8; 4])>> {
        let mut r = c.read(values);
        r.skip(at)?;
        let first = r.i32()?;
        r.skip(AGAIN - 4)?;
        let second = r.i32()?;
        let starts = lane.points.first().is_some_and(|p| p.1 == first);
        let place = values.body.start + at + AGAIN;
        Ok((first != second && starts).then_some((place, first.to_le_bytes())))
    };
    // A volume that moves can have two values, and then neither tells who wrote it.
    let volume = match feed.volumes.moves() {
        true => None,
        false => old(1, &feed.volumes)?,
    };
    let pan = |at, there: bool, lane| match there {
        true => old(at, lane),
        false => Ok(None),
    };
    let (left, right) = (feed.left.is_some(), feed.right.is_some());
    let side = if right { "left pan" } else { "pan" };
    let all = [
        (Control::Volume, "volume", volume),
        (Control::Mute, "mute", old(5, &feed.mutes)?),
        (Control::Left, side, pan(13, left, &feed.lefts)?),
        (Control::Right, "right pan", pan(41, right, &feed.rights)?),
    ];
    let all = all.map(|(control, what, fix)| (control, what, Vec::from_iter(fix)));
    Ok(all.into_iter().filter(|o| !o.2.is_empty()).collect())
}
