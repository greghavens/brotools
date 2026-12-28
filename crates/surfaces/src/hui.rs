//! Mackie HUI, the protocol third-party surfaces use with Pro Tools.
//!
//! Mackie never published it. Source: "MACKIE HUI MIDI protocol", theageman, SSEI,
//! 2010, measured on a HUI with firmware 1.45.
use crate::{
    Button, Codec, Input, Key, Layout, Light, Output,
    midi::{Every, Msg, Parser, ascii, digits, steps, sysex, unit},
};
use std::time::Duration;

const PING: Duration = Duration::from_secs(1);
/// The unit itself gives up after about two seconds.
const LOST: Duration = Duration::from_secs(3);
/// Nine significant bits out of fourteen.
const TOP: f32 = 0x3fe0 as f32;
const HEADER: [u8; 5] = [0, 0, 0x66, 5, 0];
const NONE: u8 = 0xff;

/// Zone, port and neutral button. Any other port is `Other(zone * 8 + port)`.
const BUTTONS: [(u8, u8, Button); 63] = [
    (0x08, 0, Button::Control),
    (0x08, 1, Button::Shift),
    (0x08, 3, Button::Undo),
    (0x08, 4, Button::Command),
    (0x08, 5, Button::Option),
    (0x08, 7, Button::Save),
    (0x09, 0, Button::MixWindow),
    (0x09, 1, Button::EditWindow),
    (0x09, 2, Button::TransportWindow),
    (0x09, 3, Button::Marker),
    (0x0a, 0, Button::ChannelLeft),
    (0x0a, 1, Button::BankLeft),
    (0x0a, 2, Button::ChannelRight),
    (0x0a, 3, Button::BankRight),
    (0x0b, 2, Button::Pan),
    (0x0d, 0, Button::Down),
    (0x0d, 1, Button::Left),
    (0x0d, 2, Button::Zoom),
    (0x0d, 3, Button::Right),
    (0x0d, 4, Button::Up),
    (0x0d, 5, Button::Scrub),
    (0x0d, 6, Button::Shuttle),
    (0x0e, 1, Button::Rewind),
    (0x0e, 2, Button::Forward),
    (0x0e, 3, Button::Stop),
    (0x0e, 4, Button::Play),
    (0x0e, 5, Button::Record),
    (0x0f, 0, Button::Start),
    (0x0f, 1, Button::End),
    (0x0f, 2, Button::Online),
    (0x0f, 3, Button::Loop),
    (0x0f, 4, Button::Punch),
    (0x10, 0, Button::Audition),
    (0x10, 1, Button::PreRoll),
    (0x10, 2, Button::In),
    (0x10, 3, Button::Out),
    (0x10, 4, Button::PostRoll),
    (0x14, 0, Button::Enter),
    (0x16, 0, Button::Timecode),
    (0x16, 2, Button::Beats),
    (0x16, 3, Button::AnySolo),
    (0x18, 0, Button::Trim),
    (0x18, 1, Button::Latch),
    (0x18, 2, Button::Read),
    (0x18, 3, Button::AutoOff),
    (0x18, 4, Button::Write),
    (0x18, 5, Button::Touch),
    (0x19, 5, Button::Group),
    (0x1a, 0, Button::Paste),
    (0x1a, 1, Button::Cut),
    (0x1a, 3, Button::Delete),
    (0x1a, 4, Button::Copy),
    (0x1a, 5, Button::Separate),
    (0x1b, 0, Button::Function(1)),
    (0x1b, 1, Button::Function(2)),
    (0x1b, 2, Button::Function(3)),
    (0x1b, 3, Button::Function(4)),
    (0x1b, 4, Button::Function(5)),
    (0x1b, 5, Button::Function(6)),
    (0x1b, 6, Button::Function(7)),
    (0x1b, 7, Button::Function(8)),
    (0x1d, 0, Button::Footswitch(1)),
    (0x1d, 1, Button::Footswitch(2)),
];

fn button(zone: u8, port: u8) -> Option<Button> {
    if !(8..=0x1d).contains(&zone) {
        return None;
    }
    Some(
        BUTTONS
            .iter()
            .find(|b| (b.0, b.1) == (zone, port))
            .map_or(Button::Other(u16::from(zone) << 3 | u16::from(port)), |b| {
                b.2
            }),
    )
}

fn place(button: Button) -> Option<(u8, u8)> {
    if let Some(b) = BUTTONS.iter().find(|b| b.2 == button) {
        return Some((b.0, b.1));
    }
    match button {
        // Zone 1D drives relays, the click and the beeper, not lamps.
        Button::Other(n) if (0x40..0xe8).contains(&n) => Some(((n >> 3) as u8, (n & 7) as u8)),
        _ => None,
    }
}

/// Deltas are offset by 40h. Values below run the other way.
fn ticks(value: u8) -> i32 {
    match value {
        0x41.. => i32::from(value) - 0x40,
        0x40 => 0,
        _ => -i32::from(value),
    }
}

#[derive(Default)]
pub struct Hui {
    parser: Parser,
    zone: Option<u8>,
    high: [Option<u8>; 8],
    ping: Every,
    heard: Duration,
    online: bool,
}

impl Hui {
    pub fn new() -> Self {
        Self::default()
    }

    fn drop_link(&mut self, input: &mut Vec<Input>) {
        self.zone = None;
        self.high = [None; 8];
        if std::mem::take(&mut self.online) {
            input.push(Input::Offline);
        }
    }

    fn switch(&mut self, port: u8, on: bool, input: &mut Vec<Input>) {
        let Some(zone) = self.zone else { return };
        if zone > 7 {
            input.extend(button(zone, port).map(|button| Input::Button { button, on }));
            return;
        }
        let key = match port {
            0 => return input.push(Input::Touch { strip: zone, on }),
            1 => Key::Select,
            2 => Key::Mute,
            3 => Key::Solo,
            5 => Key::Encoder,
            7 => Key::Arm,
            _ => return,
        };
        input.push(Input::Key {
            strip: zone,
            key,
            on,
        });
    }
}

impl Codec for Hui {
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
        _out: &mut Vec<Vec<u8>>,
    ) {
        let mut parser = std::mem::take(&mut self.parser);
        parser.feed(bytes, |m| match m {
            Msg::Reset => self.drop_link(input),
            Msg::Short(0x90, 0, 0x7f) => {
                self.heard = now;
                if !std::mem::replace(&mut self.online, true) {
                    input.push(Input::Online);
                }
            }
            Msg::Short(0xb0, 0x0f, zone) => self.zone = Some(zone),
            Msg::Short(0xb0, 0x2f, v) if v & 0x38 == 0 => self.switch(v & 7, v & 0x40 != 0, input),
            Msg::Short(0xb0, strip @ 0..=7, v) => self.high[usize::from(strip)] = Some(v),
            Msg::Short(0xb0, c @ 0x20..=0x27, lo) => {
                let strip = c & 7;
                if let Some(hi) = self.high[usize::from(strip)].take() {
                    let value = unit((f32::from(hi) * 128. + f32::from(lo)) / TOP);
                    input.push(Input::Fader { strip, value });
                }
            }
            Msg::Short(0xb0, c @ 0x40..=0x47, v) => input.push(Input::Encoder {
                strip: c & 7,
                delta: ticks(v),
            }),
            Msg::Short(0xb0, 0x0d, v) => input.push(Input::Jog { delta: ticks(v) }),
            _ => {}
        });
        self.parser = parser;
    }

    fn send(&mut self, output: &Output, out: &mut Vec<Vec<u8>>) {
        let mut light = |zone: u8, port: u8, on: Light| {
            let on = if on == Light::Off { 0 } else { 0x40 };
            out.push(vec![0xb0, 0x0c, zone]);
            out.push(vec![0xb0, 0x2c, on | port]);
        };
        match *output {
            Output::Fader { strip, value } if strip < 8 => {
                let v = (unit(value) * TOP).round() as u16;
                out.push(vec![0xb0, strip, (v >> 7) as u8]);
                out.push(vec![0xb0, 0x20 | strip, (v & 127) as u8]);
            }
            Output::Ring { strip, value } if strip < 8 => {
                let v = value.map_or(0, |v| 1 + (unit(v) * 10.).round() as u8);
                out.push(vec![0xb0, 0x10 | strip, v]);
            }
            Output::Key {
                strip,
                key,
                light: on,
            } if strip < 8 => {
                let port = match key {
                    Key::Select => 1,
                    Key::Mute => 2,
                    Key::Solo => 3,
                    Key::Encoder => 5,
                    Key::Arm => 7,
                };
                light(strip, port, on);
            }
            // Footswitch ports are relays when written.
            Output::Button {
                button: Button::Footswitch(_),
                ..
            } => {}
            Output::Button { button, light: on } => {
                if let Some((zone, port)) = place(button) {
                    light(zone, port, on);
                }
            }
            Output::Text {
                strip,
                row: 0,
                text,
            } if strip < 8 => {
                out.push(sysex(&HEADER, [0x10, strip].into_iter().chain(ascii(text, 4))));
            }
            Output::Meter { strip, level } if strip < 8 => {
                for (side, db) in level.into_iter().enumerate() {
                    out.push(vec![0xa0, strip, (side as u8) << 4 | steps(db)]);
                }
            }
            Output::Timecode(text) => {
                let mut body = [NONE; 8];
                for (slot, (digit, point)) in body.iter_mut().zip(digits(text)) {
                    *slot = digit | if point { 0x10 } else { 0 };
                }
                let body = body.into_iter().take_while(|&d| d != NONE);
                out.push(sysex(&HEADER, [0x11].into_iter().chain(body)));
            }
            Output::Message(text) => {
                let text: Vec<u8> = ascii(text, 80).collect();
                // At most four of the eight zones per message.
                for (half, zones) in text.chunks(40).enumerate() {
                    let mut body = vec![0x12];
                    for (i, zone) in zones.chunks(10).enumerate() {
                        body.push((half * 4 + i) as u8);
                        body.extend_from_slice(zone);
                    }
                    out.push(sysex(&HEADER, body));
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, now: Duration, input: &mut Vec<Input>, out: &mut Vec<Vec<u8>>) {
        if self.online && now.saturating_sub(self.heard) > LOST {
            self.drop_link(input);
        }
        if self.ping.due(now, PING) {
            out.push(vec![0x90, 0, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_table_has_no_duplicates() {
        for (i, a) in BUTTONS.iter().enumerate() {
            assert!(
                BUTTONS[..i]
                    .iter()
                    .all(|b| (b.0, b.1) != (a.0, a.1) && b.2 != a.2)
            );
            assert_eq!(button(a.0, a.1), Some(a.2));
            assert_eq!(place(a.2), Some((a.0, a.1)));
        }
    }
}
