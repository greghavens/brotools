//! Which clip gain a clip has. Opening a session does not apply it yet, so the
//! clips of a session do not say. A save must not give a clip that of another.
//!
//! That the list holds clip gain is inferred: the values fit in five real
//! sessions, and so do the clips that name them.
use super::{
    Placed,
    container::{Block, Container, Cursor},
    document::Document,
};
use brotools_engine::Result;
use std::collections::HashMap;

/// What a clip says about its gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Named {
    None,
    Row(u32),
    /// Its end has an unknown layout.
    Unread,
}
/// The list of gains of a session.
#[derive(Debug, PartialEq)]
pub(super) enum Gains {
    None,
    Rows(Vec<Vec<u8>>),
    Unread,
}

/// The gain a clip names, from its core.
pub(super) fn named(c: &Container, core: &Block) -> Named {
    let read = || -> Result<Named> {
        let mut r = c.read(core);
        // A stretched clip has a block ahead of the end.
        let end = match core.of(0x2636).last() {
            Some(child) => c.after(core, child).rest(),
            None => {
                r.text()?;
                let widths = r.take(5)?;
                let sizes = widths[1..].iter().map(|w| (w >> 4) + (w & 15));
                // Two bytes of color and two more follow the numbers.
                r.skip(sizes.map(usize::from).sum::<usize>() + 4)?;
                r.rest()
            }
        };
        // One or two bytes follow, and then an identity in newer sessions.
        if !matches!(end.len(), 34 | 35 | 51) {
            return Ok(Named::Unread);
        }
        Ok(match Cursor::new(&end[29..]).u32()? {
            u32::MAX => Named::None,
            row => Named::Row(row),
        })
    };
    read().unwrap_or(Named::Unread)
}
/// The rows of the list, each with its size ahead of it.
pub(super) fn gains(c: &Container) -> Gains {
    let read = || -> Result<Gains> {
        let Some(list) = c.top(0x2637)? else {
            return Ok(Gains::None);
        };
        let mut r = c.read(list);
        let mut rows = Vec::new();
        for _ in 0..r.u32()? {
            let mut row = r.take(8)?.to_vec();
            let size = u32::from_le_bytes([row[4], row[5], row[6], row[7]]);
            row.extend(r.take(size as usize)?);
            rows.push(row);
        }
        Ok(match (r.rest().is_empty(), rows.is_empty()) {
            (false, _) => Gains::Unread,
            (_, true) => Gains::None,
            _ => Gains::Rows(rows),
        })
    };
    read().unwrap_or(Gains::Unread)
}
impl Document {
    /// Whether two clip records surely have the same gain.
    fn level(&self, a: usize, b: usize) -> bool {
        let row = |n: u32| match &self.gains {
            Gains::Rows(rows) => rows.get(n as usize),
            _ => None,
        };
        match (self.clips[a].gain, self.clips[b].gain) {
            _ if a == b => true,
            (Named::None, Named::None) => true,
            (Named::Row(a), Named::Row(b)) => a == b || row(a).is_some_and(|a| Some(a) == row(b)),
            _ => false,
        }
    }
    /// Whether a clip made from this record gets no gain with it.
    pub(super) fn is_level(&self, clip: usize) -> bool {
        let gain = self.clips.get(clip).map(|c| c.gain);
        self.gains == Gains::None || gain == Some(Named::None)
    }
}

/// The clip records on the tracks, by recording and channel.
pub(super) struct Levels(HashMap<(usize, u32), Shown>);
struct Shown {
    clips: Vec<usize>,
    /// Whether all of them have the same gain.
    even: bool,
}
impl Levels {
    pub fn new(doc: &Document, lanes: &[Placed]) -> Self {
        let mut found = HashMap::<_, Vec<_>>::new();
        if doc.gains != Gains::None {
            for placed in lanes {
                let events = &doc.playlists[placed.list].events;
                for &event in &placed.events {
                    let n = events[event].index;
                    let from = (doc.clips[n].media, doc.clips[n].channel);
                    found.entry(from).or_default().push(n);
                }
            }
        }
        let shown = |mut clips: Vec<usize>| {
            clips.sort_unstable();
            clips.dedup();
            let even = clips.iter().all(|&n| doc.level(clips[0], n));
            Shown { clips, even }
        };
        Self(
            found
                .into_iter()
                .map(|(from, c)| (from, shown(c)))
                .collect(),
        )
    }
    /// The record to make a clip of this part from: the wanted one, or another
    /// of the same recording that has the gain the clip had. None if that is
    /// not clear, as clips with other gains show some of the part as well.
    pub fn base(&self, doc: &Document, wanted: usize, offset: u64, frames: u64) -> Option<usize> {
        if doc.gains == Gains::None {
            return Some(wanted);
        }
        let clip = doc.clips.get(wanted)?;
        let from = (clip.media, clip.channel);
        let Some(shown) = self.0.get(&from) else {
            // The recording is new, so no clip had a gain.
            return doc.is_level(wanted).then_some(wanted);
        };
        let end = offset.checked_add(frames)?;
        let shows = |n: &&usize| {
            let c = &doc.clips[**n];
            c.offset < end && offset < c.offset.saturating_add(c.frames)
        };
        let first = match shown.even {
            true => *shown.clips.first()?,
            false => {
                let mut like = shown.clips.iter().filter(shows);
                let first = *like.next()?;
                like.all(|&n| doc.level(first, n)).then_some(first)?
            }
        };
        // The clip the user cut looks most like the new one.
        Some(match doc.level(first, wanted) {
            true => wanted,
            false => first,
        })
    }
}
