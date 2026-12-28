//! Notes and beats on their way to the plug-ins that sound them.
use super::{Process, TILE};
use crate::{
    Result, Session,
    midi::{Note, Score},
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// The number pairs a note with its end.
    On {
        id: u32,
        key: u8,
        velocity: u8,
    },
    Off {
        id: u32,
    },
    /// Between minus one and one.
    Bend(f32),
    /// Modulation wheel between zero and one.
    Wheel(f32),
    Beat {
        first: bool,
    },
}
#[derive(Clone, Copy, Debug)]
pub struct Cue {
    pub frame: u64,
    pub act: Act,
}
pub type Cues = Arc<[Cue]>;

/// Everything an instrument on this track plays, in order.
pub fn cues(doc: &Session, track: usize, notes: &[Note], score: &Score) -> Result<Cues> {
    let mut out = Vec::with_capacity(notes.len() * 2);
    for (id, note) in notes.iter().enumerate().filter(|(_, n)| n.stop > n.start) {
        let id = u32::try_from(id)?;
        let on = Act::On {
            id,
            key: note.key,
            velocity: note.velocity,
        };
        out.push(Cue {
            frame: note.start,
            act: on,
        });
        out.push(Cue {
            frame: note.stop,
            act: Act::Off { id },
        });
    }
    for event in doc.tracks[track].midi.iter().flat_map(|m| m.events.iter()) {
        let act = match (event.status >> 4, event.data.as_slice()) {
            (14, &[low, high]) => {
                let at = i32::from(high) * 128 + i32::from(low) - 8192;
                Act::Bend((at as f32 / 8191.).max(-1.))
            }
            (11, &[1, value]) => Act::Wheel(f32::from(value) / 127.),
            _ => continue,
        };
        out.push(Cue {
            frame: score.frame_at_tick(event.tick)?,
            act,
        });
    }
    // Ends come first, so a repeated key starts afresh.
    out.sort_by_key(|c| {
        let order = match c.act {
            Act::Off { .. } => 0,
            Act::On { .. } | Act::Beat { .. } => 2,
            _ => 1,
        };
        (c.frame, order)
    });
    Ok(out.into())
}

/// Beats and whether each opens a bar.
pub fn beats(list: &[(u64, bool)]) -> Cues {
    let cue = |&(frame, first)| Cue {
        frame,
        act: Act::Beat { first },
    };
    list.iter().map(cue).collect()
}

const NONE: u64 = u64::MAX;
/// Follows the session frame of every sample a plug-in works on. Delayed audio
/// takes its frame numbers along, through loops too.
pub struct Feed {
    pub cues: Cues,
    next: usize,
    last: u64,
    line: Vec<u64>,
    at: usize,
    /// Frames that arrived since the last reset. Older ones do not count.
    valid: usize,
    times: [u64; TILE],
}
impl Feed {
    pub fn new(late: usize) -> Self {
        Self {
            cues: Arc::from([]),
            next: 0,
            last: NONE,
            line: vec![NONE; late],
            at: 0,
            valid: 0,
            times: [NONE; TILE],
        }
    }
    pub fn enter(&mut self, from: u64, count: usize) {
        for (time, frame) in self.times[..count].iter_mut().zip(from..) {
            if self.line.is_empty() {
                *time = frame;
                continue;
            }
            let old = std::mem::replace(&mut self.line[self.at], frame);
            self.at = (self.at + 1) % self.line.len();
            *time = if self.valid < self.line.len() {
                self.valid += 1;
                NONE
            } else {
                old
            };
        }
    }
    /// Pass on what happens at this sample.
    pub fn play(&mut self, at: usize, to: &mut dyn Process) {
        let time = self.times[at];
        if time == NONE {
            return;
        }
        if self.last == NONE || time != self.last {
            if self.last == NONE || time != self.last + 1 {
                if self.last != NONE {
                    to.hush();
                }
                self.next = self.cues.partition_point(|c| c.frame < time);
            }
            self.last = time;
        }
        while let Some(cue) = self.cues.get(self.next).filter(|c| c.frame == time) {
            to.cue(cue.act);
            self.next += 1;
        }
    }
    /// Samples from here on without anything new, at least one.
    pub fn quiet(&mut self, at: usize, most: usize) -> usize {
        let next = self.cues.get(self.next).map_or(NONE, |c| c.frame);
        let mut n = 1;
        while n < most {
            let (before, time) = (self.times[at + n - 1], self.times[at + n]);
            if time == next && time != NONE
                || time != before.wrapping_add(u64::from(before != NONE))
            {
                break;
            }
            n += 1;
        }
        if self.times[at] != NONE {
            self.last = self.times[at + n - 1];
        }
        n
    }
    pub fn reset(&mut self) {
        self.last = NONE;
        self.valid = 0;
    }
}
