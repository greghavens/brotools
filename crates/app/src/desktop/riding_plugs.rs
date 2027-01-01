//! Controls of plug-ins that are moved while the session plays. Their points
//! hold where a control stands on its way, from zero to one. The player has the
//! points it was made with, so what was written since goes along by hand.
use super::*;
use brotools_engine::{
    PointEdit, Surround, edit_spots,
    plugins::{BYPASS, Insert, Param, Paths, Role, spec},
};

/// The place of the bypass, behind all controls.
pub(in crate::desktop) const BYPASSED: u8 = u8::MAX;

/// A control by its slot and by its place among the others.
fn param(track: &Track, slot: u8, place: u8) -> Option<(&Insert, Option<&'static Param>)> {
    let insert = track.inserts.get(usize::from(slot))?;
    // Notes are changed before playback, where nothing can move.
    let known = spec(&insert.plugin).filter(|s| s.role != Role::Notes)?;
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
    /// Its points hold where it stands on its way.
    pub fn is_spot(self) -> bool {
        matches!(self, Self::Plugin(..) | Self::Room(..))
    }
    /// The surround panner that it belongs to.
    fn room(self, track: &Track) -> Option<(&Surround, Axis)> {
        let Self::Room(place, axis) = self else {
            return None;
        };
        let own = match place {
            None => &track.props.surround,
            Some(n) => &track.routing.sends.get(usize::from(n))?.surround,
        };
        Some((own.as_deref()?, axis))
    }
    fn room_mut(self, track: &mut Track) -> Option<(&mut Surround, Axis)> {
        let Self::Room(place, axis) = self else {
            return None;
        };
        let own = match place {
            None => &mut track.props.surround,
            Some(n) => &mut track.routing.sends.get_mut(usize::from(n))?.surround,
        };
        Some((own.as_deref_mut()?, axis))
    }
    pub fn is_plugin(self) -> bool {
        matches!(self, Self::Plugin(..))
    }
    fn plug(self, track: &Track) -> Option<(&Insert, Option<&'static Param>)> {
        match self {
            Self::Plugin(slot, place) => param(track, slot, place),
            _ => None,
        }
    }
    /// The same control after an edit of the session, on the track `i` until then.
    pub(in crate::desktop) fn moved(
        self,
        trail: Option<&plugins::Trail>,
        i: usize,
        old: &Track,
        new: &Track,
    ) -> Option<Self> {
        let (Self::Plugin(slot, place), Some(trail)) = (self, trail) else {
            return self.after(old, new);
        };
        let (_, to) = trail.insert(i, slot.into())?;
        let same = old.inserts.get(usize::from(slot))?.plugin == new.inserts.get(to)?.plugin;
        let own = Self::Plugin(u8::try_from(to).ok()?, place);
        (same && own.plug_line(new).is_some()).then_some(own)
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
        match self {
            Self::Room(_, Axis::Front) => return tracks::pan_text(1. - 2. * spot),
            Self::Room(_, Axis::Depth) => return format!("{:.0} %", 200. * spot - 100.),
            Self::Room(..) => return format!("{:.0} %", 100. * spot),
            _ => {}
        }
        match self.plug(track) {
            Some((_, Some(p))) => faces::written(p, p.at(spot)),
            Some((_, None)) if spot > 0.5 => "bypassed".into(),
            _ => "on".into(),
        }
    }
    pub(super) fn plug_line(self, track: &Track) -> Option<Line> {
        if let Some((own, axis)) = self.room(track) {
            return Some(Line::Spot(Spots {
                rest: own.spot(axis),
                points: own.line(axis),
                switch: false,
            }));
        }
        let (insert, p) = self.plug(track)?;
        let points = insert.moves.get(id_of(p))?.clone();
        Some(Line::Spot(Spots {
            rest: self.plug_rest(track)?,
            points,
            switch: is_switch(p),
        }))
    }
    pub(super) fn plug_rest(self, track: &Track) -> Option<f32> {
        if let Some((own, axis)) = self.room(track) {
            return Some(own.spot(axis));
        }
        let (insert, p) = self.plug(track)?;
        Some(match p {
            Some(p) => p.spot(insert.value(p)),
            None => f32::from(u8::from(insert.bypass)),
        })
    }
    pub(super) fn plug_set(self, track: &mut Track, spot: f32) {
        if let Some((own, axis)) = self.room_mut(track) {
            return own.set_spot(axis, spot);
        }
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
        if let Some((own, axis)) = self.room_mut(track) {
            return own.set_line(axis, points);
        }
        let (Self::Plugin(slot, _), Some((_, p))) = (self, self.plug(track)) else {
            return;
        };
        let insert = &mut track.inserts[usize::from(slot)];
        insert.moves.insert(id_of(p).into(), points);
    }
    /// Whether this control has a point at exactly this frame.
    pub(in crate::desktop) fn has_plug_point(self, track: &Track, frame: u64) -> bool {
        let line = self.plug_line(track);
        matches!(line, Some(Line::Spot(own)) if own.points.iter().any(|p| p.frame == frame))
    }
    /// Changes the points of a control as a lane asks for it, on this track and on
    /// others that have the points. Each keeps its distance in value, and none goes
    /// further in time than all can. Returns how many of the others have no part.
    pub(in crate::desktop) fn edit_plugs(
        self,
        doc: &mut Session,
        lead: usize,
        others: &BTreeSet<usize>,
        edit: &PointEdit,
    ) -> Result<usize> {
        let own = |doc: &Session, i: usize| match self.plug_line(&doc.tracks[i]) {
            Some(Line::Spot(own)) => Some(own),
            _ => None,
        };
        let takes = |line: &Spots| match *edit {
            PointEdit::Move { from: frame, .. } | PointEdit::Remove { frame } => {
                line.points.iter().any(|p| p.frame == frame)
            }
            PointEdit::Nudge { from, to, .. } => {
                line.points.iter().any(|p| (from..=to).contains(&p.frame))
            }
            _ => true,
        };
        let first = own(doc, lead).ok_or("this track has no such control")?;
        let mut all = vec![(lead, first.clone())];
        for &i in others {
            let same = self.is_alike(&doc.tracks[lead], &doc.tracks[i]);
            let line = own(doc, i).filter(|line| same && takes(line));
            all.extend(line.map(|line| (i, line)));
        }
        let apart = others.len() + 1 - all.len();
        for (i, line) in &all {
            let own = match *edit {
                PointEdit::Move { from, to, at } => PointEdit::Move {
                    from,
                    to: all.iter().fold(to, |to, (_, line)| line.within(from, to)),
                    at: line.beside(&first, from, at),
                },
                PointEdit::Add {
                    frame,
                    at: Some(at),
                } => PointEdit::Add {
                    frame,
                    at: Some(line.beside(&first, frame, at)),
                },
                ref edit => edit.clone(),
            };
            let points = edit_spots(&line.points, line.rest, line.switch, &own)?;
            self.plug_give(&mut doc.tracks[*i], points);
        }
        Ok(apart)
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
    /// The value that goes with this one of the lead, as far off as they are.
    fn beside(&self, lead: &Self, frame: u64, at: f32) -> f32 {
        // The way first, so that none at all changes nothing.
        let way = at - lead.at(frame);
        (self.at(frame) + way).clamp(0., 1.)
    }
    /// How far the point that is here can go to that place.
    fn within(&self, from: u64, to: u64) -> u64 {
        let n = self.points.partition_point(|p| p.frame < from);
        let low = n.checked_sub(1).map_or(0, |n| self.points[n].frame + 1);
        let high = self.points.get(n + 1).map_or(u64::MAX, |p| p.frame - 1);
        to.clamp(low, high)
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
        // Only what is written now goes in steps, with the frame ahead of it.
        let new = ride.first().map_or(0, |f| f.0.saturating_sub(1));
        let new = new..=ride.last().map_or(0, |l| l.0);
        let tidy = |p: &GainPoint| GainPoint {
            gain: (p.gain * own).clamp(0., 1.),
            step: p.step || self.switch && new.contains(&p.frame),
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
    pub fn holds_plugins(&self) -> bool {
        self.holds.iter().any(|h| h.what.is_plugin())
    }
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
    pub fn insert_now(&self, doc: &Session, i: usize, slot: usize, at: u64) -> Insert {
        let track = &doc.tracks[i];
        let mut own = track.insert_heard(&track.inserts[slot]).into_owned();
        if track.inserts[slot].moves.is_empty() {
            return own;
        }
        let made = self.made.get(i).and_then(|t| t.get(slot));
        let mut out = track.clone();
        for (what, ..) in choices(track, slot).into_iter().filter(|c| c.2) {
            let Some((_, p)) = what.plug(track) else {
                continue;
            };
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
        own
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
    /// Turns a plug-in to these settings, as a hand on its window does. All that one
    /// gesture moves is one step.
    pub(in crate::desktop) fn turn_plugs(&mut self, i: usize, slot: usize, next: &Insert) {
        self.begin_gesture();
        let Some(doc) = &self.doc else { return };
        let now = &doc.tracks[i];
        let mut shown = now.clone();
        if let Some(own) = self.riding.insert_shown(doc, i, slot, self.cursor) {
            shown.inserts[slot] = own;
        }
        let all = turned(&shown, slot, next);
        // What is enabled goes the way of a fader, and the rest is set.
        let mut rest = next.clone();
        for (what, _, on) in choices(now, slot) {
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
        if rest != now.inserts[slot] {
            self.edit_insert(i, slot, rest);
        }
        for &(what, spot) in &all {
            if let Err(e) = self.turn_control(i, what, spot) {
                self.status = format!("Error · {e}");
            }
        }
        if !all.is_empty() {
            self.update_inserts();
            self.mix();
        }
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
