//! The step sequencer of the drum machine. A held key above the pads plays one of
//! its patterns, over and over in the tempo of the session. The steps become notes
//! before playback. Live keys use a fixed step table prepared with the rack.
use super::{
    Insert, spec,
    synth::{FIRST, PADS},
};
use crate::{
    Result,
    midi::{Note, Score},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const STEPS: usize = 16;
pub const PATTERNS: u8 = 16;
/// The key of the first pattern.
pub const CHOICE: u8 = 60;
/// How hard each step is struck, from 1 to 127. None at zero.
pub type Row = [u8; STEPS];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sequence {
    /// The keys of the patterns play them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on: bool,
    /// Zero is straight. At 100 a pair has a two-to-one rhythm.
    #[serde(default, skip_serializing_if = "straight")]
    pub swing: u8,
    /// By the number of the pattern, then by that of the pad.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub patterns: BTreeMap<u8, BTreeMap<u8, Row>>,
}
fn straight(value: &u8) -> bool {
    *value == 0
}
impl Sequence {
    pub fn level(&self, pattern: u8, pad: u8, step: usize) -> u8 {
        let row = self.patterns.get(&pattern).and_then(|p| p.get(&pad));
        row.and_then(|row| row.get(step)).copied().unwrap_or(0)
    }
    /// Rows and patterns without a step are left out.
    pub fn set(&mut self, pattern: u8, pad: u8, step: usize, level: u8) {
        let rows = self.patterns.entry(pattern).or_default();
        if let Some(own) = rows.entry(pad).or_default().get_mut(step) {
            *own = level.min(127);
        }
        rows.retain(|_, row| *row != [0; STEPS]);
        self.patterns.retain(|_, rows| !rows.is_empty());
    }
    pub fn is_sound(&self) -> bool {
        self.swing <= 100
            && self.patterns.iter().all(|(n, rows)| {
                let fits = |(pad, row): (&u8, &Row)| {
                    usize::from(*pad) < PADS && row.iter().all(|level| *level < 128)
                };
                *n < PATTERNS && rows.iter().all(fits)
            })
    }
}
struct Held {
    id: u32,
    pattern: usize,
    phase: f64,
    step: usize,
}
pub(super) struct Live {
    hits: Box<[[[u8; PADS]; STEPS]; PATTERNS as usize]>,
    held: Vec<Held>,
    delay: f64,
    pub tempo: u32,
}
impl Live {
    pub fn new(s: &Sequence) -> Self {
        let mut hits = Box::new([[[0; PADS]; STEPS]; PATTERNS as usize]);
        for (pattern, steps) in hits.iter_mut().enumerate() {
            for (i, pads) in steps.iter_mut().enumerate() {
                for (pad, velocity) in pads.iter_mut().enumerate() {
                    *velocity = s.level(pattern as u8, pad as u8, i);
                }
            }
        }
        Self {
            hits,
            held: Vec::with_capacity(super::TOGETHER),
            delay: f64::from(s.swing) / 300.,
            tempo: 500_000,
        }
    }
    pub fn play(&mut self, id: u32, key: u8) {
        if let Some(n) = key.checked_sub(CHOICE).filter(|n| *n < PATTERNS)
            && self.held.len() < super::TOGETHER
        {
            self.held.push(Held {
                id,
                pattern: n.into(),
                phase: 0.,
                step: 0,
            });
        }
    }
    pub fn stop(&mut self, id: u32) {
        self.held.retain(|h| h.id != id);
    }
    pub fn clear(&mut self) {
        self.held.clear();
    }
    pub fn tick(&mut self, rate: f64) -> Option<[u8; PADS]> {
        if self.held.is_empty() {
            return None;
        }
        let advance = 4e6 / (rate * f64::from(self.tempo.max(1)));
        let mut hits = None;
        for h in &mut self.held {
            let due = h.step as f64 + if h.step % 2 == 1 { self.delay } else { 0. };
            if h.phase + 1e-9 >= due {
                let pads = hits.get_or_insert([0u8; PADS]);
                for (v, hit) in pads.iter_mut().zip(self.hits[h.pattern][h.step]) {
                    *v = (*v).max(hit);
                }
                h.step += 1;
                if h.step == STEPS {
                    h.step = 0;
                    h.phase -= STEPS as f64;
                }
            }
            h.phase += advance;
        }
        hits
    }
}
/// Puts the steps in place of the notes that choose patterns. `room` is how many
/// notes the session may still gain.
pub fn sequenced(
    inserts: &[Insert],
    notes: Vec<Note>,
    score: &Score,
    room: &mut usize,
) -> Result<Vec<Note>> {
    let drums = inserts.iter().find(|i| i.plays());
    let drums = drums.filter(|i| spec(&i.plugin).is_some_and(|s| s.id == "drums"));
    let Some(own) = drums.and_then(|i| i.sequence.as_ref()).filter(|s| s.on) else {
        return Ok(notes);
    };
    let clock = score.timing(0);
    let mut out = Vec::with_capacity(notes.len());
    for note in notes {
        let chosen = note.key.checked_sub(CHOICE).filter(|n| *n < PATTERNS);
        let Some(chosen) = chosen else {
            out.push(note);
            continue;
        };
        let Some(rows) = own.patterns.get(&chosen).filter(|_| note.stop > note.start) else {
            continue;
        };
        // Only steps with a hit are looked at, and each hit costs of the room.
        let hits = |step: usize| {
            let all = rows.iter().map(move |(pad, row)| (*pad, row[step]));
            all.filter(|hit| hit.1 > 0).collect::<Vec<_>>()
        };
        let steps = (0..STEPS).map(|step| (step as i128, hits(step)));
        let steps = steps.filter(|s| !s.1.is_empty()).collect::<Vec<_>>();
        if steps.is_empty() {
            continue;
        }
        // A step has as many quarters of a tick as a quarter note has ticks.
        let from = clock.place(note.start, 4)?;
        let at = |n: i128| -> Result<u64> {
            let shift = (n % 2) * i128::from(own.swing);
            let place = from * 300 + (n * 300 + shift) * i128::from(score.ppq());
            let frame = clock.frame_at(place, 1200)?;
            Ok(frame.unwrap_or(0).max(note.start))
        };
        'held: for round in 0.. {
            for (step, hits) in &steps {
                let n = round * STEPS as i128 + step;
                let start = if n == 0 { note.start } else { at(n)? };
                if start >= note.stop {
                    break 'held;
                }
                let stop = at(n + 1)?.min(note.stop);
                let left = room.checked_sub(hits.len());
                *room = left.ok_or("the drum patterns make too many notes")?;
                for &(pad, velocity) in hits.iter().filter(|_| stop > start) {
                    out.push(Note {
                        key: FIRST + pad,
                        velocity,
                        start,
                        stop,
                        ..note.clone()
                    });
                }
            }
        }
    }
    Ok(out)
}
