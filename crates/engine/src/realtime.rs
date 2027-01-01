//! Rebuild the notes at plan time, never in the audio callback.
use super::{Notes, Result, Session, midi::Score};
use serde::{Deserialize, Serialize};

/// Grid is a note denominator (zero disables it). Delay uses 960 ticks per quarter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MidiProperties {
    pub grid: u8,
    pub duration: u16,
    pub delay: i32,
    pub velocity: i16,
    pub transpose: i16,
}

impl Default for MidiProperties {
    fn default() -> Self {
        Self {
            grid: 0,
            duration: 100,
            delay: 0,
            velocity: 0,
            transpose: 0,
        }
    }
}
impl MidiProperties {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    fn check(self) -> Result<()> {
        if !matches!(self.grid, 0 | 1 | 2 | 4 | 8 | 16 | 32 | 64)
            || !(1..=400).contains(&self.duration)
            || self.delay.unsigned_abs() > 38400
            || self.transpose.unsigned_abs() > 127
            || self.velocity.unsigned_abs() > 126
        {
            return Err("invalid MIDI Real-Time Properties".into());
        }
        Ok(())
    }
}

impl Session {
    pub fn has_midi_properties(&self) -> bool {
        self.tracks
            .iter()
            .any(|t| !t.props.midi_properties.is_plain())
    }
    /// Used on a playback copy or by Write to Track. Reset before editing so
    /// validation of the result cannot project the same operation twice.
    pub fn write_midi_properties(&mut self, track: usize) -> Result<Notes> {
        self.staged(|doc| {
            let t = doc.tracks.get_mut(track).ok_or("unknown track")?;
            t.thawed()?;
            if t.midi.is_none() {
                return Err("choose an instrument track".into());
            }
            let settings = std::mem::take(&mut t.props.midi_properties);
            doc.apply_midi_properties(track, settings)
        })
    }

    pub(super) fn project_midi_properties(&mut self) -> Result<()> {
        let mut tracks = Vec::new();
        for (i, t) in self.tracks.iter_mut().enumerate() {
            let settings = std::mem::take(&mut t.props.midi_properties);
            if settings.is_plain() || t.frozen.is_some() {
                continue;
            }
            if t.midi.is_none() {
                return Err("MIDI properties require an instrument track".into());
            }
            tracks.push((i, settings));
        }
        for (i, settings) in tracks {
            self.apply_midi_properties(i, settings)?;
        }
        Ok(())
    }

    fn apply_midi_properties(&mut self, track: usize, controls: MidiProperties) -> Result<Notes> {
        controls.check()?;
        let score = Score::compile(self)?;
        let mut notes = Notes::new();
        for note in &score.notes[track] {
            if note.off.is_none() {
                return Err("MIDI properties need paired notes".into());
            }
            notes.insert((track, note.on));
        }
        if notes.is_empty() || controls.is_plain() {
            return Ok(notes);
        }
        self.perform_on(&notes, |_, ppq, sheet, selected| {
            let ppq = i128::from(ppq);
            let delay = (i128::from(controls.delay).abs() * ppq + 480) / 960
                * i128::from(controls.delay.signum());
            let grid = i128::from(controls.grid);
            for &i in selected {
                let note = &mut sheet.notes[i];
                let mut tick = i128::from(note.start);
                if grid > 0 {
                    let beat = ppq * 4;
                    let cell = (tick * grid + beat / 2) / beat;
                    tick = (cell * beat + grid / 2) / grid;
                }
                let length = i128::from(note.stop - note.start);
                let scaled = (length * i128::from(controls.duration) + 50) / 100;
                let length = if length > 0 { scaled.max(1) } else { 0 };
                note.start = u64::try_from(tick + delay)
                    .map_err(|_| "MIDI delay goes outside the timeline")?;
                note.stop = u64::try_from(tick + delay + length)
                    .map_err(|_| "MIDI duration exceeds the timeline")?;
                let key = i16::from(note.key.1) + controls.transpose;
                if !(0..=127).contains(&key) {
                    return Err("transposed MIDI note is out of range".into());
                }
                note.key.1 = key as u8;
                note.velocity = (i16::from(note.velocity) + controls.velocity).clamp(1, 127) as u8;
            }
            Ok(())
        })
    }
}
