//! What the protocols share: one unit's controls, its face, and the record
//! of what it already shows.
use crate::{
    Button, Counter, Profile, Protocol, StripKey,
    digi::Desk,
    diginet::{self, DigiNet},
    model::Pot,
    motor::NEAR,
};
use std::{collections::HashMap, time::Duration};

/// Strips of a unit whose protocol fixes the number.
pub(crate) const STRIPS: usize = 8;
pub(crate) const MOST_STRIPS: usize = 64;
/// Fader number of the master.
pub(crate) const MASTER: usize = MOST_STRIPS;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Input {
    /// The unit answered. Whatever it showed before is unknown.
    Up,
    /// The unit is there but silent. Drive it anyway.
    Assumed,
    Down,
    /// The release of a touch may have been lost. The motor stays off until
    /// the fader is moved, touched or let go.
    Doubt(usize),
    /// The same for everything that is down.
    DoubtAll,
    Touch(usize, bool),
    Fader(usize, f32),
    Pot(usize, i32),
    /// Position of a knob with ends, from 0 to 1.
    Knob(usize, f32),
    Strip(usize, StripKey),
    Set(usize, StripKey, bool),
    Button(Button, bool),
    Jog(i32),
    /// Where a sprung ring stands. It rests at 0.
    Shuttle(i32),
    Parameter(u8, i32),
}

#[derive(Default)]
pub(crate) struct Io {
    pub inputs: Vec<Input>,
    pub bytes: Vec<u8>,
}

pub(crate) trait Codec: Send {
    /// A port has just been connected.
    fn open(&mut self, now: Duration, io: &mut Io);
    /// The port is gone. Nothing is drawn until the next one opens.
    fn close(&mut self);
    /// The output is being taken to be sent. Adds what could still have been
    /// taken back until now.
    fn leave(&mut self, _out: &mut Vec<u8>) {}
    fn receive(&mut self, bytes: &[u8], now: Duration, io: &mut Io);
    /// Keeps the connection alive and notices when it ends.
    fn tick(&mut self, now: Duration, io: &mut Io);
    /// Whether the unit can be drawn on.
    fn ready(&self) -> bool;
    /// Whether a fader reports the hand on it, if the profile says they do.
    fn feels(&self, _fader: usize) -> bool {
        true
    }
    /// Whether a released fader goes back by itself, so that a movement alone
    /// does not prove a hand.
    fn returns(&self) -> bool {
        false
    }
    /// Whether a fader or a knob is ever told where to stand.
    fn drives(&self, _slot: Slot) -> bool {
        true
    }
    /// What a position becomes on its way to a fader or a knob, and how much
    /// a repetition of it can differ. Motors do not stop exactly.
    fn repeats(&self, _slot: Slot, at: f32) -> (f32, f32) {
        (at, NEAR)
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>);
}

pub(crate) fn codec(profile: &Profile, main: bool) -> Box<dyn Codec> {
    match profile.protocol {
        Protocol::MackieControl => Box::new(crate::mcu::Mcu::new(main, profile.lcd_meters)),
        Protocol::Hui => Box::new(crate::hui::Hui::default()),
        Protocol::Command8 => Box::new(crate::digi::Digi::new(Desk::Command8)),
        Protocol::Digi002 => Box::new(crate::digi::Digi::new(Desk::Digi002)),
        Protocol::Digi003 => Box::new(crate::digi::Digi::new(Desk::Digi003)),
        Protocol::ProControl => Box::new(DigiNet::new(&diginet::PRO_CONTROL)),
        Protocol::Control24 => Box::new(DigiNet::new(&diginet::CONTROL_24)),
        Protocol::Midi => Box::new(crate::generic::Generic::new(profile)),
        Protocol::Osc => Box::new(crate::osc::Osc::new(profile)),
    }
}

#[derive(Default)]
pub(crate) struct StripFace {
    /// A track is here. Everything else is empty without one.
    pub used: bool,
    /// Absent while a hand holds it.
    pub fader: Option<f32>,
    pub name: String,
    pub value: String,
    pub pot: Pot,
    /// The knob is being turned, so its position is not sent back.
    pub turning: bool,
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    pub select: bool,
    pub peak: [f32; 2],
    pub clip: bool,
}
pub(crate) struct Face<'a> {
    pub strips: Vec<StripFace>,
    /// Absent on extenders and while a hand holds it.
    pub master: Option<f32>,
    /// Whether this unit has the parts that exist once per surface.
    pub main: bool,
    pub lit: &'a dyn Fn(Button) -> bool,
    pub any_solo: bool,
    pub counter: Counter,
    pub assignment: &'a str,
    pub message: &'a [String; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Slot {
    Setup(usize),
    Fader(usize),
    Ring(usize),
    Name(usize),
    Value(usize),
    Meter(usize),
    Clip(usize),
    Digit(usize),
    Light(u8, u8),
    Counter,
    Assignment,
    Message(usize),
    Key(usize, StripKey),
    Control(usize),
}

/// The last bytes sent for each part of a unit.
#[derive(Default)]
pub(crate) struct Sent {
    shown: HashMap<Slot, (Vec<u8>, Duration)>,
    moved: Vec<Slot>,
}
impl Sent {
    pub fn put(&mut self, slot: Slot, bytes: &[u8], now: Duration, out: &mut Vec<u8>) {
        if self.shown.get(&slot).is_none_or(|(old, _)| old != bytes) {
            out.extend(bytes);
            self.shown.insert(slot, (bytes.to_vec(), now));
            if matches!(slot, Slot::Fader(_) | Slot::Ring(_)) {
                self.moved.push(slot);
            }
        }
    }
    /// Meters fall by themselves, so a steady level has to be repeated.
    pub fn put_meter(
        &mut self,
        slot: Slot,
        bytes: &[u8],
        silent: bool,
        now: Duration,
        out: &mut Vec<u8>,
    ) {
        const AGAIN: Duration = Duration::from_millis(250);
        let stale = |at: Duration| !silent && now.saturating_sub(at) >= AGAIN;
        if self.shown.get(&slot).is_some_and(|(_, at)| stale(*at)) {
            self.shown.remove(&slot);
        }
        self.put(slot, bytes, now, out);
    }
    /// Faders and rings sent since the last call.
    pub fn moved(&mut self) -> Vec<Slot> {
        std::mem::take(&mut self.moved)
    }
    pub fn forget(&mut self, slot: Slot) {
        self.shown.remove(&slot);
    }
    pub fn clear(&mut self) {
        self.shown.clear();
    }
}

/// Travel as fourteen bits, high part first.
pub(crate) fn travel(position: f32) -> [u8; 2] {
    let n = (position.clamp(0., 1.) * 16383.).round() as u16;
    [(n >> 7) as u8, (n & 0x7f) as u8]
}

/// Both protocols number the ring patterns alike: a single dot, a fill from
/// the center, a fill from the left and a spread, in steps of 16.
pub(crate) fn ring(pot: Pot) -> u8 {
    let step = |x: f32, steps: f32| (x.clamp(0., 1.) * steps).round() as u8 + 1;
    match pot {
        Pot::Off => 0,
        Pot::Pan(at) => {
            let dot = step((at + 1.) / 2., 10.);
            // The lamp under the ring marks the exact center.
            dot | if at.abs() < 0.005 { 0x40 } else { 0 }
        }
        Pot::Level(x) => 0x20 + step(x, 10.),
        Pot::Width(x) => 0x30 + step(x, 5.),
    }
}

/// Which of up to 16 lamps around a knob are lit. The first is on the left.
pub(crate) fn lamps(pot: Pot, count: u8) -> u16 {
    let last = f32::from(count - 1);
    let step = |x: f32, steps: f32| (x.clamp(0., 1.) * steps).round() as u16;
    match pot {
        Pot::Off => 0,
        Pot::Pan(at) => 1 << step((at + 1.) / 2., last),
        Pot::Level(x) => (2 << step(x, last)) - 1,
        Pot::Width(x) => {
            let side = step(x, last / 2.);
            ((2 << (2 * side)) - 1) << (u16::from(count / 2) - side)
        }
    }
}

/// Fourteen steps from the bottom. The Control|24 has marked its seventh
/// -18 dB; the others are ours.
pub(crate) fn segments(db: f32) -> u16 {
    const STEPS: [f32; 14] = [
        -60., -50., -42., -36., -30., -24., -18., -14., -10., -8., -6., -4., -2., 0.,
    ];
    let lit = STEPS.iter().filter(|s| db >= **s).count();
    (1 << lit) - 1
}

/// Lights on a twelve-step meter, from the HUI table.
pub(crate) fn level(db: f32) -> u8 {
    const STEPS: [f32; 12] = [
        -60., -50., -40., -30., -20., -14., -10., -8., -6., -4., -2., 0.,
    ];
    STEPS.iter().filter(|s| db >= **s).count() as u8
}

/// What is down, by the control that holds it. Two controls can do the same.
#[derive(Default)]
pub(crate) struct Holds(Vec<(usize, Input, Duration)>);
impl Holds {
    /// Notes a press or a release of `end`, the input that ends the hold.
    /// Answers whether the first took hold or the last let go.
    pub fn set(&mut self, source: usize, end: Input, down: bool, now: Duration) -> bool {
        let before = self.has(end);
        self.0.retain(|h| (h.0, h.1) != (source, end));
        if down {
            self.0.push((source, end, now));
        }
        before != self.has(end)
    }
    pub fn has(&self, end: Input) -> bool {
        self.0.iter().any(|h| h.1 == end)
    }
    pub fn renew(&mut self, end: Input, now: Duration) {
        for hold in self.0.iter_mut().filter(|h| h.1 == end) {
            hold.2 = now;
        }
    }
    /// Ends holds that were not renewed for so long.
    pub fn expire(&mut self, lease: Duration, now: Duration) -> Vec<Input> {
        let over = |h: &(usize, Input, Duration)| now.saturating_sub(h.2) >= lease;
        let mut ends: Vec<_> = self.0.iter().filter(|h| over(h)).map(|h| h.1).collect();
        self.0.retain(|h| !over(h));
        ends.retain(|end| !self.has(*end));
        ends
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// A touched motor fader. Desks return a released fader to the last position
/// they were given, and their touch sensors flicker while it moves.
#[derive(Clone, Copy, Default)]
pub(crate) struct Grip {
    held: bool,
    /// Where the hand has taken it.
    at: Option<f32>,
    /// The sensor feels nothing, and at this time the hold is over.
    ends: Option<Duration>,
    /// A position from the time without contact. It counts if the hand turns
    /// out to be there still.
    gap: Option<f32>,
    /// Where the motor has to stay, still to be sent.
    stay: Option<f32>,
    /// Last use, to show the value for a while.
    used: Option<Duration>,
}
impl Grip {
    /// Answers whether to report the touch, and a position that the hand has
    /// moved it to meanwhile.
    pub fn touch(&mut self, down: bool, calm: Duration, now: Duration) -> (bool, Option<f32>) {
        self.used = Some(now);
        if down {
            (self.stay, self.ends) = (None, None);
            let gap = self.gap.take();
            self.at = gap.or(self.at);
            return (!std::mem::replace(&mut self.held, true), gap);
        }
        if self.held && self.ends.is_none() {
            self.ends = Some(now + calm);
            self.stay = self.at;
        }
        (!self.held, None)
    }
    /// Answers whether to report the position.
    pub fn moved(&mut self, at: f32, now: Duration) -> bool {
        self.used = Some(now);
        if self.ends.is_some() {
            self.gap = Some(at);
            return false;
        }
        self.at = self.held.then_some(at);
        true
    }
    /// An order for the motor of a fader that was let go. Any new touch
    /// cancels it.
    pub fn stay(&mut self) -> Option<f32> {
        self.stay.take()
    }
    /// A hold has begun and is not over yet.
    pub fn held(&self) -> bool {
        self.held
    }
    /// The hand is known to be gone, though the hold is not over yet.
    pub fn left(&self) -> bool {
        self.ends.is_some()
    }
    /// The knob above it was turned.
    pub fn turned(&mut self, now: Duration) {
        self.used = Some(now);
    }
    /// Whether the hand has now been away for long enough.
    pub fn over(&mut self, now: Duration) -> bool {
        let over = self.ends.is_some_and(|t| now >= t);
        if over {
            (self.held, self.ends) = (false, None);
            // From here on the session says where it stands.
            (self.at, self.gap, self.stay) = (None, None, None);
        }
        over
    }
    /// Whether to show the value in place of the name.
    pub fn busy(&self, now: Duration) -> bool {
        const SHOWN: Duration = Duration::from_millis(1500);
        self.held || self.used.is_some_and(|t| now.saturating_sub(t) < SHOWN)
    }
}
