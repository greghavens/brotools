//! Cut, Copy, Paste, Delete, Duplicate and Repeat for the points of a curve in
//! its automation lane. Clips are never touched, whatever the mode is. What was
//! copied goes to the same curve of the track it is pasted on, or with "To
//! Current Automation Type" into the lane that is selected.
use super::*;
use brotools_engine::{Piece, Playlist};
use edits::Command;
use lane_edit::{held_by, others};
use riding::What;
use special::Special;
use std::{collections::BTreeSet, ops::Range};

const NOTHING: &str = "copy automation in a lane first";

/// The same stretch of a curve on a track and on those of its edit group.
#[derive(Clone)]
pub(super) struct Points {
    frames: u64,
    /// In the order of the tracks. Some have no such automation.
    rows: Vec<Option<Piece>>,
    /// The one of the lane it was taken from.
    lead: usize,
}
/// Where it goes: tracks in their order with what each one gets there.
type Goals<'a> = Vec<(usize, Option<&'a Piece>)>;
impl Points {
    fn copy(doc: &Session, track: usize, what: What, range: &Range<u64>) -> Result<Self> {
        let all = with_group(doc, track, what);
        let curve = what.playlist();
        let rows = all.iter().map(|&i| doc.copy_curve(i, curve, range));
        let rows = rows.collect::<Result<Vec<_>>>()?;
        if rows.iter().all(Option::is_none) {
            return Err("there is no automation in this lane to copy".into());
        }
        Ok(Self {
            frames: range.end - range.start,
            rows,
            lead: all.range(..track).count(),
        })
    }
    /// The one that tells which curve it is.
    fn first(&self) -> Result<&Piece> {
        let own = self.rows.get(self.lead).and_then(Option::as_ref);
        let own = own.or_else(|| self.rows.iter().flatten().next());
        Ok(own.ok_or(NOTHING)?)
    }
    /// One after the other. A lone one is for all tracks, and a lone track gets
    /// the one of the lane.
    fn fit(&self, tracks: &BTreeSet<usize>) -> Result<Goals<'_>> {
        let own = |n: usize| self.rows[n].as_ref();
        let place = |n: usize| match (self.rows.len(), tracks.len()) {
            (a, b) if a == b => Some(own(n)),
            (1, _) => Some(own(0)),
            (_, 1) => Some(own(self.lead)),
            _ => None,
        };
        let all = tracks.iter().enumerate();
        let all = all.map(|(n, &i)| Some((i, place(n)?)));
        let all = all.collect::<Option<Goals<'_>>>();
        all.ok_or_else(|| "the tracks here do not match the copied ones".into())
    }
}
/// The track with the others whose curve is edited with its own.
fn with_group(doc: &Session, track: usize, what: What) -> BTreeSet<usize> {
    let mut all = doc.point_followers(track, what.attribute(), false);
    all.insert(track);
    all
}

impl Studio {
    pub(super) fn holds_points(&self) -> bool {
        matches!(self.clipboard, Some(clipboard::Audio::Points(_)))
    }
    fn held_points(&self) -> Result<&Points> {
        match &self.clipboard {
            Some(clipboard::Audio::Points(held)) => Ok(held),
            _ => Err(NOTHING.into()),
        }
    }
    /// Whether this is about the points of a lane: those that are selected, or
    /// those that were copied.
    pub(super) fn is_for_points(&self, a: &Action) -> bool {
        let inside = self.chosen_lane().is_some();
        match a {
            Action::Copy(_) | Action::Delete | Action::ClearRange | Action::Duplicate => inside,
            Action::Command(Command::Delete | Command::Repeat(_)) => inside,
            Action::Paste | Action::Command(Command::Special(Special::Paste { .. })) => {
                let none = self.clipboard.is_none() && self.editors.held.is_none();
                self.holds_points() || inside && none
            }
            Action::Command(Command::Special(Special::ToCurrent)) => true,
            _ => false,
        }
    }
    pub(super) fn edit_curve(&mut self, a: &Action) -> Result<()> {
        match a {
            Action::Copy(cut) => self.copy_points(*cut),
            Action::Delete | Action::ClearRange | Action::Command(Command::Delete) => {
                self.delete_points()
            }
            Action::Duplicate => self.repeat_points(1),
            Action::Command(Command::Repeat(times)) => self.repeat_points(*times),
            Action::Paste => self.paste_points(false),
            Action::Command(Command::Special(Special::Paste { fill })) => self.paste_points(*fill),
            Action::Command(Command::Special(Special::ToCurrent)) => self.paste_in_lane(),
            _ => Err(lane_edit::CLIPS.into()),
        }
    }
    /// The lane that is selected and the range in it, which can be empty.
    fn chosen_points(&self) -> Result<(usize, What, Range<u64>)> {
        let span = self.span.as_ref();
        let own = self.chosen_lane().zip(span.map(tools::Span::range));
        let ((track, _, what), range) = own.ok_or("click in an automation lane first")?;
        Ok((track, what, range))
    }
    /// The tracks of these that can be edited, and how many are frozen. Fails if
    /// the first one cannot, or if any of them is being written.
    fn free_tracks(&self, track: usize, what: What) -> Result<(BTreeSet<usize>, usize)> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if let Some(why) = held_by(doc, &self.riding, self.tape.live.is_some(), track, what) {
            return Err(why.into());
        }
        let (mut all, frozen) = others(doc, track, what, false);
        all.insert(track);
        Ok((all, frozen))
    }
    fn copy_points(&mut self, cut: bool) -> Result<()> {
        let (track, what, range) = self.chosen_points()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let made = Points::copy(doc, track, what, &range)?;
        let name = what.name(&doc.tracks[track]);
        let done = if cut { "Cut" } else { "Copied" };
        let mut told = format!("{done} automation · {name}");
        if cut {
            let (all, frozen) = self.free_tracks(track, what)?;
            let mut next = doc.clone();
            let apart = next.clear_curve(&all, what.playlist(), &range, true)?;
            self.put_curves(next)?;
            told += &lane_edit::apart(apart + frozen);
        }
        self.clipboard = Some(clipboard::Audio::Points(made));
        // Paste looks for notes first.
        self.editors.held = None;
        self.editing.label = true;
        self.status = told;
        Ok(())
    }
    fn delete_points(&mut self) -> Result<()> {
        let (track, what, range) = self.chosen_points()?;
        let (all, frozen) = self.free_tracks(track, what)?;
        let mut next = self.doc.clone().ok_or("open a session")?;
        let apart = next.clear_curve(&all, what.playlist(), &range, false)?;
        let name = what.name(&next.tracks[track]);
        self.status = match self.put_curves(next)? {
            true => format!("Automation points deleted · {name}"),
            // The other side of a pan still has points here.
            false => "No automation to change in the selection".into(),
        };
        self.status += &lane_edit::apart(apart + frozen);
        Ok(())
    }
    /// Copies right behind the selection, which goes on to them. What was copied
    /// before stays on the clipboard.
    fn repeat_points(&mut self, times: u32) -> Result<()> {
        let (track, what, range) = self.chosen_points()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let made = Points::copy(doc, track, what, &range)?;
        let length = made.frames.checked_mul(times.into());
        let end = length.and_then(|l| range.end.checked_add(l));
        let to = range.end..end.ok_or("the copies exceed the timeline")?;
        let done = match times {
            1 => "Duplicated automation",
            _ => "Repeated automation",
        };
        self.lay_points(&made, &BTreeSet::from([track]), what, &to, done)
    }
    /// On the same curve of the tracks that are selected, whatever lane is.
    fn paste_points(&mut self, fill: bool) -> Result<()> {
        let held = self.held_points()?.clone();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let (tracks, range) = match &self.span {
            Some(span) => (span.tracks(), span.range()),
            None => {
                let own = self.selection.map(|s| s.0).or(self.paste_target);
                let own = own.ok_or("click the target track first")?;
                (own..=own, self.cursor..self.cursor)
            }
        };
        let range = match fill {
            true if range.is_empty() => return Err("select a range to fill first".into()),
            true => range,
            false => {
                let end = range.start.checked_add(held.frames);
                range.start..end.ok_or("paste exceeds the timeline")?
            }
        };
        let piece = held.first()?;
        let own = |i: usize| {
            let track = doc.tracks.get(i).filter(|_| doc.is_shown(i))?;
            let what = What::from(piece.place(track)?);
            What::lanes(track).contains(&what).then_some((i, what))
        };
        let all = tracks.filter_map(own).collect::<Vec<_>>();
        let &(_, what) = all
            .first()
            .ok_or("the track here does not have the control that was copied")?;
        let tracks = all.iter().map(|a| a.0).collect();
        self.lay_points(&held, &tracks, what, &range, "Pasted automation")
    }
    /// In the lane that is selected, whatever it was copied from.
    fn paste_in_lane(&mut self) -> Result<()> {
        let mut held = self.held_points()?.clone();
        let (track, what, range) = self.chosen_points()?;
        // By how high it is in its lane.
        let pan = |level| 1. - 2. * mix::throw(level);
        let level = |pan| mix::gain_at((1. - pan) / 2.);
        for row in held.rows.iter_mut().flatten() {
            let new = row.turned(what.playlist(), pan, level);
            *row = new.ok_or("mutes and controls that move gradually cannot be exchanged")?;
        }
        let end = range.start.checked_add(held.frames);
        let range = range.start..end.ok_or("paste exceeds the timeline")?;
        let tracks = BTreeSet::from([track]);
        self.lay_in(&held, &tracks, what, &range, "Pasted automation", true)
    }
    fn lay_points(
        &mut self,
        new: &Points,
        tracks: &BTreeSet<usize>,
        what: What,
        range: &Range<u64>,
        done: &str,
    ) -> Result<()> {
        self.lay_in(new, tracks, what, range, done, false)
    }
    /// Puts it on these tracks and their groups. With `current` it goes into this
    /// curve, and otherwise into the same one that it came from.
    fn lay_in(
        &mut self,
        new: &Points,
        tracks: &BTreeSet<usize>,
        what: What,
        range: &Range<u64>,
        done: &str,
        current: bool,
    ) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let first = *tracks.first().ok_or("click the target track first")?;
        let all = tracks.iter().flat_map(|&i| with_group(doc, i, what));
        let goals = new.fit(&all.collect())?;
        let (mut rows, mut apart) = (Vec::new(), 0);
        for (i, piece) in goals {
            let track = &doc.tracks[i];
            let curve = piece.and_then(|p| match current {
                true => Some(what.playlist()),
                false => p.place(track),
            });
            let own = curve.filter(|&c| What::from(c).is_there(track));
            let Some((curve, piece)) = own.zip(piece) else {
                if tracks.contains(&i) {
                    return Err(format!("nothing that was copied fits {}", track.name).into());
                }
                apart += 1;
                continue;
            };
            let what = What::from(curve);
            if self.riding.is_written_by_hand(i, what) {
                return Err(lane_edit::TAKEN.into());
            }
            if track.frozen.is_some() {
                if tracks.contains(&i) {
                    return Err(lane_edit::FROZEN.into());
                }
                apart += 1;
                continue;
            }
            rows.push((i, curve, piece));
        }
        let mut next = doc.clone();
        next.paste_curves(&rows, range)?;
        let name = what.name(&doc.tracks[first]);
        self.put_curves(next)?;
        self.show_laid(tracks, what, range)?;
        self.status = format!("{done} · {name}{}", lane_edit::apart(apart));
        Ok(())
    }
    /// Selects what was pasted, if a lane was selected and one shows it. A range
    /// on the track itself stays there.
    fn show_laid(&mut self, tracks: &BTreeSet<usize>, what: What, at: &Range<u64>) -> Result<()> {
        let Some((own, lane, shows)) = self.chosen_lane() else {
            return Ok(());
        };
        let track = tracks.first().copied().unwrap_or(own);
        let same = (own, shows) == (track, what);
        let lane = same.then_some(lane);
        let lane = lane.or_else(|| self.auto_lanes.id(track, what));
        // A selection ends with the session at the latest.
        let range = at.start..at.end.min(self.end);
        match lane.filter(|_| !range.is_empty()) {
            Some(lane) => self.mark(tools::Span::over(track..=track, &range).in_lane(Some(lane))),
            None => Ok(()),
        }
    }
}
impl What {
    pub fn playlist(self) -> Playlist {
        match (self, self.knob()) {
            (_, Some(knob)) => Playlist::Control(knob),
            (Self::SendMute(n), None) => Playlist::SendMute(n),
            (_, None) => Playlist::Mute,
        }
    }
}
impl From<Playlist> for What {
    fn from(curve: Playlist) -> Self {
        match curve {
            Playlist::Control(knob) => Self::of(knob),
            Playlist::Mute => Self::Mute,
            Playlist::SendMute(n) => Self::SendMute(n),
        }
    }
}

#[cfg(test)]
#[path = "lane_clip_tests.rs"]
mod tests;
