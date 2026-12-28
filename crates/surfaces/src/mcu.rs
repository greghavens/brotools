//! Mackie Control and Logic Control, with extenders.
//!
//! Source: Emagic/Mackie, Logic Control User's Manual, appendices B and C, firmware
//! 1.0. It documents model numbers 10 and 11. Mackie Control uses 14 and 15 with the
//! same messages, as reported by users. The number is taken from the unit when it
//! announces itself. Avid S1, S3, Dock and Artist units arrive here through Avid's
//! EuControl, which presents them as Mackie Control ports.
use crate::{
    Button, Codec, Input, Key, Layout, Light, Output,
    midi::{Msg, Parser, ascii, steps, sysex, unit},
};
use std::time::Duration;

/// Ten significant bits out of fourteen.
const TOP: f32 = 0x3ff0 as f32;
const MASTER: u8 = 8;

const BUTTONS: [(u8, Button); 54] = [
    (0x28, Button::Track),
    (0x29, Button::Send),
    (0x2a, Button::Pan),
    (0x2b, Button::Plugin),
    (0x2c, Button::Eq),
    (0x2d, Button::Instrument),
    (0x2e, Button::BankLeft),
    (0x2f, Button::BankRight),
    (0x30, Button::ChannelLeft),
    (0x31, Button::ChannelRight),
    (0x32, Button::Flip),
    (0x36, Button::Function(1)),
    (0x37, Button::Function(2)),
    (0x38, Button::Function(3)),
    (0x39, Button::Function(4)),
    (0x3a, Button::Function(5)),
    (0x3b, Button::Function(6)),
    (0x3c, Button::Function(7)),
    (0x3d, Button::Function(8)),
    (0x46, Button::Shift),
    (0x47, Button::Option),
    (0x48, Button::Control),
    (0x49, Button::Command),
    (0x4a, Button::Read),
    (0x4b, Button::Write),
    (0x4c, Button::Trim),
    (0x4d, Button::Touch),
    (0x4e, Button::Latch),
    (0x4f, Button::Group),
    (0x50, Button::Save),
    (0x51, Button::Undo),
    (0x52, Button::Cancel),
    (0x53, Button::Enter),
    (0x54, Button::Marker),
    (0x55, Button::Nudge),
    (0x56, Button::Loop),
    (0x57, Button::Punch),
    (0x59, Button::Click),
    (0x5b, Button::Rewind),
    (0x5c, Button::Forward),
    (0x5d, Button::Stop),
    (0x5e, Button::Play),
    (0x5f, Button::Record),
    (0x60, Button::Up),
    (0x61, Button::Down),
    (0x62, Button::Left),
    (0x63, Button::Right),
    (0x64, Button::Zoom),
    (0x65, Button::Scrub),
    (0x66, Button::Footswitch(1)),
    (0x67, Button::Footswitch(2)),
    (0x71, Button::Timecode),
    (0x72, Button::Beats),
    (0x73, Button::AnySolo),
];

/// Global view, name/value, SMPTE/beats, replace and solo.
fn unnamed(note: u8) -> bool {
    matches!(note, 0x33..=0x35 | 0x3e..=0x45 | 0x58 | 0x5a)
}

fn button(note: u8) -> Option<Button> {
    BUTTONS
        .iter()
        .find(|b| b.0 == note)
        .map(|b| b.1)
        .or(unnamed(note).then_some(Button::Other(note.into())))
}

fn note(button: Button) -> Option<u8> {
    match button {
        Button::Other(n) => u8::try_from(n).ok().filter(|&n| unnamed(n)),
        _ => BUTTONS.iter().find(|b| b.1 == button).map(|b| b.0),
    }
}

/// Bit 6 is the direction, set for counter-clockwise.
fn ticks(value: u8) -> i32 {
    let n = i32::from(value & 0x3f);
    if value & 0x40 == 0 { n } else { -n }
}

pub struct Mcu {
    model: u8,
    extender: bool,
    parser: Parser,
    digits: [u8; 10],
    over: u8,
}

impl Mcu {
    pub fn main() -> Self {
        Self::new(0x14, false)
    }

    pub fn extender() -> Self {
        Self::new(0x15, true)
    }

    fn new(model: u8, extender: bool) -> Self {
        Self {
            model,
            extender,
            parser: Parser::default(),
            digits: [b' '; 10],
            over: 0,
        }
    }

    fn message(&self, body: impl IntoIterator<Item = u8>) -> Vec<u8> {
        sysex(&[0, 0, 0x66, self.model], body)
    }

    fn reset(&mut self) {
        self.digits = [b' '; 10];
        self.over = 0;
    }

    fn sysex(&mut self, body: &[u8], input: &mut Vec<Input>, out: &mut Vec<Vec<u8>>) {
        let [0, 0, 0x66, model @ (0x10 | 0x11 | 0x14 | 0x15), rest @ ..] = body else {
            return;
        };
        self.model = *model;
        match rest {
            // Only a Logic Control waits for an answer to its challenge.
            [1, id @ ..] if id.len() == 11 && *model < 0x14 => {
                let mut reply = vec![2];
                reply.extend_from_slice(&id[..7]);
                reply.extend(response([id[7], id[8], id[9], id[10]]));
                out.push(self.message(reply));
            }
            [1, ..] | [3, ..] => {
                self.reset();
                input.push(Input::Online);
            }
            _ => {}
        }
    }
}

/// Printed in the manual with C operator order: arithmetic, then shifts, then XOR.
fn response(l: [u8; 4]) -> [u8; 4] {
    let [a, b, c, d] = l.map(i32::from);
    [
        a + (b ^ 0xa) - d,
        (c >> 4) ^ (a + d),
        (d - (c << 2)) ^ (a | b),
        b - c + (0xf0 ^ (d << 4)),
    ]
    .map(|r| (r & 0x7f) as u8)
}

impl Codec for Mcu {
    fn layout(&self) -> Layout {
        Layout {
            strips: 8,
            master: !self.extender,
            motor: true,
            touch: true,
            decay: true,
            ..Layout::default()
        }
    }

    fn connect(&mut self, _now: Duration, input: &mut Vec<Input>, out: &mut Vec<Vec<u8>>) {
        self.parser = Parser::default();
        self.reset();
        out.push(self.message([0]));
        input.push(Input::Online);
    }

    fn receive(
        &mut self,
        bytes: &[u8],
        _now: Duration,
        input: &mut Vec<Input>,
        out: &mut Vec<Vec<u8>>,
    ) {
        let mut parser = std::mem::take(&mut self.parser);
        parser.feed(bytes, |m| match m {
            Msg::SysEx(body) => self.sysex(body, input, out),
            Msg::Short(s @ 0xe0..=0xe8, lo, hi) => input.push(Input::Fader {
                strip: s & 15,
                value: unit((f32::from(hi) * 128. + f32::from(lo)) / TOP),
            }),
            Msg::Short(s @ (0x80 | 0x90), n, v) => {
                let on = s == 0x90 && v > 0;
                let strip = n & 7;
                let key = |key| Input::Key { strip, key, on };
                match n {
                    0x00..=0x07 => input.push(key(Key::Arm)),
                    0x08..=0x0f => input.push(key(Key::Solo)),
                    0x10..=0x17 => input.push(key(Key::Mute)),
                    0x18..=0x1f => input.push(key(Key::Select)),
                    0x20..=0x27 => input.push(key(Key::Encoder)),
                    0x68..=0x70 => input.push(Input::Touch {
                        strip: n - 0x68,
                        on,
                    }),
                    _ => input.extend(button(n).map(|button| Input::Button { button, on })),
                }
            }
            Msg::Short(0xb0, n @ 0x10..=0x17, v) => input.push(Input::Encoder {
                strip: n & 7,
                delta: ticks(v),
            }),
            Msg::Short(0xb0, 0x3c, v) => input.push(Input::Jog { delta: ticks(v) }),
            _ => {}
        });
        self.parser = parser;
    }

    fn send(&mut self, output: &Output, out: &mut Vec<Vec<u8>>) {
        match *output {
            Output::Fader { strip, value } if strip <= MASTER => {
                let v = (unit(value) * TOP).round() as u16;
                out.push(vec![0xe0 | strip, (v & 127) as u8, (v >> 7) as u8]);
            }
            Output::Ring { strip, value } if strip < 8 => {
                let v = value.map_or(0, |v| {
                    let step = (unit(v) * 10.).round() as u8;
                    // The lamp under the ring marks the exact centre.
                    1 + step | if (v - 0.5).abs() < 0.005 { 0x40 } else { 0 }
                });
                out.push(vec![0xb0, 0x30 | strip, v]);
            }
            Output::Key { strip, key, light } if strip < 8 => {
                let row = match key {
                    Key::Arm => 0,
                    Key::Solo => 0x08,
                    Key::Mute => 0x10,
                    Key::Select => 0x18,
                    Key::Encoder => return,
                };
                out.push(vec![0x90, row | strip, lamp(light)]);
            }
            Output::Button { button, light } if !self.extender => {
                out.extend(note(button).map(|n| vec![0x90, n, lamp(light)]));
            }
            Output::Text { strip, row, text } if strip < 8 && row < 2 => {
                // Six characters and a gap. The last strip shows six.
                let mut m = vec![0x12, row * 0x38 + strip * 7];
                m.extend(ascii(text, 6).chain([b' ']));
                out.push(self.message(m));
            }
            Output::Meter { strip, level } if strip < 8 => {
                let peak = level[0].max(level[1]);
                let bit = 1 << strip;
                out.push(vec![0xd0, strip << 4 | steps(peak)]);
                if peak >= 0. && self.over & bit == 0 {
                    self.over |= bit;
                    out.push(vec![0xd0, strip << 4 | 0xe]);
                } else if peak < -60. && self.over & bit != 0 {
                    // Overload stays lit until the signal stops.
                    self.over &= !bit;
                    out.push(vec![0xd0, strip << 4 | 0xf]);
                }
            }
            Output::Timecode(text) if !self.extender => {
                let next = clock(text);
                for (i, (&new, old)) in next.iter().zip(&mut self.digits).enumerate() {
                    if new != *old {
                        *old = new;
                        out.push(vec![0xb0, 0x40 | i as u8, new]);
                    }
                }
            }
            _ => {}
        }
    }

    fn close(&mut self, out: &mut Vec<Vec<u8>>) {
        // Documented for Logic Control only.
        if self.model < 0x14 {
            out.push(self.message([0x0f, 0x7f]));
        }
    }
}

fn lamp(light: Light) -> u8 {
    match light {
        Light::Off => 0,
        Light::On => 0x7f,
        Light::Flash => 1,
    }
}

/// Ten characters, rightmost first. Four fields use the printed 3-2-2-3 groups.
fn clock(text: &str) -> [u8; 10] {
    let fields: Vec<&[u8]> = text
        .as_bytes()
        .split(|b| !b.is_ascii_digit())
        .filter(|f| !f.is_empty())
        .collect();
    let widths = [3, 2, 2, 3];
    let grouped = fields.len() == 4 && fields.iter().zip(widths).all(|(f, w)| f.len() <= w);
    let mut out = [b' '; 10];
    let mut at = 0;
    for (i, field) in fields.iter().enumerate().rev() {
        for (j, digit) in field.iter().rev().enumerate() {
            if let Some(slot) = out.get_mut(at + j) {
                let point = j == 0 && i + 1 < fields.len();
                *slot = digit | if point { 0x40 } else { 0 };
            }
        }
        at += if grouped { widths[i] } else { field.len() };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_uses_the_printed_operator_order() {
        // r1 = 1+(2^10)-4 = 5, r2 = 0^5 = 5, r3 = (4-12)^3 = -5, r4 = 2-3+(F0^40).
        assert_eq!(response([1, 2, 3, 4]), [5, 5, 0x7b, 0x2f]);
    }

    #[test]
    fn clock_matches_the_manual() {
        // "109.02.01.126" is printed as 36 32 31 71 30 72 30 79 30 31.
        assert_eq!(
            clock("109.02.01.126"),
            [0x36, 0x32, 0x31, 0x71, 0x30, 0x72, 0x30, 0x79, 0x30, 0x31]
        );
        assert_eq!(&clock("01:02:03:04"), b"40 s0r0q0 ");
        assert_eq!(clock("12345678901234"), *b"4321098765");
        assert_eq!(clock("junk"), [b' '; 10]);
    }

    #[test]
    fn button_table_has_no_duplicates() {
        for (i, a) in BUTTONS.iter().enumerate() {
            assert!(BUTTONS[..i].iter().all(|b| b.0 != a.0 && b.1 != a.1));
            assert_eq!(button(a.0), Some(a.1));
            assert_eq!(note(a.1), Some(a.0));
        }
    }
}
