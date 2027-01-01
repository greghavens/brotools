//! The consoles Digidesign Digi 002 and 003, as they speak on the control port of
//! their own. Both have one grid of buttons and differ in the rest.
//!
//! Written from the tables of messages that two projects took from the hardware:
//! Digi002-Bridge, which states no licence, and the 003 notes of
//! the Digi003 console driver project (Apache-2.0). Their facts are used
//! and their code is not.
use crate::{
    Button::{self, *},
    StripKey,
    codec::{Codec, Face, Holds, Input, Io, STRIPS, Sent, Slot, StripFace, lamps},
    model::{fit, shorten},
    wire::{Message, Parser},
};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Desk {
    Digi002,
    Digi003,
}
use Desk::{Digi002, Digi003};

/// Number, bank and meaning, on both. Default, Utility, Fader Mute and Focus
/// have no counterpart here.
const COMMON: [(u8, u8, Button); 42] = [
    (0, 10, AssignPan),
    (1, 10, AssignSend),
    (2, 10, AssignPlugin),
    (3, 10, SendA),
    (4, 10, SendB),
    (5, 10, SendC),
    (6, 10, SendD),
    (7, 10, SendE),
    (8, 10, Shift),
    (9, 10, OptionKey),
    (10, 10, Control),
    (11, 10, Command),
    (0, 11, AssignEq),
    (1, 11, AssignDynamics),
    (2, 11, ChannelInsert),
    (3, 11, ChannelPanSend),
    // Marked Page.
    (4, 11, Left),
    (5, 11, Right),
    // Marked Bypass.
    (6, 11, ParameterBypass),
    (7, 11, Cancel),
    (8, 11, NameValue),
    (0, 12, Enter),
    (1, 12, Undo),
    (0, 13, Flip),
    (1, 13, MasterFaders),
    (5, 13, Left),
    (6, 13, Right),
    (7, 13, Up),
    (8, 13, Down),
    (0, 14, PluginWindow),
    (1, 14, ShowMix),
    (2, 14, ShowEdit),
    (3, 14, Loop),
    (4, 14, LoopRecord),
    (5, 14, QuickPunch),
    (6, 14, ToStart),
    (7, 14, Rewind),
    (8, 14, Forward),
    (9, 14, Stop),
    (10, 14, Play),
    (11, 14, Record),
    (12, 14, MemoryLocations),
];
const DIGI_002: [(u8, u8, Button); 5] = [
    // Also marked Utility, Naming, Snapshot, Fader Mute and Focus.
    (9, 13, F1),
    (10, 13, F2),
    (11, 13, F3),
    (12, 13, F4),
    (13, 13, F5),
];
/// MIDI Edit, MIDI Recall and the monitor section, bank 15, work inside the
/// unit.
const DIGI_003: [(u8, u8, Button); 8] = [
    // Marked Input, beside the automation modes.
    (13, 10, Monitor),
    (14, 10, AutoWrite),
    (15, 10, AutoRead),
    (16, 10, AutoTouch),
    (17, 10, AutoOff),
    (18, 10, AutoLatch),
    (19, 10, Suspend),
    (2, 12, Save),
];

/// Three lit buttons choose what the left and right arrows do.
#[derive(Clone, Copy, PartialEq, Default)]
enum Arrows {
    #[default]
    Bank,
    Nudge,
    Zoom,
}
const ARROWS: [(u8, Arrows); 3] = [(2, Arrows::Bank), (3, Arrows::Nudge), (4, Arrows::Zoom)];
const ARROW_BANK: u8 = 13;
const MODE_BANK: u8 = 12;
/// The sprung ring around the wheel of a 003.
const RING: usize = usize::MAX;

/// A Digi 002 takes a few seconds to leave standby and misses what it is sent.
const WAKING: Duration = Duration::from_secs(5);
/// The touch sensors of a Digi 002 flicker for up to 50 ms.
const CALM: Duration = Duration::from_millis(100);

/// A touched motor fader. The consoles return a released fader to the last position
/// they were given, and their touch sensors flicker while it moves.
#[derive(Clone, Copy, Default)]
pub(super) struct Grip {
    pub(super) held: bool,
    /// Where the hand has taken it.
    at: Option<f32>,
    /// The sensor feels nothing, and at this time the hold is over.
    pub(super) ends: Option<Duration>,
    /// Where the motor has to stay, to be sent at the end of what has arrived.
    pub(super) stay: Option<f32>,
    /// Last use, to show the value for a while.
    pub(super) used: Option<Duration>,
}
impl Grip {
    /// Answers whether to report the touch.
    pub(super) fn touch(&mut self, down: bool, calm: Duration, now: Duration) -> bool {
        self.used = Some(now);
        if down {
            (self.stay, self.ends) = (None, None);
            return !std::mem::replace(&mut self.held, true);
        }
        if self.held && self.ends.is_none() {
            self.ends = Some(now + calm);
            self.stay = self.at;
        }
        !self.held
    }
    /// Answers whether to report the position. Without contact it may be the
    /// motor's, even if the hand is back in a moment.
    pub(super) fn moved(&mut self, at: f32, now: Duration) -> bool {
        self.used = Some(now);
        if self.ends.is_some() {
            return false;
        }
        self.at = self.held.then_some(at);
        true
    }
    /// Whether the hand has now been away for long enough.
    pub(super) fn over(&mut self, now: Duration) -> bool {
        let over = self.ends.is_some_and(|t| now >= t);
        if over {
            (self.held, self.ends) = (false, None);
            // From here on the session says where it stands.
            (self.at, self.stay) = (None, None);
        }
        over
    }
    /// Whether to show the value in place of the name.
    pub(super) fn busy(&self, now: Duration) -> bool {
        const SHOWN: Duration = Duration::from_millis(1500);
        self.held || self.used.is_some_and(|t| now.saturating_sub(t) < SHOWN)
    }
}

/// What the Meter button has chosen: both sides, the left or the right. On a
/// Digi 002, whose rings are its meters, position or level.
type Meter = u8;

pub(crate) struct Digi {
    desk: Desk,
    parser: Parser,
    open: bool,
    /// It has said something.
    up: bool,
    /// When it can be drawn on.
    awake: Duration,
    /// That time has come.
    woken: bool,
    arrows: Arrows,
    /// What is down, by number and bank of the key, or [`RING`].
    holds: Holds,
    /// The Select buttons arm tracks.
    arming: bool,
    meter: Meter,
    grips: [Grip; STRIPS],
    /// Strip and high part of a position whose low part has to come next.
    high: Option<(usize, u8)>,
}

/// A position as the ten bits both use.
fn ten(at: f32) -> u16 {
    (at.clamp(0., 1.) * 1023.).round() as u16
}
fn fader(desk: Desk, n: u8, at: f32) -> Vec<u8> {
    let p = ten(at);
    let (high, low) = ((p >> 3) as u8, (p & 7) as u8);
    match desk {
        // Ignored unless both halves follow a single status byte.
        Digi002 => vec![0xb0, n, high, 0x20 + n, low << 4],
        Digi003 => vec![0xb0, low << 3 | n, high],
    }
}
/// Fourteen lamps from the bottom. Their levels are ours.
pub(super) fn segments(db: f32) -> u16 {
    const STEPS: [f32; 14] = [
        -60., -50., -42., -36., -30., -24., -18., -14., -10., -8., -6., -4., -2., 0.,
    ];
    let lit = STEPS.iter().filter(|s| db >= **s).count();
    (1 << lit) - 1
}

impl Digi {
    pub fn new(desk: Desk) -> Self {
        Self {
            desk,
            parser: Parser::default(),
            open: false,
            up: false,
            awake: Duration::ZERO,
            woken: false,
            arrows: Arrows::default(),
            holds: Holds::default(),
            arming: false,
            meter: 0,
            grips: [Grip::default(); STRIPS],
            high: None,
        }
    }
    fn buttons(&self) -> impl Iterator<Item = &'static (u8, u8, Button)> + use<> {
        let own: &[_] = match self.desk {
            Digi002 => &DIGI_002,
            Digi003 => &DIGI_003,
        };
        COMMON.iter().chain(own)
    }
    /// Numbers of Solo, Mute and the touch of a fader.
    fn rows(&self) -> [u8; 3] {
        match self.desk {
            Digi003 => [1, 2, 3],
            _ => [2, 3, 5],
        }
    }
    /// Numbers of the Rec Arm and Meter buttons.
    fn modes(&self) -> (u8, u8) {
        match self.desk {
            Digi003 => (5, 6),
            _ => (3, 4),
        }
    }
    fn light(&self, number: u8, id: u8, on: bool) -> [u8; 3] {
        let lit = if self.desk == Digi003 { 0x20 } else { 0x40 };
        [0x90, number, id | if on { lit } else { 0 }]
    }
    fn sysex(&self, body: &[u8]) -> Vec<u8> {
        let id = match self.desk {
            Digi002 => 0,
            Digi003 => 2,
        };
        let mut out = vec![0xf0, 0x13, id];
        out.extend(body);
        out.push(0xf7);
        out
    }

    fn button(
        &mut self,
        number: u8,
        bank: u8,
        down: bool,
        now: Duration,
        io: &mut Io,
    ) -> Option<Input> {
        if bank == ARROW_BANK
            && let Some((_, mode)) = ARROWS.iter().find(|a| a.0 == number)
        {
            if down {
                self.arrows = *mode;
            }
            return None;
        }
        let (arm, meter) = self.modes();
        if bank == MODE_BANK && [arm, meter].contains(&number) {
            if down && number == arm {
                self.arming = !self.arming;
            } else if down {
                let choices = if self.desk == Digi002 { 2 } else { 3 };
                self.meter = (self.meter + 1) % choices;
            }
            return None;
        }
        let (.., button) = self.buttons().find(|b| (b.0, b.1) == (number, bank))?;
        let button = match (self.arrows, *button) {
            (Arrows::Bank, Left) if bank == ARROW_BANK => BankLeft,
            (Arrows::Bank, Right) if bank == ARROW_BANK => BankRight,
            (Arrows::Nudge, Left) if bank == ARROW_BANK => ChannelLeft,
            (Arrows::Nudge, Right) if bank == ARROW_BANK => ChannelRight,
            (_, button) => button,
        };
        let source = usize::from(bank) << 8 | usize::from(number);
        // An arrow stays what it was when it went down.
        if !down || self.holds.of(source).is_none() {
            self.hold(source, down.then_some(button), now, io);
        }
        None
    }
    fn touch(&mut self, strip: usize, down: bool, now: Duration) -> Option<Input> {
        let calm = match self.desk {
            Digi002 => CALM,
            _ => Duration::ZERO,
        };
        let tell = self.grips[strip].touch(down, calm, now);
        (tell || self.grips[strip].over(now)).then_some(Input::Touch(strip, down))
    }
    fn moved(&mut self, strip: usize, raw: u16, now: Duration) -> Option<Input> {
        let at = f32::from(raw) / 1023.;
        let tell = self.grips[strip].moved(at, now);
        tell.then_some(Input::Fader(strip, at))
    }
    /// What this key or ring holds down from now on. Several can hold the same button.
    fn hold(&mut self, source: usize, button: Option<Button>, now: Duration, io: &mut Io) {
        let (old, new) = (
            self.holds.of(source),
            button.map(|b| Input::Button(b, false)),
        );
        if old == new {
            return;
        }
        let ends = old.filter(|old| self.holds.set(source, *old, false, now));
        io.inputs.extend(ends);
        if let Some((end, button)) = new.zip(button)
            && self.holds.set(source, end, true, now)
        {
            io.inputs.push(Input::Button(button, true));
        }
    }
    fn cut(&mut self, number: Option<u8>, now: Duration, io: &mut Io) {
        // The number alone does not say which bank or strip it was.
        let named = |n: u8| number.is_none_or(|number| number == n);
        for source in self.holds.sources() {
            if source != RING && named(source as u8) {
                self.hold(source, None, now, io);
            }
        }
        if named(self.rows()[2]) {
            // The hand may also be back where the sensor felt nothing for a moment.
            self.grips = Default::default();
            io.inputs.extend((0..STRIPS).map(Input::Doubt));
        }
    }
    /// The ring around the wheel rests at 8 and winds to either side.
    fn sprung(&mut self, at: u8, now: Duration, io: &mut Io) -> Option<Input> {
        let button = match at {
            0..8 => Some(Rewind),
            8 => None,
            9.. => Some(Forward),
        };
        self.hold(RING, button, now, io);
        None
    }
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let [solo, mute, touch] = self.rows();
        let high = self.high.take();
        if !self.up && matches!(message, Message::Short(0x90 | 0xb0, ..)) {
            self.up = true;
            io.inputs.push(Input::Up);
        }
        let input = match message {
            Message::Reset => {
                let up = self.up;
                *self = Self {
                    open: self.open,
                    awake: now + self.waking(),
                    ..Self::new(self.desk)
                };
                up.then_some(Input::Down)
            }
            Message::Cut(0x90, number) => {
                self.cut(number, now, io);
                None
            }
            Message::Cut(0xb0, None | Some(0x5e)) => self.sprung(8, now, io),
            Message::Short(0x90, number, value) => {
                let (down, id) = (value & 0x40 != 0, value & 0x3f);
                let strip = usize::from(id);
                let key = |key| down.then_some(Input::Strip(strip, key));
                match (number, id) {
                    (0, 0..=7) if self.arming => key(StripKey::Arm),
                    (0, 0..=7) => key(StripKey::Select),
                    (n, 0..=7) if n == solo => key(StripKey::Solo),
                    (n, 0..=7) if n == mute => key(StripKey::Mute),
                    (n, 0..=7) if n == touch => self.touch(strip, down, now),
                    _ => self.button(number, id, down, now, io),
                }
            }
            Message::Short(0xb0, n @ 0..=0x3f, value) if self.desk == Digi002 => {
                let strip = usize::from(n & 0x1f);
                match (strip, n & 0x20) {
                    (STRIPS.., _) => None,
                    (_, 0) => {
                        self.high = Some((strip, value));
                        None
                    }
                    _ => {
                        let high = high.filter(|h| h.0 == strip);
                        let raw = high.map(|(_, h)| u16::from(h) << 3 | u16::from(value >> 4));
                        raw.and_then(|raw| self.moved(strip, raw, now))
                    }
                }
            }
            // The controller number carries the three low bits of the position.
            Message::Short(0xb0, n @ 0..=0x3f, value) => {
                let raw = u16::from(value) << 3 | u16::from(n >> 3);
                self.moved(usize::from(n & 7), raw, now)
            }
            Message::Short(0xb0, n @ 0x40..=0x47, value) => {
                self.grips[usize::from(n & 7)].used = Some(now);
                Some(Input::Pot(usize::from(n & 7), i32::from(value) - 0x40))
            }
            Message::Short(0xb0, 0x4e, value) if self.desk == Digi003 => {
                Some(Input::Jog(i32::from(value) - 0x40))
            }
            Message::Short(0xb0, 0x5e, value) if self.desk == Digi003 => {
                self.sprung(value, now, io)
            }
            _ => None,
        };
        io.inputs.extend(input);
    }
    fn expire(&mut self, now: Duration, io: &mut Io) {
        for (strip, grip) in self.grips.iter_mut().enumerate() {
            if grip.over(now) {
                io.inputs.push(Input::Touch(strip, false));
            }
        }
    }
    fn waking(&self) -> Duration {
        match self.desk {
            Digi002 => WAKING,
            _ => Duration::ZERO,
        }
    }

    fn strip(&self, n: u8, strip: &StripFace, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        let i = usize::from(n);
        let [solo, mute, _] = self.rows();
        let select = if self.arming { strip.arm } else { strip.select };
        for (number, on) in [(solo, strip.solo), (mute, strip.mute)] {
            let bytes = self.light(number, n, on);
            sent.put(Slot::Light(number, n), &bytes, now, out);
        }
        match self.desk {
            // Number 1 is the red half of Select and 4 a lamp above it.
            Digi002 => {
                let (green, red) = (select && !self.arming, select && self.arming);
                for (number, on) in [(0, green), (1, red), (4, strip.arm)] {
                    let bytes = self.light(number, n, on);
                    sent.put(Slot::Light(number, n), &bytes, now, out);
                }
            }
            // One bit is green and the other red.
            Digi003 => {
                let color = if self.arming { 0x40 } else { 0x20 };
                let bytes = [0x90, 0, n | if select { color } else { 0 }];
                sent.put(Slot::Light(0, n), &bytes, now, out);
            }
        }
        if let Some(at) = strip.fader {
            sent.put(Slot::Fader(i), &fader(self.desk, n, at), now, out);
        }
        let [left, right] = strip.peak;
        let peak = match self.meter {
            1 if self.desk != Digi002 => left,
            2 => right,
            _ => left.max(right),
        };
        let mut show = |slot, body: &[u8]| sent.put(slot, &self.sysex(body), now, out);
        if self.desk == Digi002 {
            // The last of the fifteen lamps is green or red.
            let (lit, end) = if self.meter == 1 {
                (segments(peak), if strip.clip { 0x40 } else { 0 })
            } else {
                let lit = lamps(strip.pot, 15);
                (lit, if lit & 1 << 14 != 0 { 0x20 } else { 0 })
            };
            let ring = [0, n | end, (lit >> 7 & 0x7f) as u8, (lit & 0x7f) as u8];
            show(Slot::Ring(i), &ring);
            let text = if self.grips[i].busy(now) && !strip.value.is_empty() {
                fit(&strip.value, 4)
            } else {
                shorten(&strip.name, 4)
            };
            show(Slot::Name(i), &[&[0x40, n, 0x78, 0][..], &text].concat());
            return;
        }
        // Its lamps are numbered from the right.
        let ring = lamps(strip.pot, 11).reverse_bits() >> 5;
        let ring = [0, n | ((ring >> 7) << 3) as u8, (ring & 0x7f) as u8];
        show(Slot::Ring(i), &ring);
        let line = |cell: u8, text| [vec![0x40, cell | n, 0x7f, 0], text].concat();
        show(Slot::Name(i), &line(0x10, shorten(&strip.name, 7)));
        show(Slot::Value(i), &line(0, fit(&strip.value, 7)));
        // Two layers of the same five lamps, for one level meter.
        let steps = [-42., -12., -6., -3.];
        let rows = steps.iter().filter(|s| peak >= **s).count();
        let lit = ((1u8 << rows) - 1) | if strip.clip { 0x10 } else { 0 };
        let (a, b) = (lit & 0x0f, lit & 0x18);
        show(
            Slot::Meter(i),
            &[0x10, (a & 0x1c) << 2 | n, (a & 3) << 5 | b],
        );
    }
}

impl Codec for Digi {
    fn open(&mut self, now: Duration, io: &mut Io) {
        *self = Self {
            open: true,
            awake: now + self.waking(),
            ..Self::new(self.desk)
        };
        self.tick(now, io);
    }
    fn close(&mut self) {
        *self = Self::new(self.desk);
    }
    fn receive(&mut self, bytes: &[u8], now: Duration, io: &mut Io) {
        // What comes now is no part of a gesture that is over.
        self.expire(now, io);
        let mut parser = std::mem::take(&mut self.parser);
        for b in bytes {
            // Every new status, and not only one that says something, ends a position
            // that has only its first half.
            if (0x80..0xf8).contains(b) {
                self.high = None;
            }
            parser.feed(*b, &mut |m| self.message(m, now, io));
        }
        self.parser = parser;
        for (n, grip) in (0u8..).zip(&mut self.grips) {
            let at = grip.stay.take().filter(|_| self.woken);
            io.bytes
                .extend(at.map(|at| fader(self.desk, n, at)).unwrap_or_default());
        }
    }
    fn tick(&mut self, now: Duration, io: &mut Io) {
        if !self.open {
            return;
        }
        self.expire(now, io);
        // Out of standby. What it was sent before is lost.
        if !self.woken && now >= self.awake {
            self.woken = true;
            io.inputs.push(Input::Assumed);
        }
    }
    fn returns(&self) -> bool {
        true
    }
    fn ready(&self) -> bool {
        self.woken
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        for (number, bank, button) in self.buttons() {
            let on = !matches!(button, Left | Right) && (face.lit)(*button);
            let bytes = self.light(*number, *bank, on);
            sent.put(Slot::Light(*number, *bank), &bytes, now, out);
        }
        let (arm, meter) = self.modes();
        let modes = [(arm, self.arming), (meter, self.meter != 0)];
        let arrows = ARROWS.map(|(number, mode)| (number, ARROW_BANK, mode == self.arrows));
        let modes = modes.map(|(number, on)| (number, MODE_BANK, on));
        for (number, bank, on) in arrows.into_iter().chain(modes) {
            let bytes = self.light(number, bank, on);
            sent.put(Slot::Light(number, bank), &bytes, now, out);
        }
        for (n, strip) in (0u8..STRIPS as u8).zip(&face.strips) {
            self.strip(n, strip, now, sent, out);
        }
        if self.desk == Digi002 {
            // Two more cells above the sample rate lamps.
            for (i, half) in fit(face.assignment, 8).chunks(4).enumerate() {
                let body = [&[0x40, 8 + i as u8, 0x78, 0][..], half].concat();
                sent.put(Slot::Message(i), &self.sysex(&body), now, out);
            }
        }
    }
}
