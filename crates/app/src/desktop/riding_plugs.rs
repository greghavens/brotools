//! Controls of plug-ins that are moved while the session plays. Their points
//! hold where a control stands on its way, from zero to one. The player has the
//! points it was made with, so what was written since goes along by hand.
use super::*;
use brotools_engine::{
    GainPoint, PointEdit,
    plugins::{BYPASS, Insert, Param, Paths, spec},
};

/// The place of the bypass, behind all controls.
pub(in crate::desktop) const BYPASSED: u8 = u8::MAX;

/// A control by its slot and by its place among the others.
fn param(track: &Track, slot: u8, place: u8) -> Option<(&Insert, Option<&'static Param>)> {
    let insert = track.inserts.get(usize::from(slot))?;
    let known = spec(&insert.plugin)?;
    match place {
        BYPASSED => Some((insert, None)),
        n => {
            let p = known.params.get(usize::from(n)).filter(|p| p.moves())?;
            Some((insert, Some(p)))
        }
    }
}
fn id_of(p: Option<&'static Param>) -> &'static str {
    p.map_or(BYPASS, |p| p.id)
}
/// Whether it goes from one of its places to the next, with nothing between.
fn is_switch(p: Option<&Param>) -> bool {
    p.is_none_or(|p| !p.choices.is_empty())
}
/// The controls that this plug-in can have written, with their places.
pub(in crate::desktop) fn choices(track: &Track, slot: usize) -> Vec<(What, &'static str, bool)> {
    let Ok(slot) = u8::try_from(slot) else {
        return vec![];
    };
    let all = (0..BYPASSED).chain([BYPASSED]);
    let known = track.inserts.get(usize::from(slot));
    let count = known
        .and_then(|i| spec(&i.plugin))
        .map_or(0, |s| s.params.len());
    let all = all.filter(|&n| n == BYPASSED || usize::from(n) < count);
    let all = all.filter_map(|n| {
        let (insert, p) = param(track, slot, n)?;
        let on = insert.moves.contains_key(id_of(p));
        Some((What::Plugin(slot, n), p.map_or("Bypass", |p| p.name), on))
    });
    all.collect()
}
/// The control that a hand turned between these two, if it was one.
pub(in crate::desktop) fn turned(track: &Track, slot: usize, next: &Insert) -> Vec<(What, f32)> {
    let all = choices(track, slot).into_iter().filter(|c| c.2);
    let all = all.filter_map(|(what, ..)| {
        let mut other = track.clone();
        other.inserts[slot] = next.clone();
        let (a, b) = (what.plug_rest(track)?, what.plug_rest(&other)?);
        (a != b).then_some((what, b))
    });
    all.collect()
}
impl What {
    pub fn is_plugin(self) -> bool {
        matches!(self, Self::Plugin(..))
    }
    fn plug(self, track: &Track) -> Option<(&Insert, Option<&'static Param>)> {
        match self {
            Self::Plugin(slot, place) => param(track, slot, place),
            _ => None,
        }
    }
    /// Those that are enabled for automation, which their points tell.
    pub(super) fn plugs(track: &Track) -> impl Iterator<Item = Self> + '_ {
        let all = (0..track.inserts.len()).flat_map(|n| choices(track, n));
        all.filter(|c| c.2).map(|c| c.0)
    }
    /// It is the same control of the same plug-in on both.
    pub(in crate::desktop) fn is_alike(self, a: &Track, b: &Track) -> bool {
        let Self::Plugin(slot, _) = self else {
            return true;
        };
        let own = |t: &Track| Some(t.inserts.get(usize::from(slot))?.plugin.clone());
        own(a).is_some() && own(a) == own(b)
    }
    /// Frozen audio has what its plug-ins did.
    pub(in crate::desktop) fn is_frozen(self, track: &Track) -> bool {
        matches!(self, Self::Plugin(slot, _) if track.holds_insert(slot.into()))
    }
    pub(super) fn plug_name(self, track: &Track) -> String {
        let (Self::Plugin(slot, _), Some((insert, p))) = (self, self.plug(track)) else {
            return String::new();
        };
        let name = p.map_or("Bypass", |p| p.name);
        format!("{} {} {name}", tracks::letter(slot.into()), insert.title())
    }
    pub(super) fn plug_reads(self, track: &Track, spot: f32) -> String {
        match self.plug(track) {
            Some((_, Some(p))) => faces::written(p, p.at(spot)),
            Some((_, None)) if spot > 0.5 => "bypassed".into(),
            _ => "on".into(),
        }
    }
    pub(super) fn plug_line(self, track: &Track) -> Option<Line> {
        let (insert, p) = self.plug(track)?;
        let points = insert.moves.get(id_of(p))?.clone();
        Some(Line::Spot(Spots {
            rest: self.plug_rest(track)?,
            points,
            switch: is_switch(p),
        }))
    }
    pub(super) fn plug_rest(self, track: &Track) -> Option<f32> {
        let (insert, p) = self.plug(track)?;
        Some(match p {
            Some(p) => p.spot(insert.value(p)),
            None => f32::from(u8::from(insert.bypass)),
        })
    }
    pub(super) fn plug_set(self, track: &mut Track, spot: f32) {
        let (Self::Plugin(slot, _), Some((_, p))) = (self, self.plug(track)) else {
            return;
        };
        let insert = &mut track.inserts[usize::from(slot)];
        match p {
            Some(p) => insert.set(p, p.at(spot)),
            None => insert.bypass = spot > 0.5,
        }
    }
    pub(super) fn plug_give(self, track: &mut Track, points: Points) {
        let (Self::Plugin(slot, _), Some((_, p))) = (self, self.plug(track)) else {
            return;
        };
        let insert = &mut track.inserts[usize::from(slot)];
        insert.moves.insert(id_of(p).into(), points);
    }
    /// Changes the points of a control as a lane asks for it.
    pub(in crate::desktop) fn edit_plug(self, track: &mut Track, edit: &PointEdit) -> Result<()> {
        let gone = || "this automation point is gone";
        let line = self.plug_line(track);
        let Some(Line::Spot(own)) = line else {
            return Err("this track has no such control".into());
        };
        let mut all = own.points.to_vec();
        let find = |all: &[GainPoint], frame| all.iter().position(|p| p.frame == frame);
        let point = |frame, gain: f32| GainPoint {
            frame,
            gain: gain.clamp(0., 1.),
            step: own.switch,
        };
        let put = |all: &mut Vec<GainPoint>, new: GainPoint| {
            let n = all.partition_point(|p| p.frame < new.frame);
            if all.get(n).is_none_or(|p| p.frame != new.frame) {
                all.insert(n, new);
            }
        };
        match *edit {
            PointEdit::Add { frame, at } => {
                put(&mut all, point(frame, at.unwrap_or(own.at(frame))));
            }
            PointEdit::Move { from, to, at } => {
                let n = find(&all, from).ok_or_else(gone)?;
                let low = n.checked_sub(1).map_or(0, |k| all[k].frame + 1);
                let high = all.get(n + 1).map_or(u64::MAX - 1, |p| p.frame - 1);
                all[n].frame = to.clamp(low, high);
                all[n].gain = at.clamp(0., 1.);
            }
            PointEdit::Remove { frame } => {
                let n = find(&all, frame).ok_or_else(gone)?;
                all.remove(n);
            }
            PointEdit::Trim {
                ref range,
                by,
                anchors,
            } => {
                if range.is_empty() {
                    return Err("select a range to trim its automation".into());
                }
                let last = range.end - 1;
                let ends = [range.start, last].map(|f| point(f, own.at(f)));
                if anchors {
                    let before = range.start.checked_sub(1);
                    let edges = before.into_iter().chain([range.end]);
                    let edges = edges.map(|f| point(f, own.at(f))).collect::<Vec<_>>();
                    edges.into_iter().for_each(|p| put(&mut all, p));
                }
                ends.into_iter().for_each(|p| put(&mut all, p));
                for p in all.iter_mut().filter(|p| range.contains(&p.frame)) {
                    p.gain = (p.gain + by).clamp(0., 1.);
                }
            }
            PointEdit::Nudge { from, to, by } => {
                let (own, rest): (Vec<_>, Vec<_>) =
                    all.iter().partition(|p| (from..=to).contains(&p.frame));
                if own.is_empty() {
                    return Err("there are no automation points in the selection".into());
                }
                all = rest;
                let span = (all.partition_point(|p| p.frame < from), own.len());
                for mut p in own {
                    p.frame = p
                        .frame
                        .checked_add_signed(by)
                        .ok_or("it leaves the session")?;
                    let n = all.partition_point(|q| q.frame < p.frame);
                    let meets = all.get(n).is_some_and(|q| q.frame == p.frame);
                    if meets || !(span.0..=span.0 + span.1).contains(&n) {
                        return Err("another automation point is in the way".into());
                    }
                    all.insert(n, p);
                }
            }
        }
        self.plug_give(track, all.into());
        Ok(())
    }
}
/// A control of a plug-in with the points that move it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Spots {
    pub rest: f32,
    pub points: Points,
    pub switch: bool,
}
impl Spots {
    pub fn at(&self, frame: u64) -> f32 {
        match self.points.is_empty() {
            true => self.rest,
            false => level_at((1., &self.points), frame),
        }
    }
    pub fn write(&self, ride: &Ride, back: u64) -> Result<Self> {
        let first = [GainPoint {
            frame: 0,
            gain: self.rest,
            step: self.switch,
        }];
        let base = match self.points.is_empty() {
            true => first.to_vec().into(),
            false => self.points.clone(),
        };
        let back = if self.switch { 1 } else { back };
        let (own, points) = write(&(1., base), ride, back)?;
        let tidy = |p: &GainPoint| GainPoint {
            gain: (p.gain * own).clamp(0., 1.),
            step: p.step || self.switch,
            ..*p
        };
        Ok(Self {
            points: points.iter().map(tidy).collect(),
            ..self.clone()
        })
    }
}
/// The points that each plug-in of a player was made with.
pub(super) type Made = Vec<Vec<Paths>>;
pub(super) fn made(doc: &Session) -> Made {
    let own = |t: &Track| t.inserts.iter().map(|i| i.moves.clone()).collect();
    doc.tracks.iter().map(own).collect()
}
impl Riding {
    /// Whether the window has to lead some of them, as the player has other points.
    pub fn leads(&self, doc: &Session) -> bool {
        let held = |h: &Hold| h.what.is_plugin();
        let differs = |(track, made): (&Track, &Vec<Paths>)| {
            let mut pairs = track.inserts.iter().zip(made);
            pairs.any(|(i, m)| i.is_ridden() && i.moves != *m)
        };
        self.holds.iter().any(held) || doc.tracks.iter().zip(&self.made).any(differs)
    }
    /// A plug-in as the player should have it now. Controls whose points it does
    /// not know stand where they are at this frame.
    pub fn insert_now(&self, doc: &Session, i: usize, slot: usize, at: u64) -> Option<Insert> {
        let track = doc.tracks.get(i)?;
        let mut own = track.insert_heard(track.inserts.get(slot)?).into_owned();
        let made = self.made.get(i).and_then(|t| t.get(slot));
        let mut out = track.clone();
        for (what, ..) in choices(track, slot).into_iter().filter(|c| c.2) {
            let (_, p) = what.plug(track)?;
            let id = id_of(p);
            let Some(Line::Spot(line)) = self.line(doc, i, what) else {
                continue;
            };
            let known = made
                .and_then(|m| m.get(id))
                .is_some_and(|m| *m == line.points);
            let spot = match self.open(i, what).map(|h| h.level) {
                Some(At::Spot(spot)) => spot,
                _ if known || track.is_automation_off() => continue,
                _ => line.at(at),
            };
            out.inserts[slot] = own;
            what.plug_set(&mut out, spot);
            own = out.inserts[slot].clone();
            own.moves.remove(id);
        }
        Some(own)
    }
}
impl Studio {
    /// Has controls of a plug-in written by the modes, or none of these any more.
    /// Then their automation goes too.
    pub(in crate::desktop) fn enable_plugs(
        &mut self,
        i: usize,
        all: &[What],
        on: bool,
    ) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.advance();
        self.commit_pending_mix();
        let mut next = self.doc.clone().ok_or("open a session")?;
        let track = &mut next.tracks[i];
        for what in all {
            let (What::Plugin(slot, _), Some((insert, p))) = (*what, what.plug(track)) else {
                continue;
            };
            if what.is_frozen(track) {
                return Err(lane_edit::FROZEN.into());
            }
            let (slot, id) = (usize::from(slot), id_of(p));
            let known = insert.moves.contains_key(id);
            let moves = &mut track.inserts[slot].moves;
            if on && !known {
                moves.insert(id.into(), Default::default());
            } else if !on {
                moves.remove(id);
            }
        }
        if self.put_curves(next)? {
            let how = if on { "enabled" } else { "disabled" };
            self.status = format!("Plug-in automation {how}");
        }
        Ok(())
    }
    /// Turns controls of a plug-in that are enabled for automation, as a hand on
    /// them does. Returns the settings that are left to be set as before.
    pub(in crate::desktop) fn turn_plugs(
        &mut self,
        i: usize,
        slot: usize,
        next: &Insert,
    ) -> Insert {
        let mut rest = next.clone();
        let Some(doc) = &self.doc else { return rest };
        let mut shown = doc.tracks[i].clone();
        if let Some(own) = self.riding.insert_shown(doc, i, slot, self.cursor) {
            shown.inserts[slot] = own;
        }
        let was = doc.tracks[i].clone();
        let all = turned(&shown, slot, next);
        for &(what, spot) in &all {
            if let Err(e) = self.turn_control(i, what, spot) {
                self.status = format!("Error · {e}");
            }
        }
        if !all.is_empty() {
            self.update_inserts();
            self.mix();
        }
        // What is enabled is turned above, and is no part of the other settings.
        let now = self.doc.as_ref().map_or(&was, |d| &d.tracks[i]);
        for (what, _, on) in choices(&was, slot) {
            let (true, Some((insert, p))) = (on, what.plug(now)) else {
                continue;
            };
            match p {
                None => rest.bypass = insert.bypass,
                Some(p) => match insert.params.get(p.id) {
                    Some(&value) => drop(rest.params.insert(p.id.into(), value)),
                    None => drop(rest.params.remove(p.id)),
                },
            }
        }
        rest.moves.clone_from(&now.inserts[slot].moves);
        rest
    }
}
impl Riding {
    /// A plug-in with its controls where they show.
    pub fn insert_shown(&self, doc: &Session, i: usize, slot: usize, at: u64) -> Option<Insert> {
        let track = doc.tracks.get(i)?;
        let mut out = track.clone();
        for (what, _, on) in choices(track, slot) {
            if on
                && !track.is_automation_off()
                && let Some(At::Spot(spot)) = self.own(doc, i, what, at)
            {
                // Rounding it again would look like a hand.
                if what.plug_rest(&out) != Some(spot) {
                    what.plug_set(&mut out, spot);
                }
            }
        }
        out.inserts.get(slot).cloned()
    }
}

#[cfg(test)]
#[path = "plug_tests.rs"]
mod tests;
