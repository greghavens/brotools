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
    /// It keeps its time.
    pub still: bool,
    pub shuffle: bool,
    pub follow: bool,
}
type Outline = std::result::Result<Vec<(usize, Clip)>, String>;
#[derive(Default)]
pub(super) struct Dragged {
    /// All that are selected, if the one that was taken is among them.
    many: Option<Clips>,
    pub cut: Option<tools::Span>,
    pub insertion: u64,
    /// Those of them that are stereo, once their recordings were asked.
    wide: Option<std::result::Result<Clips, String>>,
    /// What came of the last place of the mouse, as the tracks were then.
    plan: Option<(Goal, Outline)>,
}
impl Dragged {
    pub fn new(many: Option<Clips>) -> Self {
        Self {
            many,
            ..Self::default()
        }
    }
    fn separated(&self, doc: &mut Session, goal: &Goal) -> Result<Clips> {
        let Some(span) = &self.cut else {
            return self.clips(doc, goal);
        };
        let tracks = board::reach(doc, span.tracks());
        if tracks
            .iter()
            .any(|&i| doc.tracks[i].kind() != brotools_engine::Kind::Audio)
        {
            return Err("select audio tracks for the Separation Grabber".into());
        }
        let range = span.range();
        doc.allow_locked(|d| d.separate_range(&tracks, range.clone()))?;
        let clips = doc.clips_in(&tracks, &range);
        if !clips.iter().any(|c| c.0 == goal.one.0) {
            return Err("select audio to separate".into());
        }
        Ok(clips)
    }
    fn clips(&self, doc: &Session, goal: &Goal) -> Result<Clips> {
        match &self.many {
            Some(own) => Ok(doc.whole_clips(own)?),
            None => edits::picked(doc, goal.one),
        }
    }
    /// How they go there.
    fn how(
        &mut self,
        doc: &Session,
        project: &std::path::Path,
        goal: &Goal,
    ) -> Result<(Session, Clips, Carry)> {
        let mut next = doc.clone();
        let clips = self.separated(&mut next, goal)?;
        let doc = &next;
        let wide = self.wide.get_or_insert_with(|| {
            let mut out = Clips::new();
            for &(t, c) in &clips {
                let clip = &doc.tracks[t].clips[c];
                let wide = clip.is_wide(project);
                let why = |_| format!("the audio file of {} cannot be read", clip.title());
                if wide.map_err(why)? {
                    out.insert((t, c));
                }
            }
            Ok(out)
        });
        let wide = wide.clone()?;
        let how = how(doc, &clips, goal, wide)?;
        Ok((next, clips, how))
    }
    /// It only goes along its track, as one clip or group.
    fn stays(&self, goal: &Goal) -> bool {
        goal.onto == goal.one.0
            && !goal.copy
            && !goal.shuffle
            && self.many.is_none()
            && self.cut.is_none()
    }
    /// Their places there, or why they cannot go. Worked out once for each place.
    pub fn plan(&mut self, doc: &Session, project: &std::path::Path, goal: Goal) -> Outline {
        if let Some((_, made)) = self.plan.as_ref().filter(|p| p.0 == goal) {
            return made.clone();
        }
        let made = self.outline(doc, project, &goal).map_err(|e| e.to_string());
        self.plan = Some((goal, made.clone()));
        made
    }
    fn outline(
        &mut self,
        doc: &Session,
        project: &std::path::Path,
        goal: &Goal,
    ) -> Result<Vec<(usize, Clip)>> {
        if self.stays(goal) {
            let moved = self.clips(doc, goal)?.into_iter().map(|(t, c)| {
                let clip = shifted(&doc.tracks[t].clips[c], goal.by.into());
                Ok((t, clip.ok_or("it cannot go there")?))
            });
            return moved.collect();
        }
        let (mut next, clips, how) = self.how(doc, project, goal)?;
        append_destinations(&mut next, &clips, &how)?;
        // A lock is asked about once they are let go.
        let (made, _) = next.allow_locked(|doc| doc.carry_clips(&clips, &how))?;
        let notes = |&(t, c): &(usize, usize)| next.tracks[t].clips[c].holds_notes();
        if made.iter().any(notes) {
            // As long as they are at the tempo there.
            next.settle(Some(doc))?;
        }
        let clip = |(t, c): (usize, usize)| Some((t, next.tracks[t].clips.get(c)?.clone()));
        Ok(made.into_iter().filter_map(clip).collect())
    }
    /// What letting go of them there does, or why nothing can.
    pub fn drop(
        &mut self,
        doc: &Session,
        project: &std::path::Path,
        goal: Goal,
        to: u64,
    ) -> Result<Action> {
        self.plan = None;
        if self.stays(&goal) {
            return Ok(Action::Move(goal.one.0, goal.one.1, to));
        }
        let (_, clips, how) = self.how(doc, project, &goal)?;
        Ok(Action::Carry(clips, Box::new(how), self.cut.clone()))
    }
}
/// The track at this height, or the nearest one.
pub(super) fn row_at(rows: &[(usize, Rect)], y: f32) -> Option<usize> {
    let away = |r: &Rect| (r.top() - y).max(y - r.bottom()).max(0.);
    let near = rows.iter().min_by(|a, b| away(&a.1).total_cmp(&away(&b.1)));
    near.map(|r| r.0)
}
/// Each track goes as far down or up the tracks that show as the one under the mouse.
fn how(doc: &Session, clips: &Clips, goal: &Goal, wide: Clips) -> Result<Carry> {
    const NONE: &str = "there are not enough tracks for these clips";
    if goal.onto == doc.tracks.len() {
        let sources = clips.iter().map(|c| c.0).collect::<BTreeSet<_>>();
        let onto = sources
            .into_iter()
            .enumerate()
            .map(|(n, t)| (t, goal.onto + n))
            .collect();
        return Ok(Carry {
            onto,
            by: goal.by,
            copy: goal.copy,
            still: goal.still,
            shuffle: goal.shuffle,
            follow: goal.follow,
            wide,
        });
    }
    let shown = (0..doc.tracks.len()).filter(|&i| board::seen(doc, i));
    let shown = shown.collect::<Vec<_>>();
    let place = |t: usize| shown.iter().position(|&s| s == t);
    let (from, to) = place(goal.one.0).zip(place(goal.onto)).ok_or(NONE)?;
    let mut onto = BTreeMap::new();
    let pair = clips.iter().map(|c| c.0).collect::<BTreeSet<_>>();
    let join = pair.len() == 2
        && wide.is_empty()
        && doc.tracks[goal.onto].pan.is_some_and(|p| p.right.is_some())
        && pair
            .iter()
            .all(|&i| doc.tracks[i].kind() == brotools_engine::Kind::Audio && board::seen(doc, i));
    for &(t, _) in clips {
        if join {
            onto.insert(t, goal.onto);
            continue;
        }
        let own = place(t).ok_or(edits::HIDDEN)?;
        let there = (own + to).checked_sub(from).and_then(|n| shown.get(n));
        onto.insert(t, *there.ok_or(NONE)?);
    }
    Ok(Carry {
        onto,
        by: goal.by,
        copy: goal.copy,
        still: goal.still,
        shuffle: goal.shuffle,
        follow: goal.follow,
        wide,
    })
}
/// Prepare the same empty destinations for the ghost and for the edit.
/// A failed edit discards its private session, including any new tracks.
fn append_destinations(doc: &mut Session, clips: &Clips, how: &Carry) -> Result<()> {
    let first = doc.tracks.len();
    let mut rows = vec![];
    for (&source, &dest) in &how.onto {
        if dest < first {
            continue;
        }
        if dest != first + rows.len() {
            return Err("there is no track there".into());
        }
        let track = &doc.tracks[source];
        let mut held = clips.iter().filter(|c| c.0 == source);
        if held.clone().any(|c| track.clips[c.1].holds_notes()) {
            return Err("choose a track showing MIDI clips".into());
        }
        let wide = held.any(|c| how.wide.contains(c));
        rows.push((track.name.clone(), wide));
    }
    if !rows.is_empty() {
        doc.tracks.extend(dialogs::audio_tracks(doc, &rows));
    }
    Ok(())
}
impl Studio {
    pub(super) fn carry_clips(
        &mut self,
        clips: &Clips,
        how: &Carry,
        cut: Option<tools::Span>,
    ) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        if let Some(span) = cut {
            let tracks = board::reach(&next, span.tracks());
            edits::permit(self.allowed(), &mut next, |doc| {
                doc.separate_range(&tracks, span.range())
            })?;
            if next.clips_in(&tracks, &span.range()) != *clips {
                return Err("the selected clips changed during the drag".into());
            }
        }
        append_destinations(&mut next, clips, how)?;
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
        let before_len = before.tracks.len();
        self.history.record(before);
        self.span = None;
        let tracks = made.iter().map(|c| c.0).collect::<BTreeSet<_>>();
        self.choose_made(tracks.clone());
        self.pick_made(&made);
        self.paste_target = tracks.first().copied();
        if how.onto.values().any(|n| *n >= before_len) {
            self.reveal = self.paste_target;
        }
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
        // An interleaved clip keeps its exact channels through a round trip.
        let mut session = made()?.studio.doc.clone().unwrap();
        let original = session.tracks[1].clips[0].clone();
        session.tracks[4].clips.push(original.clone());
        let one = Clips::from([(4, 0)]);
        let goal = Goal {
            one: (4, 0),
            onto: 2,
            by: 100,
            copy: false,
            still: false,
            shuffle: false,
            follow: true,
        };
        let split = how(&session, &one, &goal, one.clone())?;
        let (both, _) = session.carry_clips(&one, &split)?;
        assert_eq!(both, Clips::from([(2, 0), (3, 0)]));
        for (channel, track) in session.tracks[2..=3].iter().enumerate() {
            assert_eq!(track.clips[0].props.channel, Some(channel as _));
        }
        let join = how(
            &session,
            &both,
            &Goal {
                one: (3, 0),
                onto: 4,
                by: -100,
                ..goal
            },
            Clips::new(),
        )?;
        let mut different = session.clone();
        different.tracks[3].clips[0].frames -= 1;
        let saved = different.clone();
        assert!(different.carry_clips(&both, &join).is_err());
        assert_eq!(different, saved);
        session.carry_clips(&both, &join)?;
        assert_eq!(session.tracks[4].clips[0], original);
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
        let below = w.at(0.35, 4, 1.) + egui::vec2(0., 10.);
        drag(&mut w, from, below, none);
        assert_eq!(all(&w).len(), 6, "{}", w.studio.status);
        assert_eq!(all(&w)[5], [120]);
        w.studio.run(Action::Undo(false))?;
        assert_eq!(w.studio.doc, before);
        w.frame(vec![]);
        let mut section = made()?;
        section.studio.tool = tools::Tool::Grab;
        section.studio.separation = true;
        section
            .studio
            .mark(tools::Span::over(0..=0, &(2400..7200)))?;
        section.frame(vec![]);
        drag(&mut section, from, to, none);
        assert_eq!(
            all(&section),
            [vec![0, 72], vec![0], vec![144], vec![], vec![]],
            "{}",
            section.studio.status
        );
        assert_eq!(
            section.studio.doc.as_ref().unwrap().tracks[2].clips[0].frames,
            4800
        );
        section.studio.run(Action::Undo(false))?;
        assert_eq!(section.studio.doc, before);
        let mut snap = made()?;
        snap.studio.put_insertion(6000);
        let same = snap.at(0.35, 0, 0.7);
        drag(&mut snap, from, same, start::START);
        assert_eq!(all(&snap)[0], [60], "{}", snap.studio.status);
        snap.studio.mode = tools::Mode::Grid;
        snap.studio.grid = brotools_engine::midi::Grid::Eighth;
        snap.studio.relative_grid = true;
        let from_grid = snap.at(0.2, 0, 0.7);
        let to_grid = snap.at(0.46, 2, 0.7);
        drag(&mut snap, from_grid, to_grid, none);
        assert_eq!(all(&snap)[2], [180], "{}", snap.studio.status);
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
        // A bar of notes takes twice as long at half the tempo, and has the room for it.
        let mut w = made()?;
        w.studio.mode = tools::Mode::Shuffle;
        w.studio.rework("", |d, _, _| {
            let event = |tick, kind: u8, data: &[u8]| {
                let event =
                    serde_json::json!({"tick": tick, "status": 255, "meta": kind, "data": data});
                serde_json::from_value::<brotools_engine::midi::Event>(event)
            };
            let mut all = Vec::new();
            for name in ["Ia", "Ib"] {
                let mut track = row(name, None);
                let mut midi = brotools_engine::midi::MidiTrack::empty(480, name);
                let tempo = [
                    event(0, 0x51, &[7, 161, 32])?,
                    event(1_920, 0x51, &[15, 66, 64])?,
                ];
                let end = event(7_680, 0x2f, &[])?;
                let note = |tick, on: u8| {
                    let event = serde_json::json!({"tick": tick, "status": on, "data": [60, 100]});
                    serde_json::from_value::<brotools_engine::midi::Event>(event)
                };
                let at = if name == "Ia" { 0 } else { 1_920 };
                let mut events = vec![note(at, 0x90)?, note(at + 480, 0x80)?, end];
                if name == "Ia" {
                    events.extend(tempo);
                }
                events.sort_by_key(|e| e.tick);
                midi.events = std::sync::Arc::new(events);
                track.midi = Some(midi);
                all.push(track);
            }
            d.tracks = all;
            d.show_note_clips(0, true)?;
            d.show_note_clips(1, true)?;
            Ok(Default::default())
        })?;
        let (clips, from) = (Clips::from([(0, 0)]), |w: &Window| {
            let clips = w.studio.doc.as_ref().unwrap().tracks[1].clips.iter();
            let mut all = clips.map(|c| (c.start, c.frames)).collect::<Vec<_>>();
            all.sort_unstable();
            all
        });
        assert_eq!(from(&w), [(96_000, 192_000)]);
        let how = Carry {
            onto: [(0, 1)].into(),
            by: 90_000,
            copy: false,
            still: false,
            shuffle: true,
            follow: true,
            wide: Clips::new(),
        };
        w.studio.run(Action::Carry(clips, Box::new(how), None))?;
        assert_eq!(from(&w), [(96_000, 192_000), (288_000, 192_000)]);
        Ok(())
    }
}
