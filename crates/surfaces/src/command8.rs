//! Digidesign Command|8 over its own USB MIDI port.
//!
//! Written from the message tables in command8-cpp, docs/PROTOCOL.md, which were
//! captured from the hardware. That project is GPL-3.0-or-later. No code was copied.
//! Current Linux kernels need its quirk before the input port appears.
use crate::{
    Button, Codec, Input, Key, Layout, Light, Output,
    midi::{Every, Msg, Parser, ascii, sysex, unit},
};
use std::time::Duration;

const PING: Duration = Duration::from_secs(4);
/// Every ping is echoed. Three missed ones mean the unit has gone.
const LOST: Duration = Duration::from_secs(13);
const HEADER: [u8; 2] = [0x13, 1];

/// Note, bank and neutral button.
const BUTTONS: [(u8, u8, Button); 30] = [
    (0, 10, Button::Pan),
    (1, 10, Button::Send),
    (2, 10, Button::Plugin),
    (8, 10, Button::Shift),
    (9, 10, Button::Option),
    (10, 10, Button::Control),
    (11, 10, Button::Command),
    (0, 11, Button::Eq),
    (1, 11, Button::Dynamics),
    (7, 11, Button::Cancel),
    (0, 12, Button::Enter),
    (1, 12, Button::Undo),
    (0, 13, Button::Flip),
    (2, 13, Button::Other(13 << 4 | 2)),
    (3, 13, Button::Nudge),
    (4, 13, Button::Zoom),
    (5, 13, Button::Left),
    (6, 13, Button::Right),
    (7, 13, Button::Up),
    (8, 13, Button::Down),
    (1, 14, Button::MixWindow),
    (2, 14, Button::EditWindow),
    (3, 14, Button::Loop),
    (4, 14, Button::LoopRecord),
    (5, 14, Button::Punch),
    (6, 14, Button::Start),
    (7, 14, Button::Rewind),
    (8, 14, Button::Forward),
    (9, 14, Button::Stop),
    (10, 14, Button::Play),
];
const RECORD: (u8, u8) = (11, 14);
const MARKER: (u8, u8) = (12, 14);
const BANK: Button = Button::Other(13 << 4 | 2);

#[derive(Clone, Copy, Eq, PartialEq)]
enum Arrows {
    Bank,
    Nudge,
    Zoom,
}

pub struct Command8 {
    parser: Parser,
    ping: Every,
    heard: Duration,
    online: bool,
    arrows: Arrows,
    /// What a held left or right key was when it went down.
    held: [Option<Button>; 2],
}

impl Default for Command8 {
    fn default() -> Self {
        Self {
            parser: Parser::default(),
            ping: Every::default(),
            heard: Duration::ZERO,
            online: false,
            arrows: Arrows::Bank,
            held: [None; 2],
        }
    }
}

fn button(note: u8, bank: u8) -> Option<Button> {
    match (note, bank) {
        RECORD => Some(Button::Record),
        MARKER => Some(Button::Marker),
        (_, 10..=14) => Some(
            BUTTONS
                .iter()
                .find(|b| (b.0, b.1) == (note, bank))
                .map_or(Button::Other(u16::from(bank) << 4 | u16::from(note)), |b| {
                    b.2
                }),
        ),
        _ => None,
    }
}

fn place(button: Button) -> Option<(u8, u8)> {
    match button {
        Button::Record => Some(RECORD),
        Button::Marker => Some(MARKER),
        Button::Other(n) if (160..240).contains(&n) => Some(((n & 15) as u8, (n >> 4) as u8)),
        _ => BUTTONS
            .iter()
            .find(|b| b.2 == button)
            .map(|b| (b.0, b.1)),
    }
}

fn lamp(note: u8, id: u8, light: Light) -> Vec<u8> {
    vec![0x90, note, id | if light == Light::Off { 0 } else { 0x40 }]
}

impl Command8 {
    pub fn new() -> Self {
        Self::default()
    }

    fn arrow_lamps(&self, out: &mut Vec<Vec<u8>>) {
        for (note, mode) in [(2, Arrows::Bank), (3, Arrows::Nudge), (4, Arrows::Zoom)] {
            out.push(lamp(note, 13, (mode == self.arrows).into()));
        }
    }

    /// The printed manual gives the arrows three jobs, chosen by three lit switches.
    fn press(&mut self, button: Button, on: bool, input: &mut Vec<Input>, out: &mut Vec<Vec<u8>>) {
        let mode = match button {
            BANK => Some(Arrows::Bank),
            Button::Nudge => Some(Arrows::Nudge),
            Button::Zoom => Some(Arrows::Zoom),
            _ => None,
        };
        if let Some(mode) = mode {
            if on {
                self.arrows = mode;
                self.arrow_lamps(out);
            }
            return;
        }
        let button = match button {
            Button::Left | Button::Right => {
                let right = button == Button::Right;
                let held = &mut self.held[usize::from(right)];
                let now = match (self.arrows, right) {
                    (Arrows::Bank, false) => Button::BankLeft,
                    (Arrows::Bank, true) => Button::BankRight,
                    (Arrows::Nudge, false) => Button::ChannelLeft,
                    (Arrows::Nudge, true) => Button::ChannelRight,
                    (Arrows::Zoom, _) => button,
                };
                if on {
                    *held = Some(now);
                    now
                } else {
                    held.take().unwrap_or(now)
                }
            }
            _ => button,
        };
        input.push(Input::Button { button, on });
    }
}

impl Codec for Command8 {
    fn layout(&self) -> Layout {
        Layout {
            strips: 8,
            motor: true,
            touch: true,
            ..Layout::default()
        }
    }

    fn connect(&mut self, _now: Duration, _input: &mut Vec<Input>, _out: &mut Vec<Vec<u8>>) {
        *self = Self::default();
    }

    fn receive(
        &mut self,
        bytes: &[u8],
        now: Duration,
        input: &mut Vec<Input>,
        out: &mut Vec<Vec<u8>>,
    ) {
        let mut parser = std::mem::take(&mut self.parser);
        parser.feed(bytes, |m| match m {
            Msg::Short(0x90, 0, 0x7f) => {
                // Never answered here. An answer would be echoed for ever.
                self.heard = now;
                if !std::mem::replace(&mut self.online, true) {
                    input.push(Input::Online);
                    self.arrow_lamps(out);
                }
            }
            Msg::Short(0x90, note, v) => {
                let (on, id) = (v & 0x40 != 0, v & 0x3f);
                let key = match (note, id) {
                    (0, 0..=7) => Key::Select,
                    (2, 0..=7) => Key::Solo,
                    (3, 0..=7) => Key::Mute,
                    (5, 0..=7) => return input.push(Input::Touch { strip: id, on }),
                    _ => {
                        if let Some(button) = button(note, id) {
                            self.press(button, on, input, out);
                        }
                        return;
                    }
                };
                input.push(Input::Key { strip: id, key, on });
            }
            Msg::Short(0xb0, c @ 0..=0x3f, v) => input.push(Input::Fader {
                strip: c & 7,
                value: f32::from(u16::from(v) << 3 | u16::from(c >> 3)) / 1023.,
            }),
            Msg::Short(0xb0, c @ 0x40..=0x47, v) => input.push(Input::Encoder {
                strip: c & 7,
                delta: i32::from(v) - 0x40,
            }),
            _ => {}
        });
        self.parser = parser;
    }

    fn send(&mut self, output: &Output, out: &mut Vec<Vec<u8>>) {
        match *output {
            Output::Fader { strip, value } if strip < 8 => {
                out.push(vec![0xb0, strip, (unit(value) * 127.).round() as u8]);
            }
            Output::Ring { strip, value } if strip < 8 => {
                // One bit per lamp, eleven lamps, split over two data bytes.
                let bits = value.map_or(0, |v| 1u16 << (unit(v) * 10.).round() as u16);
                let place = strip | ((bits >> 7) << 3) as u8;
                out.push(sysex(&HEADER, [0, place, (bits & 0x7f) as u8]));
            }
            Output::Key { strip, key, light } if strip < 8 => {
                // Select reads on note 0 and lights on note 1.
                let note = match key {
                    Key::Select => 1,
                    Key::Solo => 2,
                    Key::Mute => 3,
                    Key::Arm => 4,
                    Key::Encoder => return,
                };
                out.push(lamp(note, strip, light));
            }
            Output::Button { button, light }
                if ![BANK, Button::Nudge, Button::Zoom].contains(&button) =>
            {
                out.extend(place(button).map(|(note, bank)| lamp(note, bank, light)));
            }
            Output::Text { strip, row, text } if strip < 8 && row < 2 => {
                let cell = strip | if row == 0 { 0x10 } else { 0 };
                let body = [0x40, cell, 0x7f, 0].into_iter().chain(ascii(text, 7));
                out.push(sysex(&HEADER, body));
            }
            Output::Meter { strip, level } if strip < 8 => {
                // The capture notes give lamps, not levels. Ours: -50, -30, -14, -8, -2, 0.
                let db = level[0].max(level[1]);
                let rows = [-50., -30., -14., -8., -2., 0.]
                    .iter()
                    .filter(|&&t| db >= t)
                    .count();
                let bits = ((1u8 << rows) - 1) << (6 - rows);
                out.push(vec![0x90, 0x40 | bits, strip]);
            }
            _ => {}
        }
    }

    fn tick(&mut self, now: Duration, input: &mut Vec<Input>, out: &mut Vec<Vec<u8>>) {
        if self.online && now.saturating_sub(self.heard) > LOST {
            self.online = false;
            self.held = [None; 2];
            input.push(Input::Offline);
        }
        if self.ping.due(now, PING) {
            out.push(vec![0x90, 0, 0x7f]);
        }
    }
}
