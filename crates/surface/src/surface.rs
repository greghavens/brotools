//! One surface made of several units, whatever they speak.
use crate::{
    Button, Event, On, Profile, State, StripKey, Target, Wheel,
    codec::{self, Codec, Face, Input, Io, MASTER, Sent, Slot, StripFace},
    motor::{Motor, Pickup},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

/// A fader that cannot feel the hand counts as held until it has rested for
/// this long.
const REST: Duration = Duration::from_millis(500);
const FADERS: usize = MASTER + 1;

#[derive(Clone, Copy, Default)]
struct Hand {
    held: bool,
    /// It may have ended unheard. The motor stays off until that is settled.
    doubt: bool,
    /// What it stood for before the doubt, as long as it still does.
    was: Option<Target>,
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
    faders: Vec<Motor>,
    knobs: Vec<Motor>,
    /// The same controls where they have no motor.
    loose: [Pickup; FADERS],
    loose_knobs: [Pickup; FADERS],
    turned: [Option<Duration>; FADERS],
    /// Buttons that are down, by their own names.
    down: BTreeSet<Button>,
}

/// What a control without a motor has to meet.
struct Goal {
    id: u64,
    fader: f32,
    fader_on: On,
    pan: Option<f32>,
    pot_on: On,
}

/// Clicks of a knob that is for this.
fn turned(on: Target, ticks: i32) -> Option<Event> {
    match on {
        Target::Track(track) => Some(Event::Pan { track, ticks }),
        Target::Bond(on) => Some(Event::Turn { on, ticks }),
        Target::Master => None,
    }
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
    /// Knobs that belong to no track, by fader and ring.
    knobs: Option<Vec<(f32, Option<f32>, On)>>,
    flip: bool,
    parameters: [On; 4],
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
            faders: vec![Motor::default(); FADERS],
            knobs: vec![Motor::default(); FADERS],
            loose: [Pickup::default(); FADERS],
            loose_knobs: [Pickup::default(); FADERS],
            turned: [None; FADERS],
            down: BTreeSet::new(),
        };
        Ok(Self {
            units: (0..usize::from(profile.units)).map(unit).collect(),
            width: profile.width(),
            main,
            touch: profile.touch,
            motor: profile.motor,
            travels: profile.protocol != crate::Protocol::Osc,
            remap: profile.remap.clone(),
            tracks: vec![],
            knobs: None,
            flip: false,
            parameters: [On::Own; 4],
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

    /// Goes on where another one was, on the same tracks and with the same wheel.
    pub(crate) fn follow(&mut self, old: &mut Self) {
        (self.first, self.wheel, self.master) = (old.first, old.wheel, old.master);
        self.tracks = std::mem::take(&mut old.tracks);
        (self.knobs, self.flip) = (old.knobs.take(), old.flip);
        self.parameters = old.parameters;
        self.view(self.first);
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
        let mut out = std::mem::take(&mut self.units[unit].out);
        self.units[unit].codec.leave(&mut out);
        out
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
            fader_on: t.fader_on,
            pan: t.pot.place(),
            pot_on: t.pot_on,
        }));
        let knobs = state.knobs.as_ref();
        let one = |k: &crate::Knob| (k.fader, k.pot.place(), k.on);
        self.knobs = knobs.map(|all| all.iter().map(one).collect());
        self.flip = state.flip;
        self.parameters = state.parameters.map(|p| p.1);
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
                self.units[unit].loose[fader].review(on, at);
                let on = self.knob(unit, fader);
                self.units[unit].loose_knobs[fader].review(on, pan.unwrap_or(0.));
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
            let turning = turned[i].is_some_and(|t| now.saturating_sub(t) < REST);
            let own = state.knobs.as_ref().map(|all| all.get(unit * width + i));
            let knob = |mut face: StripFace| {
                let Some(own) = own else { return face };
                let none = crate::Knob::default();
                let own = own.unwrap_or(&none);
                (face.name, face.value) = (own.name.clone(), own.value.clone());
                match state.flip {
                    true => face.fader = free.then_some(own.fader),
                    false => (face.pot, face.turning) = (own.pot, turning),
                }
                face
            };
            let track = state.tracks.get(self.first + unit * width + i);
            let Some(track) = track else {
                return knob(StripFace {
                    fader: free.then_some(0.),
                    peak: [f32::NEG_INFINITY; 2],
                    ..StripFace::default()
                });
            };
            knob(StripFace {
                used: true,
                fader: free.then_some(track.fader),
                name: track.name.clone(),
                value: track.value.clone(),
                pot: track.pot,
                turning,
                mute: track.mute,
                solo: track.solo,
                arm: track.arm,
                select: track.select,
                peak: track.peak,
                clip: track.clip,
            })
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
            parameters: state.parameters.map(|p| p.0),
        };
        let units = &mut self.units[unit];
        units.codec.draw(&face, now, &mut sent, &mut out);
        // Only what was really sent can come back.
        for slot in sent.moved() {
            let (motor, at) = match slot {
                Slot::Fader(MASTER) => (&mut units.faders[MASTER], Some(state.master)),
                Slot::Fader(i) => (&mut units.faders[i], face.strips[i].fader),
                Slot::Ring(i) => (&mut units.knobs[i], face.strips[i].pot.place()),
                _ => continue,
            };
            if let Some(at) = at {
                motor.order(units.codec.repeats(slot, at), now);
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
            return (unit == self.main).then_some(Target::Master);
        }
        self.holder(unit, fader, self.flip, |t| t.fader_on)
    }
    /// What the knob above a strip is for.
    fn knob(&self, unit: usize, strip: usize) -> Option<Target> {
        self.holder(unit, strip, !self.flip, |t| t.pot_on)
    }
    fn holder(
        &self,
        unit: usize,
        strip: usize,
        free: bool,
        on: impl Fn(&Goal) -> On,
    ) -> Option<Target> {
        let n = unit * self.width + strip;
        if let Some(all) = self.knobs.as_ref().filter(|_| free) {
            return all.get(n)?.2.target(None);
        }
        let track = self.tracks.get(self.first + n)?;
        on(track).target(Some(track.id))
    }
    /// Where a fader and the knob above it should stand.
    fn goal(&self, unit: usize, fader: usize) -> (f32, Option<f32>) {
        if fader == MASTER {
            return (self.master, None);
        }
        let track = self.tracks.get(self.first + unit * self.width + fader);
        let (at, pan) = track.map_or((0., None), |t| (t.fader, t.pan));
        let Some(all) = &self.knobs else {
            return (at, pan);
        };
        let own = all.get(unit * self.width + fader);
        let (fader, ring) = own.map_or((0., None), |k| (k.0, k.1));
        if self.flip { (fader, pan) } else { (at, ring) }
    }
    /// Whether a fader reports the hand on it. Otherwise it counts as held
    /// while it moves.
    fn feels(&self, unit: usize, fader: usize) -> bool {
        self.touch && self.units[unit].codec.feels(fader)
    }
    /// Ends every hold whose track is no longer under the hand.
    fn regrip(&mut self) {
        for unit in 0..self.units.len() {
            for fader in 0..FADERS {
                let Hand { on, was, .. } = self.units[unit].hands[fader];
                if was != self.target(unit, fader) {
                    self.units[unit].hands[fader].was = None;
                }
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
        if hand.held && !hand.doubt {
            hand.until = until;
            return;
        }
        *hand = Hand {
            held: true,
            doubt: false,
            was: None,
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
                self.units[unit].faders = vec![Motor::default(); FADERS];
                self.units[unit].knobs = vec![Motor::default(); FADERS];
                self.units[unit].loose = [Pickup::default(); FADERS];
                self.units[unit].loose_knobs = [Pickup::default(); FADERS];
                self.units[unit].turned = [None; FADERS];
                self.let_go(unit);
                if std::mem::take(&mut self.units[unit].up) {
                    self.events.push(Event::Link { unit, up: false });
                }
            }
            Input::Doubt(fader) => self.doubt(unit, fader),
            Input::DoubtAll => {
                (0..FADERS).for_each(|fader| self.doubt(unit, fader));
                self.let_go_buttons(unit);
            }
            Input::Touch(fader, true) => self.take(unit, fader, None),
            Input::Touch(fader, false) => self.release(unit, fader),
            Input::Fader(fader, position) => {
                let hand = self.units[unit].hands[fader];
                let feels = self.feels(unit, fader);
                if !self.motor || !self.units[unit].codec.drives(Slot::Fader(fader)) {
                    let Some(on) = self.target(unit, fader) else {
                        return;
                    };
                    let (goal, _) = self.goal(unit, fader);
                    if !self.units[unit].loose[fader].accept(on, position, goal) {
                        return;
                    }
                } else {
                    let travels = self.travels;
                    let motor = &mut self.units[unit].faders[fader];
                    let echo = motor.echo(position, travels, now);
                    // A motor lets go of a held fader, but a late echo can
                    // still arrive from a tablet.
                    if echo && !(travels && (hand.held || feels)) {
                        return;
                    }
                    motor.hand(position, travels);
                }
                if hand.doubt {
                    // The motor is off, so only a hand can have moved it. It
                    // takes nothing else than it had.
                    if hand.was.is_some() && !self.units[unit].codec.returns() {
                        self.take(unit, fader, None);
                    }
                } else if !feels && (!hand.held || hand.until.is_some()) {
                    self.take(unit, fader, Some(now + REST));
                }
                // A fader that can feel a hand but does not is being moved by
                // its motor.
                let on = self.units[unit].hands[fader].on;
                self.events
                    .extend(on.map(|on| Event::Fader { on, position }));
            }
            Input::Pot(_, 0) => {}
            Input::Pot(strip, ticks) => {
                let on = self.knob(unit, strip);
                self.events.extend(on.and_then(|on| turned(on, ticks)));
            }
            Input::Knob(strip, at) => {
                let Some(on) = self.knob(unit, strip) else {
                    return;
                };
                let (_, goal) = self.goal(unit, strip);
                let driven = self.motor && self.units[unit].codec.drives(Slot::Ring(strip));
                if driven {
                    let knob = &mut self.units[unit].knobs[strip];
                    if knob.echo(at, false, now) {
                        return;
                    }
                    knob.hand(at, false);
                } else if let Some(goal) = goal
                    && !self.units[unit].loose_knobs[strip].accept(on, at, goal)
                {
                    return;
                }
                self.units[unit].turned[strip] = Some(now);
                self.events.push(match on {
                    Target::Bond(on) => Event::TurnTo { on, at },
                    Target::Track(track) => Event::PanTo {
                        track,
                        at: at * 2. - 1.,
                    },
                    _ => return,
                });
            }
            Input::Strip(strip, key) => self.strip(unit, strip, key),
            Input::Set(strip, key, on) => {
                let track = self.track(unit, strip);
                self.events
                    .extend(track.map(|track| Event::Set { track, key, on }));
            }
            Input::Button(button, down) => {
                let held = &mut self.units[unit].down;
                // A press that is repeated or released twice counts once.
                let known = if down {
                    held.insert(button)
                } else {
                    held.remove(&button)
                };
                if known {
                    self.press(unit, button, down);
                }
            }
            Input::Jog(0) | Input::Parameter(_, 0) => {}
            Input::Jog(ticks) => {
                let wheel = self.wheel;
                self.events.push(Event::Jog { wheel, ticks });
            }
            Input::Parameter(knob, ticks) => {
                let on = self.parameters.get(usize::from(knob));
                self.events.push(match on {
                    Some(On::Bond(on)) => Event::Turn { on: *on, ticks },
                    _ => Event::Parameter { knob, ticks },
                });
            }
        }
    }
    fn let_go(&mut self, unit: usize) {
        for fader in 0..FADERS {
            self.release(unit, fader);
        }
        self.let_go_buttons(unit);
    }
    /// Ends a hold for the session, but not for the motor.
    fn doubt(&mut self, unit: usize, fader: usize) {
        let hand = &mut self.units[unit].hands[fader];
        if hand.held && hand.until.is_none() {
            hand.doubt = true;
            if let Some(on) = hand.on.take() {
                hand.was = Some(on);
                self.events.push(Event::Touch { on, held: false });
            }
        }
    }
    fn let_go_buttons(&mut self, unit: usize) {
        while let Some(button) = self.units[unit].down.pop_first() {
            self.press(unit, button, false);
        }
    }
    /// Several buttons can do the same, on one unit or on two. Only the first
    /// press and the last release count.
    fn press(&mut self, unit: usize, button: Button, down: bool) {
        let action = self.mapped(button);
        let same = |(i, u): (usize, &Unit)| {
            let mut others = u.down.iter().filter(|b| (i, **b) != (unit, button));
            others.any(|b| self.mapped(*b) == action)
        };
        if !self.units.iter().enumerate().any(same) {
            self.button(button, down);
        }
    }
    fn strip(&mut self, unit: usize, strip: usize, key: StripKey) {
        if key == StripKey::Pot {
            match self.knob(unit, strip) {
                Some(Target::Track(_)) => {}
                Some(Target::Bond(on)) => return self.events.push(Event::Push { on }),
                _ => return,
            }
        }
        let track = self.track(unit, strip);
        self.events
            .extend(track.map(|track| Event::Strip { track, key }));
    }
    fn button(&mut self, button: Button, down: bool) {
        let bank = self.strips();
        let toggle = |now: Wheel, to| if now == to { Wheel::Jog } else { to };
        let parameters = [
            Button::Parameter1,
            Button::Parameter2,
            Button::Parameter3,
            Button::Parameter4,
        ];
        let knob = parameters.iter().position(|b| *b == self.mapped(button));
        if let Some(On::Bond(on)) = knob.map(|n| self.parameters[n]) {
            self.events.extend(down.then_some(Event::Push { on }));
            return;
        }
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
