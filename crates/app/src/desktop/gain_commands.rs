//! The commands of clip gain in the menus.
use super::*;
use brotools_engine::{Clips, CopiedGain};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Gain {
    Effects(clip_effects::Edit),
    Clear,
    Cut,
    Paste,
    /// Up, or down, by what the preferences say.
    Nudge(bool),
    /// Later by the Nudge value, or earlier.
    Slide(bool),
    /// A point of the line at the cursor.
    Point,
    Bypass,
    Render,
    /// On top of the volume that is there, or in its place.
    ToVolume(bool),
    ToClips(bool),
}
/// The menu of the icon on a clip, for that clip alone. None within the answer shows or
/// hides the line of all clips.
pub(super) fn menu(
    ui: &mut egui::Ui,
    clip: &brotools_engine::Clip,
    line: bool,
) -> Option<Option<Gain>> {
    let mut asked = None;
    let bypassed = clip.props.bypassed.is_some();
    let has = bypassed || clip.gain != 1. || !clip.props.line.is_empty();
    let bypass = egui::Button::selectable(bypassed, "Bypass Clip Gain");
    if ui.add_enabled(has, bypass).clicked() {
        asked = Some(Some(Gain::Bypass));
    }
    let item = |ui: &mut egui::Ui, on: bool, name: &str, how: Gain| {
        let press = ui.add_enabled(on, egui::Button::new(name));
        press.clicked().then_some(Some(how))
    };
    asked = item(ui, has, "Clear Clip Gain", Gain::Clear).or(asked);
    asked = item(ui, has && !bypassed, "Render Clip Gain", Gain::Render).or(asked);
    ui.separator();
    let name = match line {
        true => "Hide Clip Gain Line",
        false => "Show Clip Gain Line",
    };
    if ui.button(name).clicked() {
        asked = Some(None);
    }
    ui.separator();
    let to = "Convert Clip Gain to Volume Automation";
    asked = item(ui, has && !bypassed, to, Gain::ToVolume(false)).or(asked);
    let back = "Convert Volume to Clip Gain";
    asked = item(ui, !bypassed, back, Gain::ToClips(false)).or(asked);
    if asked.is_some() {
        ui.close();
    }
    asked
}
/// These clips with all that belongs to them. Each has to show.
fn shown(doc: &Session, clips: &Clips) -> Result<Clips> {
    let all = doc.whole_clips(clips)?;
    match edits::hidden(doc, &all)? {
        true => Err(edits::HIDDEN.into()),
        false => Ok(all),
    }
}
/// The same where each has to have audio too.
fn members(doc: &Session, clips: &Clips) -> Result<Clips> {
    let all = shown(doc, clips)?;
    match all
        .iter()
        .any(|&(t, c)| doc.tracks[t].clips[c].holds_notes())
    {
        true => Err("this works on audio clips. Leave out the MIDI clips.".into()),
        false => Ok(all),
    }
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
    pub(super) fn effects_selection(&self, doc: &Session) -> Result<Clips> {
        members(doc, self.work()?.whole()?)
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
                self.clipboard = Some(clipboard::Audio::Gain(gain));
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
        matches!(self.clipboard, Some(clipboard::Audio::Gain(_)))
    }
    pub(super) fn change_gain(
        &self,
        doc: &mut Session,
        pool: &mut MediaPool,
        how: Gain,
        on: Option<(usize, usize)>,
    ) -> Result<(String, Vec<PathBuf>)> {
        if let Gain::Effects(edit) = how {
            return self.change_effects(doc, pool, edit);
        }
        if how == Gain::Paste {
            let Some(clipboard::Audio::Gain(gain)) = &self.clipboard else {
                return Err("copy clip gain first".into());
            };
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
        if how == Gain::Point {
            let at = self.paste_place().start;
            let mut clips = Clips::new();
            for t in self.under_cursor()? {
                let all = doc.tracks[t].clips.iter().enumerate();
                let here = all.filter(|(_, c)| c.start <= at && at < c.start + c.frames);
                let here = here.filter(|(_, c)| !c.holds_notes());
                let top = here.max_by_key(|(n, c)| (c.props.layer, *n));
                clips.extend(top.map(|(c, _)| (t, c)));
            }
            if clips.is_empty() {
                return Err("place the cursor in a clip".into());
            }
            return match doc.add_clip_gain_points(&shown(doc, &clips)?, at)? {
                true => Ok(("Added a clip gain point".into(), vec![])),
                false => Err("there is a clip gain point already".into()),
            };
        }
        let (clips, range) = match on {
            Some(one) => {
                let whole = members(doc, &Clips::from([one]))?;
                let range = doc.clip_range(&whole)?;
                (whole, range)
            }
            None => self.gain_area()?,
        };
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
            Gain::Effects(_) | Gain::Paste | Gain::Point => "",
            Gain::Clear | Gain::Cut => {
                doc.clear_clip_gain_in(&clips, &range)?;
                "Cleared clip gain"
            }
            Gain::Nudge(up) => {
                let step = f32::from(self.preferences.usual.gain_step) / 10.;
                let by = if up { step } else { -step };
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
