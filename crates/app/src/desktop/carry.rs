//! Dragging clips with the Grabber, along their tracks and to others.
use super::*;
use brotools_engine::{Carry, Clip, Clips};
use std::collections::{BTreeMap, BTreeSet};

/// Where the clips go that the mouse holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Goal {
    /// The clip that the mouse took.
    pub one: (usize, usize),
    /// The track it is over.
    pub onto: usize,
    pub by: i64,
    pub copy: bool,
    pub shuffle: bool,
    pub follow: bool,
}
type Outline = std::result::Result<Vec<(usize, Clip)>, String>;
#[derive(Default)]
pub(super) struct Dragged {
    /// All that are selected, if the one that was taken is among them.
    many: Option<Clips>,
    /// What came of the last place of the mouse, as the tracks were then.
    plan: Option<(Goal, Outline)>,
}
impl Dragged {
    pub fn new(many: Option<Clips>) -> Self {
        Self { many, plan: None }
    }
    fn clips(&self, doc: &Session, goal: &Goal) -> Result<Clips> {
        match &self.many {
            Some(own) => Ok(doc.whole_clips(own)?),
            None => edits::picked(doc, goal.one),
        }
    }
    /// It only goes along its track, as one clip or group.
    fn stays(&self, goal: &Goal) -> bool {
        goal.onto == goal.one.0 && !goal.copy && !goal.shuffle && self.many.is_none()
    }
    /// Their places there, or why they cannot go. Worked out once for each place.
    pub fn plan(&mut self, doc: &Session, goal: Goal) -> Outline {
        if let Some((_, made)) = self.plan.as_ref().filter(|p| p.0 == goal) {
            return made.clone();
        }
        let made = self.outline(doc, &goal).map_err(|e| e.to_string());
        self.plan = Some((goal, made.clone()));
        made
    }
    fn outline(&self, doc: &Session, goal: &Goal) -> Result<Vec<(usize, Clip)>> {
        let clips = self.clips(doc, goal)?;
        if self.stays(goal) {
            let moved = clips.into_iter().map(|(t, c)| {
                let clip = shifted(&doc.tracks[t].clips[c], goal.by.into());
                Ok((t, clip.ok_or("it cannot go there")?))
            });
            return moved.collect();
        }
        let how = how(doc, &clips, goal)?;
        let mut next = doc.clone();
        // A lock is asked about once they are let go.
        let (made, _) = next.allow_locked(|doc| doc.carry_clips(&clips, &how))?;
        let clip = |(t, c): (usize, usize)| (t, next.tracks[t].clips[c].clone());
        Ok(made.into_iter().map(clip).collect())
    }
    /// What letting go of them there does.
    pub fn drop(&mut self, doc: &Session, goal: Goal, to: u64) -> Action {
        self.plan = None;
        if self.stays(&goal) {
            return Action::Move(goal.one.0, goal.one.1, to);
        }
        let clips = self.clips(doc, &goal).unwrap_or_default();
        match how(doc, &clips, &goal) {
            Ok(how) => Action::Carry(clips, Box::new(how)),
            // That says why.
            Err(_) => Action::Carry(
                clips,
                Box::new(Carry {
                    onto: Default::default(),
                    by: 0,
                    copy: goal.copy,
                    shuffle: false,
                    follow: false,
                }),
            ),
        }
    }
}
/// The track at this height, or the nearest one.
pub(super) fn row_at(rows: &[(usize, Rect)], y: f32) -> Option<usize> {
    let away = |r: &Rect| (r.top() - y).max(y - r.bottom()).max(0.);
    let near = rows.iter().min_by(|a, b| away(&a.1).total_cmp(&away(&b.1)));
    near.map(|r| r.0)
}
/// Each track goes as far down or up the tracks that show as the one under the mouse.
fn how(doc: &Session, clips: &Clips, goal: &Goal) -> Result<Carry> {
    const NONE: &str = "there are not enough tracks for these clips";
    let shown = (0..doc.tracks.len()).filter(|&i| board::seen(doc, i));
    let shown = shown.collect::<Vec<_>>();
    let place = |t: usize| shown.iter().position(|&s| s == t);
    let (from, to) = place(goal.one.0).zip(place(goal.onto)).ok_or(NONE)?;
    let mut onto = BTreeMap::new();
    for &(t, _) in clips {
        let own = place(t).ok_or(edits::HIDDEN)?;
        let there = (own + to).checked_sub(from).and_then(|n| shown.get(n));
        onto.insert(t, *there.ok_or(NONE)?);
    }
    Ok(Carry {
        onto,
        by: goal.by,
        copy: goal.copy,
        shuffle: goal.shuffle,
        follow: goal.follow,
    })
}
impl Studio {
    pub(super) fn carry_clips(&mut self, clips: &Clips, how: &Carry) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let (made, missing) =
            edits::permit(self.allowed(), &mut next, |doc| doc.carry_clips(clips, how))?;
        if next == before {
            self.status = "Nothing to change in the selection".into();
            return Ok(());
        }
        let range = next.clip_range(&made)?;
        self.editing.carry = true;
        let done = self.refresh(next, self.path.clone(), self.pool.clone());
        self.editing.carry = false;
        done?;
        self.history.record(before);
        self.span = None;
        let tracks = made.iter().map(|c| c.0).collect::<BTreeSet<_>>();
        self.choose_made(tracks.clone());
        self.pick_made(&made);
        self.paste_target = tracks.first().copied();
        if self.selection.is_none()
            && let Some((first, last)) = tracks.first().zip(tracks.last())
        {
            let span = tools::Span::over(*first..=*last, &range);
            self.span = Some(span);
            if self.area().is_ok_and(|a| a.clips == made) {
                self.editing.made.clone_from(&self.span);
            } else {
                self.span = None;
            }
        }
        self.settle_point();
        self.status = if how.copy { "Copied" } else { "Moved" }.into();
        self.status += &follow::left_out(missing);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tools::tests::Window, *};
    use brotools_engine::{GainPoint, Pan, Track};
    use egui::{Event, PointerButton, Pos2};

    fn row(name: &str, right: Option<f32>) -> Track {
        let mut track = Track::auxiliary(name.into());
        track.routing.auxiliary = false;
        let left = if right.is_some() { -1. } else { 0. };
        let center = 0.;
        track.pan = Some(Pan {
            left,
            right,
            center,
        });
        track
    }
    fn drag(w: &mut Window, from: Pos2, to: Pos2, modifiers: egui::Modifiers) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        w.frame(vec![Event::PointerMoved(from)]);
        w.frame(vec![button(from, true)]);
        w.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        w.frame(vec![Event::PointerMoved(to)]);
        w.frame(vec![button(to, false)]);
        w.frame(vec![]);
    }
    /// Two mono tracks with a clip each and volume on the first, two empty ones and a
    /// stereo track.
    #[test]
    fn clips_are_dragged_to_other_tracks() -> Result<()> {
        let none = egui::Modifiers::NONE;
        let point = |frame, gain| GainPoint {
            frame,
            gain,
            step: false,
        };
        let made = || -> Result<Window> {
            let mut w = Window::new()?;
            w.studio.rework("", |d, _, _| {
                let clip = d.tracks[0].clips[0].clone();
                for track in &mut d.tracks {
                    track.pan = row("", None).pan;
                    track.clips[0].frames = 12_000;
                }
                d.tracks[0].gain_points = vec![point(0, 0.5), point(11_999, 0.25)].into();
                d.minimum_frames = Some(clip.frames);
                let new = [row("C", None), row("D", None), row("E", Some(1.))];
                d.tracks.extend(new);
                Ok(Default::default())
            })?;
            w.frame(vec![]);
            Ok(w)
        };
        let all = |w: &Window| {
            let doc = w.studio.doc.as_ref().unwrap();
            let starts = |t: &Track| t.clips.iter().map(|c| c.start / 100).collect::<Vec<_>>();
            doc.tracks.iter().map(starts).collect::<Vec<_>>()
        };
        // Later and two tracks down, with its volume, in one step.
        let mut w = made()?;
        let before = w.studio.doc.clone();
        let done = w.studio.history.done();
        let (from, to) = (w.at(0.1, 0, 0.7), w.at(0.35, 2, 0.5));
        drag(&mut w, from, to, none);
        assert_eq!(all(&w), [vec![], vec![0], vec![120], vec![], vec![]]);
        assert_eq!(w.studio.selection, Some((2, 0)));
        let doc = w.studio.doc.clone().unwrap();
        assert!((doc.tracks[2].level_at(12_000) - 0.5).abs() < 0.01);
        assert!((doc.tracks[2].level_at(23_990) - 0.25).abs() < 0.01);
        assert_eq!(w.studio.history.done(), done + 1);
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.doc, before);
        // Both with one of them, and with Alt as copies.
        w.studio.mark(tools::Span::over(0..=1, &(0..12_000)))?;
        w.frame(vec![]);
        drag(&mut w, from, to, egui::Modifiers::ALT);
        assert_eq!(all(&w), [vec![0], vec![0], vec![120], vec![120], vec![]]);
        // There the second one would come to a stereo track.
        let status = |w: &Window| w.studio.status.clone();
        let (kept, down) = (all(&w), w.at(0.35, 3, 0.5));
        w.studio.mark(tools::Span::over(0..=1, &(0..12_000)))?;
        w.frame(vec![]);
        drag(&mut w, from, down, none);
        assert_eq!(all(&w), kept, "{}", status(&w));
        assert!(status(&w).contains("stereo"), "{}", status(&w));
        // In Shuffle it makes room at the nearest edge.
        let mut w = made()?;
        w.studio.mode = tools::Mode::Shuffle;
        let near = w.at(0.12, 1, 0.5);
        drag(&mut w, from, near, none);
        assert_eq!(all(&w)[..2], [vec![], vec![120, 0]], "{}", status(&w));
        Ok(())
    }
}
