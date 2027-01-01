//! Mackie HUI, the protocol other makers' surfaces use with Pro Tools. There
//! is no official document. The byte tables come from theageman's published
//! observations of a unit with firmware 1.45, checked against an independent
//! open implementation.
use crate::{
    Button::{self, *},
    Counter, StripKey,
    codec::{Codec, Face, Input, Io, STRIPS, Sent, Slot, level, ring, travel},
    model::{fit, shorten},
    wire::{Message, Parser},
};
use std::time::Duration;

/// Buttons from zone 8 on, eight ports to a zone.
const ZONES: [[Button; 8]; 22] = [
    [
        Control, Shift, EditMode, Undo, Command, OptionKey, EditTool, Save,
    ],
    [
        ShowMix,
        ShowEdit,
        ShowTransport,
        MemoryLocations,
        ShowStatus,
        ShowAlternate,
        Nothing,
        Nothing,
    ],
    [
        ChannelLeft,
        BankLeft,
        ChannelRight,
        BankRight,
        Nothing,
        Nothing,
        Nothing,
        Nothing,
    ],
    [
        AssignOutput,
        AssignInput,
        AssignPan,
        SendE,
        SendD,
        SendC,
        SendB,
        SendA,
    ],
    [
        Assign,
        ResetPots,
        Suspend,
        PotShift,
        SendMute,
        InsertBypass,
        RecordReadyAll,
        Nothing,
    ],
    [Down, Left, Zoom, Right, Up, Scrub, Shuttle, Nothing],
    [
        Talkback, Rewind, Forward, Stop, Play, Record, Nothing, Nothing,
    ],
    [
        ToStart, ToEnd, Online, Loop, QuickPunch, Nothing, Nothing, Nothing,
    ],
    [
        Audition, PreRoll, PunchIn, PunchOut, PostRoll, Nothing, Nothing, Nothing,
    ],
    [
        Listen3, Listen2, Listen1, ListenMute, Discrete, Nothing, Nothing, Nothing,
    ],
    [
        Speakers3, Speakers2, Speakers1, Dim, Mono, Nothing, Nothing, Nothing,
    ],
    [Key0, Key1, Key4, Key2, Key5, KeyPoint, Key3, Key6],
    [
        Enter, KeyPlus, Nothing, Nothing, Nothing, Nothing, Nothing, Nothing,
    ],
    [
        Key7, Key8, Key9, KeyMinus, KeyClear, KeyEquals, KeySlash, KeyStar,
    ],
    // Lights beside the counter. No buttons.
    [Nothing; 8],
    [
        EnablePlugin,
        EnablePan,
        EnableFader,
        EnableSendMute,
        EnableSend,
        EnableMute,
        Nothing,
        Nothing,
    ],
    [
        AutoTrim, AutoLatch, AutoRead, AutoOff, AutoWrite, AutoTouch, Nothing, Nothing,
    ],
    [
        Phase,
        Monitor,
        Auto,
        SuspendGroups,
        CreateGroup,
        Group,
        Nothing,
        Nothing,
    ],
    [
        Paste, Cut, Capture, Delete, Copy, Separate, Nothing, Nothing,
    ],
    [F1, F2, F3, F4, F5, F6, F7, F8],
    [
        Parameter,
        ParameterAssign,
        Parameter1,
        Parameter2,
        Parameter3,
        Parameter4,
        ParameterBypass,
        Compare,
    ],
    // Foot switches. The host's side of this zone is relays and a beeper, so
    // nothing is ever sent to it.
    [
        FootA, FootB, Nothing, Nothing, Nothing, Nothing, Nothing, Nothing,
    ],
];
const FIRST_ZONE: u8 = 8;
const COUNTER_ZONE: u8 = 0x16;
const FOOT_ZONE: u8 = 0x1d;

const PING_EVERY: Duration = Duration::from_secs(1);
/// A unit goes offline by itself after about two seconds without a ping, so a
/// longer gap means it may have forgotten everything.
const PING_GAP: Duration = Duration::from_secs(2);
const LOST_AFTER: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct Hui {
    parser: Parser,
    open: bool,
    up: bool,
    pinged: Option<Duration>,
    heard: Duration,
    /// Set by a zone select, used by the port message after it.
    zone: Option<u8>,
    /// High half of each fader, waiting for the low half.
    high: [Option<u8>; STRIPS],
}

/// Clicks from a wheel: six bits and a sign, set for clockwise. The reverse
/// of a Mackie Control.
fn ticks(value: u8) -> i32 {
    let n = i32::from(value & 0x3f);
    if value & 0x40 != 0 { n } else { -n }
}

fn sysex(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xf0, 0, 0, 0x66, 5, 0];
    out.extend(body);
    out.push(0xf7);
    out
}

impl Hui {
    fn down(&mut self, io: &mut Io) {
        if std::mem::take(&mut self.up) {
            io.inputs.push(Input::Down);
        }
        self.zone = None;
        self.high = [None; STRIPS];
    }
    fn port(&mut self, value: u8) -> Option<Input> {
        let zone = self.zone?;
        let (down, port) = match value {
            0x40..=0x47 => (true, usize::from(value & 7)),
            0..=7 => (false, usize::from(value)),
            _ => return None,
        };
        if zone < FIRST_ZONE {
            let strip = usize::from(zone);
            let key = match port {
                0 => return Some(Input::Touch(strip, down)),
                1 => StripKey::Select,
                2 => StripKey::Mute,
                3 => StripKey::Solo,
                4 => StripKey::Auto,
                5 => StripKey::Pot,
                6 => StripKey::Insert,
                _ => StripKey::Arm,
            };
            return down.then_some(Input::Strip(strip, key));
        }
        match ZONES.get(usize::from(zone - FIRST_ZONE))?[port] {
            Nothing => None,
            button => Some(Input::Button(button, down)),
        }
    }
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let (control, value) = match message {
            Message::Reset => {
                self.down(io);
                // Ask at once instead of waiting for the next second.
                self.pinged = None;
                return;
            }
            Message::Short(0x90, 0, 0x7f) => {
                self.heard = now;
                if !std::mem::replace(&mut self.up, true) {
                    io.inputs.push(Input::Up);
                }
                return;
            }
            Message::Cut(0xb0, first @ (None | Some(0x0f | 0x2f))) => {
                match (first, self.zone) {
                    (Some(0x2f), Some(zone)) if zone < FIRST_ZONE => {
                        io.inputs.push(Input::Doubt(usize::from(zone)));
                    }
                    (Some(0x2f), Some(zone)) => {
                        let buttons = ZONES.get(usize::from(zone - FIRST_ZONE));
                        let buttons = buttons.into_iter().flatten();
                        io.inputs.extend(buttons.map(|b| Input::Button(*b, false)));
                    }
                    // The next port may belong to a zone that was lost.
                    _ => {
                        self.zone = None;
                        io.inputs.push(Input::DoubtAll);
                    }
                }
                return;
            }
            // Without a reply there is no end to a hold either.
            Message::Short(0xb0, control, value) if self.up => (control, value),
            _ => return,
        };
        let input = match control {
            0..=7 => {
                self.high[usize::from(control)] = Some(value);
                None
            }
            0x20..=0x27 => {
                let strip = usize::from(control & 7);
                self.high[strip].take().map(|high| {
                    let raw = u16::from(high) << 7 | u16::from(value);
                    // Units resolve nine bits, so this is as high as they go.
                    let at = if raw >= 0x3fe0 {
                        1.
                    } else {
                        f32::from(raw) / 16383.
                    };
                    Input::Fader(strip, at)
                })
            }
            0x0f => {
                self.zone = Some(value);
                None
            }
            0x2f => self.port(value),
            0x40..=0x47 => Some(Input::Pot(usize::from(control & 7), ticks(value))),
            0x48..=0x4c => Some(Input::Parameter(control - 0x48, ticks(value))),
            0x0d => Some(Input::Jog(ticks(value))),
            _ => None,
        };
        io.inputs.extend(input);
    }
}

impl Codec for Hui {
    fn open(&mut self, now: Duration, io: &mut Io) {
        *self = Self {
            open: true,
            ..Self::default()
        };
        self.tick(now, io);
    }
    fn close(&mut self) {
        *self = Self::default();
    }
    fn receive(&mut self, bytes: &[u8], now: Duration, io: &mut Io) {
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
        let since = |at: Duration| now.saturating_sub(at);
        if since(self.heard) >= LOST_AFTER || self.pinged.is_some_and(|at| since(at) >= PING_GAP) {
            self.down(io);
        }
        if self.pinged.is_none_or(|at| since(at) >= PING_EVERY) {
            self.pinged = Some(now);
            io.bytes.extend([0x90, 0, 0]);
        }
    }
    fn ready(&self) -> bool {
        self.up
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        let mut light = |sent: &mut Sent, zone: u8, port: u8, on: bool| {
            let port_on = port | if on { 0x40 } else { 0 };
            let bytes = [0xb0, 0x0c, zone, 0xb0, 0x2c, port_on];
            sent.put(Slot::Light(zone, port), &bytes, now, out);
        };
        for (i, strip) in (0u8..).zip(&face.strips) {
            light(sent, i, 1, strip.select);
            light(sent, i, 2, strip.mute);
            light(sent, i, 3, strip.solo);
            light(sent, i, 7, strip.arm);
        }
        for (zone, ports) in (FIRST_ZONE..FOOT_ZONE).zip(ZONES) {
            for (port, button) in (0u8..).zip(ports) {
                if button != Nothing {
                    light(sent, zone, port, (face.lit)(button));
                }
            }
        }
        let counter = [
            matches!(face.counter, Counter::Timecode { .. }),
            matches!(face.counter, Counter::Feet { .. }),
            matches!(face.counter, Counter::Bars { .. }),
            face.any_solo,
        ];
        for (port, on) in (0u8..).zip(counter) {
            light(sent, COUNTER_ZONE, port, on);
        }
        for (n, strip) in (0u8..).zip(&face.strips) {
            let i = usize::from(n);
            if let Some(at) = strip.fader {
                let [high, low] = travel(at);
                let bytes = [0xb0, n, high, 0xb0, 0x20 + n, low];
                sent.put(Slot::Fader(i), &bytes, now, out);
            }
            sent.put(Slot::Ring(i), &[0xb0, 0x10 + n, ring(strip.pot)], now, out);
            let mut name = vec![0x10, n];
            name.extend(shorten(&strip.name, 4));
            sent.put(Slot::Name(i), &sysex(&name), now, out);
            for (side, peak) in (0u8..).zip(strip.peak) {
                let peak = level(peak);
                let slot = Slot::Meter(2 * i + usize::from(side));
                sent.put_meter(slot, &[0xa0, n, side << 4 | peak], peak == 0, now, out);
            }
        }
        // The rings of the parameter knobs follow those of the strips.
        for (n, pot) in (0u8..).zip(face.parameters) {
            let slot = Slot::Control(usize::from(n));
            sent.put(slot, &[0xb0, 0x18 + n, ring(pot)], now, out);
        }
        // Right to left, with 16 added for a decimal point.
        let mut counter = vec![0x11];
        counter.extend(face.counter.digits(false).iter().rev().map(|(c, dot)| {
            let digit = if c.is_ascii_digit() { c - b'0' } else { b' ' };
            digit + if *dot { 0x10 } else { 0 }
        }));
        sent.put(Slot::Counter, &sysex(&counter), now, out);
        let mut assignment = vec![0x10, STRIPS as u8];
        assignment.extend(shorten(face.assignment, 4));
        sent.put(Slot::Assignment, &sysex(&assignment), now, out);
        // Two lines, each in four pieces of ten.
        let lines = face.message.iter().flat_map(|line| fit(line, 40));
        let lines: Vec<u8> = lines.collect();
        for (zone, piece) in lines.chunks(10).enumerate() {
            let mut body = vec![0x12, zone as u8];
            body.extend(piece);
            sent.put(Slot::Message(zone), &sysex(&body), now, out);
        }
    }
}
