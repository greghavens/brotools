//! The commands of clip gain in the menus.
use super::*;
use brotools_engine::{Clips, CopiedGain};
use std::ops::Range;

/// How much a nudge changes the gain.
const STEP: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Gain {
    Clear,
    Cut,
    Paste,
    /// Half a decibel up, or down.
    Nudge(bool),
    /// Later by the Nudge value, or earlier.
    Slide(bool),
    Bypass,
    Render,
    /// On top of the volume that is there, or in its place.
    ToVolume(bool),
    ToClips(bool),
}
impl Studio {
    /// The clips that are meant, and the time in them.
    fn gain_area(&self) -> Result<(Clips, Range<u64>)> {
        let area = self.work()?;
        if !self.ranged() {
            return Ok((area.whole()?.clone(), area.range));
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let mut out = Clips::new();
        for t in doc.linked(area.tracks.iter().copied()) {
            let clips = doc.tracks[t].clips.iter().enumerate();
            let hit = clips
                .filter(|(_, c)| c.start < area.range.end && area.range.start < c.start + c.frames);
            out.extend(hit.map(|(c, _)| (t, c)));
        }
        match out.is_empty() {
            true => Err("select one or more clips first".into()),
            false => Ok((out, area.range)),
        }
    }
    /// The gain of the one clip that the selection lies in.
    fn picked_gain(&self) -> Result<CopiedGain> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (clips, range) = self.gain_area()?;
        let first = *clips.first().ok_or("select a clip first")?;
        let sides = doc.sides(first.0);
        if !clips.iter().all(|c| sides.contains(&c.0) && c.1 == first.1) {
            return Err("select one clip, or a part of one".into());
        }
        doc.copy_clip_gain(first, &range)
    }
    /// Copy clip gain alone, or cut it.
    pub(super) fn copy_gain(&mut self, cut: bool) {
        let done = self.picked_gain().and_then(|gain| {
            if cut {
                self.command(edits::Command::Gain(Gain::Cut))?;
            }
            Ok(gain)
        });
        match done {
            Ok(gain) => {
                self.gain_copy = Some(gain);
                // What was copied last is what Paste takes.
                self.clipboard = None;
                self.editors.held = None;
                self.editing.label = true;
                self.status = if cut {
                    "Cut clip gain"
                } else {
                    "Copied clip gain"
                }
                .into();
            }
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
    pub(super) fn holds_gain(&self) -> bool {
        self.gain_copy.is_some() && self.clipboard.is_none() && self.editors.held.is_none()
    }
    pub(super) fn change_gain(
        &self,
        doc: &mut Session,
        pool: &mut MediaPool,
        how: Gain,
    ) -> Result<(String, Vec<PathBuf>)> {
        if how == Gain::Paste {
            let gain = self.gain_copy.as_ref().ok_or("copy clip gain first")?;
            let at = self.paste_place().start;
            let track = match &self.span {
                Some(span) => Some(*span.tracks().start()),
                None => self.selection.map(|s| s.0).or(self.paste_target),
            };
            let track = track.ok_or("click the target track first")?;
            let clip = match self.selection.filter(|_| self.span.is_none()) {
                Some(clip) => Some(clip),
                // One that starts here counts as well.
                None => {
                    let clips = doc.tracks.get(track).into_iter().flat_map(|t| &t.clips);
                    let clips = clips.enumerate();
                    let here = clips.filter(|(_, c)| c.start <= at && at < c.start + c.frames);
                    let top = here.max_by_key(|(_, c)| c.props.layer);
                    top.map(|(c, _)| (track, c))
                }
            };
            doc.paste_clip_gain(clip.ok_or("place the cursor in a clip")?, at, gain)?;
            return Ok(("Pasted clip gain".into(), vec![]));
        }
        let (clips, range) = self.gain_area()?;
        let whole = || {
            let own = clips.iter().filter(|&&(t, c)| {
                let clip = &doc.tracks[t].clips[c];
                range.start <= clip.start && clip.start + clip.frames <= range.end
            });
            let own = own.copied().collect::<Clips>();
            match own.is_empty() {
                true => Err("select one or more whole clips first"),
                false => Ok(own),
            }
        };
        let mut files = vec![];
        let said = match how {
            Gain::Paste => "",
            Gain::Clear | Gain::Cut => {
                doc.clear_clip_gain_in(&clips, &range)?;
                "Cleared clip gain"
            }
            Gain::Nudge(up) => {
                let by = if up { STEP } else { -STEP };
                doc.nudge_clip_gain(&clips, &range, 10f32.powf(by / 20.))?;
                if up { "Clip gain up" } else { "Clip gain down" }
            }
            Gain::Slide(later) => {
                let by = self.nudge_by(doc, range.start, self.nudge_value(), later)?;
                doc.slide_clip_gain(&clips, &range, by)?;
                "Nudged clip gain"
            }
            Gain::Bypass => {
                let own = whole()?;
                match doc.bypass_clip_gain(&own)? {
                    true => "Bypassed clip gain",
                    false => "Clip gain is heard again",
                }
            }
            Gain::Render => {
                let own = whole()?;
                let now = self.doc.as_ref().ok_or("open a session")?;
                let reserved = self.history.reserved(&self.path, now);
                files = doc.render_clip_gain(&self.path, pool, &own, &reserved)?;
                "Rendered clip gain"
            }
            Gain::ToVolume(on_top) => {
                doc.clip_gain_to_volume(&clips, &range, on_top)?;
                "Clip gain is volume automation now"
            }
            Gain::ToClips(on_top) => {
                doc.volume_to_clip_gain(&clips, &range, on_top)?;
                "Volume is clip gain now"
            }
        };
        Ok((said.into(), files))
    }
}

#[cfg(test)]
#[path = "gain_commands_tests.rs"]
mod tests;
