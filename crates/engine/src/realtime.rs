//! Rebuild the notes at plan time, never in the audio callback.
use super::{Notes, Result, Session, midi::Score};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MidiDynamics {
    pub percent: u16,
    pub minimum: u8,
    pub maximum: u8,
}
impl Default for MidiDynamics {
    fn default() -> Self {
        Self {
            percent: 100,
            minimum: 1,
            maximum: 127,
        }
    }
}
impl MidiDynamics {
    pub fn plain(&self) -> bool {
        *self == Self::default()
    }
    fn valid(&self) -> bool {
        self.percent <= 200
            && self.minimum > 0
            && self.minimum <= self.maximum
            && self.maximum <= 127
    }
    /// For note-ons only. The live monitor uses the same bounded arithmetic.
    pub fn apply(self, value: u8, offset: i16) -> u8 {
        if value == 0 || !self.valid() {
            return value;
        }
        let delta = (i32::from(value) - 64) * i32::from(self.percent);
        let scaled = (delta + delta.signum() * 50) / 100;
        (64 + scaled + i32::from(offset)).clamp(self.minimum.into(), self.maximum.into()) as u8
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiLength {
    #[default]
    Scale,
    Set,
    Add,
    Subtract,
    Gap,
    Overlap,
}
impl MidiLength {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scale => "Scale",
            Self::Set => "Set",
            Self::Add => "Add",
            Self::Subtract => "Subtract",
            Self::Gap => "Legato gap",
            Self::Overlap => "Legato overlap",
        }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MidiPitch {
    #[default]
    By,
    To(u8),
    InKey(i8),
}
impl MidiPitch {
    pub fn apply(self, key: u8, by: i16, tonic: i32) -> Option<u8> {
        let mapped = match self {
            Self::By => i32::from(key) + i32::from(by),
            Self::To(note) => i32::from(note),
            Self::InKey(steps) => {
                super::performance::stepped(i32::from(key), tonic.rem_euclid(12), i32::from(steps))
            }
        };
        u8::try_from(mapped).ok().filter(|&k| k <= 127)
    }
}
/// Grid is a note denominator (zero disables it). Delay uses 960 ticks per quarter.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MidiProperties {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groove: Option<std::sync::Arc<super::Groove>>,
    pub grid: u8,
    pub grid_offset: i16,
    pub swing: u16,
    pub tuplet: Option<(u8, u8)>,
    pub strength: u8,
    pub include: Option<u8>,
    pub random: u8,
    pub duration: u16,
    pub length_mode: MidiLength,
    pub length_ticks: u32,
    pub minimum_ticks: Option<u32>,
    pub maximum_ticks: Option<u32>,
    pub delay: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<i16>,
    #[serde(skip_serializing_if = "MidiDynamics::plain")]
    pub dynamics: MidiDynamics,
    pub velocity: i16,
    pub transpose: i16,
    pub pitch: MidiPitch,
}

impl Default for MidiProperties {
    fn default() -> Self {
        Self {
            groove: None,
            grid: 0,
            grid_offset: 0,
            swing: 0,
            tuplet: None,
            strength: 100,
            include: None,
            random: 0,
            duration: 100,
            length_mode: MidiLength::Scale,
            length_ticks: 240,
            minimum_ticks: None,
            maximum_ticks: None,
            delay: 0,
            delay_ms: None,
            dynamics: MidiDynamics::default(),
            velocity: 0,
            transpose: 0,
            pitch: MidiPitch::By,
        }
    }
}
impl MidiProperties {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    pub(super) fn check(&self) -> Result<()> {
        if let Some(groove) = &self.groove {
            groove.check()?;
            if self.grid != 0 {
                return Err("choose one groove or grid".into());
            }
        }
        if !matches!(self.grid, 0 | 1 | 2 | 4 | 8 | 16 | 32 | 64)
            || self.grid_offset.unsigned_abs() > 2000
            || self.swing > 300
            || self.strength > 100
            || self.random > 100
            || self.include.is_some_and(|n| n > 100)
            || self
                .tuplet
                .is_some_and(|(notes, beats)| notes == 0 || beats == 0)
            || !(1..=400).contains(&self.duration)
            || self.minimum_ticks == Some(0)
            || self.maximum_ticks == Some(0)
            || self
                .minimum_ticks
                .zip(self.maximum_ticks)
                .is_some_and(|(a, b)| a > b)
            || (self.length_mode == MidiLength::Set && self.length_ticks == 0)
            || self.delay.unsigned_abs() > 38400
            || self
                .delay_ms
                .is_some_and(|ms| ms.unsigned_abs() > 2000 || self.delay != 0)
            || self.transpose.unsigned_abs() > 127
            || matches!(self.pitch, MidiPitch::To(128..))
            || (self.pitch != MidiPitch::By && self.transpose != 0)
            || !self.dynamics.valid()
            || self.velocity.unsigned_abs() > 127
        {
            return Err("invalid MIDI Real-Time Properties".into());
        }
        Ok(())
    }
}

type Overrides = Vec<(std::ops::Range<u64>, MidiProperties)>;
impl super::Clip {
    pub fn set_midi_override(&mut self, value: Option<MidiProperties>) -> Result<()> {
        self.editable()?;
        if let Some(controls) = &value {
            controls.check()?;
        }
        self.props
            .notes
            .as_mut()
            .ok_or("choose a MIDI clip")?
            .properties = value;
        Ok(())
    }
}
impl super::Track {
    /// Tick ranges whose events follow clip settings, including neutral overrides.
    pub fn midi_override_ranges(&self, score: &Score) -> Result<Vec<std::ops::Range<u64>>> {
        if !self.has_clip_properties() {
            return Ok(Vec::new());
        }
        Ok(super::note_clips::heard_ticks(score, &self.clips)?
            .into_iter()
            .filter_map(|(index, range)| {
                self.clips[index]
                    .props
                    .notes
                    .as_ref()?
                    .properties
                    .as_ref()
                    .map(|_| range)
            })
            .collect())
    }
    pub fn has_clip_properties(&self) -> bool {
        self.clips.iter().any(|c| {
            c.props
                .notes
                .as_ref()
                .is_some_and(|n| n.properties.is_some())
        })
    }
}
impl Session {
    fn overrides(&self, track: usize) -> Result<Overrides> {
        let t = &self.tracks[track];
        if !t.has_clip_properties() {
            return Ok(Vec::new());
        }
        let mut ranges = Vec::new();
        let mut end = 0;
        for (i, range) in super::note_clips::heard_ticks(&Score::compile(self)?, &t.clips)? {
            if range.start < end {
                return Err("overlapping MIDI property windows".into());
            }
            end = range.end;
            if let Some(p) = t.clips[i]
                .props
                .notes
                .as_ref()
                .and_then(|n| n.properties.clone())
            {
                p.check()?;
                ranges.push((range, p));
            }
        }
        Ok(ranges)
    }

    pub fn has_midi_properties(&self) -> bool {
        self.tracks
            .iter()
            .any(|t| !t.props.midi_properties.is_plain() || t.has_clip_properties())
    }
    /// Bake only this window. Preserve the track settings for all other clips.
    pub fn write_midi_clip_properties(&mut self, track: usize, index: usize) -> Result<Notes> {
        self.staged(|doc| {
            let t = doc.tracks.get(track).ok_or("unknown track")?;
            t.thawed()?;
            let clip = t.clips.get(index).ok_or("choose a MIDI clip")?;
            let notes = clip.props.notes.as_ref().ok_or("choose a MIDI clip")?;
            let parts = t
                .audible_parts()
                .into_iter()
                .nth(index)
                .ok_or("unknown clip")?;
            if clip.muted || parts.len() != 1 || parts[0] != (clip.start..clip.end()) {
                return Err("Unmute and reveal the entire MIDI clip before writing".into());
            }
            let controls = notes
                .properties
                .as_ref()
                .unwrap_or(&t.props.midi_properties)
                .clone();
            let original = doc.clone();
            let before = doc.heard()?.tracks[track].midi.clone();
            let range = super::note_clips::heard_ticks(&Score::compile(doc)?, &t.clips)?
                .into_iter()
                .find(|(i, _)| *i == index)
                .ok_or("empty MIDI window")?
                .1;
            let neutral = (!t.props.midi_properties.is_plain()).then(MidiProperties::default);
            doc.tracks[track].clips[index].set_midi_override(neutral)?;
            let written = doc.apply_midi_properties(
                track,
                MidiProperties::default(),
                &vec![(range, controls)],
            )?;
            doc.settle_note_clips(Some(&original))?;
            let after = doc.heard()?;
            let same = before
                .as_ref()
                .zip(after.tracks[track].midi.as_ref())
                .is_some_and(|(left, right)| {
                    left.events.len() == right.events.len()
                        && left.events.iter().zip(right.events.iter()).all(|(a, b)| {
                            a.tick == b.tick
                                && a.status == b.status
                                && a.data == b.data
                                && a.meta == b.meta
                                && a.muted() == b.muted()
                        })
                });
            if !same {
                return Err(
                    "Writing just this clip would change playback. Write to Track instead".into(),
                );
            }
            Ok(written)
        })
    }

    /// Used on a playback copy or by Write to Track. Reset before editing so
    /// validation of the result cannot project the same operation twice.
    pub fn write_midi_properties(&mut self, track: usize) -> Result<Notes> {
        self.staged(|doc| {
            if track >= doc.tracks.len() {
                return Err("unknown track".into());
            }
            let overrides = doc.overrides(track)?;
            let t = &mut doc.tracks[track];
            t.thawed()?;
            if t.midi.is_none() {
                return Err("choose an instrument track".into());
            }
            if t.has_clip_properties() {
                for (clip, parts) in t.clips.iter().zip(t.audible_parts()) {
                    if clip
                        .props
                        .notes
                        .as_ref()
                        .is_some_and(|n| n.properties.is_some())
                        && (parts.len() != 1 || parts[0] != (clip.start..clip.end()))
                    {
                        return Err(
                            "Reveal the entire MIDI clip before writing its override".into()
                        );
                    }
                }
            }
            let settings = std::mem::take(&mut t.props.midi_properties);
            for clip in &mut t.clips {
                if clip.props.notes.is_some() {
                    clip.set_midi_override(None)?;
                }
            }
            doc.apply_midi_properties(track, settings, &overrides)
        })
    }

    pub(super) fn project_midi_properties(&mut self, source: &Session) -> Result<()> {
        let mut tracks = Vec::new();
        for (i, t) in self.tracks.iter_mut().enumerate() {
            let settings = std::mem::take(&mut t.props.midi_properties);
            if (settings.is_plain() && !source.tracks[i].has_clip_properties())
                || t.frozen.is_some()
            {
                continue;
            }
            if t.midi.is_none() {
                return Err("MIDI properties require an instrument track".into());
            }
            tracks.push((i, settings));
        }
        for (i, settings) in tracks {
            self.apply_midi_properties(i, settings, &source.overrides(i)?)?;
        }
        Ok(())
    }

    fn apply_midi_properties(
        &mut self,
        track: usize,
        controls: MidiProperties,
        overrides: &Overrides,
    ) -> Result<Notes> {
        controls.check()?;
        let score = Score::compile(self)?;
        let mut notes = Notes::new();
        for note in &score.notes[track] {
            if note.off.is_none() {
                return Err("MIDI properties need paired notes".into());
            }
            notes.insert((track, note.on));
        }
        let by_tick = |tick| {
            let index = overrides.partition_point(|(r, _)| r.end <= tick);
            overrides
                .get(index)
                .filter(|(r, _)| r.contains(&tick))
                .map_or(&controls, |(_, p)| p)
        };
        let rate = self.sample_rate;
        let shifted = |tick: u64, ms: i16| -> Result<u64> {
            if ms == 0 {
                return Ok(tick);
            }
            let frames = (i64::from(rate) * i64::from(ms.unsigned_abs()) + 500) / 1000;
            let at = score
                .frame_at_tick(tick)?
                .checked_add_signed(frames * i64::from(ms.signum()))
                .ok_or("MIDI millisecond delay goes outside the timeline")?;
            if at < score.frame_at_tick(0)? {
                return Err("MIDI millisecond delay precedes the song".into());
            }
            score.tick_at_frame(at)
        };
        let delay_events = |sheet: &mut super::phrases::Sheet| -> Result<()> {
            let mut moved = false;
            for (event, note) in &mut sheet.events {
                if note.is_none()
                    && event.meta.is_none()
                    && let Some(ms) = by_tick(event.tick).delay_ms
                {
                    event.tick = shifted(event.tick, ms)?;
                    moved = true;
                }
            }
            if moved {
                sheet.events.sort_by_key(|(event, _)| event.tick);
            }
            Ok(())
        };
        if notes.is_empty()
            && (controls.delay_ms.is_some() || overrides.iter().any(|(_, p)| p.delay_ms.is_some()))
        {
            self.each_sheet(&[track].into_iter().collect(), |_, _, sheet| {
                delay_events(sheet)
            })?;
        }
        if notes.is_empty() || (controls.is_plain() && overrides.is_empty()) {
            return Ok(notes);
        }
        let mut grids = std::collections::BTreeMap::new();
        for p in std::iter::once(&controls).chain(overrides.iter().map(|(_, p)| p)) {
            if p.grid != 0
                && (p.grid_offset != 0
                    || p.swing != 0
                    || p.tuplet.is_some()
                    || p.strength != 100
                    || p.include.is_some()
                    || p.random != 0)
            {
                grids
                    .entry(p)
                    .or_insert_with(|| super::quantize::playback_grid(self, p.clone()));
            }
        }
        self.perform_on(&notes, |_, ppq, sheet, selected| {
            let ticks = f64::from(ppq) / 960.;
            let resolution = ppq;
            let ppq = i128::from(ppq);
            let mut lengths = Vec::new();
            let mut needs_next = false;
            for &i in selected {
                let note = &mut sheet.notes[i];
                let controls = by_tick(note.start);
                if controls.is_plain() {
                    continue;
                }
                let original_tick = note.start;
                if let Some(groove) = &controls.groove {
                    groove.project_note(note, ticks, &groove.playback_feel())?;
                }
                let delay = (i128::from(controls.delay).abs() * ppq + 480) / 960
                    * i128::from(controls.delay.signum());
                let grid = i128::from(controls.grid);
                let mut tick = i128::from(note.start);
                if let Some(project) = grids.get(controls) {
                    let seed = note.start.rotate_left(16)
                        ^ u64::from(note.key.0) << 8
                        ^ u64::from(note.key.1);
                    tick = i128::from(project(note.start, seed));
                } else if grid > 0 {
                    let beat = ppq * 4;
                    let cell = (tick * grid + beat / 2) / beat;
                    tick = (cell * beat + grid / 2) / grid;
                }
                let length = i128::from(note.stop - note.start);
                needs_next |= matches!(controls.length_mode, MidiLength::Gap | MidiLength::Overlap);
                lengths.push((i, controls));
                note.start = u64::try_from(tick + delay)
                    .map_err(|_| "MIDI delay goes outside the timeline")?;
                note.stop = u64::try_from(tick + delay + length)
                    .map_err(|_| "MIDI duration exceeds the timeline")?;
                if let Some(ms) = controls.delay_ms {
                    note.start = shifted(note.start, ms)?;
                    note.stop = shifted(note.stop, ms)?;
                    if length > 0 && note.stop <= note.start {
                        note.stop = note
                            .start
                            .checked_add(1)
                            .ok_or("MIDI duration exceeds timeline")?;
                    }
                }
                note.key.1 = controls
                    .pitch
                    .apply(
                        note.key.1,
                        controls.transpose,
                        score.tonic_at(original_tick),
                    )
                    .ok_or("transposed MIDI note is out of range")?;
                note.velocity = controls.dynamics.apply(note.velocity, controls.velocity);
            }
            delay_events(sheet)?;
            let next =
                needs_next.then(|| super::performance::legato(sheet, selected, 0, resolution));
            let own = |ticks: u32| (i128::from(ticks) * ppq + 480) / 960;
            for (i, p) in lengths {
                let note = &mut sheet.notes[i];
                let length = i128::from(note.stop - note.start);
                let amount = own(p.length_ticks);
                let projected = match p.length_mode {
                    MidiLength::Scale => (length * i128::from(p.duration) + 50) / 100,
                    MidiLength::Set => amount,
                    MidiLength::Add => length + amount,
                    MidiLength::Subtract => length - amount,
                    MidiLength::Gap | MidiLength::Overlap => next
                        .as_ref()
                        .and_then(|ends| ends.get(&i))
                        .map_or(length, |end| {
                            let distance = i128::from(*end - note.start);
                            if p.length_mode == MidiLength::Gap {
                                distance - amount
                            } else {
                                distance + amount
                            }
                        }),
                };
                let low = p.minimum_ticks.map_or(0, own);
                let high = p.maximum_ticks.map_or(i128::MAX, own);
                let least = i128::from(
                    length > 0 || p.minimum_ticks.is_some() || p.length_mode != MidiLength::Scale,
                );
                let length = projected.clamp(low, high).max(least);
                note.stop = u64::try_from(i128::from(note.start) + length)
                    .map_err(|_| "MIDI duration exceeds the timeline")?;
            }
            Ok(())
        })
    }
}
