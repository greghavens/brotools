//! DigiNet, the Ethernet protocol of the Digidesign ProControl and Control|24.
//!
//! Every message for a desk, meters included, goes out in the one kind of data
//! frame. The desk acknowledges each of them and nothing more is sent until it
//! has. No other kind that carries state exists here, and none may be added:
//! US patent 7,733,858 claims a second kind for meters that a desk does not
//! acknowledge. The D-Command and the C|24 have that kind in their firmware, so
//! this codec answers only to the names of the two older desks.
//!
//! Written from the protocol notes of libdiginet, procontrol-linux and
//! ReaControl24, which are GPL: their facts are used and their code is not.
//!
//! The port hands over whole DigiNet frames, without the Ethernet header in
//! front and the padding behind, and only those of its own desk.
use crate::{
    Button::{self, *},
    Counter, StripKey,
    codec::{Codec, Face, Grip, Input, Io, Sent, Slot, StripFace, lamps, segments},
    model::{fit, shorten},
    wire::{Message, Parser},
};
use std::{collections::VecDeque, time::Duration};

const HEADER: usize = 16;
/// Largest frame that fits in an Ethernet packet.
const LARGEST: usize = 1500;
/// Limits that both desks have been driven with.
const COMMANDS: usize = 48;
const BODY: usize = 300;
const DATA: u8 = 0;
const ACK: u8 = 0xa0;
const OFFLINE: u8 = 0xe0;
const ONLINE: u8 = 0xe1;
const WAKE: u8 = 0xe2;

const AGAIN: Duration = Duration::from_millis(100);
const TRIES: u16 = 10;
/// Desks have held out for at least 20 seconds without one.
const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// Touch sensors flicker for up to 240 ms while a fader moves.
const CALM: Duration = Duration::from_millis(250);
const MOST_STRIPS: usize = 24;

pub(crate) struct Desk {
    /// What it calls itself when it announces itself.
    name: &'static [u8],
    id: u8,
    strips: usize,
    /// Characters of a cell. The longer ones come in two rows.
    cell: usize,
    counter: u8,
    /// Zone of the automation buttons and the modifiers.
    utility: u8,
    buttons: &'static [(u8, u8, Button)],
}
pub(crate) const PRO_CONTROL: Desk = Desk {
    name: b"MAINUNIT",
    id: 0,
    strips: 8,
    cell: 8,
    counter: 9,
    utility: 8,
    buttons: &PRO_CONTROL_BUTTONS,
};
pub(crate) const CONTROL_24: Desk = Desk {
    name: b"CNTRL|24",
    id: 1,
    strips: 24,
    cell: 4,
    counter: 0x19,
    utility: 0x18,
    buttons: &CONTROL_24_BUTTONS,
};

/// Automation, modifiers and their neighbors, by number.
const UTILITY: [(u8, Button); 21] = [
    (0x0d, SendMute),
    (0x14, SoloClear),
    (0x15, Suspend),
    (0x17, AutoWrite),
    (0x18, EnableFader),
    (0x19, AutoTouch),
    (0x1a, EnablePan),
    (0x1b, AutoLatch),
    (0x1c, EnableMute),
    (0x1d, AutoTrim),
    (0x1e, EnableSend),
    (0x1f, AutoRead),
    (0x20, EnableSendMute),
    (0x21, AutoOff),
    (0x22, EnablePlugin),
    (0x23, Shift),
    (0x24, OptionKey),
    (0x25, Control),
    (0x26, Command),
    (0x01, RecordReadyAll),
    (0x07, Default),
];
/// Number and zone of the buttons that have the same place on both.
const COMMON: [(u8, u8, Button); 53] = [
    (0x00, 0x19, ShowMix),
    (0x01, 0x19, ShowEdit),
    (0x02, 0x19, ShowStatus),
    (0x03, 0x19, ShowTransport),
    (0x00, 0x1a, Key0),
    (0x01, 0x1a, Key1),
    (0x02, 0x1a, Key2),
    (0x03, 0x1a, Key3),
    (0x04, 0x1a, Key4),
    (0x05, 0x1a, Key5),
    (0x06, 0x1a, Key6),
    (0x07, 0x1a, Key7),
    (0x08, 0x1a, Key8),
    (0x09, 0x1a, Key9),
    (0x0a, 0x1a, KeyClear),
    (0x0b, 0x1a, KeyEquals),
    (0x0c, 0x1a, KeySlash),
    (0x0d, 0x1a, KeyStar),
    (0x0e, 0x1a, KeyMinus),
    (0x0f, 0x1a, KeyPlus),
    (0x10, 0x1a, KeyPoint),
    (0x11, 0x1a, Enter),
    (0x00, 0x1b, Shuffle),
    (0x01, 0x1b, Slip),
    (0x02, 0x1b, Spot),
    (0x03, 0x1b, Grid),
    (0x04, 0x1b, Cut),
    (0x05, 0x1b, Copy),
    (0x06, 0x1b, Paste),
    (0x07, 0x1b, Delete),
    (0x08, 0x1b, Separate),
    (0x09, 0x1b, Capture),
    (0x0d, 0x1b, Trim),
    (0x0e, 0x1b, Select),
    (0x0f, 0x1b, Grab),
    (0x10, 0x1b, Pencil),
    (0x00, 0x1c, Audition),
    (0x01, 0x1c, PreRoll),
    (0x02, 0x1c, PunchIn),
    (0x03, 0x1c, PunchOut),
    (0x04, 0x1c, PostRoll),
    (0x08, 0x1c, ExternalTransport),
    (0x09, 0x1c, Loop),
    (0x0a, 0x1c, LoopRecord),
    (0x0b, 0x1c, QuickPunch),
    (0x0c, 0x1c, Talkback),
    (0x0d, 0x1c, Rewind),
    (0x0e, 0x1c, Forward),
    (0x0f, 0x1c, Stop),
    (0x10, 0x1c, Play),
    (0x11, 0x1c, Record),
    (0x12, 0x1c, Scrub),
    (0x13, 0x1c, Shuttle),
];
const CONTROL_24_BUTTONS: [(u8, u8, Button); 44] = [
    (0x00, 0x18, F1),
    (0x02, 0x18, F2),
    (0x04, 0x18, F3),
    (0x06, 0x18, F4),
    (0x08, 0x18, F5),
    (0x32, 0x18, F6),
    (0x33, 0x18, F7),
    (0x34, 0x18, F8),
    (0x10, 0x18, NameValue),
    (0x04, 0x19, AssignPan),
    (0x05, 0x19, ShowAlternate),
    (0x06, 0x19, ShowPlugin),
    (0x07, 0x19, MemoryLocations),
    (0x0d, 0x19, Zoom),
    (0x0f, 0x19, Up),
    (0x10, 0x19, Left),
    (0x11, 0x19, Right),
    (0x12, 0x19, Down),
    (0x13, 0x19, CounterMode),
    (0x13, 0x1b, MasterFaders),
    (0x14, 0x1b, Undo),
    (0x15, 0x1b, Save),
    (0x17, 0x1b, CreateGroup),
    (0x18, 0x1b, Group),
    (0x1b, 0x1b, SuspendGroups),
    (0x21, 0x1b, Cancel),
    (0x05, 0x1c, ToStart),
    (0x06, 0x1c, ToEnd),
    (0x07, 0x1c, Online),
    (0x00, 0x1d, Phase),
    (0x02, 0x1d, Compare),
    (0x03, 0x1d, InsertBypass),
    (0x04, 0x1d, AssignPlugin),
    (0x05, 0x1d, AssignInput),
    (0x06, 0x1d, AssignOutput),
    (0x07, 0x1d, Assign),
    (0x0a, 0x1d, Flip),
    (0x0b, 0x1d, SendA),
    (0x0c, 0x1d, SendB),
    (0x0d, 0x1d, SendC),
    (0x0e, 0x1d, SendD),
    (0x0f, 0x1d, SendE),
    (0x14, 0x1d, PageLeft),
    (0x15, 0x1d, PageRight),
];
const PRO_CONTROL_BUTTONS: [(u8, u8, Button); 39] = [
    (0x00, 0x08, F1),
    (0x02, 0x08, F2),
    (0x04, 0x08, F3),
    (0x06, 0x08, F4),
    (0x08, 0x08, AssignPan),
    (0x09, 0x08, Phase),
    (0x0a, 0x08, AssignInput),
    (0x0b, 0x08, AssignOutput),
    (0x0c, 0x08, Assign),
    (0x0e, 0x08, SendA),
    (0x10, 0x08, SendB),
    (0x12, 0x08, SendC),
    (0x0f, 0x08, SendD),
    (0x11, 0x08, SendE),
    (0x13, 0x08, Flip),
    (0x16, 0x08, NameValue),
    (0x00, 0x15, CounterMode),
    (0x02, 0x15, AssignPlugin),
    (0x03, 0x15, AssignSend),
    (0x04, 0x15, CreateGroup),
    (0x05, 0x15, Group),
    (0x08, 0x15, SuspendGroups),
    (0x09, 0x15, Compare),
    (0x0a, 0x15, InsertBypass),
    (0x02, 0x16, Listen1),
    (0x03, 0x16, Listen2),
    (0x04, 0x16, Listen3),
    (0x05, 0x16, Mono),
    (0x06, 0x16, Dim),
    (0x07, 0x16, ListenMute),
    (0x23, 0x17, MasterFaders),
    (0x30, 0x17, Cancel),
    (0x04, 0x19, ShowPlugin),
    (0x05, 0x19, MemoryLocations),
    (0x06, 0x19, Undo),
    (0x07, 0x19, Save),
    (0x05, 0x1c, Online),
    (0x06, 0x1c, ToStart),
    (0x07, 0x1c, ToEnd),
];
const NUDGE: (u8, u8) = (0x0b, 0x1b);
const BANKS: [(u8, u8); 2] = [(0x0a, 0x1b), (0x0c, 0x1b)];
const TOUCH: u8 = 9;

struct Flight {
    kind: u8,
    count: u8,
    body: Vec<u8>,
    counter: u32,
    at: Duration,
    retry: u16,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Link {
    #[default]
    Off,
    /// Its answer to our wake frame is on the way.
    Waking,
    Up,
}

pub(crate) struct DigiNet {
    desk: &'static Desk,
    open: bool,
    link: Link,
    inbox: Vec<u8>,
    /// The computer the desk says it belongs to, once it has said so.
    owner: Option<[u8; 6]>,
    /// Commands sent in this session.
    counter: u32,
    flight: Option<Flight>,
    queue: VecDeque<(u8, Vec<u8>)>,
    /// When data was last sent. Acknowledgments do not keep a desk awake.
    spoke: Duration,
    /// Number of the last frame that was carried out.
    done: Option<u32>,
    nudge: bool,
    held: [Option<Button>; 2],
    grips: [Grip; MOST_STRIPS],
    high: [Option<u8>; MOST_STRIPS],
}

fn sum(body: &[u8]) -> u16 {
    body.iter().fold(0, |n, b| n.wrapping_add(u16::from(*b)))
}
fn frame(kind: u8, counter: u32, ack: u32, retry: u16, count: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + body.len());
    out.extend(((HEADER + body.len()) as u16).to_be_bytes());
    out.extend(sum(body).to_be_bytes());
    out.extend(counter.to_be_bytes());
    out.extend(ack.to_be_bytes());
    out.extend(retry.to_be_bytes());
    out.extend([kind, count]);
    out.extend(body);
    out
}
/// Seven segments, the top one in bit 6 and then clockwise to the middle.
fn seven(digit: u8) -> u8 {
    const DIGITS: [u8; 10] = [0x7e, 0x30, 0x6d, 0x79, 0x33, 0x5b, 0x5f, 0x70, 0x7f, 0x7b];
    match digit {
        b'0'..=b'9' => DIGITS[usize::from(digit - b'0')],
        _ => 0,
    }
}
/// The low seven bits in the opposite order.
fn mirror(bits: u16) -> u8 {
    (bits as u8 & 0x7f).reverse_bits() >> 1
}

impl DigiNet {
    pub fn new(desk: &'static Desk) -> Self {
        Self {
            desk,
            open: false,
            link: Link::Off,
            inbox: vec![],
            owner: None,
            counter: 0,
            flight: None,
            queue: VecDeque::new(),
            spoke: Duration::ZERO,
            done: None,
            nudge: false,
            held: [None; 2],
            grips: [Grip::default(); MOST_STRIPS],
            high: [None; MOST_STRIPS],
        }
    }
    fn reset(&mut self) {
        *self = Self {
            open: self.open,
            inbox: std::mem::take(&mut self.inbox),
            ..Self::new(self.desk)
        };
    }
    fn lose(&mut self, io: &mut Io) {
        if self.link == Link::Up {
            io.inputs.push(Input::Down);
        }
        self.reset();
    }
    fn buttons(&self) -> impl Iterator<Item = (u8, u8, Button)> + use<> {
        let (zone, own) = (self.desk.utility, self.desk.buttons);
        let utility = UTILITY.iter().map(move |(n, b)| (*n, zone, *b));
        utility.chain(COMMON).chain(own.iter().copied())
    }

    fn send(&mut self, kind: u8, count: u8, body: Vec<u8>, now: Duration, out: &mut Vec<u8>) {
        self.counter = self.counter.wrapping_add(u32::from(count));
        out.extend(frame(kind, self.counter, 0, 0, count, &body));
        self.spoke = now;
        self.flight = Some(Flight {
            kind,
            count,
            body,
            counter: self.counter,
            at: now,
            retry: 0,
        });
    }
    /// Sends what waits, one frame at a time.
    fn pump(&mut self, now: Duration, out: &mut Vec<u8>) {
        if self.link == Link::Up
            && self.flight.is_none()
            && let Some((count, body)) = self.queue.pop_front()
        {
            self.send(DATA, count, body, now, out);
        }
    }

    fn arrive(&mut self, bytes: &[u8], now: Duration, io: &mut Io) {
        let (header, body) = bytes.split_at(HEADER);
        let word = |at: usize| u32::from_be_bytes([0, 1, 2, 3].map(|i| header[at + i]));
        // It sends a damaged frame again when no answer comes.
        if u16::from_be_bytes([header[2], header[3]]) != sum(body) {
            return;
        }
        match header[14] {
            OFFLINE | ONLINE if body.get(24..32) != Some(self.desk.name) => {}
            // It belongs to nobody. A Control|24 says so once more after its
            // first session and stays in the second.
            OFFLINE if self.link != Link::Waking => {
                self.lose(io);
                self.link = Link::Waking;
                self.send(WAKE, 0, vec![], now, &mut io.bytes);
            }
            ONLINE if self.link == Link::Up => {
                let owner = [0, 1, 2, 3, 4, 5].map(|i| body[i]);
                if *self.owner.get_or_insert(owner) != owner {
                    self.lose(io);
                }
            }
            ACK if self.flight.as_ref().is_some_and(|f| f.counter == word(8)) => {
                self.flight = None;
                if self.link == Link::Waking {
                    self.link = Link::Up;
                    io.inputs.push(Input::Up);
                }
                self.pump(now, &mut io.bytes);
            }
            DATA if self.link == Link::Up => {
                let number = word(4);
                io.bytes.extend(frame(ACK, self.counter, number, 0, 0, &[]));
                // It repeats what it thinks was lost.
                let again = header[12..14] != [0, 0] && self.done == Some(number);
                self.done = Some(number);
                if !again {
                    let mut parser = Parser::default();
                    for b in body {
                        parser.feed(*b, &mut |m| self.message(m, now, io));
                    }
                }
            }
            _ => {}
        }
    }
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let strips = self.desk.strips;
        let input = match message {
            Message::Cut(..) => {
                self.grips = [Grip::default(); MOST_STRIPS];
                self.held = [None; 2];
                Some(Input::DoubtAll)
            }
            Message::Short(0x90, number, value) => {
                let (down, zone) = (value & 0x40 != 0, value & 0x3f);
                let strip = usize::from(zone);
                if strip >= strips {
                    self.button(number, zone, down)
                } else if number == TOUCH {
                    let (tell, hold) = self.grips[strip].touch(down, CALM, now);
                    if let Some(at) = hold {
                        self.queue.push_back((1, order(zone, at)));
                        self.pump(now, &mut io.bytes);
                    }
                    tell.then_some(Input::Touch(strip, down))
                } else {
                    let key = match number {
                        0 => Some(StripKey::Arm),
                        5 => Some(StripKey::Auto),
                        6 => Some(StripKey::Select),
                        7 => Some(StripKey::Solo),
                        8 => Some(StripKey::Mute),
                        0x0a => Some(StripKey::Insert),
                        _ => None,
                    };
                    key.filter(|_| down).map(|key| Input::Strip(strip, key))
                }
            }
            Message::Short(0xb0, 0x5c, value) => Some(Input::Jog(i32::from(value) - 0x40)),
            Message::Short(0xb0, number, value) => {
                let strip = usize::from(number & 0x1f);
                match number >> 5 {
                    _ if strip >= strips => None,
                    0 => {
                        self.high[strip] = Some(value);
                        None
                    }
                    1 => self.high[strip].take().map(|high| {
                        let raw = u16::from(high) << 3 | u16::from(value >> 4);
                        let at = f32::from(raw) / 1023.;
                        self.grips[strip].moved(at, now);
                        Input::Fader(strip, at)
                    }),
                    2 => {
                        self.grips[strip].turned(now);
                        Some(Input::Pot(strip, i32::from(value) - 0x40))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        io.inputs.extend(input);
    }
    fn button(&mut self, number: u8, zone: u8, down: bool) -> Option<Input> {
        if (number, zone) == NUDGE {
            self.nudge ^= down;
            return None;
        }
        if let Some(side) = BANKS.iter().position(|b| *b == (number, zone)) {
            let button = if self.nudge {
                [ChannelLeft, ChannelRight][side]
            } else {
                [BankLeft, BankRight][side]
            };
            let held = &mut self.held[side];
            let button = if !down {
                held.take()?
            } else if held.is_some() {
                return None;
            } else {
                *held.insert(button)
            };
            return Some(Input::Button(button, down));
        }
        let (.., button) = self.buttons().find(|b| (b.0, b.1) == (number, zone))?;
        Some(Input::Button(button, down))
    }

    fn sysex(&self, body: &[u8]) -> Vec<u8> {
        [&[0xf0, 0x13, self.desk.id][..], body, &[0xf7]].concat()
    }
    fn strip(&self, n: u8, strip: &StripFace, now: Duration, put: &mut impl FnMut(Slot, &[u8])) {
        let i = usize::from(n);
        let keys = [strip.arm, strip.select, strip.solo, strip.mute];
        for (number, on) in [0, 6, 7, 8].into_iter().zip(keys) {
            put(Slot::Light(number, n), &light(number, n, on));
        }
        if let Some(at) = strip.fader {
            put(Slot::Fader(i), &order(n, at));
        }
        // The first of the fifteen lamps goes with the number of the strip.
        let lit = lamps(strip.pot, 15);
        let first = if lit & 1 != 0 { 0x40 } else { 0 };
        let ring = [0, n | first, mirror(lit >> 1), mirror(lit >> 8)];
        put(Slot::Ring(i), &self.sysex(&ring));
        let width = self.desk.cell;
        let mut line = |slot, cell: u8, text: Vec<u8>| {
            put(slot, &self.sysex(&[&[0x40, cell, 0][..], &text].concat()));
        };
        if width == 8 {
            line(Slot::Value(i), n, fit(&strip.value, width));
            line(Slot::Name(i), 0x20 + n, shorten(&strip.name, width));
        } else if self.grips[i].busy(now) && !strip.value.is_empty() {
            line(Slot::Name(i), n, fit(&strip.value, width));
        } else {
            line(Slot::Name(i), n, shorten(&strip.name, width));
        }
        for (side, peak) in (0u8..).zip(strip.peak) {
            let lit = segments(peak);
            let bits = [(lit >> 7) as u8, (lit & 0x7f) as u8];
            let body = [0x10, n | side << 5, bits[0], bits[1]];
            put(
                Slot::Meter(i + usize::from(side) * MOST_STRIPS),
                &self.sysex(&body),
            );
        }
    }
    fn counter(&self, counter: Counter, put: &mut impl FnMut(Slot, &[u8])) {
        let mode = match counter {
            Counter::Timecode { .. } => 0x20,
            Counter::Feet { .. } => 0x10,
            Counter::Bars { .. } => 8,
            Counter::Time { .. } => 0x40,
            Counter::Blank | Counter::Samples(_) => 0,
        };
        let at = self.desk.counter;
        put(Slot::Assignment, &self.sysex(&[0x20, at, mode]));
        let digits = counter.digits(false);
        // The last digit has no point.
        let points = (0..7).filter(|i| digits[*i].1).map(|i| 1 << i).sum();
        let mut body = vec![0x30, at, points];
        body.extend(digits.iter().rev().map(|(digit, _)| seven(*digit)));
        put(Slot::Counter, &self.sysex(&body));
    }
}

fn light(number: u8, id: u8, on: bool) -> [u8; 3] {
    [0x90, number, id | if on { 0x40 } else { 0 }]
}
/// Tells a motor where to stand.
fn order(n: u8, at: f32) -> Vec<u8> {
    let p = (at.clamp(0., 1.) * 1023.).round() as u16;
    vec![0xb0, n, (p >> 3) as u8, 0x20 + n, ((p & 7) << 4) as u8]
}

impl Codec for DigiNet {
    fn open(&mut self, _now: Duration, _io: &mut Io) {
        // It speaks first, every few seconds.
        *self = Self {
            open: true,
            ..Self::new(self.desk)
        };
    }
    fn close(&mut self) {
        *self = Self::new(self.desk);
    }
    fn receive(&mut self, bytes: &[u8], now: Duration, io: &mut Io) {
        if !self.open {
            return;
        }
        self.inbox.extend(bytes);
        let mut inbox = std::mem::take(&mut self.inbox);
        let mut at = 0;
        while let Some([high, low]) = inbox.get(at..at + 2) {
            let length = usize::from(u16::from_be_bytes([*high, *low]));
            if !(HEADER..=LARGEST).contains(&length) {
                // Nothing tells where the next one begins.
                at = inbox.len();
                break;
            }
            let Some(frame) = inbox.get(at..at + length) else {
                break;
            };
            self.arrive(frame, now, io);
            at += length;
        }
        inbox.drain(..at);
        self.inbox = inbox;
    }
    fn tick(&mut self, now: Duration, io: &mut Io) {
        for strip in 0..self.desk.strips {
            if self.grips[strip].over(now) {
                io.inputs.push(Input::Touch(strip, false));
            }
        }
        if let Some(f) = &mut self.flight {
            if now.saturating_sub(f.at) < AGAIN {
                return;
            }
            if f.retry == TRIES {
                return self.lose(io);
            }
            f.retry += 1;
            f.at = now;
            let bytes = frame(f.kind, f.counter, 0, f.retry, f.count, &f.body);
            io.bytes.extend(bytes);
        } else if self.link == Link::Up && now.saturating_sub(self.spoke) >= KEEP_ALIVE {
            self.queue.push_back((1, vec![0]));
            self.pump(now, &mut io.bytes);
        }
    }
    fn ready(&self) -> bool {
        self.link == Link::Up && self.flight.is_none() && self.queue.is_empty()
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        let mut commands: Vec<Vec<u8>> = vec![];
        let mut put = |slot, bytes: &[u8]| {
            let mut one = vec![];
            sent.put(slot, bytes, now, &mut one);
            if !one.is_empty() {
                commands.push(one);
            }
        };
        for (number, zone, button) in self.buttons() {
            let bytes = light(number, zone, (face.lit)(button));
            put(Slot::Light(number, zone), &bytes);
        }
        let (number, zone) = NUDGE;
        put(Slot::Light(number, zone), &light(number, zone, self.nudge));
        for (n, strip) in (0u8..).zip(&face.strips) {
            self.strip(n, strip, now, &mut put);
        }
        self.counter(face.counter, &mut put);
        for command in commands {
            match self.queue.back_mut() {
                Some((count, body))
                    if usize::from(*count) < COMMANDS && body.len() + command.len() <= BODY =>
                {
                    *count += 1;
                    body.extend(command);
                }
                _ => self.queue.push_back((1, command)),
            }
        }
        self.pump(now, out);
    }
}
