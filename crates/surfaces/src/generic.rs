//! Any other controller, from an editable profile, and MIDI learn.
//!
//! A profile is JSON with a schema number and strict fields. Learned mappings are
//! written in the same form. The profiles in `profiles/` follow printed manuals.
use crate::{
    Button, Codec, Input, Key, Layout, Light, Output, Result,
    midi::{Msg, Parser, unit},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const SCHEMA: u32 = 1;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_CONTROLS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema: u32,
    pub name: String,
    /// Evidence, never a promise.
    pub status: Status,
    pub strips: u8,
    /// Set only when the faders move by themselves.
    #[serde(default)]
    pub motor: bool,
    /// Accept MIDI Machine Control transport messages.
    #[serde(default)]
    pub mmc: bool,
    pub controls: Vec<Control>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Untested,
    Documented,
    Qualified,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub action: Action,
    pub message: Message,
    /// Values sent back for lamps and motors. Off unless the manual documents it.
    #[serde(default)]
    pub feedback: bool,
}

/// Strips count from 1, as printed on hardware.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Fader(u8),
    Master,
    Touch(u8),
    Pan(u8),
    Encoder(u8),
    Select(u8),
    Solo(u8),
    Mute(u8),
    Arm(u8),
    Jog,
    Button(Button),
}

/// Channels count from 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub kind: Kind,
    pub channel: u8,
    #[serde(default)]
    pub number: u8,
    #[serde(default)]
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Note,
    Cc,
    /// High bits on `number`, low bits on `number + 32`.
    Cc14,
    Pitch,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Position, or a button that sends on and off.
    #[default]
    Absolute,
    /// A button that alternates between two values. Every message is one press.
    Latch,
    /// Turns as 40h plus or minus the ticks.
    Offset,
    /// Turns with bit 6 as the direction.
    SignBit,
    /// Turns as seven-bit two's complement.
    TwosComplement,
}

impl Profile {
    pub fn new(name: impl Into<String>, strips: u8) -> Self {
        Self {
            schema: SCHEMA,
            name: name.into(),
            status: Status::Untested,
            strips,
            motor: false,
            mmc: false,
            controls: Vec::new(),
        }
    }

    pub fn from_json(text: &str) -> Result<Self> {
        if text.len() > MAX_BYTES {
            return Err("surface profile too large".into());
        }
        let profile: Self = serde_json::from_str(text)?;
        profile.validate()?;
        Ok(profile)
    }

    pub fn to_json(&self) -> Result<String> {
        self.validate()?;
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Replaces whatever used this action or this message.
    pub fn set(&mut self, control: Control) {
        self.controls
            .retain(|c| c.action != control.action && !c.message.overlaps(&control.message));
        self.controls.push(control);
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA {
            return Err(format!("unsupported surface profile schema {}", self.schema).into());
        }
        if !(1..=64).contains(&self.strips) || self.controls.len() > MAX_CONTROLS {
            return Err("a surface profile needs 1 to 64 strips and at most 4096 controls".into());
        }
        for (i, c) in self.controls.iter().enumerate() {
            let m = c.message;
            let bad = |why: &str| Err(format!("control {} {:?}: {why}", i + 1, c.action).into());
            if !(1..=16).contains(&m.channel) || m.number > 127 {
                return bad("channel or number out of range");
            }
            if m.kind == Kind::Cc14 && m.number > 31 {
                return bad("14-bit controllers use numbers 0 to 31");
            }
            if m.kind == Kind::Pitch && m.number != 0 {
                return bad("pitch bend has no number");
            }
            let strip = match c.action {
                Action::Fader(n)
                | Action::Touch(n)
                | Action::Pan(n)
                | Action::Encoder(n)
                | Action::Select(n)
                | Action::Solo(n)
                | Action::Mute(n)
                | Action::Arm(n) => n,
                _ => 1,
            };
            if strip == 0 || strip > self.strips {
                return bad("no such strip");
            }
            let turns = matches!(c.action, Action::Encoder(_) | Action::Jog);
            let fits = match m.mode {
                Mode::Absolute => !turns,
                Mode::Latch => !turns && m.kind != Kind::Pitch && c.button(),
                _ => turns && m.kind == Kind::Cc,
            };
            if !fits {
                return bad("mode does not suit this control");
            }
            if self.controls[..i].iter().any(|p| p.message.overlaps(&m)) {
                return bad("message already used");
            }
        }
        Ok(())
    }
}

impl Control {
    fn button(&self) -> bool {
        !matches!(
            self.action,
            Action::Fader(_) | Action::Master | Action::Pan(_) | Action::Encoder(_) | Action::Jog
        )
    }
}

impl Message {
    fn overlaps(&self, other: &Self) -> bool {
        let uses = |m: &Self, cc: u8| match m.kind {
            Kind::Cc => m.number == cc,
            Kind::Cc14 => m.number == cc || m.number + 32 == cc,
            _ => false,
        };
        self.channel == other.channel
            && match other.kind {
                Kind::Cc => uses(self, other.number),
                Kind::Cc14 => uses(self, other.number) || uses(self, other.number + 32),
                kind => self.kind == kind && self.number == other.number,
            }
    }
}

/// Stand-alone MIDI modes of consoles whose native protocol is not documented, or
/// needs a driver this system lacks.
pub fn builtin() -> Vec<Profile> {
    [
        include_str!("../profiles/digidesign-003.json"),
        include_str!("../profiles/command8-standalone.json"),
    ]
    .iter()
    .filter_map(|text| Profile::from_json(text).ok())
    .collect()
}

pub struct Generic {
    profile: Profile,
    parser: Parser,
    /// High bits waiting for their low half.
    high: Vec<Option<u8>>,
}

impl Generic {
    pub fn new(profile: Profile) -> Result<Self> {
        profile.validate()?;
        Ok(Self {
            high: vec![None; profile.controls.len()],
            profile,
            parser: Parser::default(),
        })
    }
}

/// Raw value and the largest value of its kind.
fn emit(action: Action, mode: Mode, value: u16, top: u16, strips: u8, input: &mut Vec<Input>) {
    let position = unit(f32::from(value) / f32::from(top));
    let v = i32::from(value);
    let delta = match mode {
        Mode::Offset => v - 0x40,
        Mode::SignBit if v >= 0x40 => 0x40 - v,
        Mode::TwosComplement if v >= 0x40 => v - 0x80,
        _ => v,
    };
    let mut press = |make: &dyn Fn(bool) -> Input| {
        if mode == Mode::Latch {
            input.extend([make(true), make(false)]);
        } else {
            input.push(make(value > 0));
        }
    };
    let mut key = |strip: u8, key: Key| {
        press(&|on| Input::Key {
            strip: strip - 1,
            key,
            on,
        })
    };
    match action {
        Action::Select(n) => key(n, Key::Select),
        Action::Solo(n) => key(n, Key::Solo),
        Action::Mute(n) => key(n, Key::Mute),
        Action::Arm(n) => key(n, Key::Arm),
        Action::Touch(n) => press(&|on| Input::Touch { strip: n - 1, on }),
        Action::Button(button) => press(&|on| Input::Button { button, on }),
        Action::Fader(n) => input.push(Input::Fader {
            strip: n - 1,
            value: position,
        }),
        Action::Master => input.push(Input::Fader {
            strip: strips,
            value: position,
        }),
        Action::Pan(n) => input.push(Input::Knob {
            strip: n - 1,
            value: position,
        }),
        Action::Encoder(n) => input.push(Input::Encoder {
            strip: n - 1,
            delta,
        }),
        Action::Jog => input.push(Input::Jog { delta }),
    }
}

/// Transport commands from the MIDI Machine Control specification.
fn mmc(body: &[u8]) -> Option<Button> {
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

impl Codec for Generic {
    fn layout(&self) -> Layout {
        let has = |f: fn(&Action) -> bool| self.profile.controls.iter().any(|c| f(&c.action));
        Layout {
            strips: self.profile.strips,
            master: has(|a| matches!(a, Action::Master)),
            motor: self.profile.motor,
            touch: has(|a| matches!(a, Action::Touch(_))),
            ..Layout::default()
        }
    }

    fn connect(&mut self, _now: Duration, input: &mut Vec<Input>, _out: &mut Vec<Vec<u8>>) {
        self.parser = Parser::default();
        self.high.fill(None);
        input.push(Input::Online);
    }

    fn receive(
        &mut self,
        bytes: &[u8],
        _now: Duration,
        input: &mut Vec<Input>,
        _out: &mut Vec<Vec<u8>>,
    ) {
        let Self {
            profile,
            parser,
            high,
        } = self;
        parser.feed(bytes, |m| {
            let (status, a, b) = match m {
                Msg::Short(s, a, b) => (s, a, b),
                Msg::SysEx(body) if profile.mmc => {
                    if let Some(button) = mmc(body) {
                        input.extend([true, false].map(|on| Input::Button { button, on }));
                    }
                    return;
                }
                _ => return,
            };
            for (c, high) in profile.controls.iter().zip(high) {
                let m = c.message;
                if status & 15 != m.channel - 1 {
                    continue;
                }
                let (value, top) = match (status & 0xf0, m.kind) {
                    (0x90, Kind::Note) if a == m.number => (b.into(), 127),
                    (0x80, Kind::Note) if a == m.number => (0, 127),
                    (0xb0, Kind::Cc) if a == m.number => (b.into(), 127),
                    (0xb0, Kind::Cc14) if a == m.number => {
                        *high = Some(b);
                        continue;
                    }
                    (0xb0, Kind::Cc14) if a == m.number + 32 => {
                        // Controllers may repeat only the low half.
                        let Some(hi) = *high else { continue };
                        (u16::from(hi) << 7 | u16::from(b), 0x3fff)
                    }
                    (0xe0, Kind::Pitch) => (u16::from(b) << 7 | u16::from(a), 0x3fff),
                    _ => continue,
                };
                emit(c.action, m.mode, value, top, profile.strips, input);
            }
        });
    }

    fn send(&mut self, output: &Output, out: &mut Vec<Vec<u8>>) {
        let (action, value) = match *output {
            Output::Fader { strip, value } if strip == self.profile.strips => {
                (Action::Master, value)
            }
            Output::Fader { strip, value } => (Action::Fader(strip + 1), value),
            Output::Ring { strip, value } => (Action::Pan(strip + 1), value.unwrap_or(0.)),
            Output::Key { strip, key, light } => (
                match key {
                    Key::Select => Action::Select(strip + 1),
                    Key::Solo => Action::Solo(strip + 1),
                    Key::Mute => Action::Mute(strip + 1),
                    Key::Arm => Action::Arm(strip + 1),
                    Key::Encoder => return,
                },
                f32::from(light != Light::Off),
            ),
            Output::Button { button, light } => {
                (Action::Button(button), f32::from(light != Light::Off))
            }
            _ => return,
        };
        for c in &self.profile.controls {
            if c.action != action || !c.feedback {
                continue;
            }
            let m = c.message;
            let channel = m.channel - 1;
            let wide = (unit(value) * 16383.).round() as u16;
            let (hi, lo) = ((wide >> 7) as u8, (wide & 127) as u8);
            let short = (unit(value) * 127.).round() as u8;
            match m.kind {
                Kind::Note => out.push(vec![0x90 | channel, m.number, short]),
                Kind::Cc => out.push(vec![0xb0 | channel, m.number, short]),
                Kind::Cc14 => out.extend([
                    vec![0xb0 | channel, m.number, hi],
                    vec![0xb0 | channel, m.number + 32, lo],
                ]),
                Kind::Pitch => out.push(vec![0xe0 | channel, lo, hi]),
            }
        }
    }
}

/// Collects what one control sends while the user moves it.
#[derive(Default)]
pub struct Learn {
    parser: Parser,
    seen: Vec<(u8, u8)>,
}

impl Learn {
    pub fn feed(&mut self, bytes: &[u8]) {
        let seen = &mut self.seen;
        self.parser.feed(bytes, |m| {
            let item = match m {
                Msg::Short(s @ 0x90..=0x9f, n, v) if v > 0 => (s, n),
                Msg::Short(s @ 0xb0..=0xbf, n, _) => (s, n),
                Msg::Short(s @ 0xe0..=0xef, ..) => (s, 0),
                _ => return,
            };
            if seen.len() < 512 {
                seen.push(item);
            }
        });
    }

    /// The likeliest message for this action. A fader's touch note does not hide its
    /// moves. Turn encodings look alike, so the user states the mode.
    pub fn finish(&self, action: Action, mode: Mode) -> Option<Control> {
        let button = Control {
            action,
            message: Message {
                kind: Kind::Cc,
                channel: 1,
                number: 0,
                mode,
            },
            feedback: false,
        }
        .button();
        let count = |item: (u8, u8)| self.seen.iter().filter(|&&s| s == item).count();
        let rank = |&&(status, number): &&(u8, u8)| {
            let note = status & 0xf0 == 0x90;
            (note == button, count((status, number)))
        };
        // Strictly greater keeps the first control moved when two tie.
        let mut best = self.seen.first()?;
        for item in &self.seen {
            if rank(&item) > rank(&best) {
                best = item;
            }
        }
        let &(status, number) = best;
        let (kind, number) = match status & 0xf0 {
            0x90 => (Kind::Note, number),
            0xe0 => (Kind::Pitch, 0),
            _ if !button && number < 32 && count((status, number + 32)) > 0 => (Kind::Cc14, number),
            _ if !button && (32..64).contains(&number) && count((status, number - 32)) > 0 => {
                (Kind::Cc14, number - 32)
            }
            _ => (Kind::Cc, number),
        };
        Some(Control {
            action,
            message: Message {
                kind,
                channel: (status & 15) + 1,
                number,
                mode,
            },
            feedback: false,
        })
    }
}
