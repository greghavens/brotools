//! Fit a drop across existing tracks, using the grabbed row as the time reference.
use super::*;
use brotools_engine::{Committed, Plan, WarpEdit, discard};

impl Studio {
    pub(super) fn fit_plan(&self, onto: Option<usize>) -> Result<Plan> {
        let held = &self.held_clips;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let track = onto.ok_or("drop onto the selected audio track")?;
        let range = self
            .time_range()
            .ok_or("select time on an audio track first")?;
        if !self
            .span
            .as_ref()
            .is_some_and(|s| s.tracks().contains(&track))
        {
            return Err("drop onto the selected audio track".into());
        }
        if !self.is_current(held) {
            return Err(CHANGED.into());
        }
        if held.clips.iter().any(|(c, _)| c.holds_notes()) {
            return Err("choose audio clips to fit".into());
        }
        let anchor = held
            .anchor
            .or_else(|| held.clips.first().map(|c| c.0.frames))
            .filter(|&n| n > 0)
            .ok_or("choose a nonempty clip")?;
        let length = range.end - range.start;
        // Fit always stacks tracks and replaces just the fitted durations, even in Shuffle.
        let how = Laying {
            shuffle: false,
            follow: false,
            in_a_row: false,
        };
        let mut plan = doc.plan_drop(&held.clips, track, 0, how)?;
        for seat in &mut plan.seats {
            let n = u128::from(seat.frames) * u128::from(length);
            let frames = (n + u128::from(anchor / 2)) / u128::from(anchor);
            if frames == 0 || frames + u128::from(range.start) > u128::from(brotools_engine::LATEST)
            {
                return Err("the fitted clip would be empty or too long".into());
            }
            seat.at = range.start;
            seat.frames = frames as u64;
        }
        Ok(plan)
    }

    pub(super) fn fit_listed(&mut self, held: Held, mut plan: Plan) -> Result<()> {
        self.may_change_list()?;
        if !self.is_current(&held) {
            return Err(CHANGED.into());
        }
        self.render(
            "Fit to Selection",
            move |doc, path, pool, reserved, watch| {
                for (clip, wide) in &held.clips {
                    if clip.is_wide(path)? != *wide {
                        return Err(format!("the audio file of {} was changed", title(clip)).into());
                    }
                }
                // Keep the destination settings for the stretch. No existing clip is ever
                // laid down at the unfitted length, even temporarily on the target.
                let mut scratch = doc.clone();
                let mut edits = Vec::new();
                for seat in &plan.seats {
                    for (i, clip) in &seat.parts {
                        let mut source = clip.clone();
                        source.start = 0;
                        scratch.tracks[*i].clips = vec![source];
                        if clip.frames != seat.frames && doc.linked([*i]).first() == Some(i) {
                            edits.push(((*i, 0), WarpEdit::Stretch(false, seat.frames)));
                        }
                    }
                }
                let files = scratch.warp_clips(path, pool, &edits, reserved, watch)?;
                for seat in &mut plan.seats {
                    for (i, clip) in &mut seat.parts {
                        *clip = scratch.tracks[*i].clips[0].clone();
                        if clip.frames != seat.frames {
                            return Err(discard(
                                &files,
                                "the fitted length does not match the selection".into(),
                            ));
                        }
                    }
                }
                doc.lay(&plan).map_err(|e| discard(&files, e))?;
                Ok(Committed {
                    files,
                    ..Default::default()
                })
            },
        )
    }
}
