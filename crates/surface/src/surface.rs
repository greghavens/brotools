//! One surface made of several units, whatever they speak.
use crate::{
    Button, Event, Profile, State, StripKey, Target, Wheel,
    codec::{self, Codec, Face, Input, Io, MASTER, STRIPS, Sent, Slot, StripFace},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

/// A fader that cannot feel the hand counts as held until it has rested for
/// this long.
const REST: Duration = Duration::from_millis(500);
const FADERS: usize = STRIPS + 1;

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
    /// Buttons that are down, by their own names.
    down: BTreeSet<Button>,
}

/// Turns bytes into events and state into bytes. It opens no ports and reads
/// no clock, so [`crate::Driver`] or a test can feed it.
pub struct Surface {
    units: Vec<Unit>,
    main: usize,
    touch: bool,
    remap: BTreeMap<Button, Button>,
    /// Every track in mixer order, from the last call to [`Surface::show`].
    tracks: Vec<u64>,
    first: usize,
    wheel: Wheel,
    events: Vec<Event>,
}

impl Surface {
    pub fn new(profile: &Profile) -> Result<Self, String> {
        profile.check()?;
        let main = usize::from(profile.main);
        let unit = |i| Unit {
            codec: codec::codec(profile.protocol, i == main, profile.lcd_meters),
            sent: Sent::default(),
            out: vec![],
            up: false,
            hands: Default::default(),
            down: BTreeSet::new(),
        };
        Ok(Self {
            units: (0..usize::from(profile.units)).map(unit).collect(),
            main,
            touch: profile.touch,
            remap: profile.remap.clone(),
            tracks: vec![],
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
        self.units.len() * STRIPS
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
    /// own status byte.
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
        self.tracks.extend(state.tracks.iter().map(|t| t.id));
        self.view(self.first);
        for unit in 0..self.units.len() {
            for fader in 0..FADERS {
                let hand = self.units[unit].hands[fader];
                if hand.until.is_some_and(|t| now >= t) {
                    self.release(unit, fader);
                }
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
        let lit = |button: Button| match self.mapped(button) {
            Button::Nothing => false,
            Button::Scrub => self.wheel == Wheel::Scrub,
            Button::Shuttle => self.wheel == Wheel::Shuttle,
            button => state.lights.contains(&button),
        };
        let hands = &self.units[unit].hands;
        let main = unit == self.main;
        let strips = std::array::from_fn(|i| {
            let free = !hands[i].held;
            let track = state.tracks.get(self.first + unit * STRIPS + i);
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
                mute: track.mute,
                solo: track.solo,
                arm: track.arm,
                select: track.select,
                peak: track.peak,
                clip: track.clip,
            }
        });
        let face = Face {
            strips,
            master: (main && !hands[MASTER].held).then_some(state.master),
            main,
            lit: &lit,
            any_solo: state.tracks.iter().any(|t| t.solo),
            counter: state.counter,
            assignment: &state.assignment,
            message: &state.message,
        };
        self.units[unit].codec.draw(&face, now, &mut sent, &mut out);
        self.units[unit].sent = sent;
        self.units[unit].out = out;
    }

    fn mapped(&self, button: Button) -> Button {
        self.remap.get(&button).copied().unwrap_or(button)
    }
    fn track(&self, unit: usize, strip: usize) -> Option<u64> {
        self.tracks.get(self.first + unit * STRIPS + strip).copied()
    }
    fn target(&self, unit: usize, fader: usize) -> Option<Target> {
        if fader == MASTER {
            (unit == self.main).then_some(Target::Master)
        } else {
            self.track(unit, fader).map(Target::Track)
        }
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
            Input::Strip(strip, key) => self.strip(unit, strip, key),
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
