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
/// Frames remembered to tell a repeated one.
const REMEMBERED: usize = 64;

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

/// The bytes of one command, and the strip whose motor they move.
type Command = (Option<u8>, Vec<u8>);
/// The frame whose answer is awaited.
struct Flight {
    kind: u8,
    commands: Vec<Command>,
    /// It has to go out, for the first time or again.
    due: bool,
    /// The port has it. Until then no answer can be meant for it.
    left: bool,
    counter: u32,
    at: Duration,
    retry: u16,
}

impl Flight {
    fn frame(&self) -> Vec<u8> {
        let body: Vec<u8> = self.commands.iter().flat_map(|c| &c.1).copied().collect();
        let count = self.commands.len() as u8;
        frame(self.kind, self.counter, 0, self.retry, count, &body)
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Link {
    #[default]
    Off,
    /// Our wake frame or its answer is on the way.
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
    /// What the last drawing changed and no frame has carried yet.
    queue: VecDeque<Command>,
    /// When data was last sent. Acknowledgments do not keep a desk awake.
    spoke: Duration,
    /// The last frames that were carried out, and the highest number.
    done: VecDeque<(u32, Vec<u8>)>,
    newest: Option<u32>,
    nudge: bool,
    held: [Option<Button>; 2],
    grips: [Grip; MOST_STRIPS],
    /// Strip and high part of a position whose low part has to come next.
    high: Option<(usize, u8)>,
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
/// What a desk calls itself in its announcement, up to the first zero.
fn name(body: &[u8]) -> Option<&[u8]> {
    body.get(24..)?.split(|b| *b == 0).next()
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
            done: VecDeque::new(),
            newest: None,
            nudge: false,
            held: [None; 2],
            grips: [Grip::default(); MOST_STRIPS],
            high: None,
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

    fn send(&mut self, kind: u8, commands: Vec<Command>, now: Duration) {
        self.counter = self.counter.wrapping_add(commands.len() as u32);
        self.spoke = now;
        self.flight = Some(Flight {
            kind,
            commands,
            due: true,
            left: false,
            counter: self.counter,
            at: now,
            retry: 0,
        });
    }
    fn answers(&self, counter: u32) -> bool {
        let flight = self.flight.as_ref();
        flight.is_some_and(|f| f.left && f.counter == counter)
    }
    fn expire(&mut self, now: Duration, io: &mut Io) {
        for strip in 0..self.desk.strips {
            if self.grips[strip].over(now) {
                // From here on the session says where it stands.
                self.release_motor(strip as u8);
                io.inputs.push(Input::Touch(strip, false));
            }
        }
    }
    /// Sends what waits, one frame at a time.
    fn pump(&mut self, now: Duration) {
        if self.flight.is_some() {
            return;
        }
        match self.link {
            Link::Off => return,
            Link::Waking => return self.send(WAKE, vec![], now),
            Link::Up => {}
        }
        // Released faders first: 24 orders always fit.
        let mut commands: Vec<Command> = vec![];
        for (n, grip) in (0u8..).zip(&mut self.grips) {
            let stay = grip.stay().map(|at| (Some(n), order(n, at)));
            commands.extend(stay);
        }
        let mut length: usize = commands.iter().map(|c| c.1.len()).sum();
        while let Some((_, next)) = self.queue.front()
            && commands.len() < COMMANDS
            && length + next.len() <= BODY
        {
            length += next.len();
            commands.extend(self.queue.pop_front());
        }
        if !commands.is_empty() {
            self.send(DATA, commands, now);
        }
    }
    /// Takes back every order for a fader. If its frame has to be sent again, a
    /// lamp as it is takes the place of the order.
    fn release_motor(&mut self, strip: u8) {
        self.queue.retain(|c| c.0 != Some(strip));
        let lamp = light(NUDGE.0, NUDGE.1, self.nudge);
        let commands = self.flight.iter_mut().flat_map(|f| &mut f.commands);
        for command in commands.filter(|c| c.0 == Some(strip)) {
            *command = (None, lamp.to_vec());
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
            // Whatever is there now, it is not the desk we talked to.
            OFFLINE | ONLINE if name(body) != Some(self.desk.name) => self.lose(io),
            // It belongs to nobody. A Control|24 says so once more after its
            // first session and stays in the second.
            OFFLINE if self.link != Link::Waking => {
                self.lose(io);
                self.link = Link::Waking;
            }
            ONLINE if self.link == Link::Up => {
                let owner = [0, 1, 2, 3, 4, 5].map(|i| body[i]);
                if *self.owner.get_or_insert(owner) != owner {
                    self.lose(io);
                }
            }
            ACK if body.is_empty() && header[15] == 0 && self.answers(word(8)) => {
                self.flight = None;
                if self.link == Link::Waking {
                    self.link = Link::Up;
                    io.inputs.push(Input::Up);
                }
            }
            DATA if self.link == Link::Up => {
                let number = word(4);
                let same = self
                    .done
                    .iter()
                    .find(|d| d.0 == number)
                    .map(|d| d.1 == body);
                let known = same.unwrap_or(header[12..14] != [0, 0]);
                let after = |old: u32| number.wrapping_sub(old) as i32 > 0;
                if !known && self.newest.is_some_and(|n| !after(n)) {
                    // It counts from the start again. Without an answer it
                    // gives us up and announces itself.
                    return self.lose(io);
                }
                io.bytes.extend(frame(ACK, self.counter, number, 0, 0, &[]));
                // It repeats what it thinks was lost.
                if same.is_some() || self.newest.is_some_and(|n| !after(n)) {
                    return;
                }
                self.newest = Some(number);
                if self.done.len() == REMEMBERED {
                    self.done.pop_front();
                }
                self.done.push_back((number, body.to_vec()));
                self.high = None;
                let mut parser = Parser::default();
                let mut commands = 0;
                // No command goes on in the next frame.
                for b in body.iter().chain(&[0xf7]) {
                    parser.feed(*b, &mut |m| {
                        // Both halves of a position are one.
                        commands += match m {
                            Message::Short(0xb0, 0..=0x1f, _) => 0,
                            Message::Short(0xb0, n @ 0x20..=0x3f, _) => {
                                let strip = usize::from(n - 0x20);
                                usize::from(self.high.is_some_and(|h| h.0 == strip))
                            }
                            _ => 1,
                        };
                        self.message(m, now, io);
                    });
                }
                // What is missing may have been a release. Only the frame that
                // keeps a connection alive has no command in it.
                if body != [0] && commands < usize::from(header[15]) {
                    self.message(Message::Cut(0, None), now, io);
                }
            }
            _ => {}
        }
    }
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let strips = self.desk.strips;
        let high = self.high.take();
        let input = match message {
            Message::Cut(..) | Message::Reset => {
                // Where the hand was gone, nothing is in doubt.
                for i in 0..strips {
                    let grip = std::mem::take(&mut self.grips[i]);
                    if grip.held() {
                        self.release_motor(i as u8);
                    }
                    if grip.left() {
                        io.inputs.push(Input::Touch(i, false));
                    }
                }
                self.held = [None; 2];
                Some(Input::DoubtAll)
            }
            Message::Short(0x90, number, value) => {
                let (down, zone) = (value & 0x40 != 0, value & 0x3f);
                let strip = usize::from(zone);
                if strip >= strips {
                    self.button(number, zone, down)
                } else if number == TOUCH {
                    if down {
                        self.release_motor(zone);
                    }
                    match self.grips[strip].touch(down, CALM, now) {
                        (true, _) => Some(Input::Touch(strip, down)),
                        (false, at) => at.map(|at| Input::Fader(strip, at)),
                    }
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
                        self.high = Some((strip, value));
                        None
                    }
                    1 => high.filter(|h| h.0 == strip).and_then(|(_, high)| {
                        let raw = u16::from(high) << 3 | u16::from(value >> 4);
                        let at = f32::from(raw) / 1023.;
                        let tell = self.grips[strip].moved(at, now);
                        tell.then_some(Input::Fader(strip, at))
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
        // What comes now is no part of a gesture that is over.
        self.expire(now, io);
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
    /// Only here does a frame become bytes. So a touch, an answer or another
    /// desk can stop it until then.
    fn leave(&mut self, out: &mut Vec<u8>) {
        if let Some(flight) = self.flight.as_mut().filter(|f| f.due) {
            out.extend(flight.frame());
            (flight.due, flight.left) = (false, true);
        }
    }
    fn returns(&self) -> bool {
        true
    }
    fn tick(&mut self, now: Duration, io: &mut Io) {
        self.expire(now, io);
        if let Some(f) = &mut self.flight {
            if f.due || now.saturating_sub(f.at) < AGAIN {
                return;
            }
            if f.retry == TRIES {
                return self.lose(io);
            }
            f.retry += 1;
            f.at = now;
            f.due = true;
            return;
        }
        // With nothing waiting, `draw` follows and fills the frame.
        if self.link != Link::Up || !self.queue.is_empty() {
            self.pump(now);
        }
        let quiet = now.saturating_sub(self.spoke) >= KEEP_ALIVE;
        if self.link == Link::Up && self.flight.is_none() && quiet {
            self.send(DATA, vec![(None, vec![0])], now);
        }
    }
    fn ready(&self) -> bool {
        self.link == Link::Up && self.flight.is_none() && self.queue.is_empty()
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, _out: &mut Vec<u8>) {
        let mut queue = std::mem::take(&mut self.queue);
        let mut put = |slot, bytes: &[u8]| {
            let mut one = vec![];
            sent.put(slot, bytes, now, &mut one);
            if !one.is_empty() {
                let strip = match slot {
                    Slot::Fader(i) => Some(i as u8),
                    _ => None,
                };
                queue.push_back((strip, one));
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
        self.queue = queue;
        self.pump(now);
    }
}
