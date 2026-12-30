//! Whether a clip has clip gain. Opening a session does not apply it yet, so the
//! clips of a session do not say. A save must not give a clip that of another.
//!
//! That the list holds clip gain is inferred: the values fit in five real
//! sessions, and so do the clips that name them.
use super::{
    Placed,
    container::{Block, Container, Cursor},
    document::Document,
};
use brotools_engine::{Result, Session};
use std::{collections::BTreeSet, path::PathBuf};

/// What a clip says about its gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Named {
    None,
    Row(u32),
    /// Its end has an unknown layout.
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
/// Whether the session may have any. Only a list that is surely empty says no.
pub(super) fn any(c: &Container) -> bool {
    let empty = || -> Result<bool> {
        let Some(list) = c.top(0x2637)? else {
            return Ok(true);
        };
        let mut r = c.read(list);
        Ok(r.u32()? == 0 && r.rest().is_empty())
    };
    !empty().unwrap_or(false)
}
impl Document {
    /// Whether this clip may have a gain.
    pub(super) fn raised(&self, clip: usize) -> bool {
        match self.clips[clip].gain {
            Named::None => false,
            Named::Row(_) => true,
            Named::Unread => self.gains,
        }
    }
}
/// The recordings that a clip with a gain shows. Clips do not say yet which one
/// they have, so nothing tells a copy of it from the same file imported anew.
/// All clips of such a recording have to stay as they are.
pub(super) fn held(doc: &Document, lanes: &[Placed], session: &Session) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for lane in lanes {
        let Some(track) = super::save::find(&session.tracks, lane.origin) else {
            continue;
        };
        for (clip, &event) in track.clips.iter().zip(&lane.events) {
            if doc.raised(doc.playlists[lane.list].events[event].index) {
                out.insert(clip.media.clone());
            }
        }
    }
    out
}
