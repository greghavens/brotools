//! MIDI Time Code and MIDI Machine Control: what their messages say, how they are
//! written, and ports of their own for them.
use crate::midi::{Said, Taken, hear, say};
use std::time::Instant;

/// Hours, minutes, seconds and frames.
pub type Label = [u32; 4];
/// How the frames are counted: 24, 25, 30 with some numbers left out, and 30.
pub type Kind = u8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Machine {
    Stop,
    Play,
    /// Play once it is there.
    Deferred,
    Record,
    RecordEnd,
    Pause,
    Locate(Label),
}
/// A place in the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code {
    pub label: Label,
    pub kind: Kind,
    /// Quarters of a frame that have passed since.
    pub quarters: u32,
    /// It was told at once, and does not run.
    pub still: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// The code runs on. Eight of these tell a place.
    Quarter(Option<Code>),
    Still(Code),
    /// For the machine with this number. 127 is for all.
    Machine(u8, Machine),
}
fn label(bytes: &[u8]) -> Option<(Label, Kind)> {
    let &[hours, minutes, seconds, frames, ..] = bytes else {
        return None;
    };
    let frames = frames & 0x1f;
    let own = [hours & 0x1f, minutes, seconds, frames].map(u32::from);
    let fits = own[0] < 24 && own[1] < 60 && own[2] < 60 && own[3] < 30;
    fits.then_some((own, hours >> 5 & 3))
}

/// Puts the quarters together.
#[derive(Default)]
pub struct Reader {
    pieces: [u8; 8],
    /// So many came one after the other from the first piece on.
    count: usize,
}
impl Reader {
    /// What a message says. None for all that is of no use here.
    pub fn read(&mut self, message: &[u8]) -> Option<Heard> {
        match message {
            &[0xf1, data] => Some(Heard::Quarter(self.quarter(data))),
            [0xf0, 0x7f, _, 1, 1, own @ .., 0xf7] if own.len() == 4 => {
                self.count = 0;
                let (label, kind) = label(own)?;
                Some(Heard::Still(Code {
                    label,
                    kind,
                    quarters: 0,
                    still: true,
                }))
            }
            [0xf0, 0x7f, id, 6, own @ .., 0xf7] => Some(Heard::Machine(*id, machine(own)?)),
            _ => None,
        }
    }
    fn quarter(&mut self, data: u8) -> Option<Code> {
        let piece = usize::from(data >> 4 & 7);
        // Backwards, or with one missing, it says nothing.
        self.count = match piece {
            0 => 1,
            n if n == self.count => n + 1,
            _ => 0,
        };
        self.pieces[piece] = data & 15;
        if self.count < 8 {
            return None;
        }
        self.count = 0;
        let [a, b, c, d, e, f, g, h] = self.pieces;
        let both = [(g, h), (e, f), (c, d), (a, b)].map(|(low, high)| low | high << 4);
        let (label, kind) = label(&both)?;
        Some(Code {
            label,
            kind,
            quarters: 7,
            still: false,
        })
    }
}
fn machine(own: &[u8]) -> Option<Machine> {
    Some(match own {
        [1] => Machine::Stop,
        [2] => Machine::Play,
        [3] => Machine::Deferred,
        [6] => Machine::Record,
        [7] => Machine::RecordEnd,
        [9] => Machine::Pause,
        [0x44, 6, 1, place @ ..] => Machine::Locate(label(place)?.0),
        _ => return None,
    })
}
fn written(label: Label, kind: Kind) -> [u8; 4] {
    let [h, m, s, f] = label.map(|n| (n & 0x7f) as u8);
    [h | kind << 5, m, s, f]
}
/// One of the eight quarters that tell this place, which is that of the first.
pub fn quarter(label: Label, kind: Kind, piece: u8) -> [u8; 2] {
    let [h, m, s, f] = written(label, kind);
    let own = [f, s, m, h][usize::from((piece / 2) & 3)];
    let half = if piece.is_multiple_of(2) {
        own & 15
    } else {
        own >> 4
    };
    [0xf1, piece << 4 | half]
}
/// The whole place at once.
pub fn full(label: Label, kind: Kind) -> Vec<u8> {
    [
        &[0xf0, 0x7f, 0x7f, 1, 1][..],
        &written(label, kind),
        &[0xf7],
    ]
    .concat()
}
pub fn command(id: u8, what: Machine, kind: Kind) -> Vec<u8> {
    let own = match what {
        Machine::Stop => vec![1],
        Machine::Play => vec![2],
        Machine::Deferred => vec![3],
        Machine::Record => vec![6],
        Machine::RecordEnd => vec![7],
        Machine::Pause => vec![9],
        Machine::Locate(at) => [&[0x44, 6, 1][..], &written(at, kind), &[0]].concat(),
    };
    [&[0xf0, 0x7f, id & 0x7f, 6][..], &own, &[0xf7]].concat()
}

/// An input that is open for this alone. `tell` runs on the thread of the MIDI system.
pub struct Input(#[allow(dead_code)] Taken);
impl Input {
    pub fn open(
        name: &str,
        tell: impl FnMut(Instant, &[u8]) + Send + 'static,
    ) -> Result<Self, String> {
        hear(name, tell).map(Self)
    }
}
pub struct Output(Said);
impl Output {
    pub fn open(name: &str) -> Result<Self, String> {
        say(name, false).map(Self)
    }
    /// One that gets notes, and then nothing but notes.
    pub fn for_notes(name: &str) -> Result<Self, String> {
        say(name, true).map(Self)
    }
    /// What the system calls it.
    pub fn since(&self) -> Option<u64> {
        self.0.since
    }
    pub fn port(&self) -> &(String, String) {
        &self.0.port
    }
    pub fn send(&mut self, message: &[u8]) -> Result<(), String> {
        self.0.send(message)
    }
}
