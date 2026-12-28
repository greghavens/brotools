//! The Digidesign consoles that speak MIDI messages of their own: Command|8,
//! Digi 002 and 003. They share one grid of buttons and differ in the rest.
//!
//! Written from the message tables that three projects captured from the
//! hardware: command8-cpp, Digi002-Bridge and the 003 notes of
//! Avid-Digi003-console-drivers. Their facts are used and their code is not.
use crate::{
    Button::{self, *},
    StripKey,
    codec::{Codec, Face, Grip, Input, Io, STRIPS, Sent, Slot, StripFace, lamps, segments},
    model::{fit, shorten},
    wire::{Message, Parser},
};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Desk {
    Command8,
    Digi002,
    Digi003,
}
use Desk::{Command8, Digi002, Digi003};

/// Number, bank and meaning, on all three.
const COMMON: [(u8, u8, Button); 41] = [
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
    (3, 11, ChannelSends),
    (4, 11, PageLeft),
    (5, 11, PageRight),
    (6, 11, InsertBypass),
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
    (0, 14, ShowPlugin),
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
const COMMAND_8: [(u8, u8, Button); 2] = [(12, 10, Default), (13, 10, Monitor)];
/// F1 to F5 are also printed Utility, Naming, Snapshot, Fader Mute and Focus.
const DIGI_002: [(u8, u8, Button); 6] = [
    (2, 11, ChannelInserts),
    (9, 13, F1),
    (10, 13, F2),
    (11, 13, F3),
    (12, 13, F4),
    (13, 13, F5),
];
/// MIDI Edit, MIDI Recall and the monitor section, bank 15, work inside the
/// unit. Monitor here is the Input button beside the automation modes.
const DIGI_003: [(u8, u8, Button); 13] = [
    (2, 11, ChannelInserts),
    (12, 10, Default),
    (13, 10, Monitor),
    (14, 10, AutoWrite),
    (15, 10, AutoRead),
    (16, 10, AutoTouch),
    (17, 10, AutoOff),
    (18, 10, AutoLatch),
    (19, 10, Suspend),
    (2, 12, Save),
    (9, 13, Utility),
    (12, 13, FaderMute),
    (13, 13, Focus),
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

const WAKE: [u8; 3] = [0x90, 0, 0x7f];
const WAKE_EVERY: Duration = Duration::from_secs(4);
/// A Command|8 returns every wake message, so three missing ones mean it is
/// gone.
const LOST_AFTER: Duration = Duration::from_secs(13);
/// A Digi 002 takes a few seconds to leave standby and misses what it is sent.
const WAKING: Duration = Duration::from_secs(5);
/// Its touch sensors flicker for up to 50 ms.
const CALM: Duration = Duration::from_millis(100);

/// What the Meter button has chosen: both sides, the left or the right. On a
/// Digi 002, whose rings are its meters, position or level.
type Meter = u8;

pub(crate) struct Digi {
    desk: Desk,
    parser: Parser,
    open: bool,
    /// It has said something.
    up: bool,
    /// When a unit that never answers can be drawn on.
    awake: Option<Duration>,
    woken: Option<Duration>,
    heard: Duration,
    arrows: Arrows,
    /// What the left and right arrows were when they went down.
    held: [Option<Button>; 2],
    /// The Select buttons arm tracks.
    arming: bool,
    meter: Meter,
    grips: [Grip; STRIPS],
    /// Strip and high part of a position whose low part has to come next.
    high: Option<(usize, u8)>,
}

/// A position as the ten bits all of them use.
fn ten(at: f32) -> u16 {
    (at.clamp(0., 1.) * 1023.).round() as u16
}
/// Six lamps, filled from the top bit down. The capture gives no levels for
/// them, so these are ours.
fn six(db: f32) -> u8 {
    let steps = [-50., -30., -14., -8., -2., 0.];
    let rows = steps.iter().filter(|s| db >= **s).count();
    ((1u8 << rows) - 1) << (6 - rows)
}

impl Digi {
    pub fn new(desk: Desk) -> Self {
        Self {
            desk,
            parser: Parser::default(),
            open: false,
            up: false,
            awake: None,
            woken: None,
            heard: Duration::ZERO,
            arrows: Arrows::default(),
            held: [None; 2],
            arming: false,
            meter: 0,
            grips: [Grip::default(); STRIPS],
            high: None,
        }
    }
    fn buttons(&self) -> impl Iterator<Item = &'static (u8, u8, Button)> + use<> {
        let own: &[_] = match self.desk {
            Command8 => &COMMAND_8,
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
            Command8 => 1,
            Digi003 => 2,
        };
        let mut out = vec![0xf0, 0x13, id];
        out.extend(body);
        out.push(0xf7);
        out
    }
    fn fader(&self, n: u8, at: f32) -> Vec<u8> {
        let p = ten(at);
        let (high, low) = ((p >> 3) as u8, (p & 7) as u8);
        match self.desk {
            Command8 => vec![0xb0, n, (at.clamp(0., 1.) * 127.).round() as u8],
            // Ignored unless both halves follow a single status byte.
            Digi002 => vec![0xb0, n, high, 0x20 + n, low << 4],
            Digi003 => vec![0xb0, low << 3 | n, high],
        }
    }

    fn button(&mut self, number: u8, bank: u8, down: bool) -> Option<Input> {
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
        let side = match button {
            Left => 0,
            Right => 1,
            _ => return Some(Input::Button(*button, down)),
        };
        let now = match self.arrows {
            Arrows::Bank => [BankLeft, BankRight][side],
            Arrows::Nudge => [ChannelLeft, ChannelRight][side],
            Arrows::Zoom => *button,
        };
        let held = &mut self.held[side];
        if down && held.is_some() {
            return None;
        }
        let button = if down {
            *held.insert(now)
        } else {
            held.take()?
        };
        Some(Input::Button(button, down))
    }
    fn touch(&mut self, strip: usize, down: bool, now: Duration) -> Option<Input> {
        let calm = match self.desk {
            Digi002 => CALM,
            _ => Duration::ZERO,
        };
        let (tell, at) = self.grips[strip].touch(down, calm, now);
        if tell || self.grips[strip].over(now) {
            return Some(Input::Touch(strip, down));
        }
        at.map(|at| Input::Fader(strip, at))
    }
    fn moved(&mut self, strip: usize, raw: u16, now: Duration) -> Option<Input> {
        let at = f32::from(raw) / 1023.;
        let tell = self.grips[strip].moved(at, now);
        tell.then_some(Input::Fader(strip, at))
    }
    fn cut(&mut self, number: Option<u8>, io: &mut Io) {
        // The number alone does not say which bank or strip it was.
        let named = |n: u8| number.is_none_or(|number| number == n);
        for (side, n) in [(0, 5), (1, 6)] {
            let held = self.held[side].take_if(|_| named(n));
            io.inputs.extend(held.map(|b| Input::Button(b, false)));
        }
        let lost = self.buttons().filter(|b| named(b.0));
        io.inputs.extend(lost.map(|b| Input::Button(b.2, false)));
        if named(self.rows()[2]) {
            let grips = std::mem::take(&mut self.grips);
            // Where the hand was gone, nothing is in doubt.
            let end = |(i, grip): (usize, &Grip)| match grip.left() {
                true => Input::Touch(i, false),
                false => Input::Doubt(i),
            };
            io.inputs.extend(grips.iter().enumerate().map(end));
        }
    }
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let [solo, mute, touch] = self.rows();
        let high = self.high.take();
        if self.desk != Command8 && !self.up && matches!(message, Message::Short(0x90 | 0xb0, ..)) {
            self.up = true;
            io.inputs.push(Input::Up);
        }
        let input = match message {
            Message::Reset => {
                let up = self.up;
                let desk = self.desk;
                *self = Self {
                    open: self.open,
                    awake: self.awake.map(|_| now + self.waking()),
                    ..Self::new(desk)
                };
                up.then_some(Input::Down)
            }
            // Never answered: it would return the answer for ever.
            Message::Short(0x90, 0, 0x7f) if self.desk == Command8 => {
                self.heard = now;
                if !std::mem::replace(&mut self.up, true) {
                    io.inputs.push(Input::Up);
                }
                None
            }
            Message::Cut(0x90, number) => {
                self.cut(number, io);
                None
            }
            // Without its answer there is no end to a hold either.
            _ if !self.up => None,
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
                    _ => self.button(number, id, down),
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
                self.grips[usize::from(n & 7)].turned(now);
                Some(Input::Pot(usize::from(n & 7), i32::from(value) - 0x40))
            }
            Message::Short(0xb0, 0x4e, value) if self.desk == Digi003 => {
                Some(Input::Jog(i32::from(value) - 0x40))
            }
            // The sprung ring around the wheel rests at 8.
            Message::Short(0xb0, 0x5e, value) if self.desk == Digi003 => {
                Some(Input::Shuttle((i32::from(value) - 8).clamp(-7, 7)))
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
            // Select is read from number 0 and lit through number 1.
            Command8 => {
                sent.put(Slot::Light(1, n), &self.light(1, n, select), now, out);
                sent.put(Slot::Light(4, n), &self.light(4, n, strip.arm), now, out);
            }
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
            sent.put(Slot::Fader(i), &self.fader(n, at), now, out);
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
        let ring = lamps(strip.pot, 11);
        let ring = match self.desk {
            // Its lamps are numbered from the right.
            Digi003 => ring.reverse_bits() >> 5,
            _ => ring,
        };
        let ring = [0, n | ((ring >> 7) << 3) as u8, (ring & 0x7f) as u8];
        show(Slot::Ring(i), &ring);
        let line = |cell: u8, text| [vec![0x40, cell | n, 0x7f, 0], text].concat();
        show(Slot::Name(i), &line(0x10, shorten(&strip.name, 7)));
        show(Slot::Value(i), &line(0, fit(&strip.value, 7)));
        if self.desk == Digi003 {
            // Two layers of the same five lamps, as Pro Tools draws a level.
            let steps = [-42., -12., -6., -3.];
            let rows = steps.iter().filter(|s| peak >= **s).count();
            let lit = ((1u8 << rows) - 1) | if strip.clip { 0x10 } else { 0 };
            let (a, b) = (lit & 0x0f, lit & 0x18);
            show(
                Slot::Meter(i),
                &[0x10, (a & 0x1c) << 2 | n, (a & 3) << 5 | b],
            );
        } else {
            sent.put(Slot::Meter(i), &[0x90, 0x40 | six(peak), n], now, out);
        }
    }
}

impl Codec for Digi {
    fn open(&mut self, now: Duration, io: &mut Io) {
        *self = Self {
            open: true,
            awake: (self.desk != Command8).then(|| now + self.waking()),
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
            parser.feed(*b, &mut |m| self.message(m, now, io));
        }
        self.parser = parser;
    }
    fn tick(&mut self, now: Duration, io: &mut Io) {
        if !self.open {
            return;
        }
        self.expire(now, io);
        if self.desk != Command8 {
            // Out of standby. What it was sent before is lost.
            if self.awake.is_some_and(|t| now >= t) {
                self.awake = Some(Duration::MAX);
                self.woken = Some(now);
                io.inputs.push(Input::Assumed);
            }
            // A Command|8 stays by itself.
            for strip in 0..STRIPS {
                if self.woken.is_some()
                    && let Some(at) = self.grips[strip].stay()
                {
                    io.bytes.extend(self.fader(strip as u8, at));
                }
            }
            return;
        }
        if self.up && now.saturating_sub(self.heard) >= LOST_AFTER {
            self.up = false;
            self.held = [None; 2];
            self.grips = [Grip::default(); STRIPS];
            io.inputs.push(Input::Down);
        }
        if self
            .woken
            .is_none_or(|at| now.saturating_sub(at) >= WAKE_EVERY)
        {
            self.woken = Some(now);
            io.bytes.extend(WAKE);
        }
    }
    fn returns(&self) -> bool {
        self.desk != Command8
    }
    fn ready(&self) -> bool {
        match self.desk {
            Command8 => self.up,
            _ => self.woken.is_some(),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Pot;
    #[test]
    fn rings_light_from_the_left() {
        // The three positions the Command|8 notes give.
        assert_eq!(lamps(Pot::Pan(0.), 11), 0x20);
        assert_eq!(lamps(Pot::Pan(-1.), 11), 1);
        assert_eq!(lamps(Pot::Pan(1.), 11), 1 << 10);
        let level = |x| lamps(Pot::Level(x), 11);
        assert_eq!((level(0.), level(1.)), (1, 0x7ff));
        // The spread table of the 003 notes.
        let width = |x: u8| lamps(Pot::Width(f32::from(x) / 5.), 11);
        let table = [0x20, 0x70, 0xf8, 0x1fc, 0x3fe, 0x7ff];
        assert_eq!([0, 1, 2, 3, 4, 5].map(width), table);
        assert_eq!(lamps(Pot::Off, 11), 0);
        assert_eq!(lamps(Pot::Pan(0.), 15), 1 << 7);
        assert_eq!(lamps(Pot::Width(1.), 15), 0x7fff);
    }
}
