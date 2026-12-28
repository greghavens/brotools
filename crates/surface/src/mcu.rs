//! Mackie Control Universal, its extender, and the Logic Control before them.
//! Written from the MIDI implementation printed in the Logic Control manual.
use crate::{
    Button::{self, *},
    Counter, StripKey,
    codec::{Codec, Face, Input, Io, MASTER, STRIPS, Sent, Slot, level, ring, travel},
    model::{fit, shorten},
    wire::{Message, Parser},
};
use std::time::Duration;

/// Switch and light numbers above the strips.
const BUTTONS: [(u8, Button); 64] = [
    (0x28, AssignTrack),
    (0x29, AssignSend),
    (0x2a, AssignPan),
    (0x2b, AssignPlugin),
    (0x2c, AssignEq),
    (0x2d, AssignInstrument),
    (0x2e, BankLeft),
    (0x2f, BankRight),
    (0x30, ChannelLeft),
    (0x31, ChannelRight),
    (0x32, Flip),
    (0x33, GlobalView),
    (0x34, NameValue),
    (0x35, CounterMode),
    (0x36, F1),
    (0x37, F2),
    (0x38, F3),
    (0x39, F4),
    (0x3a, F5),
    (0x3b, F6),
    (0x3c, F7),
    (0x3d, F8),
    (0x3e, ViewMidi),
    (0x3f, ViewInputs),
    (0x40, ViewAudio),
    (0x41, ViewInstruments),
    (0x42, ViewAuxes),
    (0x43, ViewBuses),
    (0x44, ViewOutputs),
    (0x45, ViewUser),
    (0x46, Shift),
    (0x47, OptionKey),
    (0x48, Control),
    (0x49, Command),
    (0x4a, AutoRead),
    (0x4b, AutoWrite),
    (0x4c, AutoTrim),
    (0x4d, AutoTouch),
    (0x4e, AutoLatch),
    (0x4f, Group),
    (0x50, Save),
    (0x51, Undo),
    (0x52, Cancel),
    (0x53, Enter),
    (0x54, Marker),
    (0x55, Nudge),
    (0x56, Loop),
    (0x57, Drop),
    (0x58, Replace),
    (0x59, Click),
    (0x5a, SoloMode),
    (0x5b, Rewind),
    (0x5c, Forward),
    (0x5d, Stop),
    (0x5e, Play),
    (0x5f, Record),
    (0x60, Up),
    (0x61, Down),
    (0x62, Left),
    (0x63, Right),
    (0x64, Zoom),
    (0x65, Scrub),
    (0x66, FootA),
    (0x67, FootB),
];
const TOUCH: u8 = 0x68;
const TIMECODE_LIGHT: u8 = 0x71;
const BEATS_LIGHT: u8 = 0x72;
const SOLO_LIGHT: u8 = 0x73;

/// How long a unit may take to answer before it is driven regardless. Many
/// compatible units never answer.
const PATIENCE: Duration = Duration::from_secs(1);
/// The display ignores text for this long after its meters are switched on.
const SETTLE: Duration = Duration::from_millis(600);

#[derive(PartialEq)]
enum Link {
    Off,
    Waiting(Duration),
    Assumed,
    Up,
}

pub(crate) struct Mcu {
    parser: Parser,
    /// Learned from the unit when it introduces itself.
    model: u8,
    link: Link,
    lcd_meters: bool,
    text_from: Duration,
}

/// The answer a unit expects to its four challenge bytes.
fn response([a, b, c, d]: [u8; 4]) -> [u8; 4] {
    let [a, b, c, d] = [a, b, c, d].map(i32::from);
    [
        a + (b ^ 0xa) - d,
        (c >> 4) ^ (a + d),
        (d - (c << 2)) ^ (a | b),
        b - c + (0xf0 ^ (d << 4)),
    ]
    .map(|r| (r & 0x7f) as u8)
}

/// The ninth fader is the master.
fn number(fader: u8) -> usize {
    let fader = usize::from(fader);
    if fader < STRIPS { fader } else { MASTER }
}

/// Clicks from a wheel: six bits and a sign, set for counter-clockwise.
fn ticks(value: u8) -> i32 {
    let n = i32::from(value & 0x3f);
    if value & 0x40 != 0 { -n } else { n }
}

/// The seven-segment displays number letters from 1 and keep the rest.
fn segment((c, dot): (u8, bool)) -> u8 {
    let c = c.to_ascii_uppercase();
    let c = if c >= 0x40 { c & 0x1f } else { c };
    c | if dot { 0x40 } else { 0 }
}

impl Mcu {
    pub fn new(main: bool, lcd_meters: bool) -> Self {
        Self {
            parser: Parser::default(),
            model: if main { 0x14 } else { 0x15 },
            link: Link::Off,
            lcd_meters,
            text_from: Duration::ZERO,
        }
    }
    fn sysex(&self, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0xf0, 0, 0, 0x66, self.model];
        out.extend(body);
        out.push(0xf7);
        out
    }
    /// Asks who is there.
    fn greet(&mut self, now: Duration, io: &mut Io) {
        self.link = Link::Waiting(now);
        io.bytes.extend(self.sysex(&[0]));
    }
    fn up(&mut self, now: Duration, io: &mut Io) {
        if self.link != Link::Up {
            self.link = Link::Up;
            self.text_from = now + SETTLE;
            io.inputs.push(Input::Up);
        }
    }
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let (status, a, b) = match message {
            Message::Sysex([0, 0, 0x66, model @ (0x10 | 0x11 | 0x14 | 0x15), body @ ..]) => {
                match body {
                    // Switched on, or asked who it is: serial and challenge.
                    [1, rest @ ..] if rest.len() == 11 => {
                        self.model = *model;
                        if self.link == Link::Up {
                            io.inputs.push(Input::Down);
                        }
                        self.link = Link::Waiting(now);
                        let answer = response([rest[7], rest[8], rest[9], rest[10]]);
                        let mut body = vec![2];
                        body.extend(&rest[..7]);
                        body.extend(answer);
                        io.bytes.extend(self.sysex(&body));
                    }
                    [3 | 0x14, ..] => {
                        self.model = *model;
                        self.up(now, io);
                    }
                    _ => {}
                }
                return;
            }
            Message::Short(status, a, b) => (status, a, b),
            Message::Reset => {
                io.inputs.push(Input::Down);
                self.greet(now, io);
                return;
            }
            // Only notes hold anything.
            Message::Cut(0x80 | 0x90, first) => {
                let button = |a| BUTTONS.iter().find(|(n, _)| *n == a);
                io.inputs.extend(match first {
                    None => Some(Input::DoubtAll),
                    Some(a) if (TOUCH..=TOUCH + 8).contains(&a) => {
                        Some(Input::Doubt(number(a - TOUCH)))
                    }
                    Some(a) => button(a).map(|(_, b)| Input::Button(*b, false)),
                });
                return;
            }
            Message::Cut(..) => return,
            Message::Sysex(_) => return,
        };
        let strip = usize::from(a % 8);
        let input = match (status, a) {
            (0xe0..=0xe8, _) => {
                let raw = u16::from(b) << 7 | u16::from(a);
                let fader = number(status & 0xf);
                Input::Fader(fader, f32::from(raw) / 16383.)
            }
            (0x80 | 0x90, _) => {
                let down = status == 0x90 && b != 0;
                let key = match a {
                    0..0x28 => Some(match a / 8 {
                        0 => StripKey::Arm,
                        1 => StripKey::Solo,
                        2 => StripKey::Mute,
                        3 => StripKey::Select,
                        _ => StripKey::Pot,
                    }),
                    _ => None,
                };
                match key {
                    Some(key) if down => Input::Strip(strip, key),
                    // Still proof that somebody is there.
                    Some(_) => return self.up(now, io),
                    None if (TOUCH..=TOUCH + 8).contains(&a) => {
                        Input::Touch(number(a - TOUCH), down)
                    }
                    None => match BUTTONS.iter().find(|(n, _)| *n == a) {
                        Some((_, button)) => Input::Button(*button, down),
                        None => return,
                    },
                }
            }
            (0xb0, 0x10..=0x17) => Input::Pot(strip, ticks(b)),
            (0xb0, 0x3c) => Input::Jog(ticks(b)),
            _ => return,
        };
        self.up(now, io);
        io.inputs.push(input);
    }
}

impl Codec for Mcu {
    fn open(&mut self, now: Duration, io: &mut Io) {
        self.parser = Parser::default();
        self.greet(now, io);
    }
    fn close(&mut self) {
        self.link = Link::Off;
    }
    fn receive(&mut self, bytes: &[u8], now: Duration, io: &mut Io) {
        let mut parser = std::mem::take(&mut self.parser);
        for b in bytes {
            parser.feed(*b, &mut |m| self.message(m, now, io));
        }
        self.parser = parser;
    }
    fn tick(&mut self, now: Duration, io: &mut Io) {
        if matches!(self.link, Link::Waiting(from) if now.saturating_sub(from) >= PATIENCE) {
            self.link = Link::Assumed;
            self.text_from = now + SETTLE;
            io.inputs.push(Input::Assumed);
        }
    }
    fn ready(&self) -> bool {
        matches!(self.link, Link::Assumed | Link::Up)
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        if self.lcd_meters {
            sent.put(Slot::Setup(STRIPS), &self.sysex(&[0x21, 1]), now, out);
        }
        // Signal light, and the meter beside the text where there is room.
        let mode = if self.lcd_meters { 5 } else { 1 };
        let text = !self.lcd_meters || now >= self.text_from;
        let mut light = |sent: &mut Sent, id: u8, on: bool| {
            let bytes = [0x90, id, if on { 0x7f } else { 0 }];
            sent.put(Slot::Light(0, id), &bytes, now, out);
        };
        for (i, strip) in (0u8..).zip(&face.strips) {
            light(sent, i, strip.arm);
            light(sent, 8 + i, strip.solo);
            light(sent, 0x10 + i, strip.mute);
            light(sent, 0x18 + i, strip.select);
        }
        if face.main {
            for (id, button) in BUTTONS {
                if !matches!(button, FootA | FootB) {
                    light(sent, id, (face.lit)(button));
                }
            }
            let timecode = matches!(face.counter, Counter::Timecode { .. });
            light(sent, TIMECODE_LIGHT, timecode);
            light(
                sent,
                BEATS_LIGHT,
                matches!(face.counter, Counter::Bars { .. }),
            );
            light(sent, SOLO_LIGHT, face.any_solo);
        }
        let mut fader = |sent: &mut Sent, i: usize, at: f32| {
            let [high, low] = travel(at);
            sent.put(
                Slot::Fader(i),
                &[0xe0 + i.min(STRIPS) as u8, low, high],
                now,
                out,
            );
        };
        if let Some(at) = face.master {
            fader(sent, MASTER, at);
        }
        for (i, strip) in face.strips.iter().enumerate() {
            if let Some(at) = strip.fader {
                fader(sent, i, at);
            }
        }
        for (n, strip) in (0u8..).zip(&face.strips) {
            let i = usize::from(n);
            sent.put(Slot::Setup(i), &self.sysex(&[0x20, n, mode]), now, out);
            sent.put(Slot::Ring(i), &[0xb0, 0x30 + n, ring(strip.pot)], now, out);
            if text {
                // Seven cells a strip, the last one kept clear between names.
                let mut line = |slot, at: u8, text: Vec<u8>| {
                    let mut body = vec![0x12, at + 7 * n];
                    body.extend(text);
                    body.push(b' ');
                    sent.put(slot, &self.sysex(&body), now, out);
                };
                line(Slot::Name(i), 0, shorten(&strip.name, 6));
                line(Slot::Value(i), 0x38, fit(&strip.value, 6));
            }
            // One meter a strip, so it shows the louder side.
            let peak = level(strip.peak[0].max(strip.peak[1]));
            sent.put_meter(Slot::Meter(i), &[0xd0, n << 4 | peak], peak == 0, now, out);
            let clip = if strip.clip { 0xe } else { 0xf };
            sent.put(Slot::Clip(i), &[0xd0, n << 4 | clip], now, out);
        }
        if face.main {
            // Digit 0 is on the right, and 10 and 11 are the assignment.
            let mut digit = |i: usize, c| {
                let bytes = [0xb0, 0x40 + i as u8, segment(c)];
                sent.put(Slot::Digit(i), &bytes, now, out);
            };
            for (i, c) in face.counter.digits(true).into_iter().rev().enumerate() {
                digit(i, c);
            }
            for (i, c) in shorten(face.assignment, 2).into_iter().rev().enumerate() {
                digit(10 + i, (c, false));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn challenge_is_answered_by_the_printed_formula() {
        assert_eq!(response([0; 4]), [0x0a, 0, 0, 0x70]);
        // Worked by hand: 1+(2^10)-4=5, 0^5=5, (4-12)^3=-5, 2-3+(240^64)=175.
        assert_eq!(response([1, 2, 3, 4]), [5, 5, 0x7b, 0x2f]);
        assert!(response([0x7f; 4]).iter().all(|r| *r < 0x80));
    }
    #[test]
    fn segments_follow_the_character_table() {
        // "109.02.01.126" as the manual writes it, right to left.
        let digits = [(b'1', false), (b'9', true), (b' ', false)];
        assert_eq!(digits.map(segment), [0x31, 0x79, 0x20]);
        assert_eq!([(b'P', false), (b'n', true)].map(segment), [0x10, 0x4e]);
    }
}
