//! Cut, Copy, Paste, Delete, Duplicate and Repeat for the points of a curve in
//! its automation lane. Clips are never touched, whatever the mode is. What was
//! copied goes to the same curve of the track it is pasted on, or with "To
//! Current Automation Type" into the lane that is selected.
use super::*;
use brotools_engine::{CurveOf, Kind, Piece, Track};
use edits::Command;
use lane_edit::{held_by, others};
use riding::What;
use special::Special;
use std::{borrow::Cow, collections::BTreeSet, ops::Range};

const NOTHING: &str = "copy automation in a lane first";

/// The same stretch of a curve on a track and on those of its edit group.
#[derive(Clone)]
pub(super) struct Points {
    frames: u64,
    /// The curve of the lane it was taken from.
    what: What,
    /// One for each track that could take part, in their order. Some have no such
    /// automation, and leave alone what they are pasted on.
    rows: Vec<Option<Piece>>,
    /// The one of the lane.
    lead: usize,
}
/// The tracks that take part in an edit of such a curve on these, in their
/// order and with their groups. Those that only follow need a lane of this kind.
/// The ones that were chosen stay in any case, so that each gets the row that is
/// meant for it, and only basic folders have no part in anything. Also how many
/// are left out. Copying and pasting go by the same list, so that what was cut
/// fits its place again. `place` finds the control of a plug-in, enabled or not.
fn taking_part(
    doc: &Session,
    tracks: &BTreeSet<usize>,
    what: What,
    place: &dyn Fn(&Track) -> Option<What>,
) -> (BTreeSet<usize>, usize) {
    let mut all = tracks.clone();
    for &i in tracks {
        all.extend(doc.point_followers(i, what.attribute(), false));
    }
    let count = all.len();
    all.retain(|&i| {
        let track = &doc.tracks[i];
        let own = tracks.contains(&i) && track.kind() != Kind::Folder;
        let follows = || match what {
            What::Plugin(..) => place(track).is_some(),
            _ => what.has_kind(track),
        };
        own || follows()
    });
    let left = count - all.len();
    (all, left)
}
impl Points {
    fn copy(doc: &Session, track: usize, what: What, range: &Range<u64>) -> Result<Self> {
        let place = |t: &Track| what.on(&doc.tracks[track], t);
        let (all, _) = taking_part(doc, &BTreeSet::from([track]), what, &place);
        let rows = all.iter().map(|&i| match place(&doc.tracks[i]) {
            Some(own) => doc.copy_curve(i, own.playlist(), range),
            None => Ok(None),
        });
        let rows = rows.collect::<Result<Vec<_>>>()?;
        if rows.iter().all(Option::is_none) {
            return Err("there is no automation in this lane to copy".into());
        }
        Ok(Self {
            frames: range.end - range.start,
            what,
            rows,
            lead: all.range(..track).count(),
        })
    }
    /// One after the other. A lone one is for all tracks, and a lone track gets
    /// the one of the lane.
    fn fit(&self, tracks: &BTreeSet<usize>) -> Result<Vec<(usize, Option<&Piece>)>> {
        let row = |n: usize| match (self.rows.len(), tracks.len()) {
            (a, b) if a == b => Some(n),
            (1, _) => Some(0),
            (_, 1) => Some(self.lead),
            _ => None,
        };
        let all = tracks.iter().enumerate();
        let all = all.map(|(n, &i)| Some((i, self.rows[row(n)?].as_ref())));
        let all = all.collect::<Option<Vec<_>>>();
        all.ok_or_else(|| "the tracks here do not match the copied ones".into())
    }
}

/// For another control of this track, with each value by how high it is in its lane.
fn exchanged(
    piece: &Piece,
    from: What,
    to: What,
    track: &Track,
) -> std::result::Result<Piece, &'static str> {
    let pan = |level| 1. - 2. * mix::throw(level);
    let level = |pan| mix::gain_at((1. - pan) / 2.);
    match to.is_spot() || from.is_spot() {
        true => (piece.exchanged(to.playlist(), track))
            .ok_or("the values of these two controls have another range or meaning"),
        false => (piece.turned(to.playlist(), pan, level))
            .ok_or("mutes and controls that move gradually cannot be exchanged"),
    }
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
    pub(super) fn chosen_points(&self) -> Result<(usize, What, Range<u64>)> {
        let span = self.span.as_ref();
        let own = self.chosen_lane().zip(span.map(tools::Span::range));
        let ((track, _, what), range) = own.ok_or("click in an automation lane first")?;
        Ok((track, what, range))
    }
    /// The tracks that an edit of this lane changes, and how many of the group
    /// stay as they are. Fails if the lane cannot be edited, or if any of them is
    /// being written.
    fn free_tracks(&self, track: usize, what: What) -> Result<(Vec<(usize, CurveOf)>, usize)> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if let Some(why) = held_by(doc, &self.riding, self.tape.live.is_some(), track, what) {
            return Err(why.into());
        }
        let (mut all, left) = others(doc, track, what, false);
        all.insert(track);
        let own = |&i: &usize| Some((i, what.on(&doc.tracks[track], &doc.tracks[i])?.playlist()));
        Ok((all.iter().filter_map(own).collect(), left))
    }
    /// The end of the session, or behind the last point of this curve on the
    /// track and its group if that comes later.
    pub(super) fn points_end(&self, doc: &Session, track: usize, what: What) -> u64 {
        let place = |t: &Track| what.on(&doc.tracks[track], t);
        let (all, _) = taking_part(doc, &BTreeSet::from([track]), what, &place);
        let last = all.iter().map(|&i| {
            let own = place(&doc.tracks[i])?;
            doc.last_point(i, own.playlist())
        });
        let last = last.max().flatten();
        last.map_or(self.end, |f| self.end.max(f.saturating_add(1)))
    }
    fn copy_points(&mut self, cut: bool) -> Result<()> {
        let (track, what, range) = self.chosen_points()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let made = Points::copy(doc, track, what, &range)?;
        let name = what.name(&doc.tracks[track]);
        let done = if cut { "Cut" } else { "Copied" };
        let mut told = format!("{done} automation · {name}");
        if cut {
            let (all, left) = self.free_tracks(track, what)?;
            let mut next = doc.clone();
            let apart = next.clear_curves(&all, &range, true)?;
            self.put_curves(next)?;
            told += &lane_edit::apart(apart + left);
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
        let (all, left) = self.free_tracks(track, what)?;
        let mut next = self.doc.clone().ok_or("open a session")?;
        let apart = next.clear_curves(&all, &range, false)?;
        let name = what.name(&next.tracks[track]);
        self.status = match self.put_curves(next)? {
            true => format!("Automation points deleted · {name}"),
            // The other side of a pan still has points here.
            false => "No automation to change in the selection".into(),
        };
        self.status += &lane_edit::apart(apart + left);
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
        // Its own place is known, as it is where it came from.
        self.lay_points(&made, &BTreeSet::from([track]), Some(what), &to, done)
    }
    /// On the same curve of the tracks that are selected, whatever lane is.
    fn paste_points(&mut self, fill: bool) -> Result<()> {
        let held = self.held_points()?.clone();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let tracks = match &self.span {
            Some(span) => span.tracks(),
            None => {
                let own = self.selection.map(|s| s.0).or(self.paste_target);
                let own = own.ok_or("click the target track first")?;
                own..=own
            }
        };
        let range = match fill {
            true if !self.ranged() => return Err("select a range to fill first".into()),
            true => self.paste_place(),
            false => self.pasted(&held)?,
        };
        let count = doc.tracks.len();
        let tracks = tracks.filter(|&i| i < count && board::seen(doc, i));
        let tracks = tracks.collect::<BTreeSet<_>>();
        if tracks.is_empty() {
            return Err("this track is hidden. Show it first.".into());
        }
        self.lay_points(&held, &tracks, None, &range, "Pasted automation")
    }
    /// Where these points go, by the cursor or the selection.
    fn pasted(&self, held: &Points) -> Result<Range<u64>> {
        let from = self.paste_place().start;
        let end = from.checked_add(held.frames);
        Ok(from..end.ok_or("paste exceeds the timeline")?)
    }
    /// In the lane that is selected, whatever it was copied from.
    fn paste_in_lane(&mut self) -> Result<()> {
        let held = self.held_points()?.clone();
        let (track, what, _) = self.chosen_points()?;
        let (tracks, range) = (BTreeSet::from([track]), self.pasted(&held)?);
        self.lay_points(&held, &tracks, Some(what), &range, "Pasted automation")
    }
    /// Puts it on these tracks and their groups, into this curve if one is given
    /// and otherwise into the same one that it came from. Those of a group that
    /// it cannot go to stay as they are and are told of. If one of `tracks` is
    /// among these, nothing changes at all.
    fn lay_points(
        &mut self,
        new: &Points,
        tracks: &BTreeSet<usize>,
        into: Option<What>,
        range: &Range<u64>,
        done: &str,
    ) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        // All rows are of the same control.
        let any = new.rows.iter().flatten().next();
        let lead = tracks.first().map(|&i| &doc.tracks[i]);
        let place = |t: &Track| match into {
            Some(what) => what.on(lead?, t),
            None => any?.place(t).map(What::from),
        };
        let (all, mut apart) = taking_part(doc, tracks, into.unwrap_or(new.what), &place);
        if tracks.is_disjoint(&all) {
            return Err("the track here does not have the control that was copied".into());
        }
        let mut rows = Vec::new();
        for (i, piece) in new.fit(&all)? {
            let Some(piece) = piece else {
                // It had no automation to copy.
                apart += 1;
                continue;
            };
            let track = &doc.tracks[i];
            // A control of our own plug-ins is enabled by what is pasted.
            let own = match into {
                Some(_) => place(track),
                None => piece.place(track).map(What::from),
            };
            let own = own.filter(|what| what.has_lane(track) || what.is_plugin());
            // Into another control it goes if the values mean the same there.
            let fits = own
                .filter(|_| into.is_some())
                .map(|what| exchanged(piece, new.what, what, track).map(|piece| (what, piece)));
            let (own, piece) = match fits {
                Some(Ok((what, piece))) => (Some(what), Cow::Owned(piece)),
                Some(Err(why)) if tracks.contains(&i) => return Err(why.into()),
                Some(Err(_)) => {
                    apart += 1;
                    continue;
                }
                None => (own, Cow::Borrowed(piece)),
            };
            let why = match own {
                None if new.what.is_plugin() => Some(format!(
                    "{} has no such plug-in here, or the control is not enabled for automation",
                    track.name
                )),
                None => Some(format!("what was copied does not fit {}", track.name)),
                Some(_) if track.frozen.is_some() => Some(lane_edit::FROZEN.into()),
                Some(_) => None,
            };
            match (why, own) {
                (Some(why), _) if tracks.contains(&i) => return Err(why.into()),
                (None, Some(what)) if self.riding.is_written_by_hand(i, what) => {
                    return Err(lane_edit::TAKEN.into());
                }
                (None, Some(what)) => rows.push((i, what, piece)),
                _ => apart += 1,
            }
        }
        // A slot of one track means nothing on another, so these two stay together.
        let own = rows.iter().find(|r| tracks.contains(&r.0));
        let own = own.map(|r| (r.0, r.1));
        let any = own.or(rows.first().map(|r| (r.0, r.1)));
        let (first, what) = any.ok_or("there is nothing to paste on this track")?;
        let name = what.name(&doc.tracks[first]);
        let rows = rows.iter().map(|r| (r.0, r.1.playlist(), &*r.2));
        let mut next = doc.clone();
        next.paste_curves(&rows.collect::<Vec<_>>(), range)?;
        self.put_curves(next)?;
        // Without a row of its own the lane that is selected still tells where
        // copies of it or a paste into it went. Any other paste changed nothing
        // there.
        let lane = self.chosen_lane().map(|l| (l.0, l.2));
        let lane = lane.filter(|l| into == Some(l.1));
        if let Some((track, what)) = own.or(lane) {
            self.show_laid(track, what, range)?;
        }
        self.status = format!("{done} · {name}{}", lane_edit::apart(apart));
        Ok(())
    }
    /// Selects what was pasted into this curve of this track, if a lane was
    /// selected and one shows it. A range on the track itself stays there.
    fn show_laid(&mut self, track: usize, what: What, at: &Range<u64>) -> Result<()> {
        let Some((own, lane, shows)) = self.chosen_lane() else {
            return Ok(());
        };
        let same = (own, shows) == (track, what);
        let lane = same.then_some(lane);
        let lane = lane.or_else(|| self.auto_lanes.id(track, what));
        // All of it, also behind the end of the session.
        match lane.filter(|_| at.start < self.end) {
            Some(lane) => self.mark(tools::Span::over(track..=track, at).in_lane(Some(lane))),
            None => Ok(()),
        }
    }
}
impl What {
    pub fn playlist(self) -> CurveOf {
        match (self, self.knob()) {
            (_, Some(knob)) => CurveOf::Control(knob),
            (Self::SendMute(n), None) => CurveOf::SendMute(n),
            (Self::Plugin(slot, place), None) => CurveOf::Plugin(slot, place),
            (Self::Room(place, axis), None) => CurveOf::Room(place, axis),
            (_, None) => CurveOf::Mute,
        }
    }
}
impl From<CurveOf> for What {
    fn from(curve: CurveOf) -> Self {
        match curve {
            CurveOf::Control(knob) => Self::of(knob),
            CurveOf::Mute => Self::Mute,
            CurveOf::SendMute(n) => Self::SendMute(n),
            CurveOf::Plugin(slot, place) => Self::Plugin(slot, place),
            CurveOf::Room(place, axis) => Self::Room(place, axis),
        }
    }
}

#[cfg(test)]
#[path = "lane_clip_tests.rs"]
mod tests;
