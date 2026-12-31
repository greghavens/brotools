//! Trim automation: changes over the levels of a track and of its sends, until
//! these take them over.
use super::{Result, Session, Track, automation::Points, automation::Products};
use std::collections::BTreeSet;

impl Track {
    /// Whether levels still have changes over them.
    pub fn has_trims(&self) -> bool {
        let sends = self.routing.sends.iter().map(|s| &s.trims);
        let mut all = sends.chain([&self.props.automation.trims]);
        all.any(|trims| !trims.is_empty())
    }
}
/// The fader and its points with the change in them.
fn coalesced(
    made: &mut Products,
    gain: &mut f32,
    points: &mut Points,
    trims: Points,
) -> Result<()> {
    match trims[..] {
        [] => return Ok(()),
        // It stands still, and so does what it changes.
        [only] if points.is_empty() => *gain *= only.gain,
        _ => {
            let lanes = [points.clone(), trims].into_iter();
            let lanes = lanes.filter(|l| !l.is_empty()).collect();
            let (share, all) = made.of(lanes)?;
            *gain *= share;
            *points = all;
        }
    }
    Ok(())
}
impl Session {
    /// Coalesce Trim Automation: the levels of these tracks take over the changes
    /// that were made to them. It sounds the same.
    pub fn coalesce_trims(&mut self, tracks: &BTreeSet<usize>) -> Result<()> {
        let mut made = Products::default();
        let all = self.tracks.iter_mut().enumerate();
        for (_, track) in all.filter(|(i, _)| tracks.contains(i)) {
            let off = track.is_automation_off();
            let trims = std::mem::take(&mut track.props.automation.trims);
            // Automation that is off plays none of them.
            let (gain, points) = (&mut track.gain, &mut track.gain_points);
            if !off {
                coalesced(&mut made, gain, points, trims)?;
            }
            for send in &mut track.routing.sends {
                let trims = std::mem::take(&mut send.trims);
                if !off {
                    coalesced(&mut made, &mut send.gain, &mut send.gain_points, trims)?;
                }
            }
        }
        Ok(())
    }
}
