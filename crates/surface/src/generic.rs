//! Any other controller, message by message, and MIDI learn.
use crate::{
    Button, Pot, Profile, StripKey,
    codec::{Codec, Face, Holds, Input, Io, MASTER, Sent, Slot, StripFace, travel},
    motor::NEAR,
    wire::{Message, Parser},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const MOST_CONTROLS: usize = 1024;

/// What a control does. Strips count from 1, as printed on hardware.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Fader(u8),
    Master,
    Touch(u8),
    TouchMaster,
    /// A pan knob with ends.
    Pan(u8),
    /// A knob without ends.
    Turn(u8),
    Select(u8),
    Solo(u8),
    Mute(u8),
    Arm(u8),
    Jog,
    Button(Button),
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Note,
    Cc,
    /// High bits on `number`, low bits on `number` + 32.
    Cc14,
    Pitch,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// A position, or a button that sends on and off.
    #[default]
    Absolute,
    /// A button that alternates between two values. Every message is a press.
    Latch,
    /// Clicks added to 64.
    Offset,
    /// Clicks with 64 as the sign of counter-clockwise.
    SignBit,
    /// Clicks in seven-bit two's complement.
    TwosComplement,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub does: Action,
    pub kind: Kind,
    /// From 1 to 16.
    pub channel: u8,
    #[serde(default)]
    pub number: u8,
    #[serde(default)]
    pub mode: Mode,
    /// Send the value back for a light or a motor.
    #[serde(default)]
    pub feedback: bool,
}
impl Control {
    /// The strip it belongs to, counted from 1.
    pub fn strip(&self) -> Option<u8> {
        match self.does {
            Action::Fader(n)
            | Action::Touch(n)
            | Action::Pan(n)
            | Action::Turn(n)
            | Action::Select(n)
            | Action::Solo(n)
            | Action::Mute(n)
            | Action::Arm(n) => Some(n),
            Action::Master | Action::TouchMaster | Action::Jog | Action::Button(_) => None,
        }
    }
    /// Whether both would answer to the same message.
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        let numbers = |c: &Self| match c.kind {
            Kind::Cc14 => [c.number, c.number + 32],
            _ => [c.number; 2],
        };
        let family = |c: &Self| match c.kind {
            Kind::Note => 0,
            Kind::Cc | Kind::Cc14 => 1,
            Kind::Pitch => 2,
        };
        self.channel == other.channel
            && family(self) == family(other)
            && (family(self) == 2 || numbers(self).iter().any(|n| numbers(other).contains(n)))
    }
}
fn is_button(action: Action) -> bool {
    use Action::*;
    !matches!(action, Fader(_) | Master | Pan(_) | Turn(_) | Jog)
}

/// Whether a position is sent back.
fn stands(c: &Control) -> bool {
    c.feedback && matches!(c.does, Action::Fader(_) | Action::Master | Action::Pan(_))
}
/// Whether the action, the message and the mode go together.
fn fits(c: &Control) -> bool {
    match c.does {
        Action::Turn(_) | Action::Jog => {
            c.kind == Kind::Cc && !matches!(c.mode, Mode::Absolute | Mode::Latch)
        }
        Action::Fader(_) | Action::Master | Action::Pan(_) => {
            c.kind != Kind::Note && c.mode == Mode::Absolute
        }
        // A note has a release, which would count as a press.
        Action::Touch(_) | Action::TouchMaster => {
            matches!(c.kind, Kind::Note | Kind::Cc) && c.mode == Mode::Absolute
        }
        _ => match c.mode {
            Mode::Absolute => matches!(c.kind, Kind::Note | Kind::Cc),
            Mode::Latch => c.kind == Kind::Cc,
            _ => false,
        },
    }
}

pub(crate) fn check(controls: &[Control], strips: usize) -> Result<(), String> {
    if controls.len() > MOST_CONTROLS {
        return Err(format!("more than {MOST_CONTROLS} controls"));
    }
    for (i, c) in controls.iter().enumerate() {
        let wrong = if !(1..=16).contains(&c.channel) || c.number > 127 {
            "channel or number out of range"
        } else if c.kind == Kind::Cc14 && c.number > 31 {
            "14-bit controllers use numbers 0 to 31"
        } else if c.strip().is_some_and(|n| n == 0 || usize::from(n) > strips) {
            "there is no such strip"
        } else if !fits(c) {
            "the message or its mode does not suit the control"
        } else if controls[..i].iter().any(|b| b.overlaps(c)) {
            "another control uses the message"
        } else if stands(c) && controls[..i].iter().any(|b| stands(b) && b.does == c.does) {
            "its position is already sent to another control"
        } else {
            continue;
        };
        return Err(format!("control {}: {wrong}", i + 1));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Hand {
    On,
    Off,
    /// A cut message may have ended the touch, or begun it.
    Lost,
    /// A cut message may have ended the touch.
    LostOff,
}
/// Which controls feel a hand on which fader.
#[derive(Default)]
struct Touches {
    sure: Vec<(usize, usize)>,
    unsure: Vec<(usize, usize)>,
}
impl Touches {
    fn held(&self, fader: usize) -> bool {
        self.sure.iter().chain(&self.unsure).any(|t| t.1 == fader)
    }
    fn set(&mut self, source: usize, fader: usize, hand: Hand) -> Option<Input> {
        let this = (source, fader);
        let known = self.sure.contains(&this) || self.unsure.contains(&this);
        self.sure.retain(|t| *t != this);
        self.unsure.retain(|t| *t != this);
        match hand {
            Hand::On => self.sure.push(this),
            // It may be a second hand on a fader that is held already.
            Hand::Lost if known || self.held(fader) => self.unsure.push(this),
            _ if !known => return None,
            Hand::Off => {}
            Hand::Lost | Hand::LostOff => self.unsure.push(this),
        }
        let any = |all: &[(usize, usize)]| all.iter().any(|t| t.1 == fader);
        Some(if any(&self.sure) {
            Input::Touch(fader, true)
        } else if any(&self.unsure) {
            Input::Doubt(fader)
        } else {
            Input::Touch(fader, false)
        })
    }
}

pub(crate) struct Generic {
    controls: Vec<Control>,
    mmc: bool,
    parser: Parser,
    open: bool,
    up: bool,
    /// High halves waiting for their low halves.
    high: Vec<Option<u8>>,
    holds: Holds,
    touches: Touches,
}

fn ticks(mode: Mode, value: i32) -> i32 {
    match mode {
        Mode::Offset => value - 0x40,
        Mode::SignBit if value >= 0x40 => 0x40 - value,
        Mode::TwosComplement if value >= 0x40 => value - 0x80,
        _ => value,
    }
}
/// The transport commands of MIDI Machine Control, to any device number.
fn machine(body: &[u8]) -> Option<Button> {
    let [0x7f, _, 6, command] = body else {
        return None;
    };
    Some(match command {
        1 => Button::Stop,
        2 | 3 => Button::Play,
        4 => Button::Forward,
        5 => Button::Rewind,
        6 => Button::Record,
        _ => return None,
    })
}

/// A press without a release of its own. It adds nothing to a button that is
/// down already.
pub(crate) fn click(holds: &Holds, button: Button, io: &mut Io) {
    if !holds.has(Input::Button(button, false)) {
        let click = [true, false].map(|down| Input::Button(button, down));
        io.inputs.extend(click);
    }
}

impl Generic {
    pub fn new(profile: &Profile) -> Self {
        Self {
            controls: profile.controls.clone(),
            mmc: profile.mmc,
            parser: Parser::default(),
            open: false,
            up: false,
            high: vec![None; profile.controls.len()],
            holds: Holds::default(),
            touches: Touches::default(),
        }
    }
    /// Any message proves that something is there.
    fn up(&mut self, io: &mut Io) {
        if !std::mem::replace(&mut self.up, true) {
            io.inputs.push(Input::Up);
        }
    }
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let (status, a, b) = match message {
            Message::Short(status, a, b) => (status, a, b),
            Message::Sysex(body) => {
                if let Some(button) = machine(body).filter(|_| self.mmc) {
                    self.up(io);
                    click(&self.holds, button, io);
                }
                return;
            }
            Message::Cut(status, first) => {
                let family = |c: &Control| match status & 0xf0 {
                    0x80 | 0x90 => c.kind == Kind::Note,
                    0xb0 => c.kind == Kind::Cc,
                    _ => false,
                };
                let hand = match status & 0xf0 {
                    0x80 => Hand::LostOff,
                    _ => Hand::Lost,
                };
                for (source, c) in self.controls.iter().enumerate() {
                    let here = status & 0xf == c.channel - 1 && family(c);
                    if !here || first.is_some_and(|n| n != c.number) {
                        continue;
                    }
                    match c.does {
                        Action::Touch(n) => {
                            let fader = usize::from(n) - 1;
                            io.inputs.extend(self.touches.set(source, fader, hand));
                        }
                        Action::TouchMaster => {
                            io.inputs.extend(self.touches.set(source, MASTER, hand));
                        }
                        Action::Button(b) => {
                            let end = Input::Button(b, false);
                            if self.holds.set(source, end, false, now) {
                                io.inputs.push(end);
                            }
                        }
                        _ => {}
                    }
                }
                return;
            }
            Message::Reset => {
                self.high.fill(None);
                self.holds.clear();
                self.touches = Touches::default();
                if std::mem::take(&mut self.up) {
                    io.inputs.push(Input::Down);
                }
                return;
            }
        };
        self.up(io);
        for (source, (c, high)) in self.controls.iter().zip(&mut self.high).enumerate() {
            if status & 0xf != c.channel - 1 {
                continue;
            }
            let wide =
                |high: u8, low: u8| f32::from(u16::from(high) << 7 | u16::from(low)) / 16383.;
            let (at, raw) = match (status & 0xf0, c.kind) {
                (0x90, Kind::Note) | (0xb0, Kind::Cc) if a == c.number => (f32::from(b) / 127., b),
                (0x80, Kind::Note) if a == c.number => (0., 0),
                (0xb0, Kind::Cc14) if a == c.number => {
                    *high = Some(b);
                    continue;
                }
                (0xb0, Kind::Cc14) if a == c.number + 32 => match *high {
                    // A small move may repeat only the low half.
                    Some(high) => (wide(high, b), b),
                    None => continue,
                },
                (0xe0, Kind::Pitch) => (wide(b, a), b),
                _ => continue,
            };
            let down = at > 0. || c.mode == Mode::Latch;
            let strip = usize::from(c.strip().unwrap_or(1)) - 1;
            let key = |key| down.then_some(Input::Strip(strip, key));
            let hand = if down { Hand::On } else { Hand::Off };
            let mut hold = |end| self.holds.set(source, end, down, now);
            let input = match c.does {
                Action::Fader(_) => Some(Input::Fader(strip, at)),
                Action::Master => Some(Input::Fader(MASTER, at)),
                Action::Touch(_) => self.touches.set(source, strip, hand),
                Action::TouchMaster => self.touches.set(source, MASTER, hand),
                Action::Pan(_) => Some(Input::Knob(strip, at)),
                Action::Turn(_) => Some(Input::Pot(strip, ticks(c.mode, raw.into()))),
                Action::Jog => Some(Input::Jog(ticks(c.mode, raw.into()))),
                Action::Select(_) => key(StripKey::Select),
                Action::Solo(_) => key(StripKey::Solo),
                Action::Mute(_) => key(StripKey::Mute),
                Action::Arm(_) => key(StripKey::Arm),
                Action::Button(button) if c.mode == Mode::Latch => {
                    click(&self.holds, button, io);
                    None
                }
                Action::Button(button) => {
                    hold(Input::Button(button, false)).then_some(Input::Button(button, down))
                }
            };
            io.inputs.extend(input);
        }
    }
}

impl Codec for Generic {
    fn open(&mut self, _: Duration, io: &mut Io) {
        self.close();
        self.open = true;
        io.inputs.push(Input::Assumed);
    }
    fn close(&mut self) {
        self.parser = Parser::default();
        self.high.fill(None);
        self.holds.clear();
        self.touches = Touches::default();
        (self.open, self.up) = (false, false);
    }
    fn receive(&mut self, bytes: &[u8], now: Duration, io: &mut Io) {
        let mut parser = std::mem::take(&mut self.parser);
        for b in bytes {
            parser.feed(*b, &mut |m| self.message(m, now, io));
        }
        self.parser = parser;
    }
    fn tick(&mut self, _: Duration, _: &mut Io) {}
    fn ready(&self) -> bool {
        self.open
    }
    fn feels(&self, fader: usize) -> bool {
        let touch = |c: &Control| match c.does {
            Action::Touch(n) => usize::from(n) == fader + 1,
            Action::TouchMaster => fader == MASTER,
            _ => false,
        };
        self.controls.iter().any(touch)
    }
    fn drives(&self, slot: Slot) -> bool {
        let driven = |c: &Control| match (c.does, slot) {
            (Action::Fader(n), Slot::Fader(i)) | (Action::Pan(n), Slot::Ring(i)) => {
                usize::from(n) == i + 1
            }
            (Action::Master, Slot::Fader(i)) => i == MASTER,
            _ => false,
        };
        self.controls.iter().any(|c| c.feedback && driven(c))
    }
    fn repeats(&self, slot: Slot, at: f32) -> (f32, f32) {
        let same = |c: &&Control| {
            let this = match c.does {
                Action::Fader(n) => slot == Slot::Fader(usize::from(n) - 1),
                Action::Master => slot == Slot::Fader(MASTER),
                Action::Pan(n) => slot == Slot::Ring(usize::from(n) - 1),
                _ => false,
            };
            c.feedback && this
        };
        let kind = self.controls.iter().find(same).map(|c| c.kind);
        let steps = match kind {
            Some(Kind::Cc14 | Kind::Pitch) => 16383.,
            _ => 127.,
        };
        let motor = matches!(slot, Slot::Fader(_));
        let near = if motor { NEAR } else { 0.4 / steps };
        ((at.clamp(0., 1.) * steps).round() / steps, near)
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        for (i, c) in self.controls.iter().enumerate().filter(|(_, c)| c.feedback) {
            let strip = &face.strips[usize::from(c.strip().unwrap_or(1)) - 1];
            let lit = |on: bool| Some(f32::from(u8::from(on)));
            let pan = |s: &StripFace| match s.pot {
                Pot::Pan(at) if !s.turning => Some((at + 1.) / 2.),
                _ => None,
            };
            // Faders keep their own slots, which a release clears.
            let (slot, at) = match c.does {
                Action::Fader(n) => (Slot::Fader(usize::from(n) - 1), strip.fader),
                Action::Master => (Slot::Fader(MASTER), face.master),
                Action::Pan(n) => (Slot::Ring(usize::from(n) - 1), pan(strip)),
                Action::Select(_) => (Slot::Control(i), lit(strip.select)),
                Action::Solo(_) => (Slot::Control(i), lit(strip.solo)),
                Action::Mute(_) => (Slot::Control(i), lit(strip.mute)),
                Action::Arm(_) => (Slot::Control(i), lit(strip.arm)),
                Action::Button(button) => (Slot::Control(i), lit((face.lit)(button))),
                Action::Touch(_) | Action::TouchMaster | Action::Turn(_) | Action::Jog => {
                    continue;
                }
            };
            let Some(at) = at else { continue };
            let channel = c.channel - 1;
            let short = (at.clamp(0., 1.) * 127.).round() as u8;
            let [high, low] = travel(at);
            let bytes: &[u8] = match c.kind {
                Kind::Note => &[0x90 | channel, c.number, short],
                Kind::Cc => &[0xb0 | channel, c.number, short],
                Kind::Cc14 => {
                    let cc = 0xb0 | channel;
                    &[cc, c.number, high, cc, c.number + 32, low]
                }
                Kind::Pitch => &[0xe0 | channel, low, high],
            };
            sent.put(slot, bytes, now, out);
        }
    }
}

/// Watches what a control sends while the user moves it.
#[derive(Default)]
pub struct Learn {
    parser: Parser,
    /// Status and number, and how often each was seen.
    seen: Vec<((u8, u8), usize)>,
    /// The values of controllers by the same.
    values: Vec<((u8, u8), u8)>,
    last: Option<Control>,
}
/// How a knob counts that has sent these, if that is certain. Small steps around 64 can be
/// of a knob with ends as well, and so can steps one way only.
fn counts(values: &[u8]) -> Option<Mode> {
    let any = |range: std::ops::RangeInclusive<u8>| values.iter().any(|v| range.contains(v));
    let (up, sign, down) = (any(1..=15), any(65..=79), any(113..=127));
    let steps = |v: &u8| matches!(v, 1..=15 | 49..=79 | 113..=127);
    if values.len() < 3 {
        None
    } else if !values.iter().all(steps) {
        Some(Mode::Absolute)
    } else if up && down && !any(49..=79) {
        Some(Mode::TwosComplement)
    } else if up && sign && !down && !any(49..=64) {
        Some(Mode::SignBit)
    } else {
        None
    }
}
impl Learn {
    pub fn feed(&mut self, bytes: &[u8]) {
        for b in bytes {
            let (seen, values, last) = (&mut self.seen, &mut self.values, &mut self.last);
            self.parser.feed(*b, &mut |message| {
                let (what, kind) = match message {
                    Message::Short(s @ 0x90..=0x9f, n, 1..) => ((s, n), Kind::Note),
                    Message::Short(s @ 0xb0..=0xbf, n, v) => {
                        if values.len() < 4096 {
                            values.push(((s, n), v));
                        }
                        ((s, n), Kind::Cc)
                    }
                    Message::Short(s @ 0xe0..=0xef, ..) => ((s, 0), Kind::Pitch),
                    _ => return,
                };
                *last = Some(Control {
                    does: Action::Button(Button::Nothing),
                    kind,
                    channel: (what.0 & 0xf) + 1,
                    number: what.1,
                    mode: Mode::Absolute,
                    feedback: false,
                });
                if let Some((_, times)) = seen.iter_mut().find(|(w, _)| *w == what) {
                    *times += 1;
                } else if seen.len() < 512 {
                    seen.push((what, 1));
                }
            });
        }
    }
    /// The last message, whatever it is good for.
    pub fn last(&self) -> Option<Control> {
        self.last
    }
    /// How often this one was moved.
    pub fn moves(&self, control: &Control) -> usize {
        let status = match control.kind {
            Kind::Note => 0x90,
            Kind::Cc | Kind::Cc14 => 0xb0,
            Kind::Pitch => 0xe0,
        } | (control.channel - 1);
        let low = control.number + 32;
        let own = |(s, n): (u8, u8)| {
            s == status && (n == control.number || control.kind == Kind::Cc14 && n == low)
        };
        let own = self.seen.iter().filter(|(what, _)| own(*what));
        own.map(|s| s.1).sum()
    }
    /// How a knob counts, if that is certain. Otherwise the user has to say it.
    pub fn guess(&self, knob: &Control) -> Option<Mode> {
        if knob.kind != Kind::Cc {
            return Some(Mode::Absolute);
        }
        let what = (0xb0 | (knob.channel - 1), knob.number);
        let own = self.values.iter().filter(|(w, _)| *w == what);
        counts(&own.map(|(_, v)| *v).collect::<Vec<_>>())
    }
    /// The likeliest message, or nothing before a control was moved. A touch
    /// note does not hide a fader's moves. The user has to say how a knob
    /// without ends counts, since the ways look alike.
    pub fn finish(&self, does: Action, mode: Mode) -> Option<Control> {
        let button = is_button(does);
        let times = |what| self.seen.iter().find(|(w, _)| *w == what).map(|s| s.1);
        let rank =
            |((status, _), times): &((u8, u8), usize)| ((status & 0xf0 == 0x90) == button, *times);
        // The first one moved wins a draw.
        let control = |status: u8, kind, number| Control {
            does,
            kind,
            channel: (status & 0xf) + 1,
            number,
            mode,
            feedback: false,
        };
        let suits = |s: &&((u8, u8), usize)| {
            let kind = match s.0.0 & 0xf0 {
                0x90 => Kind::Note,
                0xe0 => Kind::Pitch,
                _ => Kind::Cc,
            };
            fits(&control(s.0.0, kind, 0))
        };
        let best = self
            .seen
            .iter()
            .rev()
            .filter(suits)
            .max_by_key(|s| rank(s))?;
        let (status, number) = best.0;
        let half = !button && mode == Mode::Absolute;
        let (kind, number) = match status & 0xf0 {
            0x90 => (Kind::Note, number),
            0xe0 => (Kind::Pitch, 0),
            _ if half && number < 32 && times((status, number + 32)).is_some() => {
                (Kind::Cc14, number)
            }
            _ if half && (32..64).contains(&number) && times((status, number - 32)).is_some() => {
                (Kind::Cc14, number - 32)
            }
            _ => (Kind::Cc, number),
        };
        Some(control(status, kind, number))
    }
}
