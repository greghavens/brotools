//! Controls of plug-ins that are moved while the session plays. Their points
//! hold where a control stands on its way, from zero to one. The player has the
//! points it was made with, so what was written since goes along by hand.
use super::*;
use brotools_engine::{
    PointEdit, Surround, edit_spots,
    plugins::{BYPASS, Control, Insert, Param, Paths, Role, spec},
};

/// The place of the bypass, behind all controls.
pub(in crate::desktop) const BYPASSED: u32 = brotools_engine::BYPASS_PLACE;

#[derive(Clone, Copy)]
enum Own<'a> {
    Bypass,
    Ours(&'static Param),
    /// One of a plug-in of others that is enabled for automation, with its id.
    Theirs(u32, &'a Control),
}
impl Own<'_> {
    fn id(self) -> String {
        match self {
            Self::Bypass => BYPASS.into(),
            Self::Ours(p) => p.id.into(),
            Self::Theirs(id, _) => id.to_string(),
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Bypass => "Bypass",
            Self::Ours(p) => p.name,
            Self::Theirs(_, c) => &c.name,
        }
    }
    /// Whether it goes from one of its places to the next, with nothing between.
    fn is_switch(self) -> bool {
        match self {
            Self::Bypass => true,
            Self::Ours(p) => !p.choices.is_empty(),
            Self::Theirs(_, c) => c.steps,
        }
    }
}
/// A control by its slot and by its place among the others.
fn param(track: &Track, slot: u8, place: u32) -> Option<(&Insert, Own<'_>)> {
    let insert = track.inserts.get(usize::from(slot))?;
    if let Some(own) = &insert.foreign {
        return match place {
            BYPASSED => Some((insert, Own::Bypass)),
            id => Some((insert, Own::Theirs(id, own.automated.get(&id)?))),
        };
    }
    // Notes are changed before playback, where nothing can move.
    let known = spec(&insert.plugin).filter(|s| s.role != Role::Notes)?;
    match place {
        BYPASSED => Some((insert, Own::Bypass)),
        n => {
            let p = known.params.get(n as usize).filter(|p| p.moves())?;
            Some((insert, Own::Ours(p)))
        }
    }
}
/// What can be automated of a plug-in of others as it is open now.
pub(in crate::desktop) fn offers(knob: &brotools_hosting::wire::Knob) -> bool {
    knob.kind.automated && !knob.kind.shows && !knob.kind.hidden
}
/// The same as `choices`, and of a plug-in of others with those that are not enabled yet.
pub(in crate::desktop) fn all_choices(
    track: &Track,
    slot: usize,
    knobs: Option<&[brotools_hosting::wire::Knob]>,
) -> Vec<(What, String, bool)> {
    let mut all = choices(track, slot);
    let Ok(own) = u8::try_from(slot) else {
        return all;
    };
    let knobs = knobs.into_iter().flatten().filter(|k| offers(k));
    let knobs = knobs.map(|k| {
        let what = What::Plugin(own, k.id);
        let name = match k.group.is_empty() {
            true => k.name.clone(),
            false => format!("{} · {}", k.group, k.name),
        };
        (what, name, all.iter().any(|c| c.0 == what))
    });
    let knobs = knobs.collect::<Vec<_>>();
    all.retain(|c| !knobs.iter().any(|k| k.0 == c.0));
    knobs.into_iter().chain(all).collect()
}
/// The controls that this plug-in can have written, with their places. Of a plug-in of
/// others that are those that are enabled.
pub(in crate::desktop) fn choices(track: &Track, slot: usize) -> Vec<(What, String, bool)> {
    let Ok(slot) = u8::try_from(slot) else {
        return vec![];
    };
    let known = track.inserts.get(usize::from(slot));
    let ours = known.and_then(|i| spec(&i.plugin));
    let ours = 0..ours.map_or(0, |s| s.params.len() as u32);
    let theirs = known.and_then(|i| i.foreign.as_ref());
    let theirs = theirs.into_iter().flat_map(|f| f.automated.keys().copied());
    let all = ours.chain(theirs).chain([BYPASSED]);
    let all = all.filter_map(|n| {
        let (insert, p) = param(track, slot, n)?;
        let on = insert.moves.contains_key(&p.id());
        Some((What::Plugin(slot, n), p.name().to_owned(), on))
    });
    all.collect()
}
/// The control that a hand turned between these two, if it was one.
pub(in crate::desktop) fn turned(track: &Track, slot: usize, next: &Insert) -> Vec<(What, f32)> {
    let all = choices(track, slot).into_iter().filter(|c| c.2);
    let all = all.filter_map(|(what, ..)| {
        let mut other = track.clone();
        other.inserts[slot] = next.clone();
        let to = what.plug_rest(&other)?;
        (what.plug_rest(track) != Some(to)).then_some((what, to))
    });
    all.collect()
}
impl What {
    /// Its points hold where it stands on its way.
    pub fn is_spot(self) -> bool {
        matches!(self, Self::Plugin(..) | Self::Room(..))
    }
    /// The surround panner that it belongs to.
    pub(in crate::desktop) fn room(self, track: &Track) -> Option<(&Surround, Axis)> {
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
    fn plug(self, track: &Track) -> Option<(&Insert, Own<'_>)> {
        match self {
            Self::Plugin(slot, place) => param(track, slot, place),
            _ => None,
        }
    }
    /// A lane belongs to the control, wherever the window shows it.
    pub(in crate::desktop) fn suspended(self, track: &Track) -> bool {
        if let Some((room, axis)) = self.room(track) {
            return room.suspended.contains(&axis);
        }
        if let Some((insert, p)) = self.plug(track) {
            return !insert.suspended.is_empty() && insert.suspended.contains(&p.id());
        }
        let mut state = match self.slot() {
            Some(slot) => match track.routing.sends.get(slot) {
                Some(send) => send.suspended,
                None => return false,
            },
            None => track.suspended(),
        };
        self.flag(&mut state).is_some_and(|flag| *flag)
    }
    fn flag(self, state: &mut brotools_engine::Suspended) -> Option<&mut bool> {
        match self {
            Self::Volume | Self::Send(_) => Some(&mut state.volume),
            Self::Mute | Self::SendMute(_) => Some(&mut state.mute),
            Self::Pan(PanSide::Left) | Self::SendPan(_, PanSide::Left) => Some(&mut state.left),
            Self::Pan(PanSide::Right) | Self::SendPan(_, PanSide::Right) => Some(&mut state.right),
            _ => None,
        }
    }
    pub(in crate::desktop) fn set_suspended(self, track: &mut Track, on: bool) {
        if let Some((room, axis)) = self.room_mut(track) {
            if on {
                room.suspended.insert(axis);
            } else {
                room.suspended.remove(&axis);
            }
        } else if let Self::Plugin(slot, _) = self {
            let Some((_, p)) = self.plug(track) else {
                return;
            };
            let id = p.id();
            let paused = &mut track.inserts[usize::from(slot)].suspended;
            if on {
                paused.insert(id);
            } else {
                paused.remove(&id);
            }
        } else {
            let state = match self.slot() {
                None => &mut track.props.automation.suspended,
                Some(slot) => &mut track.routing.sends[slot].suspended,
            };
            if let Some(flag) = self.flag(state) {
                *flag = on;
            }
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
        let same = old.inserts.get(usize::from(slot))?.kind() == new.inserts.get(to)?.kind();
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
        let own = |t: &Track| Some(t.inserts.get(usize::from(slot))?.kind());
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
        let (slot, name) = (tracks::letter(slot.into()), p.name());
        format!("{slot} {} {name}", insert.title())
    }
    pub(super) fn plug_reads(self, track: &Track, spot: f32) -> String {
        match self {
            Self::Room(_, Axis::Object) => {
                return if spot >= 0.5 { "Object" } else { "Bus" }.into();
            }
            Self::Room(_, Axis::Yaw | Axis::Roll | Axis::Pitch) => {
                return format!("{:.0}°", 360. * spot - 180.);
            }
            Self::Room(_, Axis::Front) => return tracks::pan_text(1. - 2. * spot),
            Self::Room(_, a) if a == Axis::Depth || a.channel_offset() => {
                return format!("{:.0} %", 200. * spot - 100.);
            }
            Self::Room(..) => return format!("{:.0} %", 100. * spot),
            _ => {}
        }
        match self.plug(track) {
            Some((_, Own::Ours(p))) => faces::written(p, p.at(spot)),
            Some((_, Own::Theirs(_, c))) => c.reads(spot),
            Some((_, Own::Bypass)) if spot > 0.5 => "bypassed".into(),
            _ => "on".into(),
        }
    }
    pub(super) fn plug_line(self, track: &Track) -> Option<Line> {
        if let Some((own, axis)) = self.room(track) {
            return Some(Line::Spot(Spots {
                rest: own.spot(axis),
                points: own.line(axis),
                switch: axis == Axis::Object,
            }));
        }
        let (insert, p) = self.plug(track)?;
        let points = insert.moves.get(&p.id())?.clone();
        // Nobody may know yet where it rests, and its points are there all the same.
        let first = points.first().map_or(0.5, |p| p.gain);
        Some(Line::Spot(Spots {
            rest: self.plug_rest(track).unwrap_or(first),
            points,
            switch: p.is_switch(),
        }))
    }
    pub(super) fn plug_rest(self, track: &Track) -> Option<f32> {
        if let Some((own, axis)) = self.room(track) {
            return Some(own.spot(axis));
        }
        let (insert, p) = self.plug(track)?;
        Some(match p {
            Own::Ours(p) => p.spot(insert.value(p)),
            Own::Theirs(id, c) => c.spot(insert.foreign.as_ref()?.values.get(id)?),
            Own::Bypass => f32::from(u8::from(insert.bypass)),
        })
    }
    pub(super) fn plug_set(self, track: &mut Track, spot: f32) {
        if let Some((own, axis)) = self.room_mut(track) {
            return own.set_spot(axis, spot);
        }
        let (Self::Plugin(slot, _), Some((_, p))) = (self, self.plug(track)) else {
            return;
        };
        // One that is there already does not move by what the points round off.
        let there = self.plug_rest(track) == Some(spot);
        let to = match p {
            Own::Theirs(id, c) => Some((id, c.at(spot))),
            Own::Ours(_) | Own::Bypass => None,
        };
        let ours = match p {
            Own::Ours(p) => Some(p),
            _ => None,
        };
        let insert = &mut track.inserts[usize::from(slot)];
        match (to, ours) {
            (Some((id, value)), _) => {
                if let Some(own) = insert.foreign.as_mut().filter(|_| !there) {
                    own.values.insert(id, value);
                }
            }
            (None, Some(p)) => insert.set(p, p.at(spot)),
            (None, None) => insert.bypass = spot > 0.5,
        }
    }
    pub(super) fn plug_give(self, track: &mut Track, points: Points) {
        if let Some((own, axis)) = self.room_mut(track) {
            return own.set_line(axis, points);
        }
        let (Self::Plugin(slot, _), Some((_, p))) = (self, self.plug(track)) else {
            return;
        };
        let id = p.id();
        let insert = &mut track.inserts[usize::from(slot)];
        insert.moves.insert(id, points);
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
        let own = |doc: &Session, i: usize| {
            let what = self.on(&doc.tracks[lead], &doc.tracks[i])?;
            match what.plug_line(&doc.tracks[i]) {
                Some(Line::Spot(own)) => Some((what, own)),
                _ => None,
            }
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
        let (_, first) = own(doc, lead).ok_or("this track has no such control")?;
        let mut all = vec![(lead, self, first.clone())];
        for &i in others {
            let line = own(doc, i).filter(|(_, line)| takes(line));
            all.extend(line.map(|(what, line)| (i, what, line)));
        }
        let apart = others.len() + 1 - all.len();
        for (i, what, line) in &all {
            let own = match *edit {
                PointEdit::Move { from, to, at } => PointEdit::Move {
                    from,
                    to: all.iter().fold(to, |to, (.., line)| line.within(from, to)),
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
            what.plug_give(&mut doc.tracks[*i], points);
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
            pairs.any(|(insert, known)| {
                if insert.suspended.is_empty() {
                    return insert.is_ridden() && insert.moves != *known;
                }
                // The player has empty paths for suspended controls. Compare
                // the paths it actually reads without cloning the plug-in.
                insert.moves.iter().any(|(id, points)| {
                    !points.is_empty()
                        && !insert.suspended.contains(id)
                        && known.get(id) != Some(points)
                })
            })
        };
        self.memory.sounds()
            || self.holds.iter().any(held)
            || doc.tracks.iter().zip(&self.made).any(differs)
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
            let id = &p.id();
            let Some(Line::Spot(line)) = self.line(doc, i, what) else {
                continue;
            };
            let known = made
                .and_then(|m| m.get(id))
                .is_some_and(|m| *m == line.points);
            let spot = match self
                .audition(doc, i, what)
                .or_else(|| self.open(i, what).map(|h| h.level))
            {
                Some(At::Spot(spot)) => spot,
                _ if known || track.is_automation_off() || what.suspended(track) => continue,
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
        self.apply_plug_choices(i, all.iter().map(|&what| (what, on)))
    }
    pub(in crate::desktop) fn apply_plug_choices(
        &mut self,
        i: usize,
        changes: impl IntoIterator<Item = (What, bool)>,
    ) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.advance();
        self.commit_pending_mix();
        let mut next = self.doc.clone().ok_or("open a session")?;
        let track = next.tracks.get_mut(i).ok_or("the track has closed")?;
        for (what, on) in changes {
            let What::Plugin(slot, place) = what else {
                continue;
            };
            if what.is_frozen(track) {
                return Err(lane_edit::FROZEN.into());
            }
            let Some(insert) = track.inserts.get_mut(usize::from(slot)) else {
                continue;
            };
            if let Some(own) = insert.foreign.as_mut().filter(|_| place != BYPASSED) {
                if !on {
                    // What plays is made anew with this, and begins where it rests.
                    own.automated.remove(&place);
                } else if !own.automated.contains_key(&place) {
                    let plugs = self.hosts.plugs().ok_or("the plug-in is not here")?;
                    let hosting = plugs.hosting(own.instance);
                    let knobs = hosting.ok_or("the plug-in is not open")?.knobs();
                    let knob = knobs.iter().find(|k| k.id == place && offers(k));
                    let knob = knob.ok_or("plug-in control no longer available")?;
                    let value = plugs.value(own, place).unwrap_or(knob.start);
                    own.values.found(place, knob.fits(value));
                    let [least, most] = knob.range();
                    let control = Control {
                        name: knob.name.clone(),
                        least,
                        most,
                        steps: knob.kind.steps,
                        unit: knob.words.unit.clone(),
                        names: (knob.words.names.iter())
                            .map(|(value, name)| (value.to_string(), name.clone()))
                            .collect(),
                    };
                    own.automated.insert(place, control);
                }
                let id = place.to_string();
                match on {
                    true => _ = insert.moves.entry(id).or_default(),
                    false => {
                        insert.suspended.remove(&id);
                        insert.moves.remove(&id);
                    }
                }
                continue;
            }
            let Some((_, p)) = what.plug(track) else {
                continue;
            };
            let id = p.id();
            let insert = &mut track.inserts[usize::from(slot)];
            let moves = &mut insert.moves;
            match on {
                true => _ = moves.entry(id).or_default(),
                false => {
                    insert.suspended.remove(&id);
                    moves.remove(&id);
                }
            }
        }
        if self.put_curves(next)? {
            self.status = "Plug-in automation updated".into();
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
                Own::Bypass => rest.bypass = insert.bypass,
                // Below, all at once.
                Own::Theirs(..) => {}
                Own::Ours(p) => match insert.params.get(p.id) {
                    Some(&value) => drop(rest.params.insert(p.id.into(), value)),
                    None => drop(rest.params.remove(p.id)),
                },
            }
        }
        rest.moves.clone_from(&now.inserts[slot].moves);
        if let (Some(rest), Some(own)) = (&mut rest.foreign, &now.inserts[slot].foreign) {
            // In the order in which they were set, which counts for them.
            let set = std::mem::replace(&mut rest.values, own.values.clone());
            for &(id, value) in set.all() {
                // A hand can tell where one rests of which nobody knew that.
                let there = own.values.get(id);
                let known = own.automated.contains_key(&id) && there.is_some();
                if !known && there != Some(value) {
                    rest.values.insert(id, value);
                }
            }
        }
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
