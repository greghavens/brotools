//! Faders and pans that are moved while the session plays, and what that writes.
//!
//! What a hand does is kept apart as moves over the volume or the pan that a
//! track has.
//! With every frame of the window the session gets them. The stream plays by
//! curves without the held controls, whose values are put on top. A pass belongs
//! to one playback, and goes on in a stream that takes its place. It ends when
//! a dialog or a render has the session to itself.
use super::*;
use brotools_engine::{
    Attribute, AutomationMode, Axis, Control as Knob, GainPoint, Kind, MuteRide, Mutes, Pan,
    PanPath, PanPoint, PanRide, PanSide, Points, Ride, Send as BusSend, Track, Volume, level_at,
    muted_at, pan_at, trim, write, write_mutes, write_pan,
};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    rc::Rc,
};

/// Whose hand is on a control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Hand {
    #[default]
    Window,
    /// In the Send window with this number.
    Send(u64),
    /// On the strip of this track on a control surface.
    Desk(usize, u64),
    /// On the master fader of one, which has this track.
    Main(usize, u64),
    /// The same on its knob, which never tells.
    Knob(usize, u64),
    /// On a fader of a control surface that has this, and on a knob that does.
    Fader(usize, brotools_surface::Bond),
    Turn(usize, brotools_surface::Bond),
    /// In the plug-in window with this number.
    Plugin(u64),
    /// On this control in the window that the plug-in with this number has itself.
    Own(u64, u32),
}
/// The hands on one control. Those that cannot tell when they let go do so by
/// themselves.
type Hands = BTreeMap<Hand, Option<Instant>>;
/// Why a control stayed where its automation has it, if it did.
pub(super) type Kept = Option<String>;

/// A control of a track that can be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum What {
    Volume,
    /// Each side of a pan is written by itself.
    Pan(PanSide),
    /// The level of the send in this slot.
    Send(u8),
    SendPan(u8, PanSide),
    Mute,
    SendMute(u8),
    /// The control at this place of the plug-in in this slot, or the one with this id of a
    /// plug-in of others.
    Plugin(u8, u32),
    /// A control of the surround panner of the track, or of the send in this slot.
    Room(Option<u8>, Axis),
}
/// Does the same with a track or with its send, whichever has the control.
macro_rules! owner {
    ($what:expr, $track:expr, $get:ident, $own:ident => $done:expr) => {
        match $what.slot() {
            None => {
                let $own = $track;
                Some($done)
            }
            Some(n) => match $track.routing.sends.$get(n) {
                Some($own) => Some($done),
                None => None,
            },
        }
    };
}
impl What {
    /// All controls that a track has. A side that its pan lacks is among them.
    fn all(track: &Track) -> Vec<Self> {
        let sides = [PanSide::Left, PanSide::Right];
        let mut all = vec![Self::Volume, Self::Mute];
        all.extend(sides.map(Self::Pan));
        for n in (0..=u8::MAX).take(track.routing.sends.len()) {
            all.extend([Self::Send(n), Self::SendMute(n)]);
            all.extend(sides.map(|side| Self::SendPan(n, side)));
        }
        let places = std::iter::once(None).chain((0..=u8::MAX).map(Some));
        for place in places.take(1 + track.routing.sends.len()) {
            let axes = Axis::ALL.into_iter().filter(|&a| match a {
                Axis::Object => place.is_none() && track.has_place(),
                _ if track.routing.wide.is_some() => !a.channel_offset() && a != Axis::Lfe,
                _ if a.stereo_only() => track.pan.is_none_or(|p| p.right.is_some()),
                _ => true,
            });
            all.extend(axes.map(|axis| Self::Room(place, axis)));
        }
        all.extend(Self::plugs(track));
        all
    }
    pub fn of(knob: Knob) -> Self {
        match knob {
            Knob::Volume => Self::Volume,
            Knob::Left => Self::Pan(PanSide::Left),
            Knob::Right => Self::Pan(PanSide::Right),
            Knob::SendLevel(n) => Self::Send(n),
            Knob::SendLeft(n) => Self::SendPan(n, PanSide::Left),
            Knob::SendRight(n) => Self::SendPan(n, PanSide::Right),
        }
    }
    /// The one that a group moves in relation. A button has none.
    pub fn knob(self) -> Option<Knob> {
        Some(match self {
            Self::Volume => Knob::Volume,
            Self::Pan(PanSide::Left) => Knob::Left,
            Self::Pan(PanSide::Right) => Knob::Right,
            Self::Send(n) => Knob::SendLevel(n),
            Self::SendPan(n, PanSide::Left) => Knob::SendLeft(n),
            Self::SendPan(n, PanSide::Right) => Knob::SendRight(n),
            Self::Mute | Self::SendMute(_) | Self::Plugin(..) | Self::Room(..) => return None,
        })
    }
    pub fn attribute(self) -> Attribute {
        match self {
            Self::Volume => Attribute::Volume,
            Self::Pan(_) => Attribute::Pan,
            Self::Send(n) => Attribute::SendLevel(n),
            Self::SendPan(n, _) => Attribute::SendPan(n),
            Self::Mute => Attribute::Mute,
            Self::SendMute(n) => Attribute::SendMute(n),
            Self::Room(None, _) => Attribute::Pan,
            Self::Room(Some(n), _) => Attribute::SendPan(n),
            Self::Plugin(n, plugs::BYPASSED) => Attribute::Bypass(n),
            Self::Plugin(n, _) => Attribute::Plugin(n),
        }
    }
    fn is_mute(self) -> bool {
        matches!(self, Self::Mute | Self::SendMute(_))
    }
    /// That of the send it belongs to.
    pub fn slot(self) -> Option<usize> {
        match self {
            Self::Volume | Self::Pan(_) | Self::Mute | Self::Plugin(..) => None,
            Self::Room(place, _) => place.map(usize::from),
            Self::Send(n) | Self::SendPan(n, _) | Self::SendMute(n) => Some(n.into()),
        }
    }
    /// The same control after an edit of its track. None if its send is gone.
    pub fn after(self, old: &Track, new: &Track) -> Option<Self> {
        if self.is_plugin() {
            return self.is_alike(old, new).then_some(self);
        }
        let Some(n) = self.slot() else {
            return Some(self);
        };
        let id = old.routing.sends.get(n)?.mark.id()?;
        let is = |s: &BusSend| s.mark.id() == Some(id);
        let n = u8::try_from(new.routing.sends.iter().position(is)?).ok()?;
        Some(match self {
            Self::SendPan(_, side) => Self::SendPan(n, side),
            Self::SendMute(_) => Self::SendMute(n),
            Self::Room(_, axis) => Self::Room(Some(n), axis),
            _ => Self::Send(n),
        })
    }
    /// Those that an automation lane of this track can show.
    pub fn lanes(track: &Track) -> Vec<Self> {
        match track.kind() {
            // It holds other tracks and has no sound of its own.
            Kind::Folder => Vec::new(),
            Kind::Vca => vec![Self::Volume, Self::Mute],
            Kind::Master => {
                let all = Self::all(track).into_iter();
                let own = |w: &Self| *w == Self::Volume || w.is_plugin();
                all.filter(|w| own(w) && w.is_there(track)).collect()
            }
            _ => {
                let all = Self::all(track).into_iter();
                all.filter(|w| w.is_there(track)).collect()
            }
        }
    }
    /// Whether an automation lane of this track can show it.
    pub fn has_lane(self, track: &Track) -> bool {
        Self::lanes(track).contains(&self)
    }
    /// The same control on a track that follows this one.
    pub fn on(self, lead: &Track, track: &Track) -> Option<Self> {
        self.playlist().on(lead, track).map(Self::from)
    }
    /// The one that a hand on this moves there. Insert Bypass goes by the slot, as the
    /// attributes of a group have it, and as it does while nothing plays.
    fn led(self, lead: &Track, track: &Track) -> Option<Self> {
        match self {
            Self::Plugin(_, plugs::BYPASSED) => Some(self),
            _ => self.on(lead, track),
        }
    }
    /// Where the plug-in in this slot is on a track that follows this one.
    pub fn slot_on(slot: usize, lead: &Track, track: &Track) -> Option<usize> {
        let own = Self::Plugin(slot.try_into().ok()?, plugs::BYPASSED).on(lead, track)?;
        let Self::Plugin(slot, _) = own else {
            return None;
        };
        Some(slot.into())
    }
    /// Whether some lane of this track is of the same kind, for any of its sends.
    pub fn has_kind(self, track: &Track) -> bool {
        let same = |other: &Self| match (self, *other) {
            (Self::Send(_), Self::Send(_)) | (Self::SendMute(_), Self::SendMute(_)) => true,
            (Self::SendPan(_, a), Self::SendPan(_, b)) => a == b,
            (Self::Room(Some(_), a), Self::Room(Some(_), b)) => a == b,
            (a, b) => a == b,
        };
        Self::lanes(track).iter().any(same)
    }
    pub fn is_there(self, track: &Track) -> bool {
        self.line(track).is_some()
    }
    /// What a lane is called.
    pub fn name(self, track: &Track) -> String {
        let pan = match self {
            Self::Volume => return "volume".into(),
            Self::Mute => return "mute".into(),
            Self::Plugin(..) => return self.plug_name(track),
            Self::Room(_, axis) => axis.name(),
            Self::Send(_) => "level",
            Self::SendMute(_) => "mute",
            // A mono strip has only one.
            Self::Pan(PanSide::Left) if !Self::Pan(PanSide::Right).is_there(track) => "pan",
            Self::SendPan(n, PanSide::Left)
                if !Self::SendPan(n, PanSide::Right).is_there(track) =>
            {
                "pan"
            }
            Self::Pan(PanSide::Left) | Self::SendPan(_, PanSide::Left) => "pan left",
            Self::Pan(PanSide::Right) | Self::SendPan(_, PanSide::Right) => "pan right",
        };
        match self.slot() {
            None => pan.into(),
            Some(n) => {
                let bus = track.routing.sends.get(n).map_or("", |s| &s.bus);
                format!("{} {bus} {pan}", tracks::letter(n))
            }
        }
    }
    /// There are points that move it, here or anywhere.
    pub fn is_automated(self, track: &Track, within: Option<&Range<u64>>, sums: &Sums) -> bool {
        self.line(track)
            .is_some_and(|line| line.moves(&sums.of(&line), within))
    }
    pub fn is_level(self) -> bool {
        self.side().is_none() && !self.is_mute() && !self.is_spot()
    }
    /// The value at a height of its lane, from 0 to 1.
    pub fn value_at(self, part: f32) -> f32 {
        match self.is_level() {
            true => mix::gain_at(part),
            false if self.is_spot() => part,
            false => 1. - 2. * part,
        }
    }
    /// A value in words.
    pub fn reads(self, track: &Track, value: f32) -> String {
        match self.is_level() {
            false if self.is_spot() => self.plug_reads(track, value),
            true => format!("{} dB", mix::written(value)),
            false => tracks::pan_text(value),
        }
    }
    fn side(self) -> Option<PanSide> {
        match self {
            Self::Volume | Self::Send(_) | Self::Mute | Self::SendMute(_) => None,
            Self::Plugin(..) | Self::Room(..) => None,
            Self::Pan(side) | Self::SendPan(_, side) => Some(side),
        }
    }
    /// The mode of its track, but in trim mode write is for levels alone. All others
    /// are in touch then.
    fn mode(self, track: &Track) -> AutomationMode {
        let own = &track.props.automation;
        let level = matches!(self, Self::Volume | Self::Send(_));
        match own.mode {
            AutomationMode::Write if own.trim && !level => AutomationMode::Touch,
            mode => mode,
        }
    }
    /// The control moves by itself.
    fn moves(self, track: &Track) -> bool {
        if self.suspended(track) {
            return false;
        }
        if self.is_spot() {
            let line = self.plug_line(track).filter(|l| l.len() > 0);
            return line.is_some() && !track.is_automation_off();
        }
        let moves = owner!(self, track, get, own => match self.side() {
            None if self.is_mute() => own.is_switched(),
            None => own.is_ridden(),
            Some(_) => own.is_panned(),
        });
        moves.unwrap_or(false)
    }
    /// It is written for as long as a hand is on it, and no longer. A mute goes on
    /// up to where the next one was.
    fn is_brief(self, mode: AutomationMode) -> bool {
        match mode {
            _ if self.is_mute() => false,
            AutomationMode::Touch => true,
            AutomationMode::TouchLatch => self == Self::Volume,
            _ => false,
        }
    }
    /// Where the control stands without its automation.
    fn rest(self, track: &Track) -> Option<At> {
        if self.is_spot() {
            return self.plug_rest(track).map(At::Spot);
        }
        owner!(self, track, get, own => match self.side() {
            None if self.is_mute() => Some(At::Mute(own.mute)),
            None => Some(At::Level(own.level())),
            Some(side) => own.place().and_then(|pan| At::side(side, pan)),
        })?
    }
    /// Where its automation has it at this frame.
    fn at(self, track: &Track, frame: u64) -> Option<At> {
        if self.is_spot() {
            return match track.is_automation_off() || self.suspended(track) {
                true => self.rest(track),
                false => self.plug_line(track)?.at(frame),
            };
        }
        owner!(self, track, get, own => match self.side() {
            None if self.is_mute() => Some(At::Mute(own.mute_at(frame))),
            None => Some(At::Level(own.level_at(frame))),
            Some(side) => own.place_at(frame).and_then(|pan| At::side(side, pan)),
        })?
    }
    /// A deferred Trim pass writes the relative fader, leaving the main
    /// automation underneath it untouched.
    fn pass_line(self, track: &Track, separate: bool) -> Option<Line> {
        if !separate {
            return self.line(track);
        }
        owner!(self,track,get,own=>Line::Volume((1.,own.trim_points().clone())))
    }
    fn give_pass(self, track: &mut Track, line: Line, separate: bool) {
        if !separate {
            return self.give(track, line);
        }
        if let Line::Volume((_, points)) = line {
            let points = if points.iter().all(|p| p.gain == 1.) {
                Points::default()
            } else {
                points
            };
            owner!(self,track,get_mut,own=>own.set_trim_points(points));
        }
    }
    fn has_trim(self, track: &Track) -> bool {
        matches!(self, Self::Volume | Self::Send(_))
            && owner!(self,track,get,own=>!own.trim_points().is_empty()).unwrap_or(false)
    }
    fn line(self, track: &Track) -> Option<Line> {
        if self.is_spot() {
            return self.plug_line(track);
        }
        owner!(self, track, get, own => match self.side() {
            None if self.is_mute() => Some(Line::Mute(own.mutes())),
            None => Some(Line::Volume(own.volume())),
            Some(side) => {
                let path = own.path().filter(|p| side.of(p.0).is_some());
                path.map(|path| Line::Pan(side, path))
            }
        })?
    }
    /// Puts the control there without its automation.
    fn set(self, track: &mut Track, to: At) {
        if let At::Spot(spot) = to {
            return self.plug_set(track, spot);
        }
        owner!(self, track, get_mut, own => match to {
            At::Level(level) | At::Trim(level) => own.set_level(level),
            At::Mute(on) => own.mute = on,
            At::Spot(_) => {}
            At::Pan(side, at) => {
                if let Some(mut pan) = own.place() {
                    side.set(&mut pan, at);
                    own.set_place(pan);
                }
            }
        });
    }
    /// The same, and takes its automation away.
    fn stand(self, track: &mut Track, to: At) {
        if let At::Spot(spot) = to {
            self.plug_set(track, spot);
            return self.plug_give(track, Default::default());
        }
        owner!(self, track, get_mut, own => match to {
            At::Level(level) | At::Trim(level) => own.stand(level),
            At::Mute(on) => own.stand_mute(on),
            At::Spot(_) => {}
            At::Pan(side, at) => own.stand_side(side, at),
        });
    }
    /// Has all of this line as it is. Joining the sides of a pan again could move
    /// points, and then it would no longer be what was written.
    fn give(self, track: &mut Track, line: Line) {
        if let Line::Spot(line) = line {
            return self.plug_give(track, line.points);
        }
        owner!(self, track, get_mut, own => match line {
            Line::Volume(line) => (own.gain, own.gain_points) = line,
            Line::Pan(_, (pan, points)) => (own.pan, own.pan_points) = (Some(pan), points),
            Line::Mute(line) => (own.mute, own.mute_points) = line,
            Line::Spot(_) => {}
        });
    }
    /// Only what belongs to it. The other side of a pan stays.
    fn put(self, track: &mut Track, line: Line) {
        if let Line::Spot(line) = line {
            return self.plug_give(track, line.points);
        }
        owner!(self, track, get_mut, own => match line {
            Line::Volume(line) => (own.gain, own.gain_points) = line,
            Line::Pan(side, path) => own.put_side(side, &path),
            Line::Mute(line) => (own.mute, own.mute_points) = line,
            Line::Spot(_) => {}
        });
    }
}
/// Where a control stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    /// Without the VCA masters above it.
    Level(f32),
    Pan(PanSide, f32),
    Mute(bool),
    /// A control of a plug-in, on its way from zero to one.
    Spot(f32),
    /// By how much a level is changed in trim mode.
    Trim(f32),
}
impl At {
    fn side(side: PanSide, pan: Pan) -> Option<Self> {
        side.of(pan).map(|at| Self::Pan(side, at))
    }
}
/// A control with the points that move it.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Volume(Volume),
    /// This side of the path counts.
    Pan(PanSide, PanPath),
    Mute(Mutes),
    Spot(plugs::Spots),
}
impl Line {
    fn at(&self, frame: u64) -> Option<At> {
        match self {
            Self::Volume((gain, points)) => Some(At::Level(level_at((*gain, points), frame))),
            Self::Pan(side, (pan, points)) => At::side(*side, pan_at(Some(*pan), points, frame)?),
            Self::Mute((on, points)) => Some(At::Mute(muted_at((*on, points), frame))),
            Self::Spot(own) => Some(At::Spot(own.at(frame))),
        }
    }
    /// Puts the moves into it. What does not belong to it is as in `now`.
    fn write(&self, now: &Self, moves: &Moves, back: u64) -> Result<Self> {
        match (self, now, moves) {
            (Self::Volume(own), _, Moves::Trim(ride)) => trim(own, ride, back).map(Self::Volume),
            (Self::Volume(own), _, Moves::Level(ride)) => write(own, ride, back).map(Self::Volume),
            (&Self::Pan(side, ref own), Self::Pan(_, now), Moves::Pan(ride)) => {
                let done = write_pan(own, now, side, ride, back)?;
                Ok(Self::Pan(side, done))
            }
            (Self::Mute(own), _, Moves::Mute(ride)) => write_mutes(own, ride).map(Self::Mute),
            (Self::Spot(own), _, Moves::Level(ride)) => own.write(ride, back).map(Self::Spot),
            _ => Err("these moves belong to another control".into()),
        }
    }
}
impl Line {
    fn len(&self) -> usize {
        match self {
            Self::Volume((_, points)) => points.len(),
            Self::Pan(_, (_, points)) => points.len(),
            Self::Mute((_, points)) => points.len(),
            Self::Spot(own) => own.points.len(),
        }
    }
    fn is_shared(&self) -> bool {
        match self {
            Self::Volume((_, points)) => Arc::strong_count(points) > 1,
            Self::Pan(_, (_, points)) => Arc::strong_count(points) > 1,
            Self::Mute((_, points)) => Arc::strong_count(points) > 1,
            Self::Spot(own) => Arc::strong_count(&own.points) > 1,
        }
    }
    fn frame(&self, n: usize) -> u64 {
        match self {
            Self::Volume((_, points)) => points[n].frame,
            Self::Pan(_, (_, points)) => points[n].frame,
            Self::Mute((_, points)) => points[n].frame,
            Self::Spot(own) => own.points[n].frame,
        }
    }
    fn is_step(&self, n: usize) -> bool {
        match self {
            Self::Volume((_, points)) => points[n].step,
            Self::Pan(_, (_, points)) => points[n].step,
            Self::Spot(own) => own.points[n].step,
            // It stays as it is up to the next one.
            Self::Mute(_) => true,
        }
    }
    /// How many points come before this frame.
    fn before(&self, frame: u64) -> usize {
        match self {
            Self::Volume((_, points)) => points.partition_point(|p| p.frame < frame),
            Self::Pan(_, (_, points)) => points.partition_point(|p| p.frame < frame),
            Self::Mute((_, points)) => points.partition_point(|p| p.frame < frame),
            Self::Spot(own) => own.points.partition_point(|p| p.frame < frame),
        }
    }
    /// What a point says, for one side of a pan.
    fn value(&self, side: PanSide, n: usize) -> f32 {
        match (self, side) {
            (Self::Volume((_, points)), _) => points[n].gain,
            (Self::Pan(_, (_, points)), PanSide::Left) => points[n].left,
            (Self::Pan(_, (_, points)), PanSide::Right) => points[n].right.unwrap_or(0.),
            (Self::Spot(own), _) => own.points[n].gain,
            (Self::Mute((_, points)), _) => f32::from(u8::from(!points[n].mute)),
        }
    }
    fn side(&self) -> PanSide {
        match self {
            Self::Volume(_) | Self::Mute(_) | Self::Spot(_) => PanSide::Left,
            Self::Pan(side, _) => *side,
        }
    }
    /// A pan has its points for both sides, and one of them can rest.
    fn moves(&self, sum: &Sum, within: Option<&Range<u64>>) -> bool {
        if self.len() == 0 {
            return false;
        }
        let own = self.side();
        if let Self::Pan(_, (pan, _)) = self
            && pan.right.is_some()
        {
            let rests = |side: PanSide| {
                let [low, high] = sum.over(self, side, 0..self.len());
                self.value(side, low) == self.value(side, high)
            };
            let other = match own {
                PanSide::Left => PanSide::Right,
                PanSide::Right => PanSide::Left,
            };
            if rests(own) && !rests(other) {
                return false;
            }
        }
        // A point counts, and so does a ramp that only passes through. A jump
        // where the range ends does not.
        within.is_none_or(|r| {
            let next = self.before(r.start);
            let passes = || {
                let last = next.checked_sub(1).filter(|n| !self.is_step(*n));
                let last = last.filter(|_| next < self.len());
                last.is_some_and(|n| self.value(own, n) != self.value(own, next))
            };
            next < self.before(r.end) || passes()
        })
    }
}
/// So many points or groups are in a group.
const GROUP: usize = 16;
/// Where the lowest and the highest point of every group of points is, then of
/// every group of groups, and so on. It finds those of any range in a few steps.
#[derive(Debug)]
pub(super) struct Sum([Vec<Vec<[u32; 2]>>; 2]);
impl Sum {
    fn new(line: &Line) -> Self {
        let levels = |side| {
            let mut levels = Vec::<Vec<[u32; 2]>>::new();
            let mut size = line.len();
            while size > GROUP {
                let ends = |n| levels.last().map_or([n as u32; 2], |l| l[n]);
                let group = |from| {
                    let all = from..size.min(from + GROUP);
                    Self::widest(line, side, all.map(ends))
                };
                let next = (0..size).step_by(GROUP).map(group).collect::<Vec<_>>();
                size = next.len();
                levels.push(next);
            }
            levels
        };
        let right = matches!(line, Line::Pan(_, (pan, _)) if pan.right.is_some());
        let right = right.then(|| levels(PanSide::Right));
        Self([levels(PanSide::Left), right.unwrap_or_default()])
    }
    fn widest(line: &Line, side: PanSide, all: impl Iterator<Item = [u32; 2]>) -> [u32; 2] {
        let value = |n: u32| line.value(side, n as usize);
        let wider = |a: [u32; 2], b: [u32; 2]| {
            let low = if value(b[0]) < value(a[0]) { b } else { a };
            let high = if value(b[1]) > value(a[1]) { b } else { a };
            [low[0], high[1]]
        };
        all.reduce(wider).unwrap_or_default()
    }
    /// The numbers of the lowest and the highest of these points.
    fn over(&self, line: &Line, side: PanSide, range: Range<usize>) -> [usize; 2] {
        let levels = match side {
            PanSide::Left => &self.0[0],
            PanSide::Right => &self.0[1],
        };
        let (mut a, mut b) = (range.start, range.end);
        let mut found = Vec::new();
        for level in 0..=levels.len() {
            let ends = |n: usize| match level.checked_sub(1) {
                None => [n as u32; 2],
                Some(l) => levels[l][n],
            };
            // What fills no group of the next level is looked at here.
            let last = level == levels.len();
            while a < b && (last || a % GROUP != 0) {
                found.push(ends(a));
                a += 1;
            }
            while a < b && b % GROUP != 0 {
                b -= 1;
                found.push(ends(b));
            }
            if a == b {
                break;
            }
            (a, b) = (a / GROUP, b / GROUP);
        }
        Self::widest(line, side, found.into_iter()).map(|n| n as usize)
    }
}
/// The sums of the curves in sight. Points never change in place, so each is
/// worked out once and kept for as long as anything else holds the points.
#[derive(Default)]
pub(super) struct Sums(RefCell<BTreeMap<usize, (Line, Rc<Sum>)>>);
impl Sums {
    /// Lets go of points that nothing else has any more.
    pub fn tidy(&mut self) {
        self.0.get_mut().retain(|_, (held, _)| held.is_shared());
    }
    fn of(&self, line: &Line) -> Rc<Sum> {
        let place = match line {
            Line::Volume((_, points)) => points.as_ptr() as usize,
            Line::Pan(_, (_, points)) => points.as_ptr() as usize,
            Line::Mute((_, points)) => points.as_ptr() as usize,
            Line::Spot(own) => own.points.as_ptr() as usize,
        };
        let mut all = self.0.borrow_mut();
        // The points are held here, so nothing else can be in their place.
        if let Some((held, sum)) = all.get(&place)
            && held.len() == line.len()
            && matches!(
                (held, line),
                (Line::Volume(_), Line::Volume(_))
                    | (Line::Pan(..), Line::Pan(..))
                    | (Line::Mute(_), Line::Mute(_))
                    | (Line::Spot(_), Line::Spot(_))
            )
        {
            return sum.clone();
        }
        all.retain(|_, (held, _)| held.is_shared());
        let sum = Rc::new(Sum::new(line));
        all.insert(place, (line.clone(), sum.clone()));
        sum
    }
}
/// The curve of a control for a lane, from 0 at its foot to 1 at its top.
pub(super) struct Trace(Line, Rc<Sum>, bool, Option<Points>);
impl Trace {
    pub fn suspended(&self) -> bool {
        self.2
    }
    fn part(at: At) -> f32 {
        match at {
            At::Level(level) | At::Trim(level) => mix::throw(level),
            // Left is up.
            At::Pan(_, at) => (1. - at) / 2.,
            // Muted is down.
            At::Mute(on) => f32::from(u8::from(!on)),
            At::Spot(at) => at,
        }
    }
    pub fn at(&self, frame: u64) -> f32 {
        self.0.at(frame).map_or(0., Self::part)
    }
    /// Visual levels, without applying mute or suspend. The editable points
    /// always belong to the main trace.
    pub fn trim_levels(&self, frame: u64) -> Option<[f32; 2]> {
        let trim = level_at((1., self.3.as_ref()?), frame);
        let At::Level(base) = self.0.at(frame)? else {
            return None;
        };
        Some([mix::throw(trim), mix::throw(base * trim)])
    }
    pub fn before(&self, frame: u64) -> usize {
        self.0.before(frame)
    }
    /// The frame and the height of a point.
    pub fn point(&self, n: usize) -> (u64, f32) {
        let frame = self.0.frame(n);
        (frame, self.at(frame))
    }
    /// The numbers of the lowest and the highest of these points.
    pub fn ends(&self, points: Range<usize>) -> [usize; 2] {
        self.1.over(&self.0, self.0.side(), points)
    }
    /// Where the curve stood until this point, if it jumps there.
    pub fn held(&self, n: usize) -> Option<f32> {
        let last = n.checked_sub(1).filter(|n| self.0.is_step(*n))?;
        Some(self.point(last).1)
    }
    /// The heights that have a line of their own.
    pub fn marks(&self) -> Vec<(f32, &'static str)> {
        match self.0 {
            Line::Volume(_) => [(4., "+12"), (1., "0"), (0.251_19, "-12")]
                .map(|(gain, name)| (mix::throw(gain), name))
                .to_vec(),
            Line::Pan(..) => vec![(1., "L"), (0.5, "C"), (0., "R")],
            Line::Mute(_) => vec![(1., "on"), (0., "muted")],
            Line::Spot(_) => vec![(1., "max"), (0., "min")],
        }
    }
}

/// What a control did while it was held.
#[derive(Clone, Debug)]
enum Moves {
    Level(Ride),
    Trim(Ride),
    Pan(PanRide),
    Mute(MuteRide),
}
impl Moves {
    fn new(frame: u64, to: At) -> Self {
        match to {
            At::Level(level) | At::Spot(level) => {
                let mut ride = Ride::default();
                ride.note(frame, level);
                Self::Level(ride)
            }
            At::Trim(level) => {
                let mut ride = Ride::default();
                ride.note(frame, level);
                Self::Trim(ride)
            }
            At::Pan(_, at) => Self::Pan(PanRide::new(frame, at)),
            At::Mute(on) => Self::Mute(MuteRide::new(frame, on)),
        }
    }
    fn note(&mut self, frame: u64, to: At) {
        match (self, to) {
            (Self::Level(ride), At::Level(level) | At::Spot(level)) => ride.note(frame, level),
            (Self::Trim(ride), At::Trim(level)) => ride.note(frame, level),
            (Self::Pan(ride), At::Pan(_, at)) => ride.note(frame, at),
            (Self::Mute(ride), At::Mute(on)) => ride.note(frame, on),
            _ => {}
        }
    }
    fn last(&self) -> Option<u64> {
        match self {
            Self::Level(ride) | Self::Trim(ride) => ride.last().map(|l| l.0),
            Self::Pan(ride) => ride.last(),
            Self::Mute(ride) => Some(ride.last()),
        }
    }
    fn smooth(&mut self, near: u64, degree: Option<brotools_engine::Thin>) {
        match self {
            Self::Level(ride) | Self::Trim(ride) => ride.smooth(near, degree),
            Self::Pan(ride) => ride.smooth(near, degree),
            Self::Mute(_) => {}
        }
    }
    fn restart(&mut self) {
        match self {
            Self::Level(ride) | Self::Trim(ride) => ride.restart(),
            Self::Pan(ride) => ride.restart(),
            Self::Mute(ride) => ride.restart(),
        }
    }
}

/// A control that is being written, or was and waits for the session.
#[derive(Clone)]
struct Hold {
    /// The target of a pass is fixed when it starts, even if preferences change.
    separate: bool,
    track: usize,
    what: What,
    /// Where the control stands.
    level: At,
    /// The one that is heard, which is the one to write.
    heard: At,
    /// Those that nobody has heard yet, with what the strips that they change
    /// are marked with until then.
    waits: Vec<(u64, At)>,
    ride: Moves,
    /// The part that the session does not have yet.
    rest: Moves,
    hands: Hands,
    open: bool,
    /// Nobody has heard it yet, so nothing is written. It begins where the stream
    /// tells that it does.
    fresh: bool,
    /// An explicit punch awaits the stream even without a hand on the control.
    primed: bool,
    /// It was moved meanwhile, and that is no edit of its own.
    moved: bool,
    /// The step that is open was begun for this one and its group.
    grouped: bool,
    /// Until then a control without automation is moved in the session itself.
    /// This is where it stood, unless that edit is done.
    stood: Option<At>,
    /// What the session had before the moves, and has with them.
    wrote: Option<(Line, Line)>,
    /// Where a mute was pressed last. It is played from here on.
    from: u64,
    /// Where it was heard first in this pass.
    began: u64,
    /// The points that only its way back has put into the curve below.
    way: BTreeSet<u64>,
}
impl Hold {
    /// The tracks whose sound it changes.
    fn led(&self, doc: &Session) -> BTreeSet<usize> {
        doc.led_by(&BTreeSet::from([self.track]))
    }
    fn is(&self, track: usize, what: What) -> bool {
        (self.track, self.what) == (track, what)
    }
    /// What is heard goes on up to this frame. Between looks that are no further
    /// apart than `near` a fader glides, and otherwise it has stood there.
    fn note(&mut self, at: u64, near: u64) {
        for ride in [&mut self.ride, &mut self.rest] {
            if ride.last().is_some_and(|last| last + near < at) {
                ride.note(at - 1, self.heard);
            }
            ride.note(at, self.heard);
        }
    }
    /// The level of the last one that was marked with this or less is heard from
    /// this frame on. Returns whether there is one.
    fn hear(&mut self, mark: u64, at: u64, near: u64) -> bool {
        let count = self.waits.partition_point(|w| w.0 <= mark);
        let Some((_, level)) = self.waits.drain(..count).next_back() else {
            return false;
        };
        if std::mem::take(&mut self.fresh) {
            self.moved = false;
            self.began = at;
            self.ride = Moves::new(at, level);
            self.rest = self.ride.clone();
        } else {
            self.note(at, near);
        }
        self.heard = level;
        self.note(at, near);
        true
    }
    /// A mute turns here, ahead of what was noted of it already.
    fn back_to(&mut self, at: u64) {
        for ride in [&mut self.ride, &mut self.rest] {
            if let Moves::Mute(ride) = ride {
                ride.back_to(at);
            }
        }
    }
    /// Nobody has heard it, and it is there from the first sound on.
    fn preset(&mut self, level: At) {
        (self.level, self.heard) = (level, level);
        self.ride = Moves::new(self.from, level);
        self.rest = self.ride.clone();
        self.waits.iter_mut().for_each(|w| w.1 = level);
    }
    /// Where a mute that nobody presses any more meets the next one that was there,
    /// if that is up to this frame.
    fn meets(&self, now: Option<Line>, at: u64) -> Option<u64> {
        let Moves::Mute(ride) = &self.ride else {
            return None;
        };
        let old = self.wrote.as_ref().map(|w| &w.0).or(now.as_ref());
        let Some(Line::Mute((_, points))) = old else {
            return None;
        };
        let next = points.iter().find(|p| p.frame > ride.turned())?;
        (self.open && !self.fresh && next.frame <= at).then_some(next.frame)
    }
    /// An edit made the curve with its way back the one below. Tells the points of that
    /// way from those that were there and those that the edit has put or changed.
    fn part(&mut self, was: &Line, edited: &Line, done: &Line) {
        let base = self.wrote.as_ref().map_or(was, |w| &w.0);
        let value = |line: &Line, frame| line.at(frame).map(At::number);
        let own = |&f: &u64| {
            let mine = self.way.contains(&f) || !base.has(f);
            let same = was.has(f) && value(was, f) == value(edited, f);
            !edited.has(f) || mine && same
        };
        let from = self.rest.last().map_or(0, |last| last + 1);
        self.way = done.ahead(from).filter(own).collect();
    }
    /// The moves over `now`, which the track has. If that is no longer what
    /// was written, an edit came between and has the earlier ones in it.
    fn over(&self, now: &Line, back: u64) -> Result<(Line, Moves, Line)> {
        let mut ride = self.ride.clone();
        let base = match &self.wrote {
            Some((base, done)) if done == now => base.clone(),
            Some(_) => {
                ride = self.rest.clone();
                now.clone()
            }
            None => now.clone(),
        };
        let done = match (&base, &ride) {
            (Line::Volume(line), Moves::Trim(pass)) if self.separate => {
                Line::Volume(write(line, pass, back)?)
            }
            _ => base.write(now, &ride, back)?,
        };
        Ok((base, ride, done))
    }
}
/// A playback that is written, and where the tracks of its mixer are by now.
#[derive(Clone)]
struct Stream {
    ctrl: Arc<Control>,
    mixer: brotools_engine::Mixer,
    places: Option<Vec<Option<usize>>>,
}
impl Stream {
    fn place(&self, i: usize) -> Option<usize> {
        match &self.places {
            Some(places) => places.get(i).copied().flatten(),
            None => Some(i),
        }
    }
    /// The marks that were heard on each of so many tracks.
    fn taken(&self, tracks: usize, side: usize) -> Vec<Heard> {
        let mut all = vec![Heard::new(); tracks];
        let count = self.places.as_ref().map_or(tracks, Vec::len);
        for i in 0..count {
            if let Some(own) = self.place(i).and_then(|n| all.get_mut(n)) {
                own.extend(self.mixer.taken(i, side).iter().filter(|t| t[0] > 0));
            }
        }
        all
    }
}
/// What was written of a control, and whether that goes on.
type Tail = ((usize, What), bool, bool, Moves);
/// Marks that were heard on a strip, with the frame and the turn of each.
type Heard = Vec<[u64; 3]>;
/// A control remembered between passes, including the value the stream heard.
#[derive(Clone, Copy)]
struct Remembered {
    track: usize,
    what: What,
    value: At,
}
impl Remembered {
    fn matches(self, riding: &Riding, doc: &Session) -> bool {
        let Some(track) = doc.tracks.get(self.track) else {
            return false;
        };
        fits(track)
            && doc.is_active(self.track)
            && self.what.is_there(track)
            && !riding.memory.isolated(self.track, self.what)
            && !riding.is_held(self.track, self.what)
            && !riding.leaving.contains(&self.track)
            && riding.may_write(doc, self.track, self.what)
            && riding.trims(doc, self.track, self.what) == matches!(self.value, At::Trim(_))
    }
}
#[derive(Clone)]
struct Join {
    frame: u64,
    controls: Vec<Remembered>,
    /// Never join the stream that produced the stop point.
    ready: bool,
}
#[derive(Clone, Default)]
pub(super) struct Riding {
    pub auto_join: bool,
    pub memory: preview::Memory,
    join: Option<Join>,
    /// The playback that can be written, after those that it goes on from. What
    /// was heard of them counts until it has begun.
    streams: Vec<Stream>,
    /// An undo ended the pass. Tracks in write mode wait for the next one.
    spent: bool,
    /// In the order they began. A control has at most one that is open.
    holds: Vec<Hold>,
    /// How far the pass has been followed, and the turns of the loop by then.
    place: Option<(u64, u64)>,
    /// Where the pass began or a pause ended, and the turns by then.
    first: Option<(u64, u64)>,
    /// Tracks in write mode that a pass has written. Another one would erase
    /// it, so they go on in touch mode.
    punched: BTreeSet<usize>,
    /// Takes that were only chosen during this pass. Write mode leaves their mutes
    /// alone until one is pressed.
    picked: BTreeSet<usize>,
    /// The Automation window.
    pub writing: auto_window::Writing,
    /// How far to write once a pass ends, and whether the next one does so too.
    pub on_stop: Option<(to::To, bool)>,
    /// Tracks in write mode that had a control written until it was barred. They
    /// go on in touch mode once the pass is over.
    passed: BTreeSet<usize>,
    /// The strips that are let go right now, and the mark that tells of it.
    release: Option<(BTreeSet<usize>, u64)>,
    /// The stream had no room to let go of what is barred, so that is tried again.
    letting: bool,
    /// These are taken out of write mode, so nothing begins there.
    leaving: BTreeSet<usize>,
    /// What was written while an edit was prepared, and whether that goes on.
    tails: Option<Vec<Tail>>,
    /// What the stream plays by.
    sent: Sent,
    /// What has changed in curves that the player may not have taken, by their
    /// numbers. Those that replace them have to bring it again.
    owed: Vec<(u64, Owed)>,
    /// How late each of its strips is.
    delays: brotools_engine::Delays,
    /// It had no room for the next ones, so all that was set waits here and is
    /// tried again.
    late: bool,
    /// The step that is open has only what was simply set so far.
    bare: bool,
    /// A mute was heard, and the next turn of a loop has to play it from there.
    turned: bool,
    /// The points of the plug-ins that the stream was made with.
    made: plugs::Made,
    /// The last mark that was given out.
    marks: u64,
    /// The last marks of presses that others followed before they were heard. Each
    /// of them is a step of its own.
    bounds: Vec<u64>,
    /// Streams that brought another loop, each with the loop before it.
    pub loops: Vec<(Arc<Control>, Option<Range<u64>>)>,
    /// Whose controls are being moved.
    pub hand: Hand,
    /// Set only while dispatching a mouse gesture begun with Start.
    pub isolated: bool,
    /// How controls are let go, and what happens to what they wrote.
    pub usual: usual::Usual,
}
impl Riding {
    fn participants(&self, doc: &Session, i: usize, what: What) -> BTreeSet<usize> {
        if !self.isolated {
            doc.followers(i, what.attribute())
        } else if what.side().is_some() {
            [i].into()
        } else {
            &doc.linked([i]) | &[i].into()
        }
    }
    /// The frames in which a control returns to its earlier automation.
    fn back(&self, doc: &Session) -> u64 {
        u64::from(doc.sample_rate) * u64::from(self.usual.auto_match) / 1_000
    }
    /// When a hand that is not felt is taken to be gone.
    fn rest(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.usual.touch.into())
    }
    /// A new stream plays by the curves of this session.
    pub fn fresh(&mut self, heard: &Session, delays: brotools_engine::Delays) {
        self.sent = Sent::of(&heard.tracks);
        self.made = plugs::made(heard);
        self.delays = delays;
        self.late = false;
        self.owed.clear();
    }
    /// This stream plays, in place of another one if that `goes_on` in it.
    pub fn begin(&mut self, play: &Playback, goes_on: bool) {
        if !goes_on {
            self.streams.clear();
            if let Some(join) = &mut self.join {
                join.ready = true;
            }
        }
        self.streams.push(Stream {
            ctrl: play.ctrl.clone(),
            mixer: play.mixer.clone(),
            places: None,
        });
        if !goes_on {
            (self.place, self.first, self.spent) = (None, None, false);
            self.bounds.clear();
            self.loops.clear();
        }
    }
    /// The loop in which this turn was played, given that of the last stream. Until
    /// another one has begun, that is the loop of the one before.
    pub fn loop_of(&self, turn: u64, last: &Option<Range<u64>>) -> Option<Range<u64>> {
        let before = self.loops.iter().find(|(ctrl, _)| {
            let begun = ctrl.begun.load(std::sync::atomic::Ordering::Acquire);
            !begun || turn < ctrl.inherited.load(Relaxed)
        });
        before.map_or(last, |l| &l.1).clone()
    }
    /// Playback starts anew, and does not go on after a pause.
    pub fn start_over(&mut self) {
        self.picked.clear();
    }
    /// The session has other tracks. `places` has the new place of each.
    pub fn follow(&mut self, places: &[Option<usize>]) {
        let place = |i: usize| places.get(i).copied().flatten();
        self.memory.remap(|i, w| Some((place(i)?, w)));
        if let Some(join) = &mut self.join {
            join.controls.retain_mut(|c| {
                let Some(n) = place(c.track) else {
                    return false;
                };
                c.track = n;
                true
            });
            if join.controls.is_empty() {
                self.join = None;
            }
        }
        self.holds.retain_mut(|h| {
            let there = place(h.track);
            h.track = there.unwrap_or(h.track);
            there.is_some()
        });
        for own in [&mut self.punched, &mut self.picked, &mut self.passed] {
            *own = own.iter().filter_map(|&i| place(i)).collect();
        }
        for stream in &mut self.streams {
            stream.places = Some(match &stream.places {
                Some(old) => old.iter().map(|p| p.and_then(place)).collect(),
                None => places.to_vec(),
            });
        }
    }
    /// An edit may have chosen takes. In a pause the same pass goes on after it, and
    /// leaves their mutes alone as if they had been chosen by a press.
    pub fn note_choices(&mut self, old: &Session, new: &Session, places: &[Option<usize>]) {
        let now = new.chosen();
        for (i, (was, place)) in old.chosen().into_iter().zip(places).enumerate() {
            if !was && place.and_then(|n| now.get(n).copied()).unwrap_or(false) {
                self.picked.insert(i);
            }
        }
    }
    /// An edit may have taken a send away or put another one in its slot. Nobody
    /// holds that one. `places` has the new place of each track.
    pub fn check_sends(
        &mut self,
        old: &Session,
        new: &Session,
        places: &[Option<usize>],
        trail: Option<&plugins::Trail>,
    ) {
        self.memory.remap(|i, w| {
            let n = places.get(i).copied().flatten()?;
            Some((
                i,
                w.moved(trail, i, old.tracks.get(i)?, new.tracks.get(n)?)?,
            ))
        });
        if let Some(join) = &mut self.join {
            join.controls.retain_mut(|c| {
                let Some(n) = places.get(c.track).copied().flatten() else {
                    return false;
                };
                let Some(w) = c
                    .what
                    .moved(trail, c.track, &old.tracks[c.track], &new.tracks[n])
                else {
                    return false;
                };
                c.what = w;
                true
            });
        }
        self.holds.retain_mut(|h| {
            let there = places.get(h.track).copied().flatten();
            let pair = old
                .tracks
                .get(h.track)
                .zip(there.and_then(|n| new.tracks.get(n)));
            let Some((a, b)) = pair else { return true };
            let now = h.what.moved(trail, h.track, a, b);
            h.what = now.unwrap_or(h.what);
            now.is_some()
        });
    }
    /// Another session.
    pub fn forget(&mut self) {
        self.memory = Default::default();
        (self.streams, self.holds, self.place) = Default::default();
        self.punched.clear();
        self.picked.clear();
        self.passed.clear();
        (self.writing, self.on_stop) = Default::default();
        (self.auto_join, self.join) = Default::default();
        self.bounds.clear();
    }
    /// There are moves that the session does not have yet.
    pub fn waits(&self) -> bool {
        self.is_written() || self.holds.iter().any(|h| h.moved)
    }
    /// The same without those that nobody has heard.
    fn is_written(&self) -> bool {
        self.holds.iter().any(|h| !h.fresh) || !self.punched.is_empty()
    }
    /// Something was moved that is written if the stream begins with it.
    pub fn is_early(&self) -> bool {
        self.holds.iter().any(|h| h.stood.is_some())
    }
    /// What was set is an edit already, as nothing can be written with it.
    pub fn is_done(&self) -> bool {
        self.bare && !self.holds.iter().any(|h| h.grouped)
    }
    /// Those moves are part of an edit that is done.
    pub fn settle(&mut self) {
        self.holds.iter_mut().for_each(|h| h.stood = None);
    }
    /// This is barred, and the stream has yet to let go of it.
    fn leaves(&self, doc: &Session, i: usize, what: What) -> bool {
        self.letting && self.open(i, what).is_some() && self.bar(doc, i, what).is_some()
    }
    /// Takes the hands off all controls that may not be written any more. The
    /// session has what was written of them.
    pub fn let_barred_go(&mut self, doc: Option<&Session>) {
        let Some(doc) = doc.filter(|_| !self.letting) else {
            return;
        };
        self.prune_memory(doc);
        for n in (0..self.holds.len()).rev() {
            let hold = &self.holds[n];
            if self.bar(doc, hold.track, hold.what).is_some() {
                self.note_passed(doc, n);
                self.holds.remove(n);
            }
        }
    }
    fn note_passed(&mut self, doc: &Session, n: usize) {
        let hold = &self.holds[n];
        let mode = doc.tracks[hold.track].props.automation.mode;
        if !hold.fresh && mode == AutomationMode::Write {
            self.passed.insert(hold.track);
        }
    }
    /// The pass is over for these too. Returns whether there are any.
    fn punch_passed(&mut self, doc: &Session) -> bool {
        let mut all = std::mem::take(&mut self.passed);
        all.retain(|&i| doc.tracks[i].props.automation.mode == AutomationMode::Write);
        let any = !all.is_empty();
        self.punched.append(&mut all);
        any
    }
    /// Whether any control of this kind is being written.
    pub fn writes_now(&self, which: impl Fn(What) -> bool) -> bool {
        let mut open = self.holds.iter().filter(|h| h.open && !h.fresh);
        open.any(|h| which(h.what))
    }
    pub fn mode(&self, doc: &Session, i: usize) -> AutomationMode {
        match self.punched.contains(&i) {
            true => AutomationMode::Touch,
            false => doc.tracks[i].props.automation.mode,
        }
    }
    fn mode_of(&self, doc: &Session, i: usize, what: What) -> AutomationMode {
        match self.punched.contains(&i) {
            true => AutomationMode::Touch,
            false => what.mode(&doc.tracks[i]),
        }
    }
    pub fn join_marker(&self) -> Option<u64> {
        self.join
            .as_ref()
            .filter(|_| self.auto_join)
            .map(|j| j.frame)
    }
    fn latches(&self, doc: &Session, i: usize, what: What) -> bool {
        match self.mode_of(doc, i, what) {
            AutomationMode::Latch => true,
            AutomationMode::TouchLatch => what != What::Volume,
            _ => false,
        }
    }
    fn remember_join(&mut self, doc: &Session, frame: u64) {
        let writing = self.holds.iter().filter(|h| h.open && !h.fresh);
        let controls = writing
            .filter(|h| self.latches(doc, h.track, h.what) && self.may_write(doc, h.track, h.what))
            .map(|h| Remembered {
                track: h.track,
                what: h.what,
                value: h.heard,
            })
            .collect::<Vec<_>>();
        if !controls.is_empty() {
            self.join = Some(Join {
                frame,
                controls,
                ready: false,
            });
        }
    }
    /// Only arm a new hold. As with a hand, no point is written until the
    /// stream confirms the change. Safe and manually held controls stay put.
    fn resume_join(&mut self, doc: &Session, at: u64) -> bool {
        let Some(join) = self.join.as_ref() else {
            return false;
        };
        if self.spent || !join.ready || self.first.is_none_or(|p| p.0 >= join.frame) {
            return false;
        }
        let controls = join.controls.clone();
        let chosen = doc.chosen();
        let mut began = false;
        for control in controls {
            let Remembered { track, what, value } = control;
            if !control.matches(self, doc)
                || !self.latches(doc, track, what)
                || (what == What::Mute && (!chosen[track] || self.picked.contains(&track)))
            {
                continue;
            }
            if let At::Trim(by) = value
                && let Some(Line::Volume(line)) = what.line(&doc.tracks[track])
                && peak(&line) * by > MOST * MOST
            {
                continue;
            }
            self.hold(doc, track, what, value, at);
            began = true;
        }
        if began {
            self.join = None;
        }
        began
    }
    /// Begins to hold a control, once that is heard.
    fn hold(&mut self, doc: &Session, track: usize, what: What, level: At, at: u64) {
        self.marks += 1;
        self.holds.push(Hold {
            separate: matches!(level, At::Trim(_))
                && (self.usual.coalesce != usual::Coalesce::Pass
                    || what.has_trim(&doc.tracks[track])),
            fresh: true,
            waits: vec![(self.marks, level)],
            ..new(track, what, level, at)
        });
    }
    /// The newest mark that belongs on each strip, as holds are heard on all
    /// tracks that they lead.
    fn marked(&self, doc: &Session) -> BTreeMap<usize, u64> {
        let mut marks = BTreeMap::new();
        if let Some((strips, mark)) = &self.release {
            marks.extend(strips.iter().map(|&i| (i, *mark)));
        }
        for hold in self.holds.iter().filter(|h| h.open) {
            let Some(&(last, _)) = hold.waits.last() else {
                continue;
            };
            for i in hold.led(doc) {
                let mark = marks.entry(i).or_default();
                *mark = last.max(*mark);
            }
        }
        marks
    }
    pub fn is_held(&self, i: usize, what: What) -> bool {
        self.open(i, what).is_some()
    }
    fn open(&self, i: usize, what: What) -> Option<&Hold> {
        self.holds.iter().find(|h| h.open && h.is(i, what))
    }
    /// A control of a track with all moves that are over.
    fn line(&self, doc: &Session, i: usize, what: What) -> Option<Line> {
        self.pass_line(doc, i, what, false)
    }
    fn pass_line(&self, doc: &Session, i: usize, what: What, separate: bool) -> Option<Line> {
        let mut now = what.pass_line(&doc.tracks[i], separate)?;
        for hold in self
            .holds
            .iter()
            .filter(|h| !h.open && h.is(i, what) && h.separate == separate)
        {
            if let Ok((.., done)) = hold.over(&now, self.back(doc)) {
                now = done;
            }
        }
        Some(now)
    }
    /// Its curve for a lane, with all that was written.
    pub fn trace(&self, doc: &Session, i: usize, what: What, sums: &Sums) -> Option<Trace> {
        let line = self.line(doc, i, what)?;
        let sum = sums.of(&line);
        let trim = if matches!(what, What::Volume | What::Send(_)) {
            match self.pass_line(doc, i, what, true) {
                Some(Line::Volume((_, points))) if !points.is_empty() => Some(points),
                _ => None,
            }
        } else {
            None
        };
        Some(Trace(line, sum, what.suspended(&doc.tracks[i]), trim))
    }
    /// The value that its automation has here, also while that is off.
    pub fn value(&self, doc: &Session, i: usize, what: What, at: u64) -> Option<f32> {
        self.line(doc, i, what)?.at(at).map(|at| match at {
            At::Level(v) | At::Pan(_, v) | At::Spot(v) | At::Trim(v) => v,
            At::Mute(on) => f32::from(u8::from(!on)),
        })
    }
    /// A hand is on it, or was and the session does not have that yet.
    pub fn is_written_by_hand(&self, i: usize, what: What) -> bool {
        self.holds.iter().any(|h| h.is(i, what))
    }
    /// Where it stands, in words.
    pub fn reads(&self, doc: &Session, i: usize, what: What, at: u64) -> Option<String> {
        Some(match self.own(doc, i, what, at)? {
            At::Level(level) | At::Trim(level) => format!("{} dB", mix::written(level)),
            At::Pan(_, at) => tracks::pan_text(at),
            At::Mute(true) => "muted".into(),
            At::Mute(false) => "not muted".into(),
            At::Spot(at) => what.reads(&doc.tracks[i], at),
        })
    }
    fn own(&self, doc: &Session, i: usize, what: What, at: u64) -> Option<At> {
        if let Some(v) = self.audition(doc, i, what) {
            return Some(v);
        }
        if let Some(hold) = self.open(i, what) {
            return Some(hold.level);
        }
        let track = &doc.tracks[i];
        if self.trims(doc, i, what) {
            let line = self.pass_line(doc, i, what, true)?;
            let At::Level(level) = line.at(at)? else {
                return None;
            };
            return Some(At::Trim(level));
        }
        // In regular automation modes a fader writes its own playlist.
        // Playback applies any uncoalesced Trim on top exactly once.
        if what.has_trim(track) && !track.is_automation_off() && !what.suspended(track) {
            return self.line(doc, i, what)?.at(at);
        }
        if !self.holds.iter().any(|h| h.is(i, what)) {
            return what.at(&doc.tracks[i], at);
        }
        self.line(doc, i, what)?.at(at)
    }
    /// Whether it is muted at this moment. The button of a take that is not chosen
    /// only says so.
    pub fn mute(&self, doc: &Session, i: usize, at: u64) -> bool {
        let track = &doc.tracks[i];
        if track.take.is_some() && track.mute && !doc.chosen()[i] {
            return true;
        }
        matches!(self.own(doc, i, What::Mute, at), Some(At::Mute(true)))
    }
    /// Where a fader stands at this moment, moved by its automation, by a hand
    /// and by the VCA masters above it.
    pub fn fader(&self, doc: &Session, i: usize, at: u64) -> f32 {
        // It shows by how much it changes what is there.
        if self.trims(doc, i, What::Volume) {
            let level = self.own(doc, i, What::Volume, at);
            return match level {
                Some(At::Trim(level)) => level,
                _ => 1.,
            };
        }
        doc.fader_with(i, |n| match self.own(doc, n, What::Volume, at) {
            Some(At::Level(level)) => level,
            Some(At::Trim(level)) => {
                level * level_at((doc.tracks[n].gain, &doc.tracks[n].gain_points), at)
            }
            _ => doc.tracks[n].level_at(at),
        })
    }
    /// The same for its pan. A track with a balance has none.
    pub fn place(&self, doc: &Session, i: usize, at: u64) -> Option<Pan> {
        self.pan(doc, i, What::Pan, at)
    }
    /// The pan that has these two sides.
    fn pan(&self, doc: &Session, i: usize, of: impl Fn(PanSide) -> What, at: u64) -> Option<Pan> {
        let track = &doc.tracks[i];
        let mut pan = owner!(of(PanSide::Left), track, get, own => own.place_at(at))??;
        for side in [PanSide::Left, PanSide::Right] {
            if let Some(At::Pan(side, at)) = self.own(doc, i, of(side), at) {
                side.set(&mut pan, at);
            }
        }
        Some(pan)
    }
    /// A track with its fader, its pan and its sends there.
    pub fn shown<'a>(&self, doc: &'a Session, i: usize, at: u64) -> Cow<'a, Track> {
        let mut track = groups::shown(doc, i);
        let gain = self.fader(doc, i, at);
        if track.gain != gain {
            track.to_mut().gain = gain;
        }
        let pan = self.place(doc, i, at);
        if track.pan != pan {
            track.to_mut().pan = pan;
        }
        let mute = self.mute(doc, i, at);
        if track.mute != mute {
            track.to_mut().mute = mute;
        }
        for (n, send) in (0..=u8::MAX).zip(&doc.tracks[i].routing.sends) {
            let what = What::Send(n);
            if let Some(to) = self
                .own(doc, i, what, at)
                .filter(|to| *to != At::Level(send.level()) || self.trims(doc, i, what))
            {
                what.set(track.to_mut(), to);
            }
            let mute = self.own(doc, i, What::SendMute(n), at);
            if let Some(to) = mute.filter(|to| *to != At::Mute(send.mute)) {
                What::SendMute(n).set(track.to_mut(), to);
            }
            let pan = self.pan(doc, i, |side| What::SendPan(n, side), at);
            if let Some(pan) = pan.filter(|_| pan != send.place()) {
                track.to_mut().routing.sends[usize::from(n)].set_place(pan);
            }
        }
        track
    }
    /// A mute that is held, as it is played: by the very moves that will be
    /// written, so that it ends where they do, however late the window looks.
    fn sound(&self, doc: &Session, hold: &Hold) -> Option<Mutes> {
        let At::Mute(on) = hold.level else {
            return None;
        };
        let (base, mut ride) = self.pressed(doc, hold)?;
        let end = self.meeting(doc, hold).map_or(END, |frame| frame - 1);
        ride.note(end, on);
        let (_, points) = write_mutes(&base, &ride).ok()?;
        Some((
            on,
            points.iter().copied().filter(|p| p.frame < END).collect(),
        ))
    }
    /// Whether what is written of this control changes what is there.
    pub fn trims(&self, doc: &Session, i: usize, what: What) -> bool {
        let track = &doc.tracks[i];
        let own =
            track.props.automation.trim && !track.is_automation_off() && !what.suspended(track);
        own && matches!(what, What::Volume | What::Send(_))
    }
    /// The curve below one that is trimmed.
    fn below(&self, doc: &Session, hold: &Hold) -> Option<Line> {
        let now = self.line(doc, hold.track, hold.what)?;
        if hold.separate {
            return Some(now);
        }
        Some(match &hold.wrote {
            Some((base, done)) if *done == now => base.clone(),
            _ => now,
        })
    }
    /// What was there, and all presses since, with one that nobody has heard yet.
    fn pressed(&self, doc: &Session, hold: &Hold) -> Option<(Mutes, MuteRide)> {
        let (Moves::Mute(ride), Moves::Mute(rest), At::Mute(on)) =
            (&hold.ride, &hold.rest, hold.level)
        else {
            return None;
        };
        let Some(Line::Mute(now)) = self.line(doc, hold.track, hold.what) else {
            return None;
        };
        if hold.fresh {
            return Some((now, MuteRide::new(hold.from, on)));
        }
        let (base, mut ride) = match &hold.wrote {
            Some((Line::Mute(base), Line::Mute(done))) if *done == now => {
                (base.clone(), ride.clone())
            }
            Some(_) => (now, rest.clone()),
            None => (now, ride.clone()),
        };
        if !hold.waits.is_empty() {
            ride.back_to(hold.from);
            ride.note(hold.from, on);
        }
        Some((base, ride))
    }
    /// Where a mute that is held gives way to the next one that was there.
    fn meeting(&self, doc: &Session, hold: &Hold) -> Option<u64> {
        if self.mode_of(doc, hold.track, hold.what) != AutomationMode::Touch {
            return None;
        }
        let ((_, points), ride) = self.pressed(doc, hold)?;
        let next = points.iter().find(|p| p.frame > ride.turned())?;
        Some(next.frame)
    }
    /// The session as it sounds: held controls stand where they are, and
    /// all others have what was written.
    pub fn staged<'a>(&self, doc: &'a Session) -> Cow<'a, Session> {
        if self.holds.is_empty() && !self.memory.sounds() {
            return Cow::Borrowed(doc);
        }
        let mut out = doc.clone();
        if self.holds.iter().any(|h| h.what == What::Mute) {
            out.note_chosen();
        }
        let held = self.holds.iter().map(|h| (h.track, h.what));
        for (i, what) in held.collect::<BTreeSet<_>>() {
            let track = &mut out.tracks[i];
            match self.open(i, what) {
                Some(hold) if hold.separate => {
                    if let At::Trim(gain) = hold.level {
                        let points = vec![GainPoint {
                            frame: 0,
                            gain,
                            step: true,
                        }]
                        .into();
                        what.give_pass(track, Line::Volume((1., points)), true);
                    }
                }
                Some(hold) if matches!(hold.level, At::Trim(_)) => {
                    if let (At::Trim(by), Some(Line::Volume((gain, points)))) =
                        (hold.level, self.below(doc, hold))
                    {
                        what.give(track, Line::Volume(trimmed((gain, points), by)));
                    }
                }
                Some(hold) if what.is_mute() => {
                    if let Some(line) = self.sound(doc, hold) {
                        what.give(track, Line::Mute(line));
                    }
                }
                Some(hold) => {
                    what.stand(track, hold.level);
                    // A send takes no more than that by its level alone.
                    if let (Some(n), At::Level(level)) = (what.slot(), hold.level)
                        && let Some(send) = track.routing.sends.get_mut(n)
                    {
                        send.hold(level);
                    }
                }
                None => {
                    if self.holds.iter().any(|h| h.is(i, what) && h.separate)
                        && let Some(line) = self.pass_line(doc, i, what, true)
                    {
                        what.give_pass(track, line, true);
                    }
                    if let Some(line) = self.line(doc, i, what) {
                        what.put(track, line);
                    }
                }
            }
        }
        self.stage_preview(doc, &mut out);
        Cow::Owned(out)
    }
    /// What the stream should play by instead, if any of it differs.
    fn changed(&self, tracks: &[Track]) -> Option<Sent> {
        let mut next = Sent::of(tracks);
        if next.curves.len() != self.sent.curves.len() {
            return None;
        }
        let mut same = true;
        for (next, sent) in next.curves.iter_mut().zip(&self.sent.curves) {
            match Arc::ptr_eq(next, sent) || next == sent {
                // It knows them by this very one.
                true => next.clone_from(sent),
                false => same = false,
            }
        }
        let moved = next.paths != self.sent.paths || next.gates != self.sent.gates;
        (!same || moved || next.turned(&self.sent).next().is_some()).then_some(next)
    }
    /// That for a player that is so late, and plays by what was sent before. Also
    /// what it brings beside the volumes, of which it always has all.
    fn curves(&self, next: &Sent) -> Result<(brotools_engine::Curves, Owed)> {
        let mut owed = next.differs(&self.sent);
        for (_, old) in &self.owed {
            owed.paths.extend(&old.paths);
            owed.gates.extend(&old.gates);
            owed.sends.extend(&old.sends);
        }
        let paths = owed.paths.iter().filter_map(|&i| {
            let (center, points) = next.paths.get(i)?;
            Some((i, &**points, *center))
        });
        let gates = owed.gates.iter();
        let gates = gates.filter_map(|&i| Some((i, &**next.gates.get(i)?)));
        let sends = owed.sends.iter();
        let sends = sends.filter_map(|&(i, n)| Some((i, n, next.sends.get(i)?.get(n)?)));
        let curves = brotools_engine::Curves::new(next.curves.clone())
            .pans(&self.delays, paths)?
            .gates(&self.delays, gates)?
            .sends(&self.delays, sends)?;
        Ok((curves, owed))
    }
}
/// Which pans, key gates and sends of which slots curves bring anew.
#[derive(Clone, Default)]
struct Owed {
    paths: BTreeSet<usize>,
    gates: BTreeSet<usize>,
    sends: BTreeSet<(usize, usize)>,
}
/// The volume curves of all tracks, and the pans that move with their level at
/// the center.
#[derive(Clone, Default)]
struct Sent {
    curves: Vec<Points>,
    paths: Vec<(f32, Arc<[PanPoint]>)>,
    sends: Vec<Vec<BusSend>>,
    /// The mutes that key inputs hear.
    gates: Vec<Points>,
}
impl Sent {
    fn of(tracks: &[Track]) -> Self {
        let path = |t: &Track| {
            let center = t.pan.filter(|_| !t.pan_points.is_empty());
            (center.map_or(0., |p| p.center), t.pan_points.clone())
        };
        Self {
            curves: tracks.iter().map(|t| t.gain_points.clone()).collect(),
            paths: tracks.iter().map(path).collect(),
            sends: tracks.iter().map(|t| t.routing.sends.clone()).collect(),
            gates: tracks.iter().map(|t| t.key_gate().clone()).collect(),
        }
    }
    fn differs(&self, old: &Self) -> Owed {
        let paths = self.paths.iter().zip(&old.paths).enumerate();
        let gates = self.gates.iter().zip(&old.gates).enumerate();
        Owed {
            paths: paths.filter(|(_, (a, b))| a != b).map(|p| p.0).collect(),
            gates: gates.filter(|(_, (a, b))| a != b).map(|p| p.0).collect(),
            sends: self.turned(old).map(|(i, n, _)| (i, n)).collect(),
        }
    }
    /// The sends that move otherwise than there, each with its track and slot.
    fn turned<'a>(&'a self, old: &'a Self) -> impl Iterator<Item = (usize, usize, &'a BusSend)> {
        let tracks = self.sends.iter().zip(&old.sends).enumerate();
        tracks.flat_map(|(i, (new, old))| {
            let moves = |s: &'a BusSend| {
                let center = s.pan.filter(|_| !s.pan_points.is_empty()).map(|p| p.center);
                (&s.gain_points, &s.pan_points, center)
            };
            let pairs = new.iter().zip(old).enumerate();
            let other = pairs.filter(move |(_, (new, old))| moves(new) != moves(old));
            other.map(move |(n, (new, _))| (i, n, new))
        })
    }
}
/// Behind all that is ever played.
const END: u64 = u64::MAX - 1;
/// Only a basic folder has no controls to write.
fn fits(track: &Track) -> bool {
    track.kind() != Kind::Folder
}
/// A hand is followed in steps no longer than this while the window keeps up.
fn near(doc: &Session) -> u64 {
    u64::from(doc.sample_rate) / 20
}

#[path = "riding_plugs.rs"]
pub(super) mod plugs;
#[path = "riding_preview.rs"]
pub(super) mod preview;
#[path = "riding_to.rs"]
pub(super) mod to;

impl Studio {
    /// Automation is written while the session plays. A take has its own plans
    /// for the session, so nothing is written during one, nor behind a dialog.
    fn rides(&self) -> bool {
        let counts = |p: &&Playback| p.ctrl.waits.load(Relaxed) > 0;
        let plays = self.ridden().is_some_and(|p| !counts(&p));
        plays && !self.paused && !self.taken()
    }
    /// The playback if it can be written, and is not that of a take.
    fn ridden(&self) -> Option<&Playback> {
        let of = &self.riding.streams.last()?.ctrl;
        self.playback.as_ref().filter(|p| Arc::ptr_eq(&p.ctrl, of))
    }
    /// Whether a control can be moved now. One that follows its automation can
    /// only be written.
    pub(super) fn is_loose(&self, i: usize, what: What) -> bool {
        let Some(doc) = &self.doc else { return false };
        let writes = (self.rides() || self.riding.memory.active() && !self.taken())
            && self.riding.may_write(doc, i, what);
        let held = self.riding.open(i, what).is_some() && !self.riding.leaves(doc, i, what);
        writes || held || !what.moves(&doc.tracks[i]) && !self.riding.trims(doc, i, what)
    }
    /// A hand is on this control, which moves its group too.
    pub(super) fn touch(&mut self, i: usize, what: What) {
        let known = self.doc.as_ref().is_some_and(|d| i < d.tracks.len());
        if known && self.preview_touch(i, what) {
            return;
        }
        if !known || !self.rides() || !self.is_loose(i, what) {
            return;
        }
        let at = self.now();
        let Some(doc) = &self.doc else { return };
        // A mono strip has no right knob that could lead others.
        if what.side() == Some(PanSide::Right) && what.rest(&doc.tracks[i]).is_none() {
            return;
        }
        let hand = self.riding.hand;
        let until = match hand {
            Hand::Desk(desk, id) if !self.surfaces.feels(desk, id) => Some(self.riding.rest()),
            Hand::Main(desk, id) if !self.surfaces.leads(desk, id) => Some(self.riding.rest()),
            Hand::Fader(desk, bond) => {
                let on = brotools_surface::Target::Bond(bond);
                let rests = !self.surfaces.holds(desk, on);
                rests.then(|| self.riding.rest())
            }
            Hand::Knob(..) | Hand::Turn(..) => Some(self.riding.rest()),
            _ => None,
        };
        let mut began = false;
        for n in self.riding.participants(doc, i, what) {
            let Some(what) = what.led(&doc.tracks[i], &doc.tracks[n]) else {
                continue;
            };
            if !self.riding.may_write(doc, n, what) || !fits(&doc.tracks[n]) {
                continue;
            }
            if self.riding.open(n, what).is_none() {
                let Some(level) = self.riding.own(doc, n, what, at) else {
                    continue;
                };
                self.riding.hold(doc, n, what, level, at);
                began = true;
            }
            let mut open = self.riding.holds.iter_mut().filter(|h| h.open);
            if let Some(hold) = open.find(|h| h.is(n, what)) {
                hold.hands.insert(hand, until);
            }
        }
        if began {
            self.mix();
        }
    }
    /// The hand is still where it was, on whatever it holds.
    pub(super) fn renew(&mut self, what: What) {
        let hand = self.riding.hand;
        let rest = self.riding.rest();
        let open = self.riding.holds.iter_mut();
        // The group can have the plug-in in other slots.
        let same = |own: What| match (own, what) {
            (What::Plugin(_, a), What::Plugin(_, b)) => a == b,
            (a, b) => a == b,
        };
        for hold in open.filter(|h| h.open && same(h.what)) {
            if let Some(Some(until)) = hold.hands.get_mut(&hand) {
                *until = rest;
            }
        }
    }
    /// Whoever this is true for has let go of all controls.
    pub(super) fn let_go(&mut self, who: impl Fn(Hand, Option<Instant>) -> bool) {
        // The stream may be further than the window has seen. It was held for
        // all of that.
        self.advance();
        let mut over = false;
        let begun = self.begun();
        let Some(doc) = &self.doc else { return };
        let punched = self.riding.punched.clone();
        for hold in self.riding.holds.iter_mut().filter(|h| h.open) {
            hold.hands.retain(|&hand, &mut until| !who(hand, until));
            let own = What::mode(hold.what, &doc.tracks[hold.track]);
            let mode = match punched.contains(&hold.track) {
                true => AutomationMode::Touch,
                false => own,
            };
            // Before anything was played, no mode has latched.
            let early = hold.fresh && !hold.primed && !begun && mode != AutomationMode::Write;
            // A short move ends once all of it was heard.
            let over_now = early || hold.what.is_brief(mode) && hold.waits.is_empty();
            if hold.hands.is_empty() && over_now {
                hold.open = false;
                over = true;
            }
        }
        if over {
            self.drop_fresh(|h| !h.open);
            self.write_rides();
            self.mix();
        }
    }
    /// Move a fader and its group to what the mixer shows as `goal`.
    pub(super) fn turn_volume(&mut self, i: usize, goal: f32) -> Result<Kept> {
        self.turn_control(i, What::Volume, goal)
    }
    /// Move a pan and its group. Both have as many sides.
    pub(super) fn turn_pan(&mut self, i: usize, was: Pan, goal: Pan) -> Result<()> {
        for side in [PanSide::Left, PanSide::Right] {
            if let Some(to) = side.of(goal).filter(|&to| side.of(was) != Some(to)) {
                self.turn_control(i, What::Pan(side), to)?;
            }
        }
        Ok(())
    }
    /// Move a balance, which nothing writes, and the pans of its group.
    pub(super) fn turn_balance(&mut self, i: usize, goal: f32) -> Result<()> {
        self.turn_control(i, What::Pan(PanSide::Left), goal)
            .map(drop)
    }
    pub(super) fn turn_control(&mut self, i: usize, what: What, goal: f32) -> Result<Kept> {
        if !self.is_loose(i, what) {
            return Ok(Some(self.tell_kept(i, what)));
        }
        self.touch(i, what);
        let at = self.now();
        let begun = self.begun();
        let Some(doc) = &mut self.doc else {
            return Ok(None);
        };
        // The group moves from where its controls are now.
        let before = doc.clone();
        let mut moved = doc.clone();
        // Each with its own control, as a plug-in can be in another slot there.
        moved.grouping.suspended |= self.riding.isolated;
        let group = self.riding.participants(doc, i, what).into_iter();
        let group = group.filter_map(|n| {
            let track = &doc.tracks[n];
            let own = what.led(&doc.tracks[i], track)?;
            (!own.is_spot() || !own.is_frozen(track)).then_some((n, own))
        });
        let group = group.collect::<BTreeMap<_, _>>();
        for (n, track) in moved.tracks.iter_mut().enumerate() {
            let what = group.get(&n).copied().unwrap_or(what);
            if what.side().is_none() {
                if let Some(own) = self.riding.own(doc, n, what, at) {
                    what.stand(track, own);
                }
                continue;
            }
            // Neither side may move by itself.
            let both = |side| match what {
                What::SendPan(n, _) => What::SendPan(n, side),
                _ => What::Pan(side),
            };
            if let Some(pan) = self.riding.pan(doc, n, both, at) {
                owner!(what, track, get_mut, own => own.stand_at(pan));
            }
        }
        let mut kept = None;
        if what.is_spot() {
            for (&n, own) in &group {
                own.set(&mut moved.tracks[n], At::Spot(goal));
            }
        } else {
            let knob = what.knob().ok_or("a button cannot be turned")?;
            if what == What::Volume && self.riding.trims(doc, i, what) {
                // The masters have no part in the change that the fader shows.
                let above = RefCell::new(BTreeSet::new());
                moved.fader_with(i, |n| {
                    above.borrow_mut().insert(n);
                    1.
                });
                let above = above.into_inner().into_iter();
                for n in above.filter(|n| !group.contains_key(n)) {
                    moved.tracks[n].stand(1.);
                }
            }
            moved.turn(i, knob, goal, false)?;
        }
        if self.riding.memory.isolated(i, what) {
            if self.riding.memory.active() {
                for (&n, &own) in &group {
                    if self.riding.memory.isolated(n, own)
                        && let Some(mut value) = own.rest(&moved.tracks[n])
                    {
                        if self.riding.trims(doc, n, own)
                            && let At::Level(level) = value
                        {
                            value = At::Trim(level);
                        }
                        self.riding.memory.preview.insert((n, own), value);
                    }
                }
                self.mix();
                self.update_inserts();
            }
            return Ok(None);
        }
        let writes = group
            .iter()
            .any(|(&n, &what)| self.riding.open(n, what).is_some());
        let trimmed = group.iter().map(|(&n, &what)| (n, what));
        let trimmed = trimmed.filter(|&(n, what)| self.riding.trims(doc, n, what));
        let trimmed = trimmed.collect::<BTreeMap<_, _>>();
        for (&n, &what) in &trimmed {
            // Others of the group take no part in it.
            let hold = self.riding.open(n, what);
            let hold = hold.filter(|_| !self.riding.leaves(doc, n, what));
            let below = hold.and_then(|h| self.riding.below(doc, h));
            if let (Some(Line::Volume(line)), Some(At::Level(by))) =
                (below, what.rest(&moved.tracks[n]))
                && peak(&line) * by > MOST * MOST
            {
                let name = &doc.tracks[n].name;
                return Err(format!("{name} cannot be that loud with its automation").into());
            }
        }
        for (&n, &what) in &group {
            // It is still played, but takes no more moves.
            if self.riding.leaves(doc, n, what) {
                continue;
            }
            let track = &mut doc.tracks[n];
            let Some(level) = what.rest(&moved.tracks[n]) else {
                if what.slot().is_some() {
                    continue;
                }
                // It has a balance instead, which nothing writes.
                track.balance = moved.tracks[n].balance;
                track.props.over.clone_from(&moved.tracks[n].props.over);
                continue;
            };
            let trims = trimmed.contains_key(&n);
            let level = match level {
                At::Level(level) if trims => At::Trim(level),
                level => level,
            };
            let mut open = self.riding.holds.iter_mut().filter(|h| h.open);
            if let Some(hold) = open.find(|h| h.is(n, what)) {
                if hold.level != level {
                    self.riding.marks += 1;
                    hold.waits.push((self.riding.marks, level));
                }
                hold.level = level;
                let early = !begun || hold.stood.is_some();
                hold.moved = hold.fresh && !early;
                if hold.fresh && early && !trims && !what.moves(track) {
                    hold.stood = hold.stood.or(what.rest(track));
                    what.set(track, level);
                }
            } else if trims {
                kept = kept.or((level != At::Trim(1.)).then_some(n));
                continue;
            } else if what.moves(track) {
                kept = kept.or((what.at(track, at) != Some(level)).then_some(n));
                continue;
            } else {
                what.set(track, level);
            }
            track.props.over.clone_from(&moved.tracks[n].props.over);
        }
        if self.keep_step(before, writes) {
            let own = |h: &&mut Hold| h.open && group.get(&h.track) == Some(&h.what);
            let holds = self.riding.holds.iter_mut().filter(own);
            holds.for_each(|h| h.grouped = true);
        }
        Ok(kept.map(|n| self.tell_kept(n, group.get(&n).copied().unwrap_or(what))))
    }
    /// A group was moved. What was simply set goes into one step with what the
    /// others write, also if that begins later. Returns whether it did.
    fn keep_step(&mut self, before: Session, writes: bool) -> bool {
        if self.doc.as_ref() == Some(&before) {
            return false;
        }
        self.recovery.changed();
        if !writes {
            self.mix_before.get_or_insert(before);
            return false;
        }
        // Whatever else was set until now is an edit of its own.
        if let Some(other) = self.mix_before.take().filter(|other| *other != before) {
            self.history.record(other);
        }
        if !self.history.is_open() {
            self.riding.bare = true;
            self.riding.holds.iter_mut().for_each(|h| h.grouped = false);
            self.history.open(|| before);
        }
        true
    }
    /// Says so in the status line, and to who asked.
    pub(super) fn tell_kept(&mut self, i: usize, what: What) -> String {
        let Some(doc) = &self.doc else {
            return String::new();
        };
        let how = match (&self.tape.live, self.riding.bar(doc, i, what)) {
            (Some(_), _) => "It cannot be written during a recording",
            (_, Some(bar)) => bar.why(),
            _ => "Write it in touch, latch or write mode while playing",
        };
        let what = match what {
            What::Volume => "volume",
            What::Pan(_) => "pan",
            What::Send(_) => "send level",
            What::SendPan(..) => "send pan",
            What::Mute => "mute",
            What::SendMute(_) => "send mute",
            What::Plugin(..) => "plug-in",
            What::Room(None, Axis::Object) => "Object/Bus",
            What::Room(..) => "surround pan",
        };
        let name = &doc.tracks[i].name;
        self.status = format!("{name} follows its {what} automation · {how}");
        self.status.clone()
    }
    /// Once in every frame of the window: go along with the transport, and let
    /// the session have what was moved.
    pub(super) fn ride(&mut self) {
        self.advance();
        let now = Instant::now();
        self.let_go(|_, until| until.is_some_and(|until| now >= until));
        self.write_rides();
        if self.riding.late {
            self.mix();
        }
        if self.riding.letting {
            self.hold_back(|riding, doc, i, what| riding.bar(doc, i, what).is_some());
        }
        self.lead_inserts();
    }
    /// Where a hand moves a fader. The window may not have seen the stream go on,
    /// or begin elsewhere.
    fn now(&mut self) -> u64 {
        self.advance();
        self.riding.place.map_or(self.cursor, |p| p.0)
    }
    /// Whether anything was played since the transport last began, as far as
    /// `now` has seen. The stream may be further already.
    fn begun(&self) -> bool {
        self.riding.place.is_some() && self.riding.place != self.riding.first
    }
    /// The stream goes on after a pause, which it may not even have noticed.
    pub(super) fn resume_rides(&mut self) {
        let now = self.ridden().and_then(|p| p.ctrl.moment());
        self.riding.place = now.map(|m| (m.at, m.turns));
        self.riding.first = self.riding.place;
    }
    /// The pass never began for these. What they moved is an edit already.
    fn drop_fresh(&mut self, which: impl Fn(&Hold) -> bool) {
        self.riding.holds.retain(|h| !h.fresh || !which(h));
    }
    /// Where the stream is, and what was heard on each strip up to there. Also
    /// how many of the streams before it have nothing more to tell.
    fn hear_holds(&self) -> Option<(Moment, Vec<Heard>, usize)> {
        let play = self.ridden()?;
        let tracks = self.doc.as_ref()?.tracks.len();
        let streams = &self.riding.streams;
        // Whatever these were heard with was told before the next one began.
        let begun = |s: &Stream| s.ctrl.begun.load(Acquire);
        let over = streams.iter().rposition(begun).unwrap_or(0);
        let mut own = vec![];
        let now = play.ctrl.moment_with(&mut |side| {
            own = streams.last().map_or(vec![], |s| s.taken(tracks, side));
        })?;
        let mut taken = vec![Heard::new(); tracks];
        let mut add = |heard: Vec<Heard>| {
            // One that is told of by now may be further on than this look.
            // What is let go tells of no move.
            let release = self.riding.release.as_ref().map_or(u64::MAX, |r| r.1);
            let by_now = |t: &[u64; 3]| (t[2], t[1]) <= (now.turns, now.at) && t[0] < release;
            for (all, new) in taken.iter_mut().zip(heard) {
                all.extend(new.into_iter().filter(by_now));
            }
        };
        add(own);
        for stream in streams.iter().rev().skip(1) {
            let mut old = vec![];
            stream
                .ctrl
                .told_with(&mut |side| old = stream.taken(tracks, side))?;
            add(old);
        }
        Some((now, taken, over))
    }
    /// The turn and the frame from which on all these strips are heard with what
    /// has this mark, or with something newer. A stream that goes on from
    /// another one tells of the same marks again, so the first time counts.
    fn began(strips: &BTreeSet<usize>, mark: u64, taken: &[Heard]) -> Option<(u64, u64)> {
        let first = |&i: &usize| {
            let all = taken[i].iter().filter(|t| t[0] >= mark);
            all.map(|&[_, at, turn]| (turn, at)).min()
        };
        let all = strips.iter().map(first).collect::<Option<Vec<_>>>()?;
        all.into_iter().max()
    }
    /// What is heard by this turn of the loop begins at the very frame where
    /// that did. Faders without automation go back to where they were before, as
    /// the moves are written now. A mute that came too late for where it is played
    /// is pressed once more, at `now`. Returns whether one was.
    fn begin_holds(&mut self, taken: &[Heard], turn: u64, now: &Moment) -> bool {
        // Presses that were heard with one block are steps of their own still, also
        // while an edit is prepared, which comes after them.
        while let Some(&bound) = self.riding.bounds.first() {
            let early = |h: &Hold| h.open && h.waits.iter().any(|w| w.0 <= bound);
            let waited = self.riding.holds.iter().any(early);
            if waited && self.begin_until(taken, turn, now, bound) {
                return true;
            }
            if self.riding.holds.iter().any(early) {
                break;
            }
            self.riding.bounds.remove(0);
            if waited {
                self.write_rides();
                self.close_step();
            }
        }
        self.begin_until(taken, turn, now, u64::MAX)
    }
    /// The same for what has this mark or an older one.
    fn begin_until(&mut self, taken: &[Heard], turn: u64, now: &Moment, bound: u64) -> bool {
        let Some(doc) = &mut self.doc else {
            return false;
        };
        let near = near(doc);
        let span = |h: &Hold| {
            let waits = h.what.is_mute() && !h.waits.is_empty();
            waits.then(|| (h.from, self.riding.meeting(doc, h)))
        };
        let spans = self.riding.holds.iter().map(span).collect::<Vec<_>>();
        let mut again = false;
        for (hold, span) in self.riding.holds.iter_mut().zip(spans) {
            if !hold.open || hold.waits.is_empty() {
                continue;
            }
            let strips = hold.led(doc);
            let began = |mark| Self::began(&strips, mark, taken).filter(|b| b.0 <= turn);
            // One level after the other. Of those that came at once, only the
            // last one was heard.
            let next = |h: &Hold| h.waits.first().filter(|w| w.0 <= bound).map(|w| w.0);
            while let Some(from) = next(hold).and_then(began) {
                let late = |(start, end): (u64, Option<u64>)| {
                    from.1 < start || end.is_some_and(|end| from.1 >= end)
                };
                if span.is_some_and(late) {
                    self.riding.marks += 1;
                    hold.waits = vec![(self.riding.marks, hold.level)];
                    hold.from = now.at;
                    again = true;
                    break;
                }
                let same = hold.waits.iter().map(|w| w.0);
                let same = same.take_while(|&m| m <= bound && began(m) == Some(from));
                let mark = same.last().unwrap_or(0);
                let mut at = from.1;
                // The loop came round before anybody looked, and has played the last
                // press from where it was made.
                let last = hold.waits.last().is_some_and(|w| w.0 == mark);
                if hold.what.is_mute() && last && from.0 < now.turns {
                    at = hold.from;
                    hold.back_to(at);
                }
                hold.hear(mark, at, near);
                self.riding.turned |= hold.what.is_mute();
                let Some(level) = hold.stood.take() else {
                    continue;
                };
                // Another edit that still goes on has found it moved.
                let mix = self.mix_before.as_mut();
                let old = mix.and_then(|d| d.tracks.get_mut(hold.track));
                for track in doc.tracks.get_mut(hold.track).into_iter().chain(old) {
                    if !hold.what.moves(track) && hold.what.rest(track) == Some(hold.level) {
                        hold.what.set(track, level);
                    }
                }
            }
        }
        again
    }
    /// Whether the next pass writes tracks by itself.
    pub(super) fn writes_next(&self) -> bool {
        let Some(doc) = &self.doc else { return false };
        let mut tracks = doc.tracks.iter().enumerate();
        tracks.any(|(i, track)| {
            let open = |what| self.riding.bar(doc, i, what).is_none();
            track.props.automation.mode == AutomationMode::Write
                && What::all(track).into_iter().any(open)
        })
    }
    /// The session gets all that was played up to now.
    pub(super) fn follow_ride(&mut self) {
        self.advance();
        self.write_rides();
    }
    /// The same, and nothing more is written.
    pub(super) fn rest_rides(&mut self) {
        self.follow_ride();
        if self.give_up() {
            self.end_step();
            self.mix();
        }
    }
    pub(super) fn join_pass(&mut self) {
        self.advance();
        if self.rides()
            && !self.asked()
            && let Some(doc) = &self.doc
            && let Some((at, _)) = self.riding.place
            && self.riding.resume_join(doc, at)
        {
            self.mix();
            self.status = "Joined the last Latch pass".into();
        } else {
            self.status = "Start playback before the previous Latch stop point to join".into();
        }
    }
    /// Notes all that the transport went through since the last time.
    pub(super) fn advance(&mut self) {
        let Some((now, taken, over)) = self.hear_holds() else {
            return;
        };
        self.riding.first.get_or_insert((now.began, 0));
        if self.asked() {
            // The session stays as the dialog or the render has found it.
            if self.give_up() {
                self.end_step();
                self.mix();
            }
            // What it plays meanwhile is not written later either.
            self.riding.place = Some((now.at, now.turns));
            return;
        }
        if !self.rides() {
            return;
        }
        let (previous, before) = *self.riding.place.get_or_insert((now.began, 0));
        let mut changed = false;
        if now.turns > before {
            // The hands stay on for the turns nobody looked at. Those are alike
            // but for the first and the last, and where something begins.
            let mut turns = BTreeSet::from([before, now.turns - 1]);
            if let Some(doc) = &self.doc {
                for hold in self.riding.holds.iter().filter(|h| h.open) {
                    let strips = hold.led(doc);
                    let began = |w: &(u64, At)| Self::began(&strips, w.0, &taken);
                    let began = hold.waits.iter().filter_map(began).map(|b| b.0);
                    turns.extend(began.filter(|turn| (before..now.turns).contains(turn)));
                }
            }
            for turn in turns {
                let Some(range) = self.riding.loop_of(turn, &self.prepared.0) else {
                    continue;
                };
                changed = true;
                self.begin_holds(&taken, turn, &now);
                let end = range.end.saturating_sub(1).max(range.start);
                // A mute may have met the next one in this turn.
                self.meet_mutes(end);
                let hands = self.close_all(end);
                self.end_step();
                // What was trimmed is in the curve now, and is not trimmed again.
                let (trims, hands): (Vec<_>, _) = hands
                    .into_iter()
                    .partition(|h| !h.separate && matches!(h.level, At::Trim(_)));
                // A move that nobody has heard yet begins another change there, unless
                // that is too loud over what was just written.
                let (goes_on, over): (Vec<_>, _) = trims.into_iter().partition(|h| {
                    let doc = self.doc.as_ref();
                    let line = doc.and_then(|d| self.riding.line(d, h.track, h.what));
                    let Some(Line::Volume(line)) = line else {
                        return false;
                    };
                    let mut all = h.waits.iter().map(|w| w.1).chain([h.level]);
                    let fits = |at| matches!(at, At::Trim(by) if peak(&line) * by <= MOST * MOST);
                    !h.waits.is_empty() && all.all(fits)
                });
                if !over.is_empty() {
                    self.overtake();
                }
                for held in goes_on {
                    let still = new(held.track, held.what, At::Trim(1.), range.start);
                    self.riding.holds.push(Hold {
                        level: held.level,
                        waits: held.waits,
                        hands: held.hands,
                        fresh: true,
                        moved: true,
                        ..still
                    });
                }
                for held in hands {
                    let mut hold = new(held.track, held.what, held.heard, range.start);
                    hold.separate = held.separate;
                    // What nobody has heard begins with the turn that has it.
                    hold.fresh = held.hands.is_empty();
                    hold.moved = hold.fresh;
                    (hold.level, hold.waits) = (held.level, held.waits);
                    if hold.fresh {
                        hold.from = held.from;
                    }
                    hold.hands = held.hands;
                    self.riding.holds.push(hold);
                }
            }
        }
        changed |= self.begin_holds(&taken, now.turns, &now);
        self.riding.streams.drain(..over);
        changed |= self.meet_mutes(now.at);
        let near = self.doc.as_ref().map_or(0, near);
        let open = self.riding.holds.iter_mut().filter(|h| h.open);
        open.for_each(|h| h.note(now.at, near));
        self.riding.place = Some((now.at, now.turns));
        if let Some(marker) = self.riding.join_marker()
            && previous < marker
            && now.at >= marker
            && before == now.turns
            && let Some(doc) = &self.doc
        {
            changed |= self.riding.resume_join(doc, now.at);
        }
        if self.begun()
            && let Some(doc) = self.doc.as_ref()
        {
            changed |= self.riding.prime_pass(doc, now.at);
        }
        changed |= self.begin_writes(now.at);
        changed |= std::mem::take(&mut self.riding.turned);
        if changed {
            self.mix();
        }
    }
    /// In touch mode a mute goes on by itself up to the next one that was there.
    fn meet_mutes(&mut self, at: u64) -> bool {
        let Some(doc) = &self.doc else { return false };
        let near = near(doc);
        let mut met = vec![];
        for (n, hold) in self.riding.holds.iter().enumerate() {
            let mode = self.riding.mode_of(doc, hold.track, hold.what);
            if hold.what.is_mute() && mode == AutomationMode::Touch {
                let now = hold.what.line(&doc.tracks[hold.track]);
                met.extend(hold.meets(now, at).map(|frame| (n, frame)));
            }
        }
        for &(n, frame) in &met {
            let hold = &mut self.riding.holds[n];
            hold.note(frame - 1, near);
            hold.open = false;
            let waits = std::mem::take(&mut hold.waits);
            if !waits.is_empty() {
                // It was pressed again, and that is still to be heard.
                let mut next = new(hold.track, hold.what, hold.level, hold.from);
                (next.fresh, next.moved, next.waits) = (true, true, waits);
                self.riding.holds.push(next);
            }
        }
        !met.is_empty()
    }
    /// Press mutes. `set` does it to a session by its buttons. What can be written
    /// is, and what follows its automation stays. A take that is not chosen has its
    /// button for the choice.
    pub(super) fn press_mutes(
        &mut self,
        on: bool,
        set: impl Fn(&mut Session) -> Result<()>,
    ) -> Result<Kept> {
        let at = self.now();
        // Before anything was heard it is an edit of the button.
        let writes = self.rides() && self.begun();
        self.write_rides();
        let before = self.doc.clone().ok_or("open a session")?;
        let chosen = before.chosen();
        // Whatever it reaches turns, wherever that is now.
        let mut reach = before.clone();
        reach.note_chosen();
        for track in &mut reach.tracks {
            track.mute = !on;
            track.routing.sends.iter_mut().for_each(|s| s.mute = !on);
        }
        reach.grouping.suspended |= self.riding.isolated;
        set(&mut reach)?;
        if self.riding.memory.enabled && !self.taken() {
            let mut values = preview::Values::new();
            for (i, track) in reach.tracks.iter().enumerate() {
                let own = (track.mute == on && chosen[i]).then_some(What::Mute);
                let sends = (0..=u8::MAX)
                    .zip(&track.routing.sends)
                    .filter(|(_, s)| s.mute == on)
                    .map(|(n, _)| What::SendMute(n));
                for w in own.into_iter().chain(sends) {
                    if self.riding.memory.suspended && self.riding.memory.isolated(i, w) {
                        return Ok(None);
                    }
                    if self.riding.memory.active() && self.riding.eligible(&before, i, w, false) {
                        values.insert((i, w), At::Mute(on));
                    }
                }
            }
            if !values.is_empty() {
                self.isolate(values);
                return Ok(None);
            }
        }

        let mut next = before.clone();
        next.grouping.suspended |= self.riding.isolated;
        set(&mut next)?;
        next.grouping.suspended = before.grouping.suspended;
        let mut choice = next.chosen();
        let (mut held, mut kept, mut stays) = (vec![], None, false);
        for (i, track) in reach.tracks.iter().enumerate() {
            let own = (track.mute == on && chosen[i]).then_some(What::Mute);
            let sends = (0..=u8::MAX).zip(&track.routing.sends);
            let sends = sends.filter(|(_, s)| s.mute == on);
            let sends = sends.map(|(n, _)| What::SendMute(n));
            for what in own.into_iter().chain(sends) {
                let was = &before.tracks[i];
                let armed = self.riding.is_held(i, what);
                let own = self.riding.may_write(&before, i, what) && fits(was);
                if writes && (own || armed) {
                    held.push((i, what));
                } else if what.moves(was) {
                    if what.at(was, at) != Some(At::Mute(on)) {
                        kept = kept.or(Some((i, what)));
                    }
                } else {
                    if armed {
                        // Write mode begins with the button as it is now.
                        let mut open = self.riding.holds.iter_mut().filter(|h| h.open);
                        if let Some(hold) = open.find(|h| h.is(i, what)) {
                            hold.preset(At::Mute(on));
                        }
                    }
                    if what == What::Mute {
                        self.riding.picked.remove(&i);
                    }
                    continue;
                }
                // Its button stays, and it is chosen as before. Others of its takes
                // turn as they would.
                match what.slot() {
                    Some(n) => next.tracks[i].routing.sends[n].mute = was.routing.sends[n].mute,
                    None => {
                        next.tracks[i].mute = was.mute;
                        (choice[i], stays) = (true, true);
                    }
                }
            }
        }
        if stays {
            // The press may have noted another one.
            for (track, was) in next.tracks.iter_mut().zip(&before.tracks) {
                track.props.chosen = was.props.chosen;
            }
            if next.chosen() != choice {
                next.choose(&choice);
            }
        }
        let choice = next.chosen();
        for (i, (was, is)) in chosen.into_iter().zip(choice).enumerate() {
            match (was, is) {
                // Nothing more is heard or written of a take that lost the choice.
                (true, false) => {
                    let own = |h: &&mut Hold| h.open && h.is(i, What::Mute);
                    let holds = self.riding.holds.iter_mut().filter(own);
                    holds.for_each(|h| h.open = false);
                }
                // Also ahead of the first sound and in a pause, as the same pass goes
                // on from there.
                (false, true) if (self.ridden().is_some() || self.aside) && !self.taken() => {
                    self.riding.picked.insert(i);
                }
                _ => {}
            }
        }
        self.drop_fresh(|h| !h.open);
        if !held.is_empty() {
            // Each press is a step of its own.
            self.close_step();
            if self
                .riding
                .holds
                .iter()
                .any(|h| h.open && !h.waits.is_empty())
            {
                self.riding.bounds.push(self.riding.marks);
            }
        }
        for &(i, what) in &held {
            if what == What::Mute {
                self.riding.picked.remove(&i);
            }
            if self.riding.open(i, what).is_none()
                && let Some(level) = self.riding.own(&before, i, what, at)
            {
                self.riding.hold(&before, i, what, level, at);
            }
            let mut open = self.riding.holds.iter_mut().filter(|h| h.open);
            let Some(hold) = open.find(|h| h.is(i, what)) else {
                continue;
            };
            let level = At::Mute(on);
            if hold.level != level {
                self.riding.marks += 1;
                hold.waits.push((self.riding.marks, level));
                hold.from = at;
            }
            hold.level = level;
            hold.moved = hold.fresh;
        }
        self.doc = Some(next);
        if self.keep_step(before, !held.is_empty()) {
            let own = |h: &&mut Hold| h.open && held.contains(&(h.track, h.what));
            let holds = self.riding.holds.iter_mut().filter(own);
            holds.for_each(|h| h.grouped = true);
        }
        self.mix();
        Ok(kept.map(|(i, what)| self.tell_kept(i, what)))
    }
    /// The stream jumps, or a track goes into write mode. Such tracks are heard
    /// from there on as they will be written.
    pub(super) fn ready_writes(&mut self) {
        if !self.rides() {
            return;
        }
        let at = match (self.riding.place, &self.prepared.0) {
            (Some((at, _)), _) => at,
            // As the player does.
            (None, Some(range)) if !range.contains(&self.cursor) => range.start,
            (None, _) => self.cursor,
        };
        if self.begin_writes(at) {
            self.mix();
        }
    }
    /// Tracks in write mode are written from here on.
    fn begin_writes(&mut self, from: u64) -> bool {
        let Some(doc) = self.doc.as_ref().filter(|_| !self.riding.spent) else {
            return false;
        };
        let mut began = false;
        let chosen = doc.chosen();
        for (i, track) in doc.tracks.iter().enumerate() {
            let writes = !self.riding.leaving.contains(&i) && fits(track);
            for what in What::all(track).into_iter().filter(|_| writes) {
                let writes = self.riding.mode_of(doc, i, what) == AutomationMode::Write;
                if !writes
                    || self.riding.memory.isolated(i, what)
                    || self.riding.bar(doc, i, what).is_some()
                    || what.is_frozen(track)
                {
                    continue;
                }
                // The button of a take that is not chosen is no mute, and neither is
                // the press that chose it.
                let closed = !chosen[i] || self.riding.picked.contains(&i);
                if what == What::Mute && closed {
                    continue;
                }
                if self.riding.open(i, what).is_none()
                    && let Some(level) = self.riding.own(doc, i, what, from)
                {
                    self.riding.hold(doc, i, what, level, from);
                    began = true;
                }
            }
        }
        began
    }
    /// Ends all moves that are heard at this frame. Returns those that hands are
    /// still on or that go on to a level nobody has heard.
    fn close_all(&mut self, at: u64) -> Vec<Hold> {
        let mut held = Vec::new();
        let Some(doc) = &self.doc else { return held };
        self.riding.punch_passed(doc);
        for hold in self.riding.holds.iter_mut().filter(|h| h.open && !h.fresh) {
            hold.note(at, near(doc));
            hold.open = false;
            if doc.tracks[hold.track].props.automation.mode == AutomationMode::Write {
                self.riding.punched.insert(hold.track);
            }
            if !hold.hands.is_empty() || !hold.waits.is_empty() {
                held.push(hold.clone());
            }
            hold.hands.clear();
            hold.waits.clear();
        }
        held
    }
    /// The transport pauses or goes somewhere else.
    pub(super) fn end_pass(&mut self) {
        if self.finish_pass() {
            self.mix();
        }
    }
    /// The same for a stream that ends, which needs no other levels any more.
    /// Returns whether anything was held.
    pub(super) fn finish_pass(&mut self) -> bool {
        self.advance();
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        let held = !self.riding.holds.is_empty();
        if self.riding.place.is_some() {
            if let Some(doc) = &self.doc {
                self.riding.remember_join(doc, at);
            }
            self.write_on_stop(at);
        }
        (self.riding.place, self.riding.first) = (None, None);
        // Their turns are written, and the next pass counts from none again.
        self.riding.loops.clear();
        if held {
            // Nobody has heard these up to there.
            self.drop_fresh(|_| true);
        }
        self.close_all(at);
        self.end_step();
        held
    }
    /// Nothing more is written, and what was so far stays. Returns whether
    /// anything was held.
    pub(super) fn give_up(&mut self) -> bool {
        let Some(doc) = &self.doc else { return false };
        let passed = self.riding.punch_passed(doc);
        let held = !self.riding.holds.is_empty() || passed;
        for hold in self.riding.holds.drain(..).filter(|h| h.open && !h.fresh) {
            if doc.tracks[hold.track].props.automation.mode == AutomationMode::Write {
                self.riding.punched.insert(hold.track);
            }
        }
        held
    }
    /// Ends what is `barred` from now on, as if it were let go here. The stream is
    /// told first and looked at then, so that no move it has played is missed.
    pub(super) fn hold_back(&mut self, barred: impl Fn(&Riding, &Session, usize, What) -> bool) {
        self.advance();
        self.riding.letting = false;
        let Some(doc) = &self.doc else { return };
        let over = |r: &Riding, h: &Hold| h.open && barred(r, doc, h.track, h.what);
        let holds = std::mem::take(&mut self.riding.holds).into_iter();
        let (out, stay) = holds.partition::<Vec<_>, _>(|h| over(&self.riding, h));
        self.riding.holds = stay;
        if out.is_empty() {
            return;
        }
        let strips = out.iter().flat_map(|h| h.led(doc)).collect();
        self.riding.marks += 1;
        self.riding.release = Some((strips, self.riding.marks));
        self.mix();
        self.riding.holds.extend(out);
        if self.riding.late {
            // It plays them still, and never heard of this.
            (self.riding.release, self.riding.letting) = (None, true);
            return;
        }
        self.advance();
        self.riding.release = None;
        let Some(doc) = &self.doc else { return };
        for n in 0..self.riding.holds.len() {
            let hold = &self.riding.holds[n];
            if hold.open && barred(&self.riding, doc, hold.track, hold.what) {
                self.riding.note_passed(doc, n);
                self.riding.holds[n].open = false;
            }
        }
        self.drop_fresh(|h| !h.open);
        self.write_rides();
        self.mix();
    }
    /// Ends what is being written, as an undo comes next. What is played after
    /// that belongs to another state, so no track goes on by itself.
    pub(super) fn break_rides(&mut self) {
        let held = !self.riding.holds.is_empty();
        // The stream may begin with these at any time now. A move in a pass is
        // the step that is taken back.
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        let moved = |h: &&mut Hold| h.moved || !h.fresh && !h.waits.is_empty();
        for hold in self.riding.holds.iter_mut().filter(moved) {
            hold.hear(u64::MAX, at, 0);
        }
        self.drop_fresh(|_| true);
        for hold in &mut self.riding.holds {
            hold.open = false;
        }
        self.write_rides();
        self.riding.spent = true;
        self.riding.passed.clear();
        if let Some(doc) = &self.doc {
            self.history.close(doc);
        }
        if held {
            // There may be no other state to go to.
            self.mix();
        }
    }
    /// An edit made `next` of the session as it was a moment ago. Whatever was
    /// written since goes into both, so that it is no part of the edit. The
    /// pass ends here unless it `goes_on` in another stream.
    pub(super) fn carry_rides(&mut self, next: &mut Session, goes_on: bool) {
        if self.ridden().is_none() && !self.riding.waits() {
            return;
        }
        let Some(from) = self.doc.clone() else { return };
        self.riding.tails = Some(vec![]);
        self.fold_trims();
        match goes_on {
            true => self.follow_ride(),
            false => {
                self.finish_pass();
                self.riding.streams.clear();
            }
        }
        let tails = self.riding.tails.take().unwrap_or_default();
        let written = self.riding.holds.iter_mut().filter(|h| !h.fresh);
        written.for_each(|h| h.rest.restart());
        let Some(to) = self.doc.as_ref() else { return };
        let wrote = *to != from;
        let places = solo::Solo::places(&from, next);
        let pairs = from.tracks.iter().zip(&to.tracks).zip(places);
        let back = self.riding.back(next);
        for (i, ((was, is), place)) in pairs.enumerate() {
            let Some(track) = place.and_then(|n| next.tracks.get_mut(n)) else {
                continue;
            };
            // Both sides of a pan share its points.
            let all = What::all(was).into_iter();
            // The edit may have put its sends into other slots.
            let all = all.filter_map(|what| {
                let now = what.moved(self.rack.plan.as_ref(), i, was, track)?;
                let separate = tails.iter().any(|t| t.0 == (i, what) && t.2);
                Some((
                    what,
                    now,
                    separate,
                    now.pass_line(track, separate) == what.pass_line(was, separate),
                ))
            });
            for (what, now, separate, alike) in all.collect::<Vec<_>>() {
                if alike {
                    // A pass completed over a previously deferred playlist can
                    // have merged both levels while this edit was prepared.
                    if separate
                        && wrote
                        && !what.has_trim(is)
                        && now.line(track) == what.line(was)
                        && let Some(line) = what.line(is)
                    {
                        now.give(track, line);
                    }
                    if let Some(line) = what.pass_line(is, separate).filter(|_| wrote) {
                        now.give_pass(track, line, separate);
                    }
                    continue;
                }
                // The edit has moved or set some of it itself, and this goes on
                // top.
                let edited = now.pass_line(track, separate);
                for (.., moves) in tails
                    .iter()
                    .filter(|t| wrote && t.0 == (i, what) && t.2 == separate)
                {
                    let done = now
                        .pass_line(track, separate)
                        .map(|line| match (&line, moves) {
                            (Line::Volume(base), Moves::Trim(pass)) if separate => {
                                write(base, pass, back).map(Line::Volume)
                            }
                            _ => line.write(&line, moves, back),
                        });
                    if let Some(Ok(done)) = done {
                        now.give_pass(track, done, separate);
                    }
                }
                let mut holds = self.riding.holds.iter_mut();
                if let Some(hold) = holds.find(|h| h.is(i, what) && !h.fresh)
                    && let (Some(was), Some(edited)) = (what.pass_line(was, separate), edited)
                    && let Some(done) = now.pass_line(track, separate)
                {
                    hold.part(&was, &edited, &done);
                }
            }
            if track.props.automation.mode == was.props.automation.mode {
                track.props.automation.mode = is.props.automation.mode;
            }
        }
        if wrote {
            self.history.amend(from, to.clone());
        }
    }
    /// Tracks in write mode are heard as they will be written from the very
    /// first frame of this player on, and faders that are held stay there.
    pub(super) fn arm_rides(&mut self, player: &mut Player, goes_on: bool) -> Result<()> {
        if !goes_on && !self.taken() {
            self.riding.spent = false;
            if let Some(doc) = self.doc.as_ref() {
                self.riding.prime_pass(doc, player.position());
            }
            self.begin_writes(player.position());
        }
        let Some(doc) = self
            .doc
            .as_ref()
            .filter(|_| !self.riding.holds.is_empty() || self.riding.memory.sounds())
        else {
            return Ok(());
        };
        let levels = self.strips(doc)?;
        let mixer = player.mixer();
        for (i, level) in levels.iter().enumerate() {
            mixer.set(i, level);
        }
        for (i, mark) in self.riding.marked(doc) {
            mixer.mark(i, mark);
        }
        let next = Sent::of(&levels);
        self.riding.delays = player.delays();
        let (mut new, _) = self.riding.curves(&next)?;
        player.turn_over(&mut new);
        self.riding.sent = next;
        Ok(())
    }
    /// They were made ready for nothing.
    pub(super) fn disarm_rides(&mut self) {
        self.riding.restore_primes();
        self.riding.holds.retain(|h| !h.fresh);
    }
    /// Each strip as the stream should play it.
    fn strips(&self, doc: &Session) -> Result<Vec<Track>> {
        self.levels(&self.riding.staged(doc))
    }
    /// What was written so far is one step.
    pub(super) fn end_step(&mut self) {
        self.write_rides();
        if self.riding.holds.iter().any(|h| !h.fresh) {
            return;
        }
        self.close_step();
    }
    pub(super) fn close_step(&mut self) {
        let bare = std::mem::take(&mut self.riding.bare);
        if let Some(doc) = &self.doc
            && self.history.close(doc)
            && !bare
        {
            self.status = "Automation written".into();
        }
    }
    /// The session gets all moves so far, and those still going on go on. A
    /// dialog or a render has the session as it was, so they wait for its end.
    pub(super) fn write_rides(&mut self) {
        if !self.riding.is_written() || self.asked() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        // An edit of the mixer that still goes on is another step. What is written
        // meanwhile was there before it.
        let mut mix = self.mix_before.as_mut();
        self.history.open(|| mix.as_deref().unwrap_or(doc).clone());
        let back = self.riding.back(doc);
        let (usual, near) = (self.riding.usual, 2 * near(doc));
        let mut changed = false;
        for n in 0..self.riding.holds.len() {
            if self.riding.holds[n].fresh {
                continue;
            }
            let hold = &mut self.riding.holds[n];
            let track = &mut doc.tracks[hold.track];
            let Some(now) = hold.what.pass_line(track, hold.separate) else {
                hold.open = false;
                continue;
            };
            let switched = matches!(&now, Line::Spot(spots) if spots.switch);
            if !hold.open && usual.smooths && !switched {
                // Only the moves, so what was there before stays as it is.
                hold.ride.smooth(near, usual.thin);
                hold.rest.smooth(near, usual.thin);
            }
            match hold.over(&now, back) {
                Ok((base, ride, done)) => {
                    changed |= done != now;
                    // A session may already contain separate moves when the
                    // preference changes back to After Every Pass.
                    let merge =
                        hold.separate && !hold.open && usual.coalesce == usual::Coalesce::Pass;
                    let apply = |track: &mut Track| -> Result<()> {
                        hold.what.give_pass(track, done.clone(), hold.separate);
                        if merge
                            && let Some(result) =
                                owner!(hold.what,track,get_mut,own=>own.coalesce_level_trim())
                        {
                            result?;
                        }
                        Ok(())
                    };
                    changed |= merge && hold.what.has_trim(track);
                    if let Err(e) = apply(track) {
                        self.status = format!("Error · {e}");
                    }
                    let old = mix.as_mut().and_then(|d| d.tracks.get_mut(hold.track));
                    if let Some(old) =
                        old.filter(|t| hold.what.pass_line(t, hold.separate).as_ref() == Some(&now))
                        && let Err(e) = apply(old)
                    {
                        self.status = format!("Error · {e}");
                    }
                    // What the other side wrote is still there.
                    if let (Line::Pan(_, was), Line::Pan(_, new)) = (&now, &done) {
                        let own = (hold.track, hold.what.slot());
                        let same = |h: &&mut Hold| (h.track, h.what.slot()) == own;
                        for other in self.riding.holds.iter_mut().filter(same) {
                            if let Some((_, Line::Pan(_, path))) = &mut other.wrote
                                && path == was
                            {
                                path.clone_from(new);
                            }
                        }
                    }
                    let hold = &mut self.riding.holds[n];
                    (hold.ride, hold.wrote) = (ride, Some((base, done)));
                    let Some(tails) = &mut self.riding.tails else {
                        hold.rest.restart();
                        continue;
                    };
                    // While it goes on it only gets longer.
                    let key = (hold.track, hold.what);
                    let own = |t: &&Tail| t.0 == key && t.1;
                    let same = tails.iter().rposition(|t| own(&t));
                    let tail = (key, hold.open, hold.separate, hold.rest.clone());
                    match same {
                        Some(n) => tails[n] = tail,
                        None => tails.push(tail),
                    }
                }
                Err(e) => {
                    self.status = format!("Error · {e}");
                    hold.open = false;
                }
            }
        }
        self.riding.holds.retain(|h| h.open);
        for i in std::mem::take(&mut self.riding.punched) {
            let old = mix.as_mut().and_then(|d| d.tracks.get_mut(i));
            for track in doc.tracks.get_mut(i).into_iter().chain(old) {
                let mode = &mut track.props.automation.mode;
                if *mode == AutomationMode::Write {
                    *mode = AutomationMode::Touch;
                    changed = true;
                }
            }
        }
        if changed {
            self.recovery.changed();
            self.riding.bare = false;
        }
        if self.riding.place.is_none() && self.riding.holds.is_empty() {
            // The pass was over while a dialog was open.
            self.close_step();
        }
    }
    /// The strips and curves that the stream should play by. False if it has
    /// to be prepared again.
    pub(super) fn set_strips(&mut self) -> bool {
        let (Some(play), Some(doc)) = (&self.playback, &self.doc) else {
            return true;
        };
        let mut staged = self.riding.staged(doc);
        self.audition_spin(&mut staged);
        let Ok(levels) = self.levels(&staged) else {
            return false;
        };
        self.riding.late = false;
        // The rest is heard at once, also in a take, which cannot stop for this.
        if let Some(next) = self.riding.changed(&levels) {
            let taken = play.ctrl.turned.load(Acquire);
            self.riding.owed.retain(|o| o.0 > taken);
            let Ok((new, owed)) = self.riding.curves(&next) else {
                return false;
            };
            let Some(number) = self.ears.turn(play, new) else {
                self.riding.late = true;
                // Without these the faders and marks would mean something else.
                return true;
            };
            // It has all that the ones before it had.
            self.riding.owed = vec![(number, owed)];
            self.riding.sent = next;
        }
        let mut fits = true;
        let marks = self.riding.marked(doc);
        self.solo.listen(doc, &play.mixer);
        for (i, level) in levels.iter().enumerate() {
            fits &= play.mixer.set(i, level);
            if let Some(&mark) = marks.get(&i) {
                play.mixer.mark(i, mark);
            }
        }
        if let Some((mixer, _)) = &play.count {
            self.counted.level(&levels, mixer);
        }
        fits
    }
    /// Ends the changes that are being written in trim mode. The curve has them.
    fn fold_trims(&mut self) {
        let trims = |h: &Hold| h.open && matches!(h.level, At::Trim(_));
        if self.riding.holds.iter().any(trims) {
            self.hold_back(|riding, doc, i, what| riding.trims(doc, i, what));
            if self.riding.letting {
                // The next stream begins without them.
                self.riding.letting = false;
                self.riding
                    .holds
                    .iter_mut()
                    .filter(|h| trims(h))
                    .for_each(|h| h.open = false);
                self.drop_fresh(|h| !h.open);
                self.write_rides();
            }
            self.overtake();
        }
    }
    /// Merge every selected track and its sends in a single undo step.
    pub(super) fn edit_trim_point(
        &mut self,
        i: usize,
        what: What,
        frame: u64,
        gain: Option<f32>,
    ) -> Result<()> {
        if self.takes() || self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.advance();
        self.commit_pending_mix();
        let mut next = self.doc.clone().ok_or("open a session")?;
        if !matches!(what, What::Volume | What::Send(_)) || i >= next.tracks.len() {
            return Err("choose a volume lane".into());
        }
        if let Some(why) = lane_edit::held_by(&next, &self.riding, false, i, what) {
            return Err(why.into());
        }
        let track = &mut next.tracks[i];
        let Line::Volume((_, old)) = what.pass_line(track, true).ok_or("missing volume lane")?
        else {
            return Err("choose a fader".into());
        };
        let mut points = old.to_vec();
        match (points.binary_search_by_key(&frame, |p| p.frame), gain) {
            (Ok(k), Some(gain)) => points[k].gain = gain,
            (Err(k), Some(gain)) => points.insert(
                k,
                brotools_engine::GainPoint {
                    frame,
                    gain,
                    step: false,
                },
            ),
            (Ok(k), None) => {
                points.remove(k);
            }
            (Err(_), None) => return Err("no Trim point at the insertion".into()),
        }
        // A unity point can anchor a subsequent ramp, even when it is the only point.
        owner!(what,track,get_mut,own=>own.set_trim_points(points.into())).ok_or("missing send")?;
        if self.put_curves(next)? {
            self.status = "Trim breakpoint edited".into();
        }
        Ok(())
    }
    pub(super) fn coalesce_trim(&mut self, tracks: &BTreeSet<usize>) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.advance();
        self.commit_pending_mix();
        if self.riding.holds.iter().any(|h| tracks.contains(&h.track)) {
            return Err("Stop writing automation before coalescing Trim".into());
        }
        let mut next = self.doc.clone().ok_or("open a session")?;
        for &i in tracks {
            next.tracks
                .get_mut(i)
                .ok_or("select a track first")?
                .coalesce_trim()?;
        }
        self.status = if self.put_curves(next)? {
            "Trim automation coalesced"
        } else {
            "No separate Trim automation"
        }
        .into();
        Ok(())
    }
    /// Turns trim mode of a track and its group on or off.
    pub(super) fn set_trim(&mut self, i: usize, on: bool) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.advance();
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let own = before.followers(i, Attribute::AutomationMode);
        if self.riding.holds.iter().any(|h| own.contains(&h.track)) {
            return Err("stop writing automation before you enter or leave trim mode".into());
        }
        let mut next = before.clone();
        let exit = !on && self.riding.usual.coalesce == usual::Coalesce::Exit;
        for &n in &own {
            let track = &mut next.tracks[n];
            if exit && track.props.automation.trim {
                track.coalesce_trim()?;
            }
            track.props.automation.trim = on;
        }
        if next == before {
            return Ok(());
        }
        self.doc = Some(next);
        self.recovery.changed();
        self.mix();
        self.ready_writes();
        self.history.record(before);
        self.status = format!("Trim mode · {}", if on { "on" } else { "off" });
        Ok(())
    }
    /// Choose what the automation of a track and its group does.
    pub(super) fn set_automation(&mut self, i: usize, mode: AutomationMode) -> Result<()> {
        // Some modes need the session prepared again, which a take rules out. So
        // none changes then, whatever is automated.
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let own = doc.followers(i, Attribute::AutomationMode);
        let own = own.into_iter().collect::<BTreeSet<_>>();
        self.advance();
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        next.set_automation(i, mode, self.cursor)?;
        // Only these end what is being written, once they have the new mode.
        let kept = self.riding.clone();
        self.riding.holds.retain(|h| {
            let now = before.tracks[h.track].props.automation.mode;
            !own.contains(&h.track) || now == mode
        });
        if next == before {
            self.mix();
            return Ok(());
        }
        let mut pairs = before.tracks.iter().zip(&next.tracks);
        let heard = pairs.any(|(a, b)| a.is_automation_off() != b.is_automation_off() && a.rides());
        if heard {
            let choice = self.choice();
            self.editing.carry = true;
            self.riding.leaving = own;
            let done = self.refresh(next, self.path.clone(), self.pool.clone());
            self.editing.carry = false;
            self.riding.leaving.clear();
            if let Err(e) = done {
                self.riding = kept;
                return Err(e);
            }
            self.choose_back(choice);
        } else {
            self.doc = Some(next);
            self.recovery.changed();
            self.mix();
        }
        if let Some(doc) = &self.doc {
            self.riding.prune_memory(doc);
        }
        self.ready_writes();
        self.history.record(before);
        self.status = format!("Automation · {}", mode.name());
        Ok(())
    }
}
/// The most that a fader takes, and each of its points.
const MOST: f32 = 4.;
/// How loud a volume gets.
fn peak((gain, points): &Volume) -> f32 {
    let most = points.iter().map(|p| p.gain).reduce(f32::max);
    gain * most.unwrap_or(1.)
}
/// A volume that is this many times as loud. Its points take what is too much for the
/// fader.
fn trimmed((gain, points): Volume, by: f32) -> Volume {
    let own = gain * by;
    if own <= MOST {
        return (own, points);
    }
    let still = [GainPoint {
        frame: 0,
        gain: 1.,
        step: true,
    }];
    let all = if points.is_empty() {
        &still[..]
    } else {
        &points
    };
    let scaled = all.iter().map(|p| GainPoint {
        gain: (p.gain * own / MOST).min(MOST),
        ..*p
    });
    (MOST, scaled.collect())
}
fn new(track: usize, what: What, level: At, at: u64) -> Hold {
    let ride = Moves::new(at, level);
    Hold {
        separate: false,
        track,
        what,
        level,
        heard: level,
        waits: vec![],
        rest: ride.clone(),
        ride,
        hands: Hands::new(),
        open: true,
        fresh: false,
        primed: false,
        moved: false,
        grouped: false,
        stood: None,
        wrote: None,
        from: at,
        began: at,
        way: BTreeSet::new(),
    }
}

#[cfg(test)]
#[path = "moving_tests.rs"]
mod moving;
#[cfg(test)]
#[path = "mute_tests.rs"]
mod mutes;
#[cfg(test)]
#[path = "pan_tests.rs"]
mod pans;
#[cfg(test)]
#[path = "send_tests.rs"]
mod sends;
#[cfg(test)]
#[path = "riding_tests.rs"]
pub(super) mod tests;
