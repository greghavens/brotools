//! Which clip gain a clip has. Opening a session does not apply it yet, so the
//! clips of a session do not say. A save must not give a clip that of another.
//!
//! That the list holds clip gain is inferred: the values fit in five real
//! sessions, and so do the clips that name them.
use super::{
    container::{Block, Container, Cursor},
    document::{AudioClip, Document},
};
use brotools_engine::Result;
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
    /// Those that clips name, each with the first of them that says the same.
    Rows(BTreeMap<u32, u32>),
    Unread,
}

/// How long the end of a clip is that has no identity of its own.
pub(super) const PLAIN: [usize; 2] = [34, 35];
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
        if !PLAIN.contains(&end.len()) && end.len() != 51 {
            return Ok(Named::Unread);
        }
        Ok(match Cursor::new(&end[29..]).u32()? {
            u32::MAX => Named::None,
            row => Named::Row(row),
        })
    };
    read().unwrap_or(Named::Unread)
}
/// The rows of the list, each with its size ahead of it. Clips that name one
/// need a list that has it.
pub(super) fn gains(c: &Container, clips: &[AudioClip]) -> Gains {
    let named = clips.iter().filter_map(|c| match c.gain {
        Named::Row(row) => Some(row),
        _ => None,
    });
    let named = named.collect::<BTreeSet<_>>();
    let read = || -> Result<Gains> {
        let Some(list) = c.top(0x2637)? else {
            return Ok(Gains::None);
        };
        let mut r = c.read(list);
        let (mut rows, mut alike) = (BTreeMap::new(), HashMap::new());
        let count = r.u32()?;
        for n in 0..count {
            let head = r.take(8)?;
            let size = Cursor::new(&head[4..]).u32()?;
            let row = (head, r.take(size as usize)?);
            // A damaged list can have millions that no clip needs.
            if named.contains(&n) {
                rows.insert(n, *alike.entry(row).or_insert(n));
            }
        }
        Ok(match (r.rest().is_empty(), count) {
            (false, _) => Gains::Unread,
            (_, 0) => Gains::None,
            _ => Gains::Rows(rows),
        })
    };
    match read() {
        Ok(Gains::None) if !named.is_empty() => Gains::Unread,
        read => read.unwrap_or(Gains::Unread),
    }
}

/// Clips that have the same one surely have the same gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Level {
    None,
    Row(u32),
    /// The list does not say what this row is.
    Missing(u32),
    /// Known to be the same only for the clips that share a record.
    Unread(usize),
}
impl Document {
    pub(super) fn level(&self, clip: usize) -> Level {
        match (self.clips[clip].gain, &self.gains) {
            // A session without gains needs no more than that.
            (Named::None, _) | (Named::Unread, Gains::None) => Level::None,
            (Named::Unread, _) => Level::Unread(clip),
            (Named::Row(row), Gains::Rows(rows)) => rows
                .get(&row)
                .map_or(Level::Missing(row), |r| Level::Row(*r)),
            (Named::Row(row), _) => Level::Missing(row),
        }
    }
    /// The gain that all of these clips have, by recording. None if they differ.
    /// Clips do not say yet which one they have. After a few edits nothing tells
    /// which of them a new one was, so such a recording has to stay as it is.
    pub(super) fn common(&self, shown: &[usize]) -> HashMap<usize, Option<Level>> {
        let mut out = HashMap::new();
        for &clip in shown {
            let level = Some(self.level(clip));
            let all = out.entry(self.clips[clip].media).or_insert(level);
            if *all != level {
                *all = None;
            }
        }
        out
    }
}
