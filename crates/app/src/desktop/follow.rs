//! Automation Follows Edit: edits of clips and notes take the automation on
//! their tracks along.
use super::*;
use brotools_engine::{Clips, Moves};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub(super) const NAME: &str = "Automation Follows Edit";

/// Move clips, with their automation if it follows.
pub(super) fn nudge(doc: &mut Session, clips: &Clips, by: i64, follow: bool) -> Result<()> {
    let whole = doc.whole_clips(clips)?;
    let moved = doc.carried(&whole.into_iter().map(|c| (c, by)).collect());
    doc.nudge_clips(clips, by)?;
    if follow {
        doc.carry_automation(&moved)?;
    }
    Ok(())
}
/// Clear automation where silence replaces clips, or make room for it.
pub(super) fn silence(
    doc: &mut Session,
    tracks: &BTreeSet<usize>,
    range: Range<u64>,
    shuffle: bool,
) -> Result<()> {
    match shuffle {
        true => doc.open_along(tracks, range.start, range.end - range.start)?,
        false => doc.clear_automation(tracks, range, Moves::All)?,
    };
    Ok(())
}
/// Where clips play, by track and from the last to the first. A linked pair
/// counts as its upper track.
pub(super) fn spans(doc: &Session, clips: &Clips) -> BTreeMap<usize, Vec<Range<u64>>> {
    let mut out = BTreeMap::<usize, Vec<Range<u64>>>::new();
    for &(t, c) in clips {
        let upper = doc.linked([t]).first().copied().unwrap_or(t);
        let own = out.entry(upper).or_default();
        let span = doc.tracks[t].clips[c].span();
        if !own.contains(&span) {
            own.push(span);
        }
    }
    for own in out.values_mut() {
        own.sort_by_key(|s| std::cmp::Reverse(s.start));
    }
    out
}
/// Remove the automation of clips that are gone, and its time with `close`.
pub(super) fn remove(
    doc: &mut Session,
    gone: &BTreeMap<usize, Vec<Range<u64>>>,
    close: bool,
) -> Result<()> {
    for (&t, all) in gone {
        let track = BTreeSet::from([t]);
        for range in all {
            match close {
                true => doc.close_along(&track, range.clone())?,
                false => doc.clear_automation(&track, range.clone(), Moves::All)?,
            };
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
