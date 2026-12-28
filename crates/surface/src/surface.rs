//! One surface made of several units, whatever they speak.
use crate::{
    Button, Event, Profile, State, StripKey, Target, Wheel,
    codec::{self, Codec, Face, Input, Io, MASTER, Sent, Slot, StripFace},
    model::Pot,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

/// A fader that cannot feel the hand counts as held until it has rested for
/// this long.
const REST: Duration = Duration::from_millis(500);
const FADERS: usize = MASTER + 1;
/// A motor reports its own travel for this long after an order.
const TRAVEL: Duration = Duration::from_millis(300);
/// An echo of the position just sent can take this long.
const ECHO: Duration = Duration::from_secs(1);
/// A little over half a step of a seven-bit control.
const NEAR: f32 = 0.6 / 127.;

/// Soft takeover. A control without a motor waits until it meets the value.
#[derive(Clone, Copy, Default)]
struct Pickup {
    /// Where the control stands.
    last: Option<f32>,
    caught: Option<(Target, Duration)>,
}
impl Pickup {
    fn accept(&mut self, on: Target, at: f32, goal: f32, now: Duration) -> bool {
        let met = self.caught.is_some_and(|(t, _)| t == on)
            || (at - goal).abs() <= 2. * NEAR
            || self.last.is_some_and(|l| (l - goal) * (at - goal) <= 0.);
        self.last = Some(at);
        self.caught = met.then_some((on, now));
        met
    }
    /// Lets go once the value has gone elsewhere without the control.
    fn review(&mut self, on: Option<Target>, goal: f32, now: Duration) {
        let away = self.last.is_none_or(|l| (l - goal).abs() > 2. * NEAR);
        self.caught = self
            .caught
            .filter(|(t, at)| Some(*t) == on && !(away && now.saturating_sub(*at) >= REST));
    }
}

/// The last order to a fader: from, to and when.
type Order = (f32, f32, Duration);

#[derive(Clone, Copy, Default)]
struct Hand {
    held: bool,
    /// When an unfelt hold ends. Absent when the unit reports the release.
    until: Option<Duration>,
    /// What the fader stood for when it was taken. Cleared when the bank moves
    /// under the hand, so the rest of the gesture changes nothing.
    on: Option<Target>,
}

struct Unit {
    codec: Box<dyn Codec>,
    sent: Sent,
    out: Vec<u8>,
    up: bool,
    hands: [Hand; FADERS],
    faders: [Pickup; FADERS],
    knobs: [Pickup; FADERS],
    orders: [Option<Order>; FADERS],
    turned: [Option<Duration>; FADERS],
    /// Buttons that are down, by their own names.
    down: BTreeSet<Button>,
}

/// What a control without a motor has to meet.
struct Goal {
    id: u64,
    fader: f32,
    pan: Option<f32>,
}

/// Turns bytes into events and state into bytes. It opens no ports and reads
/// no clock, so [`crate::Driver`] or a test can feed it.
pub struct Surface {
    units: Vec<Unit>,
    /// Strips of each unit.
    width: usize,
    main: usize,
    touch: bool,
    motor: bool,
    /// Faders report where their motors take them.
    travels: bool,
    remap: BTreeMap<Button, Button>,
    /// Every track in mixer order, from the last call to [`Surface::show`].
    tracks: Vec<Goal>,
    master: f32,
    first: usize,
    wheel: Wheel,
    events: Vec<Event>,
}

impl Surface {
    pub fn new(profile: &Profile) -> Result<Self, String> {
        profile.check()?;
        let main = usize::from(profile.main);
        let unit = |i| Unit {
            codec: codec::codec(profile, i == main),
            sent: Sent::default(),
            out: vec![],
            up: false,
            hands: [Hand::default(); FADERS],
            faders: [Pickup::default(); FADERS],
            knobs: [Pickup::default(); FADERS],
            orders: [None; FADERS],
            turned: [None; FADERS],
            down: BTreeSet::new(),
        };
        Ok(Self {
            units: (0..usize::from(profile.units)).map(unit).collect(),
            width: profile.width(),
            main,
            touch: profile.touch,
            motor: profile.motor && profile.osc.as_ref().is_none_or(|m| m.write),
            travels: profile.protocol != crate::Protocol::Osc,
            remap: profile.remap.clone(),
            tracks: vec![],
            master: 0.,
            first: 0,
            wheel: Wheel::Jog,
            events: vec![],
        })
    }
    pub fn units(&self) -> usize {
        self.units.len()
    }
    /// Channel strips over all units.
    pub fn strips(&self) -> usize {
        self.units.len() * self.width
    }
    /// Position in the track list of the first strip.
    pub fn first(&self) -> usize {
        self.first
    }
    /// Whether a unit has answered. A silent Mackie Control is still driven.
    pub fn answered(&self, unit: usize) -> bool {
        self.units[unit].up
    }

    /// A unit's port has been opened, for the first time or again.
    pub fn connect(&mut self, unit: usize, now: Duration) {
        self.disconnect(unit);
        self.with(unit, |codec, io| codec.open(now, io));
    }
    /// A unit's port is gone. Lets go of everything it held.
    pub fn disconnect(&mut self, unit: usize) {
        self.units[unit].codec.close();
        self.input(unit, Input::Down, Duration::ZERO);
        self.units[unit].out.clear();
    }
    /// Bytes from a unit, cut anywhere.
    pub fn receive(&mut self, unit: usize, bytes: &[u8], now: Duration) {
        let mut io = Io::default();
        self.units[unit].codec.receive(bytes, now, &mut io);
        self.finish(unit, io, now);
    }
    /// What has happened since the last call.
    pub fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
    /// Bytes for a unit since the last call. Complete messages, each with its
    /// own status byte, or OSC packets behind their length.
    pub fn output(&mut self, unit: usize) -> Vec<u8> {
        std::mem::take(&mut self.units[unit].out)
    }
    /// Shows the tracks from this position on.
    pub fn view(&mut self, first: usize) {
        let first = first.min(self.tracks.len().saturating_sub(self.strips()));
        if first != self.first {
            self.first = first;
            self.events.push(Event::Bank { first });
        }
        self.regrip();
    }

    /// Queues what has changed since the last call. Call it regularly, even
    /// when nothing has: it also keeps the units awake.
    pub fn show(&mut self, state: &State, now: Duration) {
        self.tracks.clear();
        self.tracks.extend(state.tracks.iter().map(|t| Goal {
            id: t.id,
            fader: t.fader,
            pan: match t.pot {
                Pot::Pan(at) => Some((at + 1.) / 2.),
                _ => None,
            },
        }));
        self.master = state.master;
        self.view(self.first);
        for unit in 0..self.units.len() {
            for fader in 0..FADERS {
                let hand = self.units[unit].hands[fader];
                if hand.until.is_some_and(|t| now >= t) {
                    self.release(unit, fader);
                }
                let on = self.target(unit, fader);
                let (at, pan) = self.goal(unit, fader);
                self.units[unit].faders[fader].review(on, at, now);
                self.units[unit].knobs[fader].review(on, pan.unwrap_or(0.), now);
            }
            self.with(unit, |codec, io| codec.tick(now, io));
            if self.units[unit].codec.ready() {
                self.draw(unit, state, now);
            }
        }
    }

    fn with(&mut self, unit: usize, act: impl FnOnce(&mut dyn Codec, &mut Io)) {
        let mut io = Io::default();
        act(self.units[unit].codec.as_mut(), &mut io);
        self.finish(unit, io, Duration::ZERO);
    }
    fn finish(&mut self, unit: usize, io: Io, now: Duration) {
        self.units[unit].out.extend(io.bytes);
        for input in io.inputs {
            self.input(unit, input, now);
        }
    }
    fn draw(&mut self, unit: usize, state: &State, now: Duration) {
        let mut sent = std::mem::take(&mut self.units[unit].sent);
        let mut out = std::mem::take(&mut self.units[unit].out);
        let (remap, wheel) = (&self.remap, self.wheel);
        let lit = |button: Button| match remap.get(&button).copied().unwrap_or(button) {
            Button::Nothing => false,
            Button::Scrub => wheel == Wheel::Scrub,
            Button::Shuttle => wheel == Wheel::Shuttle,
            button => state.lights.contains(&button),
        };
        let hands = &self.units[unit].hands;
        let turned = &self.units[unit].turned;
        let width = self.width;
        let main = unit == self.main;
        let strip = |i: usize| {
            let free = !hands[i].held;
            let track = state.tracks.get(self.first + unit * width + i);
            let Some(track) = track else {
                return StripFace {
                    fader: free.then_some(0.),
                    peak: [f32::NEG_INFINITY; 2],
                    ..StripFace::default()
                };
            };
            StripFace {
                fader: free.then_some(track.fader),
                name: track.name.clone(),
                value: track.value.clone(),
                pot: track.pot,
                turning: turned[i].is_some_and(|t| now.saturating_sub(t) < REST),
                mute: track.mute,
                solo: track.solo,
                arm: track.arm,
                select: track.select,
                peak: track.peak,
                clip: track.clip,
            }
        };
        let face = Face {
            strips: (0..width).map(strip).collect(),
            master: (main && !hands[MASTER].held).then_some(state.master),
            main,
            lit: &lit,
            any_solo: state.tracks.iter().any(|t| t.solo),
            counter: state.counter,
            assignment: &state.assignment,
            message: &state.message,
        };
        let mut goals = [None; FADERS];
        for (goal, strip) in goals.iter_mut().zip(&face.strips) {
            *goal = strip.fader;
        }
        goals[MASTER] = face.master;
        self.units[unit].codec.draw(&face, now, &mut sent, &mut out);
        for (order, goal) in self.units[unit].orders.iter_mut().zip(goals) {
            let Some(to) = goal else { continue };
            match order {
                Some((_, old, _)) if *old == to => {}
                _ => *order = Some((order.map_or(to, |o| o.1), to, now)),
            }
        }
        self.units[unit].sent = sent;
        self.units[unit].out = out;
    }

    fn mapped(&self, button: Button) -> Button {
        self.remap.get(&button).copied().unwrap_or(button)
    }
    fn track(&self, unit: usize, strip: usize) -> Option<u64> {
        self.tracks
            .get(self.first + unit * self.width + strip)
            .map(|t| t.id)
    }
    fn target(&self, unit: usize, fader: usize) -> Option<Target> {
        if fader == MASTER {
            (unit == self.main).then_some(Target::Master)
        } else {
            self.track(unit, fader).map(Target::Track)
        }
    }
    /// Where a fader and the knob above it should stand.
    fn goal(&self, unit: usize, fader: usize) -> (f32, Option<f32>) {
        if fader == MASTER {
            return (self.master, None);
        }
        let track = self.tracks.get(self.first + unit * self.width + fader);
        track.map_or((0., None), |t| (t.fader, t.pan))
    }
    /// Whether a fader that cannot feel a hand only repeats what it was told.
    fn echo(&self, unit: usize, fader: usize, at: f32, now: Duration) -> bool {
        let Some((from, to, when)) = self.units[unit].orders[fader] else {
            return false;
        };
        let since = now.saturating_sub(when);
        let way = from.min(to) - NEAR..=from.max(to) + NEAR;
        (since < ECHO && (at - to).abs() <= NEAR)
            || (self.travels && since < TRAVEL && way.contains(&at))
    }
    /// Ends every hold whose track is no longer under the hand.
    fn regrip(&mut self) {
        for unit in 0..self.units.len() {
            for fader in 0..FADERS {
                let on = self.units[unit].hands[fader].on;
                if let Some(on) = on.filter(|on| self.target(unit, fader) != Some(*on)) {
                    self.units[unit].hands[fader].on = None;
                    self.events.push(Event::Touch { on, held: false });
                }
            }
        }
    }
    fn take(&mut self, unit: usize, fader: usize, until: Option<Duration>) {
        let on = self.target(unit, fader);
        let hand = &mut self.units[unit].hands[fader];
        if hand.held {
            hand.until = until;
            return;
        }
        *hand = Hand {
            held: true,
            until,
            on,
        };
        self.events
            .extend(on.map(|on| Event::Touch { on, held: true }));
    }
    fn release(&mut self, unit: usize, fader: usize) {
        let hand = std::mem::take(&mut self.units[unit].hands[fader]);
        if hand.held {
            // The motor was left out of it, so tell it where to settle.
            self.units[unit].sent.forget(Slot::Fader(fader));
            self.units[unit].orders[fader] = None;
            let end = hand.on.map(|on| Event::Touch { on, held: false });
            self.events.extend(end);
        }
    }

    fn input(&mut self, unit: usize, input: Input, now: Duration) {
        match input {
            Input::Up | Input::Assumed => {
                self.units[unit].sent.clear();
                if input == Input::Up {
                    self.units[unit].up = true;
                    self.events.push(Event::Link { unit, up: true });
                }
            }
            Input::Down => {
                self.units[unit].sent.clear();
                self.units[unit].orders = [None; FADERS];
                self.units[unit].faders = [Pickup::default(); FADERS];
                self.units[unit].knobs = [Pickup::default(); FADERS];
                self.units[unit].turned = [None; FADERS];
                for fader in 0..FADERS {
                    self.release(unit, fader);
                }
                for button in std::mem::take(&mut self.units[unit].down) {
                    self.button(button, false);
                }
                if std::mem::take(&mut self.units[unit].up) {
                    self.events.push(Event::Link { unit, up: false });
                }
            }
            Input::Touch(fader, true) => self.take(unit, fader, None),
            Input::Touch(fader, false) => self.release(unit, fader),
            Input::Fader(fader, position) => {
                let hand = self.units[unit].hands[fader];
                if !self.motor {
                    let Some(on) = self.target(unit, fader) else {
                        return;
                    };
                    let (goal, _) = self.goal(unit, fader);
                    if !self.units[unit].faders[fader].accept(on, position, goal, now) {
                        return;
                    }
                } else if !self.touch && !hand.held && self.echo(unit, fader, position, now) {
                    return;
                }
                if !self.touch && (!hand.held || hand.until.is_some()) {
                    self.take(unit, fader, Some(now + REST));
                }
                // A fader that can feel a hand but does not is being moved by
                // its motor.
                let on = self.units[unit].hands[fader].on;
                self.events
                    .extend(on.map(|on| Event::Fader { on, position }));
            }
            Input::Pot(strip, ticks) => {
                let track = self.track(unit, strip).filter(|_| ticks != 0);
                self.events
                    .extend(track.map(|track| Event::Pan { track, ticks }));
            }
            Input::Knob(strip, at) => {
                let Some(track) = self.track(unit, strip) else {
                    return;
                };
                let (_, goal) = self.goal(unit, strip);
                if let (false, Some(goal)) = (self.motor, goal) {
                    let on = Target::Track(track);
                    if !self.units[unit].knobs[strip].accept(on, at, goal, now) {
                        return;
                    }
                }
                self.units[unit].turned[strip] = Some(now);
                let at = at * 2. - 1.;
                self.events.push(Event::PanTo { track, at });
            }
            Input::Strip(strip, key) => self.strip(unit, strip, key),
            Input::Set(strip, key, on) => {
                let track = self.track(unit, strip);
                self.events
                    .extend(track.map(|track| Event::Set { track, key, on }));
            }
            Input::Button(button, down) => {
                let held = &mut self.units[unit].down;
                let known = if down {
                    held.insert(button);
                    true
                } else {
                    held.remove(&button)
                };
                if known {
                    self.button(button, down);
                }
            }
            Input::Jog(0) | Input::Parameter(_, 0) => {}
            Input::Jog(ticks) => {
                let wheel = self.wheel;
                self.events.push(Event::Jog { wheel, ticks });
            }
            Input::Parameter(knob, ticks) => self.events.push(Event::Parameter { knob, ticks }),
        }
    }
    fn strip(&mut self, unit: usize, strip: usize, key: StripKey) {
        let track = self.track(unit, strip);
        self.events
            .extend(track.map(|track| Event::Strip { track, key }));
    }
    fn button(&mut self, button: Button, down: bool) {
        let bank = self.strips();
        let toggle = |now: Wheel, to| if now == to { Wheel::Jog } else { to };
        match (self.mapped(button), down) {
            (Button::Nothing, _) => {}
            (Button::BankLeft, true) => self.view(self.first.saturating_sub(bank)),
            (Button::BankRight, true) => self.view(self.first + bank),
            (Button::ChannelLeft, true) => self.view(self.first.saturating_sub(1)),
            (Button::ChannelRight, true) => self.view(self.first + 1),
            (Button::Scrub, true) => self.wheel = toggle(self.wheel, Wheel::Scrub),
            (Button::Shuttle, true) => self.wheel = toggle(self.wheel, Wheel::Shuttle),
            (
                Button::BankLeft
                | Button::BankRight
                | Button::ChannelLeft
                | Button::ChannelRight
                | Button::Scrub
                | Button::Shuttle,
                false,
            ) => {}
            (button, down) => self.events.push(Event::Button { button, down }),
        }
    }
}
