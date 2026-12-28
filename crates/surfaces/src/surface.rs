//! One bank across several units.
use crate::{
    Button, Codec, Command, Input, Key, Layout, Light, Modifiers, Output, Result, State, Target,
    TrackId, TrackState,
    transport::{Connector, Port},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

const RETRY: Duration = Duration::from_secs(2);
/// A motor reports its own travel for a moment after each order.
const SETTLE: Duration = Duration::from_millis(250);
/// The host needs a moment to apply a move. Its older position is not sent back.
const APPLY: Duration = Duration::from_millis(300);
const MOTOR: Duration = Duration::from_millis(40);
const METER: Duration = Duration::from_millis(50);
const CLOCK: Duration = Duration::from_millis(40);
/// Messages read from one unit in one poll.
const BATCH: usize = 512;
/// Half a step of a ten-bit fader.
const SAME: f32 = 0.0005;
/// A little over one step of a seven-bit control.
const CATCH: f32 = 1.5 / 127.;
const LIT: [Key; 4] = [Key::Select, Key::Solo, Key::Mute, Key::Arm];

fn since(then: Option<Duration>, now: Duration, wait: Duration) -> bool {
    then.is_none_or(|t| now.saturating_sub(t) >= wait)
}

/// A port and the protocol spoken on it. An extender is a unit of its own.
pub struct Unit {
    connector: Box<dyn Connector>,
    codec: Box<dyn Codec>,
}

impl Unit {
    pub fn new(connector: impl Connector + 'static, codec: impl Codec + 'static) -> Self {
        Self {
            connector: Box::new(connector),
            codec: Box::new(codec),
        }
    }
}

/// Soft takeover. A control that cannot move waits until it meets the value.
#[derive(Default)]
struct Pickup {
    last: Option<f32>,
    own: Option<(f32, Duration)>,
}

impl Pickup {
    fn accept(&mut self, value: f32, goal: f32, now: Duration) -> bool {
        let met = self.own.is_some()
            || (value - goal).abs() <= CATCH
            || self.last.is_some_and(|l| (l - goal) * (value - goal) <= 0.);
        self.last = Some(value);
        if met {
            self.own = Some((value, now));
        }
        met
    }

    /// Let go once the host has moved the value elsewhere.
    fn review(&mut self, goal: f32, now: Duration) {
        if self
            .own
            .is_some_and(|(v, at)| (v - goal).abs() > CATCH && since(Some(at), now, APPLY))
        {
            self.own = None;
        }
    }
}

#[derive(Default)]
struct Shown {
    text: [Option<String>; 2],
    keys: [Option<Light>; 4],
    ring: Option<Option<f32>>,
    meter: Option<([f32; 2], Duration)>,
}

#[derive(Default)]
struct Slot {
    target: Option<Target>,
    /// A hand is on the fader.
    held: bool,
    /// The host was told so for this target. None after a bank move under the hand.
    touching: Option<Target>,
    keys: Vec<(Key, TrackId)>,
    /// Where the fader is known to stand.
    place: Option<f32>,
    moved: Option<Duration>,
    driven: Option<Duration>,
    turned: Option<Duration>,
    fader: Pickup,
    knob: Pickup,
    shown: Shown,
}

impl Slot {
    /// End every gesture. The old target gets its releases.
    fn release(&mut self, modifiers: Modifiers, commands: &mut Vec<Command>) {
        if let Some(target) = self.touching.take() {
            commands.push(Command::Touch { target, on: false });
        }
        for (key, track) in self.keys.drain(..) {
            commands.push(Command::Key {
                track,
                key,
                on: false,
                modifiers,
            });
        }
    }

    fn repaint(&mut self) {
        self.shown = Shown::default();
        self.place = None;
        self.driven = None;
    }
}

struct Link {
    unit: Unit,
    layout: Layout,
    base: usize,
    port: Option<Box<dyn Port>>,
    online: bool,
    checked: Option<Duration>,
    error: Option<String>,
    /// Strips, then the master.
    slots: Vec<Slot>,
    held: BTreeSet<Button>,
    lights: BTreeMap<Button, Light>,
    clock: Option<(String, Duration)>,
    message: Option<String>,
}

impl Link {
    fn flush(&mut self, out: Vec<Vec<u8>>) -> bool {
        match &mut self.port {
            Some(port) => out.iter().all(|m| port.send(m).is_ok()),
            None => false,
        }
    }

    fn repaint(&mut self) {
        self.slots.iter_mut().for_each(Slot::repaint);
        self.lights.clear();
        self.clock = None;
        self.message = None;
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Status {
    pub connected: bool,
    /// Why the port could not be opened.
    pub error: Option<String>,
}

pub struct Surface {
    links: Vec<Link>,
    first: usize,
    strips: usize,
    announced: usize,
}

impl Surface {
    /// Units from left to right.
    pub fn new(units: Vec<Unit>) -> Result<Self> {
        if units.is_empty() || units.len() > 16 {
            return Err("a surface needs 1 to 16 units".into());
        }
        let mut strips = 0;
        let links = units
            .into_iter()
            .map(|unit| {
                let layout = unit.codec.layout();
                let base = strips;
                strips += usize::from(layout.strips);
                let count = usize::from(layout.strips) + usize::from(layout.master);
                Link {
                    unit,
                    layout,
                    base,
                    port: None,
                    online: false,
                    checked: None,
                    error: None,
                    slots: (0..count).map(|_| Slot::default()).collect(),
                    held: BTreeSet::new(),
                    lights: BTreeMap::new(),
                    clock: None,
                    message: None,
                }
            })
            .collect();
        Ok(Self {
            links,
            first: 0,
            strips,
            announced: 0,
        })
    }

    /// Position in `State::tracks` of the leftmost strip.
    pub fn bank(&self) -> usize {
        self.first
    }

    /// Clamped on the next poll, so the last bank stays full.
    pub fn set_bank(&mut self, first: usize) {
        self.first = first;
    }

    pub fn status(&self) -> Vec<Status> {
        self.links
            .iter()
            .map(|l| Status {
                connected: l.online,
                error: l.error.clone(),
            })
            .collect()
    }

    /// One pass: reconnect, read, then send what changed. `now` only has to rise.
    /// Call it every few milliseconds, from a thread that may wait on a device.
    pub fn poll(&mut self, now: Duration, state: &State) -> Vec<Command> {
        let mut commands = Vec::new();
        self.assign(state, &mut commands);
        for unit in 0..self.links.len() {
            let mut input = Vec::new();
            let mut out = Vec::new();
            let link = &mut self.links[unit];
            if since(link.checked, now, RETRY) {
                link.checked = Some(now);
                if link.port.is_none() {
                    match link.unit.connector.open() {
                        Ok(port) => {
                            link.port = Some(port);
                            link.error = None;
                            link.unit.codec.connect(now, &mut input, &mut out);
                        }
                        Err(e) => link.error = Some(e.to_string()),
                    }
                } else if !link.unit.connector.present() {
                    self.lose(unit, &mut commands);
                    continue;
                }
            }
            let link = &mut self.links[unit];
            let Some(port) = &mut link.port else { continue };
            let mut lost = false;
            for _ in 0..BATCH {
                match port.receive() {
                    Ok(Some(bytes)) => {
                        link.unit
                            .codec
                            .receive(&bytes, now, &mut input, &mut out);
                    }
                    Ok(None) => break,
                    Err(_) => {
                        lost = true;
                        break;
                    }
                }
            }
            if !lost {
                link.unit.codec.tick(now, &mut input, &mut out);
            }
            for item in input {
                self.handle(unit, item, now, state, &mut out, &mut commands);
            }
            if lost || !self.links[unit].flush(out) {
                self.lose(unit, &mut commands);
            }
        }
        for unit in 0..self.links.len() {
            let mut out = Vec::new();
            self.show(unit, now, state, &mut out);
            if !out.is_empty() && !self.links[unit].flush(out) {
                self.lose(unit, &mut commands);
            }
        }
        commands
    }

    /// Tell the units goodbye and release everything held.
    pub fn close(&mut self) -> Vec<Command> {
        let mut commands = Vec::new();
        for unit in 0..self.links.len() {
            let link = &mut self.links[unit];
            let mut out = Vec::new();
            link.unit.codec.close(&mut out);
            link.flush(out);
            self.lose(unit, &mut commands);
        }
        commands
    }

    fn modifiers(&self) -> Modifiers {
        let held = |b| self.links.iter().any(|l| l.held.contains(&b));
        Modifiers {
            shift: held(Button::Shift),
            option: held(Button::Option),
            control: held(Button::Control),
            command: held(Button::Command),
        }
    }

    fn lose(&mut self, unit: usize, commands: &mut Vec<Command>) {
        self.offline(unit, commands);
        self.links[unit].port = None;
    }

    fn offline(&mut self, unit: usize, commands: &mut Vec<Command>) {
        let modifiers = self.modifiers();
        let link = &mut self.links[unit];
        for slot in &mut link.slots {
            slot.release(modifiers, commands);
            *slot = Slot {
                target: slot.target,
                ..Slot::default()
            };
        }
        for button in std::mem::take(&mut link.held) {
            commands.push(Command::Button {
                button,
                on: false,
                modifiers,
            });
        }
        if std::mem::take(&mut link.online) {
            commands.push(Command::Disconnected { unit });
        }
    }

    fn assign(&mut self, state: &State, commands: &mut Vec<Command>) {
        self.first = self
            .first
            .min(state.tracks.len().saturating_sub(self.strips));
        let modifiers = self.modifiers();
        for link in &mut self.links {
            for (i, slot) in link.slots.iter_mut().enumerate() {
                let target = if i == usize::from(link.layout.strips) {
                    Some(Target::Master)
                } else {
                    state
                        .tracks
                        .get(self.first + link.base + i)
                        .map(|t| Target::Track(t.id))
                };
                if target != slot.target {
                    slot.release(modifiers, commands);
                    slot.target = target;
                    slot.moved = None;
                    slot.turned = None;
                    slot.fader.own = None;
                    slot.knob.own = None;
                }
            }
        }
        if self.first != self.announced {
            self.announced = self.first;
            commands.push(Command::Bank { first: self.first });
        }
    }

    fn handle(
        &mut self,
        unit: usize,
        input: Input,
        now: Duration,
        state: &State,
        out: &mut Vec<Vec<u8>>,
        commands: &mut Vec<Command>,
    ) {
        let mut modifiers = self.modifiers();
        let first = self.first;
        let link = &mut self.links[unit];
        let layout = link.layout;
        let base = link.base;
        match input {
            Input::Online => {
                link.repaint();
                if !std::mem::replace(&mut link.online, true) {
                    commands.push(Command::Connected { unit });
                }
                return;
            }
            Input::Offline => return self.offline(unit, commands),
            _ if !link.online => return,
            _ => {}
        }
        let track = |strip: u8| {
            (strip < layout.strips)
                .then(|| state.tracks.get(first + base + usize::from(strip)))
                .flatten()
        };
        match input {
            Input::Online | Input::Offline => {}
            Input::Fader { strip, value } => {
                let Some(slot) = link.slots.get_mut(usize::from(strip)) else {
                    return;
                };
                if !layout.motor {
                    let goal = track(strip).map_or(state.master, |t| t.fader);
                    if let Some(target) = slot.target
                        && slot.fader.accept(value, goal, now)
                    {
                        commands.push(Command::Fader { target, value });
                    }
                    return;
                }
                let travelling = !slot.held && !since(slot.driven, now, SETTLE);
                if travelling || slot.place.is_some_and(|p| (p - value).abs() < SAME) {
                    return;
                }
                slot.place = Some(value);
                // Still held after a bank move, so this belongs to nobody.
                let Some(target) = slot.target else { return };
                if slot.held && slot.touching.is_none() {
                    return;
                }
                slot.moved = Some(now);
                if layout.follow {
                    let codec = &mut link.unit.codec;
                    codec.send(&Output::Fader { strip, value }, out);
                }
                commands.push(Command::Fader { target, value });
            }
            Input::Touch { strip, on } => {
                let Some(slot) = link.slots.get_mut(usize::from(strip)) else {
                    return;
                };
                if slot.held == on {
                    return;
                }
                slot.held = on;
                if on {
                    slot.touching = slot.target;
                    commands.extend(slot.target.map(|target| Command::Touch { target, on }));
                } else if let Some(target) = slot.touching.take() {
                    commands.push(Command::Touch { target, on });
                    if let (true, Some(value)) = (layout.motor, slot.place) {
                        // Hold the motor where the hand left it.
                        slot.driven = Some(now);
                        slot.moved = slot.moved.map(|_| now);
                        let codec = &mut link.unit.codec;
                        codec.send(&Output::Fader { strip, value }, out);
                    }
                }
            }
            Input::Encoder { strip, delta } => {
                if let Some(t) = track(strip)
                    && delta != 0
                {
                    commands.push(Command::Encoder { track: t.id, delta });
                }
            }
            Input::Knob { strip, value } => {
                let Some(t) = track(strip) else { return };
                let slot = &mut link.slots[usize::from(strip)];
                // A drawn knob shows the value, so it needs no takeover.
                if layout.motor || slot.knob.accept(value, t.pan.unwrap_or(0.5), now) {
                    slot.turned = Some(now);
                    slot.shown.ring = Some(Some(value));
                    commands.push(Command::Knob { track: t.id, value });
                }
            }
            Input::Key { strip, key, on } => {
                let Some(slot) = link.slots.get_mut(usize::from(strip)) else {
                    return;
                };
                let down = slot.keys.iter().position(|k| k.0 == key);
                let id = match (on, down) {
                    (true, None) => {
                        let Some(t) = track(strip) else { return };
                        slot.keys.push((key, t.id));
                        t.id
                    }
                    (false, Some(i)) => slot.keys.swap_remove(i).1,
                    _ => return,
                };
                commands.push(Command::Key {
                    track: id,
                    key,
                    on,
                    modifiers,
                });
            }
            Input::Set { strip, key, on } => {
                let Some(t) = track(strip) else { return };
                if lit(t, key) != Some(on) {
                    commands.push(Command::Set {
                        track: t.id,
                        key,
                        on,
                    });
                }
            }
            Input::Button { button, on } => {
                let step = match button {
                    Button::BankLeft => -(self.strips as isize),
                    Button::BankRight => self.strips as isize,
                    Button::ChannelLeft => -1,
                    Button::ChannelRight => 1,
                    _ => {
                        let changed = if on {
                            link.held.insert(button)
                        } else {
                            link.held.remove(&button)
                        };
                        if changed {
                            modifiers = self.modifiers();
                            commands.push(Command::Button {
                                button,
                                on,
                                modifiers,
                            });
                        }
                        return;
                    }
                };
                if on {
                    self.first = self.first.saturating_add_signed(step);
                    self.assign(state, commands);
                }
            }
            Input::Jog { delta } => {
                if delta != 0 {
                    commands.push(Command::Jog { delta, modifiers });
                }
            }
        }
    }

    fn show(&mut self, unit: usize, now: Duration, state: &State, out: &mut Vec<Vec<u8>>) {
        let first = self.first;
        let link = &mut self.links[unit];
        if !link.online {
            return;
        }
        let layout = link.layout;
        let codec = &mut link.unit.codec;
        for (i, slot) in link.slots.iter_mut().enumerate() {
            let strip = i as u8;
            let master = strip == layout.strips;
            let track = if master {
                None
            } else {
                state.tracks.get(first + link.base + i)
            };
            let fader = if master {
                state.master
            } else {
                track.map_or(0., |t| t.fader)
            };
            slot.fader.review(fader, now);
            if layout.motor
                && !slot.held
                && since(slot.moved, now, APPLY)
                && since(slot.driven, now, MOTOR)
                && slot.place.is_none_or(|p| (p - fader).abs() >= SAME)
            {
                slot.place = Some(fader);
                slot.driven = Some(now);
                let value = fader;
                codec.send(&Output::Fader { strip, value }, out);
            }
            if master {
                continue;
            }
            for (row, shown) in slot.shown.text.iter_mut().enumerate() {
                let text = track.map_or("", |t| if row == 0 { &t.name } else { &t.value });
                if shown.as_deref() != Some(text) {
                    *shown = Some(text.into());
                    let row = row as u8;
                    codec.send(&Output::Text { strip, row, text }, out);
                }
            }
            for (key, shown) in LIT.into_iter().zip(&mut slot.shown.keys) {
                let light = track.and_then(|t| lit(t, key)).unwrap_or(false).into();
                if *shown != Some(light) {
                    *shown = Some(light);
                    codec.send(&Output::Key { strip, key, light }, out);
                }
            }
            let pan = track.and_then(|t| t.pan);
            slot.knob.review(pan.unwrap_or(0.5), now);
            let same = |old: Option<f32>| match (old, pan) {
                (Some(a), Some(b)) => (a - b).abs() < SAME,
                (a, b) => a.is_none() && b.is_none(),
            };
            if since(slot.turned, now, APPLY) && !slot.shown.ring.is_some_and(same) {
                slot.shown.ring = Some(pan);
                codec.send(&Output::Ring { strip, value: pan }, out);
            }
            let level = track
                .map_or([f32::NEG_INFINITY; 2], |t| t.meter)
                .map(|v| if v.is_nan() { f32::NEG_INFINITY } else { v });
            let sounding = layout.decay && level.iter().any(|&v| v >= -60.);
            if slot.shown.meter.is_none_or(|(old, at)| {
                (old != level || sounding) && since(Some(at), now, METER)
            }) {
                slot.shown.meter = Some((level, now));
                codec.send(&Output::Meter { strip, level }, out);
            }
        }
        for &button in link.lights.keys().chain(state.lights.keys()) {
            let light = state.lights.get(&button).copied().unwrap_or_default();
            if link.lights.get(&button) != Some(&light) {
                codec.send(&Output::Button { button, light }, out);
            }
        }
        if link.lights != state.lights {
            link.lights.clone_from(&state.lights);
        }
        if link.clock.as_ref().is_none_or(|(old, at)| {
            *old != state.timecode && since(Some(*at), now, CLOCK)
        }) {
            link.clock = Some((state.timecode.clone(), now));
            codec.send(&Output::Timecode(&state.timecode), out);
        }
        if link.message.as_ref() != Some(&state.message) {
            link.message = Some(state.message.clone());
            codec.send(&Output::Message(&state.message), out);
        }
    }
}

fn lit(track: &TrackState, key: Key) -> Option<bool> {
    match key {
        Key::Select => Some(track.selected),
        Key::Solo => Some(track.solo),
        Key::Mute => Some(track.mute),
        Key::Arm => Some(track.armed),
        Key::Encoder => None,
    }
}
