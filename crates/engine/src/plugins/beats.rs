//! The step sequencer of the drum machine. A held key above the pads plays one of
//! its patterns, over and over in the tempo of the session. The steps become notes
//! before playback, so the audio thread knows nothing of them.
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
    /// By the number of the pattern, then by that of the pad.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub patterns: BTreeMap<u8, BTreeMap<u8, Row>>,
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
    pub(super) fn is_sound(&self) -> bool {
        self.patterns.iter().all(|(n, rows)| {
            let fits = |(pad, row): (&u8, &Row)| {
                usize::from(*pad) < PADS && row.iter().all(|level| *level < 128)
            };
            *n < PATTERNS && rows.iter().all(fits)
        })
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
        let from = score.tick_at_frame(note.start)?;
        let at = |n: u64| score.frame_at_tick(from + n * u64::from(score.ppq()) / 4);
        let mut start = note.start;
        for n in 0.. {
            let next = at(n + 1)?;
            for (pad, row) in rows {
                let level = row[(n % STEPS as u64) as usize];
                if level == 0 {
                    continue;
                }
                *room = room
                    .checked_sub(1)
                    .ok_or("the drum patterns make too many notes")?;
                out.push(Note {
                    key: FIRST + pad,
                    velocity: level,
                    start,
                    stop: next.clamp(start + 1, note.stop.max(start + 1)),
                    ..note.clone()
                });
            }
            if next >= note.stop {
                break;
            }
            start = next;
        }
    }
    Ok(out)
}
