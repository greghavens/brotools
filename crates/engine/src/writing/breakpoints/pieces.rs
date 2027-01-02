//! A stretch of a single curve: copied, cut out, deleted, or put in place of
//! another one. Values are those that are seen, with the fader, so a level is
//! the same on every track.
use super::*;
use crate::{
    Axis, Surround,
    plugins::{BYPASS, Insert, Role, spec},
    stretch::{FULL, MOST, Point},
};
use std::collections::{BTreeMap, btree_map::Entry};

/// One curve of a track, which an automation lane can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveOf {
    Control(Control),
    Mute,
    SendMute(u8),
    /// The control at this place of the plug-in in this slot, or the one with this id of a
    /// plug-in of others. The bypass is at `BYPASS_PLACE`.
    Plugin(u8, u32),
    /// A control of the surround panner of the track, or of the send in this slot.
    Room(Option<u8>, Axis),
}
/// Behind all controls of a plug-in.
pub const BYPASS_PLACE: u32 = u32::MAX;
impl CurveOf {
    /// The same control on a track that follows this one. That of a plug-in is found by
    /// its plug-in, which of those on the track it is, and its id.
    pub fn on(self, lead: &Track, track: &Track) -> Option<Self> {
        match self {
            Self::Plugin(..) => Home::of(lead, self)?.find(track),
            _ => Some(self),
        }
    }
}
impl From<Control> for CurveOf {
    fn from(control: Control) -> Self {
        Self::Control(control)
    }
}
impl CurveOf {
    /// That of the send it belongs to.
    pub fn slot(self) -> Option<usize> {
        match self {
            Self::Control(Control::Volume | Control::Left | Control::Right) | Self::Mute => None,
            Self::Control(Control::SendLevel(n) | Control::SendLeft(n) | Control::SendRight(n))
            | Self::SendMute(n) => Some(n.into()),
            Self::Plugin(..) => None,
            Self::Room(place, _) => place.map(usize::from),
        }
    }
    fn part(self) -> Part {
        match self {
            Self::Control(Control::Volume | Control::SendLevel(_)) => Part::Level,
            Self::Control(Control::Left | Control::SendLeft(_)) => Part::Side(PanSide::Left),
            Self::Control(Control::Right | Control::SendRight(_)) => Part::Side(PanSide::Right),
            Self::Mute | Self::SendMute(_) => Part::Mute,
            Self::Plugin(..) => Part::Plugin,
            Self::Room(_, axis) => Part::Room(axis),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Level,
    Side(PanSide),
    Mute,
    Plugin,
    Room(Axis),
}
/// What the values of a control mean that stands somewhere on its way. Only between two
/// that are alike in this they can be exchanged.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Scale {
    least: f64,
    most: f64,
    unit: String,
    log: bool,
    /// It goes from step to step, and which values of these have which names.
    pub steps: Option<BTreeMap<String, String>>,
}
/// A control of a plug-in by its place.
pub(super) struct Knob {
    pub id: String,
    pub rest: Option<f32>,
    pub scale: Scale,
}
pub(super) fn knob(insert: &Insert, place: u32) -> Option<Knob> {
    let id = match (&insert.foreign, place) {
        (_, BYPASS_PLACE) => {
            let scale = Scale {
                least: 0.,
                most: 1.,
                unit: BYPASS.into(),
                log: false,
                steps: Some(BTreeMap::new()),
            };
            return Some(Knob {
                id: BYPASS.into(),
                rest: insert.resting(BYPASS),
                scale,
            });
        }
        (Some(own), id) => {
            let c = own.automated.get(&id)?;
            let scale = Scale {
                least: c.least,
                most: c.most,
                unit: c.unit.clone(),
                log: false,
                steps: c.steps.then(|| c.names.clone()),
            };
            return Some(Knob {
                id: id.to_string(),
                rest: insert.resting(&id.to_string()),
                scale,
            });
        }
        (None, n) => n as usize,
    };
    // Notes are changed before playback, where nothing can move.
    let spec = spec(&insert.plugin).filter(|s| s.role != Role::Notes)?;
    let p = spec.params.get(id).filter(|p| p.moves())?;
    let names = p.choices.iter().enumerate();
    let names = names.map(|(n, name)| (n.to_string(), (*name).to_owned()));
    Some(Knob {
        id: p.id.into(),
        rest: insert.resting(p.id),
        scale: Scale {
            least: p.min.into(),
            most: p.max.into(),
            unit: p.unit.into(),
            log: p.log,
            steps: (!p.choices.is_empty()).then(|| names.collect()),
        },
    })
}
pub(super) fn surround(track: &Track, place: Option<u8>) -> Option<&Surround> {
    match place {
        None => track.props.surround.as_deref(),
        Some(n) => {
            let send = track.routing.sends.get(usize::from(n))?;
            send.surround.as_deref()
        }
    }
}
/// The curve that a piece was taken from, as another track can have it too.
#[derive(Clone, Debug, PartialEq)]
struct Home {
    part: Part,
    /// A pan with two sides.
    wide: bool,
    /// The bus of its send, and which of the sends there it is.
    send: Option<(String, usize)>,
    /// Its plug-in, which of those on the track it is, and the control.
    plug: Option<(String, usize, String)>,
    scale: Option<Scale>,
}
impl Home {
    fn of(track: &Track, curve: CurveOf) -> Option<Self> {
        let send = match curve.slot() {
            Some(n) => Some(track.routing.sends.get(n)?),
            None => None,
        };
        let pan = send.map_or(track.pan, |s| s.pan);
        let part = curve.part();
        let nth = |s: &Send| {
            let ahead = &track.routing.sends[..curve.slot().unwrap_or(0)];
            ahead.iter().filter(|o| o.bus == s.bus).count()
        };
        let (mut plug, mut scale) = (None, None);
        match curve {
            CurveOf::Plugin(slot, place) => {
                let insert = track.inserts.get(usize::from(slot))?;
                let own = knob(insert, place)?;
                let ahead = track.inserts[..usize::from(slot)].iter();
                let nth = ahead.filter(|i| i.kind() == insert.kind()).count();
                (plug, scale) = (Some((insert.kind(), nth, own.id)), Some(own.scale));
            }
            CurveOf::Room(place, axis) => {
                surround(track, place)?;
                scale = Some(Scale {
                    least: match axis {
                        Axis::Yaw | Axis::Roll | Axis::Pitch => -180.,
                        Axis::Front | Axis::Depth => -1.,
                        _ if axis.channel_offset() => -1.,
                        _ => 0.,
                    },
                    most: if matches!(axis, Axis::Yaw | Axis::Roll | Axis::Pitch) {
                        180.
                    } else {
                        1.
                    },
                    unit: if matches!(axis, Axis::Yaw | Axis::Roll | Axis::Pitch) {
                        "°".into()
                    } else {
                        String::new()
                    },
                    log: false,
                    steps: (axis == Axis::Object).then(BTreeMap::new),
                });
            }
            _ => {}
        }
        Some(Self {
            plug,
            scale,
            part,
            wide: matches!(part, Part::Side(_)) && pan?.right.is_some(),
            send: send.map(|s| (s.bus.clone(), nth(s))),
        })
    }
    /// The curve of the same kind on this track, if it has one.
    fn find(&self, track: &Track) -> Option<CurveOf> {
        let own = match &self.send {
            None => None,
            Some((bus, nth)) => {
                let all = track.routing.sends.iter().enumerate();
                let (n, _) = all.filter(|(_, s)| s.bus == *bus).nth(*nth)?;
                Some(u8::try_from(n).ok()?)
            }
        };
        let curve = match (self.part, own) {
            (Part::Level, None) => Control::Volume.into(),
            (Part::Level, Some(n)) => Control::SendLevel(n).into(),
            (Part::Side(PanSide::Left), None) => Control::Left.into(),
            (Part::Side(PanSide::Left), Some(n)) => Control::SendLeft(n).into(),
            (Part::Side(PanSide::Right), None) => Control::Right.into(),
            (Part::Side(PanSide::Right), Some(n)) => Control::SendRight(n).into(),
            (Part::Mute, None) => CurveOf::Mute,
            (Part::Mute, Some(n)) => CurveOf::SendMute(n),
            (Part::Room(axis), own) => CurveOf::Room(own, axis),
            (Part::Plugin, _) => {
                let (kind, nth, id) = self.plug.as_ref()?;
                let all = track.inserts.iter().enumerate();
                let (slot, insert) = all.filter(|(_, i)| i.kind() == *kind).nth(*nth)?;
                let place = match (&insert.foreign, id.as_str()) {
                    (_, BYPASS) => BYPASS_PLACE,
                    (Some(_), id) => id.parse().ok()?,
                    (None, id) => {
                        let all = spec(&insert.plugin)?.params.iter();
                        u32::try_from(all.take_while(|p| p.id != id).count()).ok()?
                    }
                };
                CurveOf::Plugin(u8::try_from(slot).ok()?, place)
            }
        };
        let mut home = Home::of(track, curve)?;
        // Another version of a plug-in can have given the same control another range.
        home.scale.clone_from(&self.scale);
        (home == *self).then_some(curve)
    }
}
/// A stretch of a curve, counted from its start.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    home: Home,
    frames: u64,
    points: Vec<Held>,
}
impl Piece {
    pub fn frames(&self) -> u64 {
        self.frames
    }
    /// The curve of the same kind on this track, if it has one.
    pub fn place(&self, track: &Track) -> Option<CurveOf> {
        self.home.find(track)
    }
    /// For another control of a plug-in or of a surround panner. None if its values mean
    /// something else.
    pub fn exchanged(&self, to: CurveOf, track: &Track) -> Option<Self> {
        let home = Home::of(track, to)?;
        let same = home.scale.is_some() && home.scale == self.home.scale;
        same.then(|| Self {
            home,
            ..self.clone()
        })
    }
    /// For a curve of any kind, with each value turned into one of that kind if
    /// it is another. None between a switch and what moves gradually.
    pub fn turned(
        &self,
        to: CurveOf,
        level_to_pan: impl Fn(f32) -> f32,
        pan_to_level: impl Fn(f32) -> f32,
    ) -> Option<Self> {
        let mut new = self.clone();
        new.home.part = to.part();
        let mut each = |turn: &dyn Fn(f32) -> f32| {
            for p in &mut new.points {
                p.0.1 = p.0.1.map(turn);
            }
        };
        match (self.home.part, to.part()) {
            (Part::Level, Part::Level)
            | (Part::Side(_), Part::Side(_))
            | (Part::Mute, Part::Mute) => {}
            (Part::Level, Part::Side(_)) => each(&level_to_pan),
            (Part::Side(_), Part::Level) => each(&pan_to_level),
            _ => return None,
        }
        Some(new)
    }
}
impl Point for Held {
    const FIELD: bool = false;
    fn frame(self) -> u64 {
        self.0.0
    }
    fn step(self) -> bool {
        self.1
    }
    fn spot(self) -> [f32; 2] {
        self.0.1
    }
    fn with(self, frame: u64, spot: [f32; 2], step: bool) -> Self {
        ((frame, spot), step)
    }
    fn slack(self, share: f64) -> f64 {
        share
    }
}
/// A point of one side of a pan.
#[derive(Clone, Copy)]
pub(super) struct Placed(pub Held);
impl Point for Placed {
    const FIELD: bool = true;
    fn frame(self) -> u64 {
        self.0.frame()
    }
    fn step(self) -> bool {
        self.0.step()
    }
    fn spot(self) -> [f32; 2] {
        self.0.spot()
    }
    fn with(self, frame: u64, spot: [f32; 2], step: bool) -> Self {
        Self(self.0.with(frame, spot, step))
    }
    fn slack(self, share: f64) -> f64 {
        share
    }
}
/// The points of a pan for an edit that has to keep its hard ends.
pub(super) fn placed(line: &[Held], edit: impl FnOnce(&[Placed]) -> Vec<Placed>) -> Vec<Held> {
    let line = line.iter().map(|&p| Placed(p)).collect::<Vec<_>>();
    edit(&line).into_iter().map(|p| p.0).collect()
}
impl Own {
    /// Its points with the values that are seen.
    fn seen(&self) -> Vec<Held> {
        match self {
            Self::Level((own, points)) => {
                let point = |p: &GainPoint| ((p.frame, [p.gain * own; 2]), p.step);
                points.iter().map(point).collect()
            }
            Self::Side(_, (_, points)) if points.is_empty() => vec![],
            Self::Side(side, path) => one_side(path, *side).unwrap_or_default(),
            Self::Switch((_, points), _) => {
                let on = |mute| f32::from(u8::from(mute));
                let point = |p: &MutePoint| ((p.frame, [on(p.mute); 2]), true);
                points.iter().map(point).collect()
            }
            Self::Spot(Spot { points, .. }) => {
                let point = |p: &GainPoint| ((p.frame, [p.gain; 2]), p.step);
                points.iter().map(point).collect()
            }
        }
    }
    /// With these seen values in place of what is in the range.
    fn laid(&self, range: Range<u64>, mut new: Vec<Held>) -> Result<Self> {
        let Self::Level((own, points)) = self else {
            return self.turned(&Place::Lay(range, new), Turn::Same);
        };
        let mut old = (*own, points.clone());
        // The points multiply the fader. While it is all the way down, there may
        // be some that wait for it to come up, and these must not be heard now.
        if *own <= 0. && new.iter().any(|p| p.0.1[0] > 0.) {
            let kept = |p: &&GainPoint| !range.contains(&p.frame) && p.gain > 0.;
            if points.iter().any(|p| kept(&p)) {
                return Err(SHUT.into());
            }
            let none = GainPoint {
                frame: 0,
                gain: 0.,
                step: false,
            };
            old = (1., Points::from([none]));
        }
        if old.0 > 0. {
            for p in &mut new {
                p.0.1 = p.0.1.map(|at| at / old.0);
            }
        }
        if !new.iter().all(|p| p.0.1[0].is_finite()) {
            return Err(WRONG.into());
        }
        Self::Level(old).turned(&Place::Lay(range, new), Turn::Same)
    }
}
fn check(range: &Range<u64>) -> Result<()> {
    match range.is_empty() {
        true => Err("select a range first".into()),
        false => Ok(()),
    }
}

/// Extend a Trim delta across a range, or from its start through the end
/// of the playlist. The main volume remains available for the whole pass.
pub fn lay_trim(points: &Points, (range, open): (Range<u64>, bool), factor: f32) -> Result<Points> {
    check(&range)?;
    if !(0.0..=MAX_GAIN).contains(&factor) || !crate::automation::valid(points, MAX_GAIN) {
        return Err(WRONG.into());
    }
    let source = Own::Level((1., points.clone()));
    let mut laid = source.laid(range.clone(), vec![((0, [factor; 2]), false)])?;
    if open && laid.has_any(range.end, u64::MAX) {
        laid = laid.turned(&Place::Delete(range.end, u64::MAX), Turn::Same)?;
    }
    let Own::Level((scale, points)) = laid else {
        return Err(WRONG.into());
    };
    if points.is_empty() && scale != 1. {
        return Ok(Points::from([GainPoint {
            frame: 0,
            gain: scale,
            step: true,
        }]));
    }
    Ok(points)
}
impl Session {
    /// The part of a curve in this range, with its values at both ends. None if
    /// the track does not have it, or if it has no points anywhere.
    pub fn copy_curve(
        &self,
        track: usize,
        curve: CurveOf,
        range: &Range<u64>,
    ) -> Result<Option<Piece>> {
        check(range)?;
        let track = self.tracks.get(track).ok_or("unknown track")?;
        let own = Home::of(track, curve).zip(Own::of(track, curve));
        let Some((home, own)) = own else {
            return Ok(None);
        };
        let points = own.seen();
        Ok((!points.is_empty()).then(|| Piece {
            home,
            frames: range.end - range.start,
            points: match own {
                Own::Side(..) => placed(&points, |p| stretch::part(p, range)),
                _ => stretch::part(&points, range),
            },
        }))
    }
    /// The frame of the last point of a curve, which can lie behind the end of
    /// the session.
    pub fn last_point(&self, track: usize, curve: CurveOf) -> Option<u64> {
        let own = self.tracks.get(track).and_then(|t| Own::of(t, curve));
        own?.frames().last().copied()
    }
    /// Takes the points in this range away. With `cut` new ones at its ends keep
    /// the curve on both sides as it was. Otherwise it then goes straight from
    /// the last point ahead of the range to the first one behind it, and one at
    /// its very end goes too. A track without the curve, or without points to
    /// take, has no part in it. Returns how many had none.
    pub fn clear_curve(
        &mut self,
        tracks: &BTreeSet<usize>,
        curve: CurveOf,
        range: &Range<u64>,
        cut: bool,
    ) -> Result<usize> {
        let rows = tracks.iter().map(|&i| (i, curve)).collect::<Vec<_>>();
        self.clear_curves(&rows, range, cut)
    }
    /// The same with a curve for each track.
    pub fn clear_curves(
        &mut self,
        rows: &[(usize, CurveOf)],
        range: &Range<u64>,
        cut: bool,
    ) -> Result<usize> {
        check(range)?;
        let place = match cut {
            true => Place::Cut(range.clone()),
            false => Place::Delete(range.start, range.end),
        };
        let mut done = Vec::new();
        for &(i, curve) in rows {
            let own = Own::of(self.tracks.get(i).ok_or("unknown track")?, curve);
            let own = own.filter(|own| match cut {
                true => own.has_any(0, u64::MAX),
                false => own.has_any(range.start, range.end),
            });
            if let Some(own) = own {
                done.push((i, curve, own.turned(&place, Turn::Same)?));
            }
        }
        if done.is_empty() {
            return Err(NONE.into());
        }
        let apart = rows.len() - done.len();
        for (i, curve, own) in done {
            own.put(&mut self.tracks[i], curve);
        }
        Ok(apart)
    }
    /// Puts these points, counted from its start and with the values that are seen, in place
    /// of what is in this range. All else keeps its values, but nothing goes on behind it if
    /// it is `open`.
    pub fn lay_curve(
        &mut self,
        track: usize,
        curve: CurveOf,
        (range, open): (Range<u64>, bool),
        points: &[GainPoint],
    ) -> Result<()> {
        check(&range)?;
        let inside = points
            .last()
            .is_some_and(|p| p.frame < range.end - range.start);
        if !inside || !points.windows(2).all(|p| p[0].frame < p[1].frame) {
            return Err(WRONG.into());
        }
        let track = self.tracks.get_mut(track).ok_or("unknown track")?;
        let own = Own::of(track, curve).ok_or("this track has no such control")?;
        let steps = match &own {
            Own::Switch(..) => true,
            Own::Spot(own) => own.switch,
            _ => false,
        };
        let point = |p: &GainPoint| ((p.frame, [p.gain; 2]), p.step || steps);
        let mut own = own.laid(range.clone(), points.iter().map(point).collect())?;
        if open && own.has_any(range.end, u64::MAX) {
            own = own.turned(&Place::Delete(range.end, u64::MAX), Turn::Same)?;
        }
        own.put(track, curve);
        Ok(())
    }
    /// Takes points of this curve out of this range that hardly change it. Each point of a
    /// switch turns it, so these stay. The other side of a pan stays as it is.
    pub fn thin_curve(
        &mut self,
        track: usize,
        curve: CurveOf,
        range: &Range<u64>,
        degree: crate::Thin,
    ) -> Result<()> {
        check(range)?;
        let track = self.tracks.get_mut(track).ok_or("unknown track")?;
        let share = degree.slack();
        let thin = |points: &Points| stretch::thinned(points, range, share).into();
        let own = match Own::of(track, curve).ok_or("this track has no such control")? {
            Own::Level((own, points)) => Own::Level((own, thin(&points))),
            Own::Spot(own) if !own.switch => Own::Spot(Spot {
                points: thin(&own.points),
                ..own
            }),
            own @ Own::Side(..) => own.turned(&Place::Thin(range.clone(), share), Turn::Same)?,
            Own::Switch(..) | Own::Spot(_) => return Ok(()),
        };
        own.put(track, curve);
        Ok(())
    }
    /// Puts pieces in place of what is in this range of these curves, each as
    /// often as it takes to fill it. All else keeps its values. If one of them
    /// cannot go there, nothing changes.
    pub fn paste_curves(
        &mut self,
        rows: &[(usize, CurveOf, &Piece)],
        range: &Range<u64>,
    ) -> Result<()> {
        check(range)?;
        let length = range.end - range.start;
        let mut left = MOST;
        for (.., piece) in rows {
            let size = length
                .div_ceil(piece.frames)
                .checked_mul(piece.points.len() as u64 + 3);
            left = size.and_then(|n| left.checked_sub(n)).ok_or(FULL)?;
        }
        // Both sides of a pan are kept in the same points, so each row goes on
        // from what the ones before it have made.
        let mut done = BTreeMap::<usize, Track>::new();
        for (n, &(i, curve, piece)) in rows.iter().enumerate() {
            if rows[..n].iter().any(|r| (r.0, r.1) == (i, curve)) {
                return Err("two pieces are for the same automation".into());
            }
            let track = match done.entry(i) {
                Entry::Occupied(own) => own.into_mut(),
                Entry::Vacant(own) => {
                    own.insert(self.tracks.get(i).ok_or("unknown track")?.clone())
                }
            };
            let own = Own::of(track, curve).ok_or("this track has no such control")?;
            let home = Home::of(track, curve);
            let same = home
                .as_ref()
                .is_some_and(|home| home.plug == piece.home.plug || home.scale == piece.home.scale);
            if curve.part() != piece.home.part || !same {
                return Err("this automation is of another kind".into());
            }
            let all = |p: &[Placed]| stretch::tiles(p, piece.frames, length);
            let new = match own {
                Own::Side(..) => placed(&piece.points, all),
                _ => stretch::tiles(&piece.points, piece.frames, length),
            };
            own.laid(range.clone(), new)?.put(track, curve);
        }
        for (i, track) in done {
            self.tracks[i] = track;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL: CurveOf = CurveOf::Control(Control::Volume);
    const LEFT: CurveOf = CurveOf::Control(Control::Left);
    const RIGHT: CurveOf = CurveOf::Control(Control::Right);

    fn session(tracks: Vec<Track>) -> Session {
        let text = r#"{"version":1,"sample_rate":48000,"tracks":[]}"#;
        let mut doc = serde_json::from_str::<Session>(text).unwrap();
        doc.tracks = tracks;
        doc
    }
    fn track(gain: f32, all: &[(u64, f32, bool)]) -> Track {
        let mut track = Track::blank("Vox");
        let point = |&(frame, gain, step)| GainPoint { frame, gain, step };
        (track.gain, track.gain_points) = (gain, all.iter().map(point).collect());
        track
    }
    fn frames(doc: &Session, i: usize) -> Vec<u64> {
        doc.tracks[i].gain_points.iter().map(|p| p.frame).collect()
    }
    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-5, "{a} {b}");
    }
    fn piece(doc: &Session, curve: CurveOf, range: Range<u64>) -> Piece {
        doc.copy_curve(0, curve, &range).unwrap().unwrap()
    }
    fn one() -> BTreeSet<usize> {
        BTreeSet::from([0])
    }

    #[test]
    fn a_cut_keeps_both_sides_and_a_deletion_spans_the_gap() -> Result<()> {
        let all = [
            (0, 1., false),
            (400, 0.2, false),
            (500, 0.9, false),
            (1_000, 0.5, false),
        ];
        let old = session(vec![track(0.8, &all)]);
        let at = |doc: &Session, f| doc.tracks[0].level_at(f);
        let mut cut = old.clone();
        assert_eq!(cut.clear_curve(&one(), LEVEL, &(200..600), true)?, 0);
        assert_eq!(frames(&cut, 0), [0, 200, 600, 1_000]);
        for f in (0..=200).chain(600..1_200) {
            near(at(&cut, f), at(&old, f));
        }
        near(at(&cut, 400), (at(&old, 200) + at(&old, 600)) / 2.);
        let mut gone = old.clone();
        gone.clear_curve(&one(), LEVEL, &(200..600), false)?;
        assert_eq!(frames(&gone, 0), [0, 1_000]);
        near(at(&gone, 500), (at(&old, 0) + at(&old, 1_000)) / 2.);
        // A point right at the end goes with a deletion.
        let mut gone = old.clone();
        gone.clear_curve(&one(), LEVEL, &(400..500), false)?;
        assert_eq!(frames(&gone, 0), [0, 1_000]);
        // No points in the range, or none at all.
        let mut same = old.clone();
        assert!(same.clear_curve(&one(), LEVEL, &(100..200), false).is_err());
        let mut bare = session(vec![track(0.8, &[])]);
        assert!(bare.clear_curve(&one(), LEVEL, &(0..200), true).is_err());
        assert_eq!(bare.copy_curve(0, LEVEL, &(0..200))?, None);
        assert!(same.clear_curve(&one(), LEVEL, &(200..200), true).is_err());
        assert_eq!(same, old);
        // A lone point does not multiply, and the last one leaves its level.
        let mut lone = session(vec![track(0.5, &[(0, 0.5, false)])]);
        lone.clear_curve(&one(), LEVEL, &(100..200), true)?;
        assert_eq!(frames(&lone, 0), [0]);
        lone.clear_curve(&one(), LEVEL, &(0..200), false)?;
        assert!(frames(&lone, 0).is_empty());
        near(at(&lone, 70), 0.25);
        Ok(())
    }
    #[test]
    fn a_pasted_piece_has_its_levels_and_leaves_the_rest() -> Result<()> {
        let from = track(0.5, &[(0, 0., false), (1_000, 2., false)]);
        let to = [(0, 0.3, false), (5_000, 0.9, true), (9_000, 0.1, false)];
        // The fader of the other track counts, one that is too low is raised.
        for fader in [1., 0.6, 0.05] {
            let old = session(vec![from.clone(), track(fader, &to)]);
            let mut new = old.clone();
            let own = piece(&old, LEVEL, 200..800);
            for at in [0, 3_000, 4_700, 8_900, 20_000] {
                let range = at..at + 600;
                new.tracks[1] = old.tracks[1].clone();
                new.paste_curves(&[(1, LEVEL, &own)], &range)?;
                for f in 0..21_000 {
                    let (is, was) = (new.tracks[1].level_at(f), old.tracks[1].level_at(f));
                    match range.contains(&f) {
                        true => near(is, old.tracks[0].level_at(f - at + 200)),
                        false => near(is, was),
                    }
                }
                assert!(new.tracks[1].gain_points.iter().all(|p| p.gain <= MAX_GAIN));
            }
        }
        // On a track without points it stands at its fader around them.
        let mut new = session(vec![from.clone(), track(0.7, &[])]);
        let own = piece(&new, LEVEL, 200..800);
        new.paste_curves(&[(1, LEVEL, &own)], &(1_000..1_600))?;
        for (f, level) in [
            (0, 0.7),
            (999, 0.7),
            (1_000, 0.2),
            (1_600, 0.7),
            (9_000, 0.7),
        ] {
            near(new.tracks[1].level_at(f), level);
        }
        Ok(())
    }
    #[test]
    fn a_fader_that_is_down_comes_up_only_for_what_is_pasted() -> Result<()> {
        let from = track(1., &[(0, 0.5, false)]);
        let mut doc = session(vec![from, track(0., &[]), track(0., &[(0, 1., false)])]);
        let own = piece(&doc, LEVEL, 0..100);
        doc.paste_curves(&[(1, LEVEL, &own)], &(300..400))?;
        for (f, level) in [(0, 0.), (299, 0.), (300, 0.5), (399, 0.5), (400, 0.)] {
            near(doc.tracks[1].level_at(f), level);
        }
        let before = doc.clone();
        let rows = [(1, LEVEL, &own), (2, LEVEL, &own)];
        assert!(doc.paste_curves(&rows, &(500..600)).is_err());
        assert_eq!(doc, before);
        Ok(())
    }
    #[test]
    fn one_side_of_a_pan_is_pasted_and_the_other_one_stays() -> Result<()> {
        let mut own = Track::blank("Pan");
        own.pan = Some(Pan {
            left: -1.,
            right: Some(1.),
            center: -3.,
        });
        let point = |&(frame, left, right)| PanPoint {
            frame,
            left,
            right: Some(right),
            step: false,
        };
        let all = [(0, -1., 1.), (1_000, 0.5, 0.2), (2_000, -0.5, 1.)];
        own.pan_points = all.iter().map(point).collect();
        let old = session(vec![own]);
        let side =
            |doc: &Session, f, side: PanSide| side.of(doc.tracks[0].place_at(f).unwrap()).unwrap();
        let left = piece(&old, LEFT, 500..1_500);
        assert_eq!(left.place(&old.tracks[0]), Some(LEFT));
        assert!(
            old.clone()
                .paste_curves(&[(0, RIGHT, &left)], &(0..9))
                .is_err()
        );
        let left = left.turned(RIGHT, |a| a, |a| a).unwrap();
        for pan in [RIGHT, LEFT] {
            let left = left.turned(pan, |a| a, |a| a).unwrap();
            let (here, there) = match pan == LEFT {
                true => (PanSide::Left, PanSide::Right),
                false => (PanSide::Right, PanSide::Left),
            };
            let mut new = old.clone();
            new.paste_curves(&[(0, pan, &left)], &(1_200..2_200))?;
            for f in 0..3_000 {
                near(side(&new, f, there), side(&old, f, there));
                match (1_200..2_200).contains(&f) {
                    true => near(side(&new, f, here), side(&old, f - 700, PanSide::Left)),
                    false => near(side(&new, f, here), side(&old, f, here)),
                }
            }
            for cut in [true, false] {
                let mut new = old.clone();
                new.clear_curve(&one(), pan, &(700..1_300), cut)?;
                for f in 0..3_000 {
                    near(side(&new, f, there), side(&old, f, there));
                }
                near(side(&new, 0, here), side(&old, 0, here));
                assert!((side(&new, 1_000, here) - side(&old, 1_000, here)).abs() > 0.1);
            }
        }
        // Nothing of a pan with two sides belongs to one with a single one.
        let mut mono = Track::blank("Mono");
        mono.pan = Some(Pan {
            left: 0.,
            right: None,
            center: -3.,
        });
        assert_eq!(piece(&old, LEFT, 0..100).place(&mono), None);
        Ok(())
    }
    #[test]
    fn mutes_are_pasted_as_they_are_and_never_as_levels() -> Result<()> {
        let mut own = Track::blank("Mute");
        let all = [(0, false), (400, true), (600, false)];
        let all = all.map(|(frame, mute)| MutePoint { frame, mute });
        own.mute_points = all.into();
        let old = session(vec![own]);
        let muted = |doc: &Session, f| doc.tracks[0].mute_at(f);
        let part = piece(&old, CurveOf::Mute, 300..500);
        let mut new = old.clone();
        new.paste_curves(&[(0, CurveOf::Mute, &part)], &(1_000..1_200))?;
        for f in 0..2_000 {
            let is = (400..600).contains(&f) || (1_100..1_200).contains(&f);
            assert_eq!(muted(&new, f), is, "{f}");
        }
        let mut new = old.clone();
        new.clear_curve(&one(), CurveOf::Mute, &(300..500), true)?;
        for f in (0..300).chain(500..900) {
            assert_eq!(muted(&new, f), muted(&old, f), "{f}");
        }
        assert!(!muted(&new, 450));
        let mut new = old.clone();
        new.clear_curve(&one(), CurveOf::Mute, &(0..900), false)?;
        assert!(new.tracks[0].mute_points.is_empty() && !new.tracks[0].mute);
        assert!(part.turned(LEVEL, |a| a, |a| a).is_none());
        let level = session(vec![track(1., &[(0, 1., false)])]);
        let level = piece(&level, LEVEL, 0..9);
        assert!(level.turned(CurveOf::Mute, |a| a, |a| a).is_none());
        Ok(())
    }
    #[test]
    fn a_piece_fills_a_range_up_to_a_limit() -> Result<()> {
        let mut doc = session(vec![track(1., &[(0, 1., false), (100, 0., false)])]);
        let own = piece(&doc, LEVEL, 0..100);
        doc.paste_curves(&[(0, LEVEL, &own)], &(1_000..1_250))?;
        for (f, level) in [
            (999, 0.),
            (1_000, 1.),
            (1_050, 0.5),
            (1_100, 1.),
            (1_249, 0.51),
        ] {
            near(doc.tracks[0].level_at(f), level);
        }
        near(doc.tracks[0].level_at(1_250), 0.);
        let before = doc.clone();
        assert!(
            doc.paste_curves(&[(0, LEVEL, &own)], &(0..u64::MAX))
                .is_err()
        );
        assert!(doc.paste_curves(&[(0, LEVEL, &own)], &(5..5)).is_err());
        assert_eq!(doc, before);
        Ok(())
    }
    #[test]
    fn a_send_is_found_by_its_bus() -> Result<()> {
        let send = |bus: &str| Send {
            bus: bus.into(),
            gain_points: [(0, 1.), (100, 0.2)]
                .map(|(frame, gain)| GainPoint {
                    frame,
                    gain,
                    step: false,
                })
                .into(),
            ..Send::default()
        };
        let mut own = Track::blank("A");
        own.routing.sends = vec![send("One"), send("Two"), send("Two")];
        let mut other = Track::blank("B");
        other.routing.sends = vec![send("Two"), send("Two")];
        let doc = session(vec![own, other]);
        for (n, there) in [(0, None), (1, Some(0)), (2, Some(1))] {
            let curve = |n| CurveOf::Control(Control::SendLevel(n));
            let own = piece(&doc, curve(n), 0..50);
            assert_eq!(own.place(&doc.tracks[0]), Some(curve(n)));
            assert_eq!(own.place(&doc.tracks[1]), there.map(curve));
        }
        Ok(())
    }
    /// A mono strip, a stereo strip and a send, each with this ramp on its left
    /// or only side. The right side of the others goes the other way.
    fn ramped(from: f32, to: f32) -> Session {
        let pan = |right| Pan {
            left: from,
            right,
            center: 0.,
        };
        let ramp = |wide: bool| {
            let point = |frame, left: f32| PanPoint {
                frame,
                left,
                right: wide.then_some(-left),
                step: false,
            };
            [point(0, from), point(1_000, to)].into()
        };
        let mut all = vec![Track::blank("Mono"), Track::blank("Wide")];
        (all[0].pan, all[0].pan_points) = (Some(pan(None)), ramp(false));
        (all[1].pan, all[1].pan_points) = (Some(pan(Some(-from))), ramp(true));
        for track in &mut all {
            track.routing.sends.push(Send {
                bus: "Room".into(),
                pan: track.pan,
                pan_points: track.pan_points.clone(),
                ..Send::default()
            });
        }
        session(all)
    }
    /// For each frame, which sides of which pans are all the way over.
    fn hard(doc: &Session, i: usize) -> Vec<[bool; 4]> {
        let track = &doc.tracks[i];
        let send = &track.routing.sends[0];
        let over = |frame| {
            let all = [track.place_at(frame), send.place_at(frame)];
            let [a, b] = all.map(|p| {
                let p = p.unwrap();
                [p.left, p.right.unwrap_or(0.)].map(|at| at.abs() == 1.)
            });
            [a[0], a[1], b[0], b[1]]
        };
        (0..1_100).map(over).collect()
    }
    #[test]
    fn a_pan_is_hard_over_for_as_long_as_before_around_an_edit() -> Result<()> {
        // Just inside of the ends, as near as rounding can tell.
        let near = 1. - f32::EPSILON / 2.;
        let nearer = [near, 1. - 3. * f32::EPSILON / 2., 0.999, 0.];
        let ramps = nearer.map(|at| [(1., at), (at, 1.), (-1., -at), (-at, -1.)]);
        for (from, to) in ramps.into_iter().flatten().chain([(-1., 1.), (1., -1.)]) {
            let old = ramped(from, to);
            for i in 0..2 {
                let before = hard(&old, i);
                let curves = [Control::Left, Control::SendLeft(0)].map(CurveOf::from);
                for range in [601..700, 100..200, 480..520, 900..1_000] {
                    let same = |new: &Session, what: &str| {
                        let all = hard(new, i).into_iter().zip(&before).enumerate();
                        let mut all = all.filter(|(f, _)| !range.contains(&(*f as u64)));
                        let odd = all.find(|(_, (a, b))| a != *b);
                        assert!(odd.is_none(), "{what} {range:?} {from} {to}: {odd:?}");
                    };
                    let mut other = ramped(0.5, 0.25);
                    let mut paste = old.clone();
                    let mut cut = old.clone();
                    for curve in curves {
                        let piece = other.copy_curve(i, curve, &(0..99))?.unwrap();
                        paste.paste_curves(&[(i, curve, &piece)], &range)?;
                        cut.clear_curve(&[i].into(), curve, &range, true)?;
                        // The copy is over at the same frames too.
                        let piece = old.copy_curve(i, curve, &range)?.unwrap();
                        other.paste_curves(&[(i, curve, &piece)], &range)?;
                    }
                    same(&paste, "paste");
                    same(&cut, "cut");
                    let inside = |all: Vec<[bool; 4]>| {
                        let all = &all[range.start as usize..range.end as usize];
                        all.iter().map(|o| [o[0], o[2]]).collect::<Vec<_>>()
                    };
                    assert_eq!(inside(hard(&other, i)), inside(before.clone()));
                    // With the mouse, and with clips.
                    let (mut trim, mut add) = (old.clone(), old.clone());
                    for control in [Control::Left, Control::SendLeft(0)] {
                        let edit = PointEdit::Trim {
                            range: range.clone(),
                            by: 0.1,
                            anchors: true,
                        };
                        trim.edit_points(i, &BTreeSet::new(), control, &edit)?;
                        let edit = PointEdit::Add {
                            frame: range.start,
                            at: None,
                        };
                        add.edit_points(i, &BTreeSet::new(), control, &edit)?;
                    }
                    same(&trim, "trim");
                    same(&add, "add");
                    assert_eq!(hard(&add, i), before);
                    let all = crate::Moves::Pan;
                    let held = ramped(0.5, 0.25).copy_automation(i, 0..99, all)?;
                    let mut laid = old.clone();
                    laid.paste_automation(&[(i, &held)], range.clone())?;
                    same(&laid, "paste with clips");
                    let mut cleared = old.clone();
                    cleared.clear_automation(&[i].into(), range.clone(), all)?;
                    same(&cleared, "clear with clips");
                    let held = old.copy_automation(i, range.clone(), all)?;
                    let mut there = ramped(0.5, 0.25);
                    there.paste_automation(&[(i, &held)], range.clone())?;
                    let part = |all: Vec<[bool; 4]>| {
                        all[range.start as usize..range.end as usize].to_vec()
                    };
                    assert_eq!(part(hard(&there, i)), part(before.clone()));
                }
            }
        }
        Ok(())
    }
    #[test]
    fn both_sides_of_a_pan_are_pasted_in_one_go() -> Result<()> {
        let old = ramped(-1., 0.5);
        let from = ramped(0.25, 0.75);
        for [left, right] in [
            [Control::Left, Control::Right],
            [Control::SendLeft(0), Control::SendRight(0)],
        ] {
            let [left, right] = [left, right].map(CurveOf::from);
            let a = from.copy_curve(1, left, &(0..100))?.unwrap();
            let b = from.copy_curve(1, right, &(0..100))?.unwrap();
            for rows in [
                [(1, left, &a), (1, right, &b)],
                [(1, right, &b), (1, left, &a)],
            ] {
                let mut new = old.clone();
                new.paste_curves(&rows, &(300..400))?;
                let at = |doc: &Session, f| match left.slot() {
                    None => doc.tracks[1].place_at(f).unwrap(),
                    Some(n) => doc.tracks[1].routing.sends[n].place_at(f).unwrap(),
                };
                for f in 300..400 {
                    near(at(&new, f).left, at(&from, f - 300).left);
                    near(
                        at(&new, f).right.unwrap(),
                        at(&from, f - 300).right.unwrap(),
                    );
                }
            }
            let mut new = old.clone();
            let twice = [(1, left, &a), (1, left, &a)];
            assert!(new.paste_curves(&twice, &(300..400)).is_err());
            // One that cannot go there leaves all as it was.
            let wrong = [(1, left, &a), (1, CurveOf::Mute, &a)];
            assert!(new.paste_curves(&wrong, &(300..400)).is_err());
            assert_eq!(new, old);
        }
        Ok(())
    }
    #[test]
    fn a_button_that_counts_stays_when_the_last_mute_points_go() -> Result<()> {
        for off in [false, true] {
            let points: std::sync::Arc<[_]> = [(0, false), (100, true)]
                .map(|(frame, mute)| MutePoint { frame, mute })
                .into();
            let mut own = Track::blank("Mute");
            own.mute_points = points.clone();
            own.routing.sends.push(Send {
                bus: "Room".into(),
                gain: 1.,
                mute_points: points,
                ..Send::default()
            });
            let mut doc = session(vec![own]);
            if off {
                doc.set_automation(0, AutomationMode::Off, 200)?;
                assert!(doc.tracks[0].mute && doc.tracks[0].routing.sends[0].mute);
            }
            for curve in [CurveOf::Mute, CurveOf::SendMute(0)] {
                doc.clear_curve(&one(), curve, &(0..900), false)?;
            }
            let track = &doc.tracks[0];
            let send = &track.routing.sends[0];
            assert!(track.mute_points.is_empty() && send.mute_points.is_empty());
            assert_eq!((track.mute, send.mute), (off, off));
        }
        Ok(())
    }
}
