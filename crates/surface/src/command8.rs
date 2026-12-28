//! Digidesign Command|8 over its own USB MIDI port. Written from the message
//! tables in the notes of the command8-cpp project, which were captured from
//! the hardware. That project is GPL, so its facts are used and its code is
//! not.
use crate::{
    Button::{self, *},
    StripKey,
    codec::{Codec, Face, Input, Io, STRIPS, Sent, Slot},
    model::{Pot, fit, shorten},
    wire::{Message, Parser},
};
use std::time::Duration;

/// Number, bank and meaning. The capture also names a plug-in window, master
/// faders, page, console and monitor buttons that have no counterpart here.
const BUTTONS: [(u8, u8, Button); 30] = [
    (0, 10, AssignPan),
    (1, 10, AssignSend),
    (2, 10, AssignPlugin),
    (8, 10, Shift),
    (9, 10, OptionKey),
    (10, 10, Control),
    (11, 10, Command),
    (0, 11, AssignEq),
    (1, 11, AssignDynamics),
    (7, 11, Cancel),
    (0, 12, Enter),
    (1, 12, Undo),
    (0, 13, Flip),
    (5, 13, Left),
    (6, 13, Right),
    (7, 13, Up),
    (8, 13, Down),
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
    // Lights with the arrows' job. See `Arrows`.
    (4, 13, Zoom),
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

const WAKE: [u8; 3] = [0x90, 0, 0x7f];
const WAKE_EVERY: Duration = Duration::from_secs(4);
/// It returns every wake message, so three missing ones mean it is gone.
const LOST_AFTER: Duration = Duration::from_secs(13);

#[derive(Default)]
pub(crate) struct Command8 {
    parser: Parser,
    open: bool,
    up: bool,
    woken: Option<Duration>,
    heard: Duration,
    arrows: Arrows,
    /// What the left and right arrows were when they went down.
    held: [Option<Button>; 2],
}

fn light(number: u8, id: u8, on: bool) -> [u8; 3] {
    [0x90, number, id | if on { 0x40 } else { 0 }]
}
fn sysex(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xf0, 0x13, 1];
    out.extend(body);
    out.push(0xf7);
    out
}
/// Eleven lamps, the first on the left.
fn lamps(pot: Pot) -> u16 {
    let step = |x: f32, steps: f32| (x.clamp(0., 1.) * steps).round() as u16;
    match pot {
        Pot::Off => 0,
        Pot::Pan(at) => 1 << step((at + 1.) / 2., 10.),
        Pot::Level(x) => (2 << step(x, 10.)) - 1,
        Pot::Width(x) => {
            let side = step(x, 5.);
            ((2 << (2 * side)) - 1) << (5 - side)
        }
    }
}

impl Command8 {
    fn button(&mut self, number: u8, bank: u8, down: bool) -> Option<Input> {
        let mode = ARROWS
            .iter()
            .find(|(n, _)| (*n, ARROW_BANK) == (number, bank));
        if let Some((_, mode)) = mode {
            if down {
                self.arrows = *mode;
            }
            return None;
        }
        let (.., button) = BUTTONS.iter().find(|b| (b.0, b.1) == (number, bank))?;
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
    fn message(&mut self, message: Message, now: Duration, io: &mut Io) {
        let input = match message {
            Message::Reset => {
                self.woken = None;
                self.held = [None; 2];
                std::mem::take(&mut self.up).then_some(Input::Down)
            }
            // Never answered: it would return the answer for ever.
            Message::Short(0x90, 0, 0x7f) => {
                self.heard = now;
                if !std::mem::replace(&mut self.up, true) {
                    io.inputs.push(Input::Up);
                }
                None
            }
            // The number alone does not say which bank or strip it was.
            Message::Cut(0x90, number) => {
                let named = |n: u8| number.is_none_or(|number| number == n);
                for (side, n) in [(0, 5), (1, 6)] {
                    let held = self.held[side].take_if(|_| named(n));
                    io.inputs.extend(held.map(|b| Input::Button(b, false)));
                }
                let lost = BUTTONS.iter().filter(|b| named(b.0));
                io.inputs.extend(lost.map(|b| Input::Button(b.2, false)));
                if named(5) {
                    io.inputs.extend((0..STRIPS).map(Input::Doubt));
                }
                None
            }
            // Without its answer there is no end to a hold either.
            _ if !self.up => None,
            Message::Short(0x90, number, value) => {
                let (down, id) = (value & 0x40 != 0, value & 0x3f);
                let strip = usize::from(id);
                let key = |key| down.then_some(Input::Strip(strip, key));
                match (number, id) {
                    (0, 0..=7) => key(StripKey::Select),
                    (2, 0..=7) => key(StripKey::Solo),
                    (3, 0..=7) => key(StripKey::Mute),
                    (5, 0..=7) => Some(Input::Touch(strip, down)),
                    _ => self.button(number, id, down),
                }
            }
            // The controller number carries the three low bits of the position.
            Message::Short(0xb0, n @ 0..=0x3f, value) => {
                let raw = u16::from(value) << 3 | u16::from(n >> 3);
                Some(Input::Fader(usize::from(n & 7), f32::from(raw) / 1023.))
            }
            Message::Short(0xb0, n @ 0x40..=0x47, value) => {
                Some(Input::Pot(usize::from(n & 7), i32::from(value) - 0x40))
            }
            _ => None,
        };
        io.inputs.extend(input);
    }
}

impl Codec for Command8 {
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
        if self.up && now.saturating_sub(self.heard) >= LOST_AFTER {
            self.up = false;
            self.held = [None; 2];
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
    fn ready(&self) -> bool {
        self.up
    }
    fn draw(&mut self, face: &Face, now: Duration, sent: &mut Sent, out: &mut Vec<u8>) {
        for (number, bank, button) in BUTTONS {
            let on = match button {
                Zoom => continue,
                Left | Right => false,
                button => (face.lit)(button),
            };
            sent.put(
                Slot::Light(number, bank),
                &light(number, bank, on),
                now,
                out,
            );
        }
        for (number, mode) in ARROWS {
            let bytes = light(number, ARROW_BANK, mode == self.arrows);
            sent.put(Slot::Light(number, ARROW_BANK), &bytes, now, out);
        }
        for (n, strip) in (0u8..STRIPS as u8).zip(&face.strips) {
            let i = usize::from(n);
            // Select is read from number 0 and lit through number 1.
            let keys = [strip.select, strip.solo, strip.mute, strip.arm];
            for (number, on) in (1..).zip(keys) {
                sent.put(Slot::Light(number, n), &light(number, n, on), now, out);
            }
            if let Some(at) = strip.fader {
                let at = (at.clamp(0., 1.) * 127.).round() as u8;
                sent.put(Slot::Fader(i), &[0xb0, n, at], now, out);
            }
            let ring = lamps(strip.pot);
            let ring = [0, n | ((ring >> 7) << 3) as u8, (ring & 0x7f) as u8];
            sent.put(Slot::Ring(i), &sysex(&ring), now, out);
            let mut line = |slot, cell: u8, text: Vec<u8>| {
                let mut body = vec![0x40, cell | n, 0x7f, 0];
                body.extend(text);
                sent.put(slot, &sysex(&body), now, out);
            };
            line(Slot::Name(i), 0x10, shorten(&strip.name, 7));
            line(Slot::Value(i), 0, fit(&strip.value, 7));
            // Six lamps, filled from the top bit down. The capture gives no
            // levels for them, so these are ours.
            let peak = strip.peak[0].max(strip.peak[1]);
            let steps = [-50., -30., -14., -8., -2., 0.];
            let rows = steps.iter().filter(|s| peak >= **s).count();
            let bits = ((1u8 << rows) - 1) << (6 - rows);
            sent.put(Slot::Meter(i), &[0x90, 0x40 | bits, n], now, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rings_light_from_the_left() {
        // The three positions the capture notes give.
        assert_eq!(lamps(Pot::Pan(0.)), 0x20);
        assert_eq!(lamps(Pot::Pan(-1.)), 1);
        assert_eq!(lamps(Pot::Pan(1.)), 1 << 10);
        assert_eq!((lamps(Pot::Level(0.)), lamps(Pot::Level(1.))), (1, 0x7ff));
        assert_eq!(
            (lamps(Pot::Width(0.)), lamps(Pot::Width(1.))),
            (0x20, 0x7ff)
        );
        assert_eq!(lamps(Pot::Off), 0);
    }
}
