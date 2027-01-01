//! Automation Follows Edit: edits of clips and notes take the automation on
//! their tracks along.
use super::*;
use brotools_engine::{Clips, Missing, Moves};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

pub(super) const NAME: &str = "Automation Follows Edit";
/// Stands between what was done and what was left out.
pub(super) const APART: &str = " · ";
/// What to say of automation that there was no place for.
pub(super) fn left_out(missing: Missing) -> String {
    let all = [
        (missing.sends, "sends missing"),
        (
            missing.plugins,
            "plug-ins or enabled controls missing or frozen",
        ),
        (missing.rooms, "surround panners missing"),
    ];
    let all = all.iter().filter(|a| a.0).map(|a| a.1);
    match all.collect::<Vec<_>>().join(", ") {
        none if none.is_empty() => none,
        all => format!("{APART}Automation left out for {all} here"),
    }
}

/// Move clips, with their automation if it follows.
pub(super) fn nudge(doc: &mut Session, clips: &Clips, by: i64, follow: bool) -> Result<()> {
    if follow {
        let whole = doc.whole_clips(clips)?.into_iter();
        let moved = doc.carried(&whole.map(|c| (c, by)).collect());
        doc.carry_automation(&moved)?;
    }
    doc.nudge_clips(clips, by)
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
        own.push(doc.tracks[t].clips[c].span());
    }
    for own in out.values_mut() {
        own.sort_by_key(|s| std::cmp::Reverse((s.start, s.end)));
        own.dedup();
    }
    out
}
/// Clear the automation of clips.
pub(super) fn clear(doc: &mut Session, clips: &Clips) -> Result<()> {
    for (t, all) in doc.carried(&clips.iter().map(|&c| (c, 0)).collect()) {
        for (range, _) in all {
            doc.clear_automation(&BTreeSet::from([t]), range, Moves::All)?;
        }
    }
    Ok(())
}
/// Take automation along with clips whose place was changed by hand, unless only
/// their start was trimmed.
pub(super) fn placed(old: &Session, doc: &mut Session, clip: (usize, usize)) -> Result<()> {
    let mut moved = brotools_engine::Moved::new();
    for t in clip_members(old, clip.0, clip.1)? {
        let [was, now] = [old, &*doc].map(|d| &d.tracks[t].clips[clip.1]);
        let place = |c: &brotools_engine::Clip| i128::from(c.start) - i128::from(c.offset);
        let by = place(now) - place(was);
        // What is still heard of it goes along.
        let start = now.offset.max(was.offset);
        let end = now.offset.saturating_add(now.frames);
        let end = end.min(was.offset.saturating_add(was.frames));
        if by != 0 && now.start != was.start && start < end {
            let by = i64::try_from(by).map_err(|_| "move exceeds the timeline")?;
            let at = |offset: u64| was.start + (offset - was.offset);
            moved.insert(t, vec![(at(start)..at(end), by)]);
        }
    }
    doc.carry_automation(&moved)?;
    Ok(())
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
