//! Absolute-tick MIDI documents, sample clock, note pairing and native audition synth.
mod curve;
use super::{Frame, Result, Session};
pub(crate) use curve::Curve;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MidiTrack {
    #[serde(default, skip_serializing_if = "Patch::unchanged")]
    pub patch: Patch,
    pub format: u16,
    pub ppq: u16,
    pub events: Arc<Vec<Event>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub tick: u64,
    pub status: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<u8>,
    pub data: Vec<u8>,
    /// How the note that begins here was played, once a command changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Box<Played>>,
}

/// What Restore Performance brings back. Time and pitch say how far commands
/// have moved the note, so that a move by hand stays.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Played {
    /// A playback switch that follows this note through edits and copies.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// Ticks from where the note begins to where it was played.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub velocity: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<u8>,
    /// Semitones.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<i16>,
}
impl Played {
    fn valid(&self) -> bool {
        self.length != Some(0)
            && self.velocity.is_none_or(|v| (1..=127).contains(&v))
            && self.release.is_none_or(|v| v < 128)
    }
    /// Nothing, once the note is as it was played.
    pub(super) fn boxed(self) -> Option<Box<Self>> {
        (self != Self::default()).then(|| Box::new(self))
    }
}
/// The first of these values, unless it is back.
pub(super) fn first<T: PartialEq>(was: Option<T>, old: T, new: &T) -> Option<T> {
    Some(was.unwrap_or(old)).filter(|first| first != new)
}

impl Event {
    pub fn muted(&self) -> bool {
        self.was.as_ref().is_some_and(|p| p.muted)
    }
    pub fn has_performance(&self) -> bool {
        self.was.as_deref().is_some_and(|p| {
            p.start.is_some()
                || p.length.is_some()
                || p.velocity.is_some()
                || p.release.is_some()
                || p.key.is_some()
        })
    }
    pub fn valid(&self) -> bool {
        let played = |was: &Played| was.valid() && self.on();
        self.formed() && self.was.as_deref().is_none_or(played)
    }
    fn formed(&self) -> bool {
        if self.data.len() > 0x0fff_ffff {
            return false;
        }
        if self.status == 0xff {
            return match self.meta {
                Some(0x2f) => self.data.is_empty(),
                Some(0x51) => self.data.len() == 3 && self.data != [0, 0, 0],
                Some(0x58) => self.data.len() == 4 && self.data[0] != 0 && self.data[1] < 32,
                Some(0..=127) => true,
                _ => false,
            };
        }
        if self.meta.is_some() {
            return false;
        }
        match self.status {
            0x80..=0xef => {
                self.data.len()
                    == if matches!(self.status >> 4, 12 | 13) {
                        1
                    } else {
                        2
                    }
                    && self.data.iter().all(|v| *v < 128)
            }
            0xf0 | 0xf7 => true,
            _ => false,
        }
    }
    pub(super) fn on(&self) -> bool {
        self.status >> 4 == 9 && self.data[1] != 0
    }
    fn tempo(&self) -> u32 {
        u32::from_be_bytes([0, self.data[0], self.data[1], self.data[2]])
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Note {
    pub on: usize,
    pub off: Option<usize>,
    pub channel: u8,
    pub key: u8,
    pub velocity: u8,
    pub start: u64,
    pub stop: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Cue {
    pub frame: u64,
    pub tick: u64,
    pub name: String,
}

#[derive(Clone, Default)]
pub struct Score {
    clock: Option<Clock>,
    pub notes: Vec<Vec<Note>>,
    pub cues: Vec<Cue>,
    tonics: BTreeMap<u64, i32>,
    pub end: u64,
    pub unmatched: u64,
    pub silent: u64,
}

#[derive(Clone, PartialEq)]
pub(super) struct Clock {
    /// The frame of the first tick.
    pub start: u64,
    pub rate: u32,
    pub ppq: u16,
    // Tick, accumulated microseconds times PPQ, microseconds per quarter.
    pub segments: Vec<(u64, u128, u32)>,
    pub links: Vec<[u64; 2]>,
}

/// An immutable tempo map for MIDI clock workers, without note or cue data.
#[derive(Clone, PartialEq)]
pub struct BeatClock(Clock);
impl Score {
    pub fn tonic_at(&self, tick: u64) -> i32 {
        self.tonics
            .range(..=tick)
            .next_back()
            .map_or(0, |(_, key)| *key)
    }
    pub fn beat_clock(&self, rate: u32) -> BeatClock {
        BeatClock(self.timing(rate))
    }
}
impl BeatClock {
    /// MIDI timing clocks since the first tick, including fractional clocks.
    /// Extend the opening tempo backwards through any lead-in.
    pub fn phase(&self, frame: u64) -> f64 {
        let c = &self.0;
        let elapsed = (i128::from(frame) - i128::from(c.start)) * i128::from(c.ppq) * 1_000_000;
        let rate = u128::from(c.rate.max(1));
        let i = c
            .segments
            .partition_point(|s| s.1.saturating_mul(rate) <= elapsed.max(0) as u128);
        let (tick, base, tempo) = c.segments[i.saturating_sub(1)];
        let since = elapsed - (base * rate) as i128;
        let time = since as f64 / rate as f64;
        let ramp = c.curve(i.saturating_sub(1)).filter(|_| since >= 0);
        let ticks =
            tick as f64 + ramp.map_or_else(|| time / f64::from(tempo.max(1)), |r| r.ticks(time));
        ticks * 24. / f64::from(c.ppq.max(1))
    }
}
impl Clock {
    fn new(doc: &Session) -> Result<Option<Self>> {
        let mut division = None;
        let mut count = 0;
        doc.grouping.manual_tempo.validate()?;
        let fixed = doc.manual_tempo();
        let read_map = fixed.is_none() || !doc.grouping.tempo_links.is_empty();
        let mut changes = BTreeMap::from([(0, 500_000)]);
        if let Some(song) = &doc.song {
            song.validate()?;
            division = Some((1, song.ppq));
            if read_map {
                for event in song.events.iter().filter(|e| e.meta == Some(0x51)) {
                    changes.insert(event.tick, event.tempo());
                }
            }
        }
        for track in &doc.tracks {
            let Some(m) = &track.midi else { continue };
            m.patch.validate()?;
            count += 1;
            if m.format > 1
                || !(1..=32767).contains(&m.ppq)
                || *division.get_or_insert((m.format, m.ppq)) != (m.format, m.ppq)
                || !(track.routing.frozen || track.clips.iter().all(crate::Clip::holds_notes))
            {
                return Err("expected dedicated MIDI tracks with one metrical clock".into());
            }
            let mut previous = 0;
            for (i, event) in m.events.iter().enumerate() {
                if !event.valid()
                    || event.tick < previous
                    || event.tick - previous > 0x0fff_ffff
                    || (event.meta == Some(0x2f)) != (i + 1 == m.events.len())
                {
                    return Err(format!("invalid MIDI event {} in {}", i + 1, track.name).into());
                }
                previous = event.tick;
                if read_map && event.meta == Some(0x51) {
                    changes.insert(event.tick, event.tempo());
                }
            }
            if m.events.is_empty() {
                return Err("MIDI track lacks end event".into());
            }
        }
        // Audio-only sessions can also use a manual clock.
        if fixed.is_some() {
            division.get_or_insert((1, 960));
        }
        let Some((format, ppq)) = division else {
            if !doc.grouping.tempo_links.is_empty() {
                return Err("Continuous tempo has no conductor events".into());
            }
            return Ok(None);
        };
        if (format == 0 && count != 1) || count > 65535 {
            return Err("invalid MIDI track count".into());
        }
        let (mut base, mut previous, mut tempo) = (0u128, 0, 500_000u32);
        let mut segments = Vec::new();
        for (tick, value) in changes {
            base += u128::from(tick - previous) * u128::from(tempo);
            segments.push((tick, base, value));
            tempo = value;
            previous = tick;
        }
        let mut clock = Self {
            start: doc.song.as_ref().map_or(0, |s| s.start),
            rate: doc.sample_rate,
            ppq,
            segments,
            links: doc.grouping.tempo_links.clone(),
        };
        clock.interpolate()?;
        if let Some(micros) = fixed {
            clock.links.clear();
            clock.segments = vec![(0, 0, micros)];
        }
        Ok(Some(clock))
    }
    /// A place in the audio, in this many parts of a tick, an even number of
    /// them. An odd place lies somewhere between its neighbours. Time ahead of
    /// the first bar counts back at its tempo.
    pub(super) fn place(&self, frame: u64, parts: u128) -> Result<i128> {
        let rate = u128::from(self.rate.max(1));
        let elapsed = u128::from(frame.abs_diff(self.start)) * u128::from(self.ppq) * 1_000_000;
        let early = frame < self.start;
        let i = match early {
            true => 0,
            false => self.segments.partition_point(|s| s.1 * rate <= elapsed) - 1,
        };
        let (tick, base, tempo) = self.segments[i];
        let (past, step) = (elapsed - base * rate, u128::from(tempo) * rate);
        if !early && let Some(curve) = self.curve(i) {
            let offset = curve.ticks(past as f64 / rate as f64) * parts as f64;
            let units = offset.floor() as u128;
            let place = u128::from(tick)
                .checked_mul(parts)
                .and_then(|n| n.checked_add(units))
                .ok_or(FAR)?;
            return Ok(i128::try_from(place)?);
        }
        let whole = (u128::from(tick) + past / step).checked_mul(parts);
        let halves = past % step * (parts / 2);
        let part = halves / step * 2 + u128::from(!halves.is_multiple_of(step));
        let place = whole.and_then(|w| w.checked_add(part));
        let place = i128::try_from(place.ok_or(FAR)?)?;
        Ok(if early { -place } else { place })
    }
    /// The frame nearest to such a place, unless it is ahead of the session.
    pub(super) fn frame_at(&self, place: i128, parts: u128) -> Result<Option<u64>> {
        let far = place.unsigned_abs();
        let i = match place < 0 {
            true => 0,
            false => {
                self.segments
                    .partition_point(|s| u128::from(s.0) * parts <= far)
                    - 1
            }
        };
        let (tick, base, tempo) = self.segments[i];
        if place >= 0
            && let Some(curve) = self.curve(i)
        {
            let ticks = (far - u128::from(tick) * parts) as f64 / parts as f64;
            return Ok(Some(
                self.curved_frame(curve, ticks, self.rate)?
                    .checked_add(self.start)
                    .ok_or(FAR)?,
            ));
        }
        let past = (far - u128::from(tick) * parts).checked_mul(tempo.into());
        let time = base.checked_mul(parts).zip(past);
        let time = time.and_then(|(b, p)| b.checked_add(p)?.checked_mul(self.rate.into()));
        let whole = u128::from(self.ppq) * 1_000_000 * parts;
        let past = u64::try_from(time.and_then(|t| t.checked_add(whole / 2)).ok_or(FAR)? / whole)?;
        match place < 0 {
            true => Ok(self.start.checked_sub(past)),
            false => Ok(Some(self.start.checked_add(past).ok_or(FAR)?)),
        }
    }
    /// The first place that comes to this frame or a later one.
    pub(super) fn first_at(&self, frame: u64, parts: u128) -> Result<i128> {
        let fits = |place| -> Result<bool> {
            Ok(self.frame_at(place, parts)?.is_some_and(|f| f >= frame))
        };
        let (mut late, mut far) = (self.place(frame, parts)?, 1);
        // Rounded towards the first bar, which can be later.
        while !fits(late)? {
            late += far;
            far *= 2;
        }
        far = 1;
        while fits(late - far)? {
            far *= 2;
        }
        let mut early = late - far;
        while late - early > 1 {
            let middle = early + (late - early) / 2;
            match fits(middle)? {
                true => late = middle,
                false => early = middle,
            }
        }
        Ok(late)
    }
    /// Carry the exact pre-ramp remainder into the single sample rounding.
    fn curved_frame(&self, curve: Curve, ticks: f64, rate: u32) -> Result<u64> {
        let base = curve.base * u128::from(rate);
        let unit = u128::from(self.ppq) * 1_000_000;
        let offset = ((base % unit) as f64 + curve.time(ticks) * f64::from(rate)) / unit as f64;
        Ok(u64::try_from(base / unit + offset.round() as u128)?)
    }
    fn frame(&self, tick: u64) -> Result<u64> {
        let index = self.segments.partition_point(|s| s.0 <= tick) - 1;
        let (at, base, tempo) = self.segments[index];
        if let Some(curve) = self.curve(index) {
            let n = self.curved_frame(curve, (tick - at) as f64, self.rate)?;
            return self.start.checked_add(n).ok_or_else(|| FAR.into());
        }
        let numerator = (base + u128::from(tick - at) * u128::from(tempo)) * u128::from(self.rate);
        let denominator = u128::from(self.ppq) * 1_000_000;
        let past = u64::try_from((numerator + denominator / 2) / denominator)?;
        Ok(self
            .start
            .checked_add(past)
            .ok_or("a tick beyond the timeline")?)
    }
}

const FAR: &str = "a place beyond the timeline";

/// A fixed musical subdivision of the session quarter note or an integer
/// number of frames. These are control-side, sample-addressed operations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grid {
    #[default]
    Slip,
    Samples(u32),
    /// Every frame or every second of timecode, counted from its start.
    Frame(crate::timecode::Timecode),
    Second(crate::timecode::Timecode),
    Quarter,
    Eighth,
    EighthTriplet,
    Sixteenth,
    ThirtySecond,
}
impl Grid {
    /// How many lines a quarter note has, if the grid follows the bars.
    pub fn parts(self) -> Option<u128> {
        match self {
            Grid::Quarter => Some(1),
            Grid::Eighth => Some(2),
            Grid::EighthTriplet => Some(3),
            Grid::Sixteenth => Some(4),
            Grid::ThirtySecond => Some(8),
            _ => None,
        }
    }
}

impl Score {
    /// How many ticks a quarter note has.
    pub(crate) fn ppq(&self) -> u16 {
        self.clock.as_ref().map_or(960, |c| c.ppq)
    }
    pub fn has_clock(&self) -> bool {
        self.clock.is_some()
    }
    /// Whether every tick falls on the same frame in both.
    pub fn same_clock(&self, other: &Self) -> bool {
        self.clock == other.clock
    }

    /// Return the nearest absolute grid boundary. Round exact ties forward.
    /// An absent MIDI clock uses 120 BPM. Integer arithmetic avoids cumulative
    /// rounding at tempo changes, odd PPQs and long post-production timelines.
    pub fn snap(&self, frame: u64, rate: u32, grid: Grid) -> u64 {
        let parts = match grid {
            Grid::Slip => return frame,
            Grid::Samples(step) => {
                let step = u64::from(step.max(1));
                let before = frame / step * step;
                return nearest(frame, before, before.checked_add(step));
            }
            Grid::Frame(code) | Grid::Second(code) => {
                let n = code.at(frame, rate);
                let edge = |by: u64| match grid {
                    Grid::Frame(_) => code.spot(n.checked_add(by)?, rate),
                    _ => {
                        let second = code.rate.second(n).checked_add(by)?;
                        code.spot(code.rate.second_starts(second)?, rate)
                    }
                };
                // The first second can begin ahead of the timeline.
                return match (edge(0), edge(1)) {
                    (Some(before), after) => nearest(frame, before, after),
                    (None, after) => after.unwrap_or(frame),
                };
            }
            _ => match grid.parts() {
                Some(parts) => parts,
                None => return frame,
            },
        };
        if rate == 0 {
            return frame;
        }
        let start = self.start();
        let Some(frame) = frame.checked_sub(start) else {
            // Ahead of the first bar the grid goes on at its tempo.
            let step = u128::from(self.tempo_at_tick(0)) * u128::from(rate);
            let whole = 1_000_000 * parts;
            let n = (u128::from(start - frame) * whole * 2 + step - 1) / (step * 2);
            let back = u64::try_from((n * step + whole / 2) / whole);
            return back.map_or(0, |b| start.saturating_sub(b));
        };
        let rate = u128::from(rate);
        let mut tempo = 500000u128;
        let mut ppq = 1u128;
        let mut tick = 0u128;
        let mut base = 0u128;
        if let Some(clock) = &self.clock {
            ppq = u128::from(clock.ppq);
            let elapsed = u128::from(frame) * ppq * 1_000_000;
            let i = clock
                .segments
                .partition_point(|s| s.1 * rate <= elapsed)
                .saturating_sub(1);
            let (at, accumulated, value) = clock.segments[i];
            if let Some(curve) = clock.curve(i) {
                let ticks = curve.ticks((elapsed - accumulated * rate) as f64 / rate as f64);
                let prior = ((at as f64 + ticks) * parts as f64 / ppq as f64).floor() as u128;
                let boundary = |n| self.division(n, parts, rate);
                return start.saturating_add(nearest(
                    frame,
                    boundary(prior).unwrap_or(frame),
                    boundary(prior + 1),
                ));
            }
            tick = u128::from(at);
            base = accumulated;
            tempo = u128::from(value);
        }
        let elapsed = u128::from(frame) * ppq * 1_000_000;
        let ticks = (elapsed.saturating_sub(base * rate) + tick * tempo * rate) * parts;
        let prior = ticks / (tempo * ppq * rate);
        let boundary = |unit| self.division(unit, parts, rate);
        let near = nearest(frame, boundary(prior).unwrap_or(frame), boundary(prior + 1));
        start.saturating_add(near)
    }
    /// The sample of a line of the grid, counted from the first bar. None for
    /// a grid that does not follow the bars.
    pub fn grid_line(&self, n: u64, rate: u32, grid: Grid) -> Option<u64> {
        let place = self.division(n.into(), grid.parts()?, rate.into())?;
        self.start().checked_add(place)
    }
    /// The sample of a part of a quarter note, counted from the first bar.
    fn division(&self, unit: u128, parts: u128, rate: u128) -> Option<u64> {
        let ppq = self.clock.as_ref().map_or(1, |c| u128::from(c.ppq));
        let t = unit * ppq;
        let mut origin = 0;
        let mut at = 0;
        let mut speed = 500000;
        if let Some(clock) = &self.clock {
            let i = clock
                .segments
                .partition_point(|s| u128::from(s.0) * parts <= t)
                .checked_sub(1)?;
            let (first, accumulated, value) = clock.segments[i];
            if let Some(curve) = clock.curve(i) {
                let ticks = (t - u128::from(first) * parts) as f64 / parts as f64;
                return clock.curved_frame(curve, ticks, rate as u32).ok();
            }
            origin = accumulated;
            at = u128::from(first);
            speed = u128::from(value);
        }
        let denominator = ppq * 1_000_000 * parts;
        let numerator = (origin * parts + (t - at * parts) * speed) * rate;
        u64::try_from((numerator + denominator / 2) / denominator).ok()
    }
}

fn nearest(frame: u64, before: u64, after: Option<u64>) -> u64 {
    match after {
        Some(next) if frame.abs_diff(next) <= frame.abs_diff(before) => next,
        _ => before,
    }
}

impl Score {
    pub fn compile(doc: &Session) -> Result<Self> {
        match Clock::new(doc)? {
            Some(clock) => Self::timed(doc, clock, 0..doc.tracks.len()),
            None => Ok(Self {
                notes: vec![vec![]; doc.tracks.len()],
                ..Self::default()
            }),
        }
    }
    /// These tracks by this clock, whatever the session has.
    pub(super) fn timed(
        doc: &Session,
        clock: Clock,
        tracks: std::ops::Range<usize>,
    ) -> Result<Self> {
        let mut score = Self {
            notes: vec![vec![]; doc.tracks.len()],
            ..Self::default()
        };
        let all = doc.tracks.iter().enumerate();
        for (index, track) in all.filter(|t| tracks.contains(&t.0)) {
            let Some(m) = &track.midi else { continue };
            let notes = &mut score.notes[index];
            let mut active = BTreeMap::<(usize, u8), VecDeque<usize>>::new();
            let mut held: [Vec<usize>; 16] = Default::default();
            let mut pedal = [false; 16];
            let end = clock.frame(m.events.last().ok_or("missing end of track")?.tick)?;
            score.end = score.end.max(end);
            for (i, event) in m.events.iter().enumerate() {
                let frame = clock.frame(event.tick)?;
                if super::phrases::is_key(event) {
                    score.tonics.insert(
                        event.tick,
                        (i32::from(event.data[0] as i8) * 7).rem_euclid(12),
                    );
                }
                let channel = usize::from(event.status & 15);
                match event.status >> 4 {
                    9 if event.on() => {
                        active
                            .entry((channel, event.data[0]))
                            .or_default()
                            .push_back(notes.len());
                        notes.push(Note {
                            on: i,
                            off: None,
                            channel: channel as u8,
                            key: event.data[0],
                            velocity: event.data[1],
                            start: frame,
                            stop: end,
                        });
                    }
                    8 | 9 => {
                        let Some(n) = active
                            .get_mut(&(channel, event.data[0]))
                            .and_then(VecDeque::pop_front)
                        else {
                            score.unmatched += 1;
                            continue;
                        };
                        notes[n].off = Some(i);
                        if pedal[channel] {
                            held[channel].push(n)
                        } else {
                            notes[n].stop = frame
                        }
                    }
                    11 if event.data[0] == 64 => {
                        pedal[channel] = event.data[1] >= 64;
                        if !pedal[channel] {
                            for n in held[channel].drain(..) {
                                notes[n].stop = frame
                            }
                        }
                    }
                    // All sound off, the controllers back, and all notes off.
                    11 if event.data[0] >= 120 && event.data[0] != 122 => {
                        let mut over = vec![];
                        if event.data[0] != 121 {
                            let own = active.range_mut((channel, 0)..=(channel, 127));
                            over.extend(own.flat_map(|(_, all)| all.drain(..)));
                        }
                        if event.data[0] == 121 {
                            pedal[channel] = false;
                        }
                        if event.data[0] >= 123 && pedal[channel] {
                            held[channel].append(&mut over);
                        } else if event.data[0] < 123 {
                            over.append(&mut held[channel]);
                        }
                        over.into_iter().for_each(|n| notes[n].stop = frame);
                    }
                    15 if matches!(event.meta, Some(6 | 7)) => score.cues.push(Cue {
                        frame,
                        tick: event.tick,
                        name: String::from_utf8_lossy(&event.data).into_owned(),
                    }),
                    _ => {}
                }
            }
            score.unmatched += notes.iter().filter(|n| n.off.is_none()).count() as u64;
            score.silent += notes.iter().filter(|n| n.start == n.stop).count() as u64;
        }
        score.clock = Some(clock);
        score.cues.sort_by_key(|c| c.frame);
        Ok(score)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteEdit {
    pub channel: u8,
    pub key: u8,
    pub velocity: u8,
    pub tick: u64,
    pub length: u64,
}

impl Score {
    /// Tick closest to a timeline sample, retaining tick-domain data in the document.
    pub fn tick_at_frame(&self, frame: u64) -> Result<u64> {
        let clock = self.clock.as_ref().ok_or("add a MIDI track first")?;
        let rate = u128::from(clock.rate);
        if rate == 0 {
            return Err("invalid project rate".into());
        }
        let past = u128::from(frame.saturating_sub(clock.start));
        let elapsed = past * u128::from(clock.ppq) * 1_000_000;
        let i = clock
            .segments
            .partition_point(|s| s.1 * rate <= elapsed)
            .checked_sub(1)
            .ok_or("missing tempo")?;
        let (tick, base, tempo) = clock.segments[i];
        if let Some(curve) = clock.curve(i) {
            let time = (elapsed - base * rate) as f64 / rate as f64;
            return Ok(tick.saturating_add(curve.ticks(time).round() as u64));
        }
        let step = u128::from(tempo) * rate;
        let delta = (elapsed - base * rate + step / 2) / step;
        Ok(u64::try_from(u128::from(tick) + delta)?)
    }

    /// Every tempo as microseconds per quarter note, and where it begins.
    pub fn tempos(&self) -> Vec<(u64, u32)> {
        let Some(clock) = &self.clock else {
            return vec![(0, 500_000)];
        };
        let all = clock.segments.iter();
        all.filter_map(|s| Some((clock.frame(s.0).ok()?, s.2)))
            .collect()
    }

    /// The same by tick, with the microseconds up to there times the ticks in
    /// a quarter note.
    pub fn tempo_events(&self) -> Vec<(u64, u128, u32)> {
        let all = self.clock.as_ref().map(|c| c.segments.clone());
        all.unwrap_or_else(|| vec![(0, 0, 500_000)])
    }
    /// Ticks in a frame at the first tempo.
    pub(super) fn first_pace(&self) -> f64 {
        self.clock.as_ref().map_or(0., |c| {
            let quarter = f64::from(c.segments[0].2) * f64::from(c.rate) / 1e6;
            f64::from(c.ppq) / quarter
        })
    }
    /// The clock, or 120 BPM without one.
    pub(super) fn timing(&self, rate: u32) -> Clock {
        self.clock.clone().unwrap_or_else(|| Clock {
            start: 0,
            rate,
            ppq: 960,
            segments: vec![(0, 0, 500_000)],
            links: vec![],
        })
    }
    /// The frame that the first bar begins at.
    pub fn start(&self) -> u64 {
        self.clock.as_ref().map_or(0, |c| c.start)
    }

    pub fn tempo_at_tick(&self, tick: u64) -> u32 {
        self.clock.as_ref().map_or(500_000, |clock| {
            let i = clock.segments.partition_point(|s| s.0 <= tick);
            if let Some(curve) = clock.curve(i - 1) {
                return curve.micros((tick - curve.tick) as f64).round() as u32;
            }
            clock.segments[i - 1].2
        })
    }

    pub fn frame_at_tick(&self, tick: u64) -> Result<u64> {
        self.clock
            .as_ref()
            .ok_or("add a MIDI track first")?
            .frame(tick)
    }
}

impl Score {
    /// The tempo and the meter for plug-ins that follow them. A new meter begins a bar.
    /// Without one, a bar has four quarters.
    pub(super) fn tempo_map(&self, doc: &Session) -> super::plugins::Map {
        use super::plugins::{Map, Meter, Stretch};
        let clock = self.timing(doc.sample_rate);
        let meters = events(doc).filter(|e| e.meta == Some(0x58));
        let meters = meters.map(|e| (e.tick, (e.data[0].max(1), e.data[1].min(16))));
        let meters = BTreeMap::from_iter(meters);
        let mut ticks = meters
            .keys()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        ticks.extend(clock.segments.iter().map(|s| s.0));
        ticks.insert(0);
        let mut all = Vec::<Stretch>::with_capacity(ticks.len());
        for tick in ticks {
            let i = clock.segments.partition_point(|s| s.0 <= tick) - 1;
            let (begin, base, tempo) = clock.segments[i];
            let curve = clock.curve(i);
            let offset = (tick - begin) as f64;
            let base = base
                + curve.map_or_else(
                    || u128::from(tick - begin) * u128::from(tempo),
                    |c| c.time(offset).round() as u128,
                );
            let tempo = curve
                .map_or(tempo, |c| c.micros(offset).round() as u32)
                .max(1);
            let new = meters.get(&tick).copied();
            let meter = match all.last().map(|s| s.meter) {
                None => {
                    let (count, unit) = new.unwrap_or((4, 2));
                    Meter {
                        tick: 0,
                        beats: 0,
                        bars: 0,
                        count,
                        unit,
                        number: 0,
                    }
                }
                Some(old) => new.map_or(old, |(count, unit)| {
                    // What a new meter cuts short counts as a whole one.
                    let past = u128::from(tick - old.tick) << old.unit;
                    let whole = u128::from(clock.ppq) * 4;
                    let bar = whole * u128::from(old.count);
                    Meter {
                        tick,
                        beats: old.beats + past.div_ceil(whole) as u64,
                        bars: old.bars + past.div_ceil(bar) as u64,
                        count,
                        unit,
                        number: old.number + 1,
                    }
                }),
            };
            if let Some(last) = all.last()
                && (last.tempo, last.meter, last.curve) == (tempo, meter, curve)
            {
                continue;
            }
            all.push(Stretch {
                tick,
                base,
                curve,
                tempo,
                meter,
            });
        }
        Map {
            start: clock.start as i64,
            rate: clock.rate,
            ppq: clock.ppq,
            all,
            zero: 0,
        }
    }
}
/// Most beats one session may count, far beyond a day at any playable tempo.
const MAX_BEATS: usize = 1 << 22;
#[derive(Clone, Copy)]
pub(crate) struct ClickSpot {
    pub frame: u64,
    pub meter: Option<bool>,
    pub divisions: u16,
}
/// One bit per note and feel. A whole note contains 96 units, so
/// sixteenths take 6, 9 or 4 units for straight, dotted or triplet.
fn divisions(at: u64) -> u16 {
    let mut bits = 0;
    for (feel, whole) in [96u64, 144, 64].into_iter().enumerate() {
        for note in 0..5 {
            if at.is_multiple_of(whole >> note) {
                bits |= 1 << (5 * feel + note);
            }
        }
    }
    bits
}
impl Score {
    /// Every beat before the end, and whether it opens a bar. Without a meter
    /// a bar has four quarters.
    pub(super) fn beats(&self, doc: &Session, end: u64) -> Result<Vec<ClickSpot>> {
        let manual = doc
            .tracks
            .iter()
            .flat_map(|t| &t.inserts)
            .any(|i| i.plugin == "click" && i.params.get("meter").is_some_and(|v| *v <= 0.5));
        let mut meters = BTreeMap::from([(0, (4u8, 2u8))]);
        for event in events(doc).filter(|e| e.meta == Some(0x58)) {
            meters.insert(event.tick, (event.data[0], event.data[1]));
        }
        let clock = self.timing(doc.sample_rate);
        let mut out = Vec::new();
        let mut remaining = MAX_BEATS;
        let mut meters = meters.into_iter().peekable();
        while let Some((from, (count, unit))) = meters.next() {
            let until = meters.peek().map_or(u64::MAX, |m| m.0);
            // No beat is shorter than a tick.
            let unit = u32::from(unit).min((u32::from(clock.ppq) * 4).ilog2());
            let mut n = 0u64;
            let mut at = 0u64;
            let ppw = u128::from(clock.ppq) * 4;
            loop {
                // Compute both positions from the meter change to avoid drift.
                let beat = (u128::from(n) * ppw) >> unit;
                let grid = if manual {
                    u128::from(at) * ppw / 96
                } else {
                    u128::MAX
                };
                let past = beat.min(grid);
                let Some(tick) = u64::try_from(past).ok().and_then(|p| from.checked_add(p)) else {
                    break;
                };
                if tick >= until {
                    break;
                }
                let frame = clock.frame(tick)?;
                if frame >= end {
                    return Ok(out);
                }
                if remaining == 0 {
                    return Err("the session has too many beats to click".into());
                }
                remaining -= 1;
                let meter = (past == beat).then(|| {
                    let first = n.is_multiple_of(count.into());
                    n += 1;
                    first
                });
                let mut mask = 0;
                if past == grid {
                    mask = divisions(at);
                    // No other position can start even the shortest note.
                    at += [4, 6, 9]
                        .into_iter()
                        .map(|step| step - at % step)
                        .min()
                        .unwrap();
                }
                if let Some(ClickSpot {
                    frame: prev,
                    meter: held,
                    divisions,
                }) = out.last_mut()
                    && *prev == frame
                {
                    *held = held.or(meter);
                    *divisions |= mask;
                    continue;
                }
                out.push(ClickSpot {
                    frame,
                    meter,
                    divisions: mask,
                });
            }
        }
        Ok(out)
    }
    /// Notes of the scale in force from each frame, as twelve bits from C.
    pub(super) fn scales(&self, doc: &Session) -> Result<Vec<(u64, u16)>> {
        let mut out = Vec::new();
        let mut keys = events(doc)
            .filter(|e| e.meta == Some(0x59))
            .collect::<Vec<_>>();
        // Several ticks can share a frame. The last tick counts there.
        keys.sort_by_key(|e| e.tick);
        for event in keys {
            // Sharps or flats already settle the notes, minor or not.
            let &[sharps, _] = event.data.as_slice() else {
                continue;
            };
            let root = (i32::from(sharps as i8) * 7).rem_euclid(12);
            let steps = [0, 2, 4, 5, 7, 9, 11];
            let scale = steps.iter().fold(0, |s, n| s | 1 << ((root + n) % 12));
            out.push((self.frame_at_tick(event.tick)?, scale));
        }
        Ok(out)
    }
}
fn events(doc: &Session) -> impl Iterator<Item = &Event> {
    let sequences = doc.tracks.iter().filter_map(|t| t.midi.as_ref());
    let own = doc.song.iter().flat_map(|s| &s.events);
    own.chain(sequences.flat_map(|m| m.events.iter()))
}

/// A key signature or a concert-pitch chord label at a MIDI tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Harmony {
    Key { sharps: i8, minor: bool },
    Chord(String),
}
const CHORD: &[u8] = b"Bro Tools chord: ";
impl Harmony {
    pub fn label(&self) -> String {
        match self {
            Self::Chord(text) => text.clone(),
            Self::Key { sharps, minor } => {
                let major = [
                    "Cb", "Gb", "Db", "Ab", "Eb", "Bb", "F", "C", "G", "D", "A", "E", "B", "F#",
                    "C#",
                ];
                let minor_names = [
                    "Ab", "Eb", "Bb", "F", "C", "G", "D", "A", "E", "B", "F#", "C#", "G#", "D#",
                    "A#",
                ];
                let n = usize::try_from(i16::from(*sharps) + 7).unwrap_or(15);
                let (names, mode) = if *minor {
                    (&minor_names, "minor")
                } else {
                    (&major, "major")
                };
                format!("{} {mode}", names.get(n).unwrap_or(&"?"))
            }
        }
    }
    pub(crate) fn tagged(e: &Event) -> bool {
        e.meta == Some(0x59) || (e.meta == Some(1) && e.data.starts_with(CHORD))
    }
    pub(crate) fn read(e: &Event) -> Option<Self> {
        match (e.meta, e.data.as_slice()) {
            (Some(0x59), [n, m]) if (-7..=7).contains(&(*n as i8)) && *m <= 1 => Some(Self::Key {
                sharps: *n as i8,
                minor: *m == 1,
            }),
            (Some(1), data) => {
                let name = std::str::from_utf8(data.strip_prefix(CHORD)?).ok()?;
                Self::valid(name).then(|| Self::Chord(name.to_string()))
            }
            _ => None,
        }
    }
    fn valid(name: &str) -> bool {
        name.len() <= 128
            && !name.trim().is_empty()
            && name.chars().count() <= 32
            && !name.chars().any(char::is_control)
    }
}
impl Session {
    /// The last track at a tick takes precedence, as in the scale used for playback.
    pub fn harmony(&self, chords: bool) -> BTreeMap<u64, Harmony> {
        events(self)
            .filter_map(|e| {
                let item = Harmony::read(e)?;
                (matches!(item, Harmony::Chord(_)) == chords).then_some((e.tick, item))
            })
            .collect()
    }
    /// Changes are kept on the existing MIDI track, or the first MIDI track for new entries.
    pub fn set_harmony(&mut self, tick: u64, chords: bool, change: Option<Harmony>) -> Result<()> {
        let data = match change {
            None => None,
            Some(Harmony::Key { sharps, minor }) if !chords && (-7..=7).contains(&sharps) => {
                Some((0x59, vec![sharps as u8, u8::from(minor)]))
            }
            Some(Harmony::Chord(name)) if chords && Harmony::valid(&name) => {
                Some((1, [CHORD, name.trim().as_bytes()].concat()))
            }
            _ => return Err("choose a key or enter a chord of 1 to 32 characters".into()),
        };
        let here = |e: &Event| {
            e.tick == tick
                && Harmony::read(e).is_some_and(|h| matches!(h, Harmony::Chord(_)) == chords)
        };
        let tracks = self
            .tracks
            .iter()
            .enumerate()
            .filter_map(|(t, track)| Some((t, track.midi.as_ref()?)));
        let mut at = None;
        let mut first = None;
        for (t, midi) in tracks {
            first.get_or_insert(t);
            for e in midi.events.iter().filter(|e| e.tick == tick) {
                if !chords && e.meta == Some(0x59) && !here(e) {
                    return Err("an unknown key signature is already there".into());
                }
                if here(e) && at.replace(t).is_some() {
                    return Err(
                        "more than one change is at this tick. Resolve it in the MIDI tracks first"
                            .into(),
                    );
                }
            }
        }
        if at.is_none() && data.is_none() {
            return Err("no change at this tick".into());
        }
        let i = at.or(first).ok_or("create a MIDI track first")?;
        self.tracks[i].thawed()?;
        let mut next = self.clone();
        let midi = next.tracks[i].midi.as_mut().ok_or("no MIDI track")?;
        let rows = Arc::make_mut(&mut midi.events);
        rows.retain(|e| !here(e));
        if let Some((kind, data)) = data {
            let end = rows
                .last_mut()
                .filter(|e| e.meta == Some(0x2f))
                .ok_or("MIDI end event missing")?;
            end.tick = end.tick.max(tick);
            let pos = rows.partition_point(|e| e.tick < tick);
            rows.insert(pos, super::song::sign(tick, kind, data));
        }
        Score::compile(&next)?;
        self.check_frozen(&next)?;
        *self = next;
        Ok(())
    }
}
/// A transport setting independent of the song and MIDI conductor events.
/// Retain the last value when the conductor is re-enabled.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManualTempo {
    micros: u32,
    enabled: bool,
}
impl Default for ManualTempo {
    fn default() -> Self {
        Self {
            micros: 500_000,
            enabled: false,
        }
    }
}
impl ManualTempo {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
    pub fn micros(self) -> u32 {
        self.micros
    }
    pub(super) fn validate(self) -> Result<()> {
        if !(60_000..=12_000_000).contains(&self.micros) {
            return Err("Manual Tempo must be between 5 and 1000 BPM".into());
        }
        Ok(())
    }
}
impl Session {
    /// Explicit conductor events, including those ignored in manual mode.
    pub fn has_tempo_events(&self) -> bool {
        events(self).any(|e| e.meta == Some(0x51))
    }
    /// Microseconds per quarter note when the conductor is off.
    pub fn manual_tempo(&self) -> Option<u32> {
        let manual = self.grouping.manual_tempo;
        manual.enabled.then_some(manual.micros)
    }
    /// Pass None to play the conductor map again. As for tempo edits,
    /// settle the session against the old one to move tick-based clips.
    pub fn set_manual_tempo(&mut self, micros: Option<u32>) -> Result<()> {
        let manual = ManualTempo {
            enabled: micros.is_some(),
            micros: micros.unwrap_or(self.grouping.manual_tempo.micros),
        };
        manual.validate()?;
        self.grouping.manual_tempo = manual;
        Ok(())
    }
    pub fn require_conductor(&self) -> Result<()> {
        if self.manual_tempo().is_some() {
            return Err("Enable the Conductor in MIDI Controls to edit tempo events".into());
        }
        Ok(())
    }
}

/// Shape in beats per minute as a function of musical position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempoShape {
    Linear,
    SCurve,
    Exponential,
    Logarithmic,
}
impl Session {
    /// Interpolate to the next tempo event or hold this tempo until then.
    pub fn connect_tempo(&mut self, start: u64, connected: bool) -> Result<()> {
        self.require_conductor()?;
        let events = Score::compile(self)?.tempo_events();
        let from = events
            .binary_search_by_key(&start, |e| e.0)
            .map_err(|_| "Select a tempo event")?;
        let end = events
            .get(from + 1)
            .ok_or("Select an event followed by another tempo")?
            .0;
        let pair = [start, end];
        let mut next = self.clone();
        let links = &mut next.grouping.tempo_links;
        match (links.binary_search(&pair), connected) {
            (Ok(index), false) => {
                links.remove(index);
            }
            (Err(index), true) => links.insert(index, pair),
            _ => return Ok(()),
        }
        Score::compile(&next)?;
        self.check_frozen(&next)?;
        *self = next;
        Ok(())
    }

    /// Write ordinary MIDI tempo events, including exact endpoint tempos. Existing
    /// tempo events in the inclusive interval are replaced, leaving other events in order.
    pub fn tempo_ramp(
        &mut self,
        start: u64,
        end: u64,
        bpm: [f64; 2],
        shape: TempoShape,
        steps: u32,
    ) -> Result<()> {
        self.write_ramp(start, end, bpm, shape, steps, false)
    }
    /// As for tempo_ramp, joining the BPM of each consecutive pair of
    /// points continuously in musical time, even inside a single tick.
    pub fn continuous_tempo(
        &mut self,
        start: u64,
        end: u64,
        bpm: [f64; 2],
        shape: TempoShape,
        steps: u32,
    ) -> Result<()> {
        self.write_ramp(start, end, bpm, shape, steps, true)
    }
    fn write_ramp(
        &mut self,
        start: u64,
        end: u64,
        bpm: [f64; 2],
        shape: TempoShape,
        steps: u32,
        connected: bool,
    ) -> Result<()> {
        self.require_conductor()?;
        let span = end
            .checked_sub(start)
            .filter(|&n| n > 0)
            .ok_or("the end must follow the start")?;
        if !(1..=4096).contains(&steps) {
            return Err("choose 1 to 4096 tempo intervals".into());
        }
        let micros = |b: f64| -> Result<u32> {
            let n = (60_000_000. / b).round();
            if !(1.0..=16777215.).contains(&n) {
                return Err("tempo is outside the MIDI range".into());
            }
            Ok(n as u32)
        };
        let [a, b] = bpm;
        let (first, last) = (micros(a)?, micros(b)?);
        let count = span.min(u64::from(steps));
        let mut changes = Vec::with_capacity(count as usize + 1);
        for i in 0..=count {
            let offset = (u128::from(span) * u128::from(i) / u128::from(count)) as u64;
            let x = offset as f64 / span as f64;
            let at = match shape {
                TempoShape::Linear => a + (b - a) * x,
                TempoShape::SCurve => a + (b - a) * x * x * (3. - 2. * x),
                TempoShape::Exponential => a * (b / a).powf(x),
                TempoShape::Logarithmic => a + (b - a) * (1. + 9. * x).log10(),
            };
            let value = if i == 0 {
                first
            } else if i == count {
                last
            } else {
                micros(at)?
            };
            changes.push(tempo_event(start + offset, value));
        }
        self.replace_tempos(start..=end, &changes, connected)
    }
    /// Replace simultaneous tempo changes with one conductor event or delete
    /// the changes at this tick. The original opaque payload order is stable.
    pub fn set_tempo(&mut self, tick: u64, micros: Option<u32>) -> Result<()> {
        if micros.is_some_and(|m| !(1..=0x00ff_ffff).contains(&m)) {
            return Err("tempo must fit a positive 24-bit microsecond count".into());
        }
        let changes = micros.map(|m| tempo_event(tick, m));
        self.replace_tempos(tick..=tick, changes.as_slice(), false)
    }
    fn replace_tempos(
        &mut self,
        range: std::ops::RangeInclusive<u64>,
        changes: &[Event],
        connected: bool,
    ) -> Result<()> {
        self.require_conductor()?;
        let conductor = self
            .tracks
            .iter()
            .position(|t| t.midi.is_some())
            .filter(|_| self.song.is_none());
        let mut next = self.clone();
        if conductor.is_none() && self.song.is_none() {
            next.put_song(self.gathered())?;
        }
        // A new event inside a link divides it. Replacing a range keeps
        // the outer links up to its two new endpoints.
        let (start, end) = (*range.start(), *range.end());
        let links = &mut next.grouping.tempo_links;
        let previous = std::mem::take(links);
        for [a, b] in previous {
            if changes.is_empty() {
                if a != start && b != start {
                    links.push([a, b]);
                }
            } else if b <= start || a >= end {
                links.push([a, b]);
            } else {
                if a < start {
                    links.push([a, start]);
                }
                if b > end {
                    links.push([end, b]);
                }
            }
        }
        if connected {
            links.extend(changes.windows(2).map(|w| [w[0].tick, w[1].tick]));
        }
        links.sort_unstable();
        let replaced = |e: &Event| range.contains(&e.tick) && e.meta == Some(0x51);
        let insert = |events: &mut Vec<Event>| {
            if changes.is_empty() {
                return;
            }
            let mut both = Vec::with_capacity(events.len() + changes.len());
            let mut add = changes.iter().peekable();
            for event in events.drain(..) {
                while add.peek().is_some_and(|e| e.tick <= event.tick) {
                    both.push(add.next().unwrap().clone());
                }
                both.push(event);
            }
            both.extend(add.cloned());
            *events = both;
        };
        if let Some(song) = next.song.as_mut().map(Arc::make_mut) {
            if !song.spread.is_empty() {
                let touched = song
                    .events
                    .iter()
                    .filter(|e| replaced(e))
                    .chain(changes)
                    .map(|e| e.tick)
                    .collect::<std::collections::BTreeSet<_>>();
                song.spread.retain(|t| !touched.contains(t));
            }
            song.events.retain(|e| !replaced(e));
            insert(&mut song.events);
        }
        for (i, t) in next.tracks.iter_mut().enumerate() {
            let Some(seq) = &mut t.midi else { continue };
            let add = Some(i) == conductor && !changes.is_empty();
            if !add && !seq.events.iter().any(replaced) {
                continue;
            }
            let events = Arc::make_mut(&mut seq.events);
            events.retain(|e| !replaced(e));
            if add {
                let end = events.last_mut().ok_or("MIDI end event missing")?;
                end.tick = end.tick.max(*range.end());
                insert(events);
            }
        }
        Score::compile(&next)?;
        self.check_frozen(&next)?;
        *self = next;
        Ok(())
    }
}

fn tempo_event(tick: u64, micros: u32) -> Event {
    Event {
        tick,
        status: 0xff,
        meta: Some(0x51),
        data: micros.to_be_bytes()[1..].to_vec(),
        was: None,
    }
}

impl MidiTrack {
    /// Keep the clock and drop what plays. Something stays at the place of
    /// every note, as a file cannot hold a longer gap than it had.
    pub(super) fn hush(&mut self) {
        for e in Arc::make_mut(&mut self.events) {
            if matches!(e.status >> 4, 8 | 9) {
                *e = Event {
                    tick: e.tick,
                    status: 0xff,
                    meta: Some(1),
                    data: vec![],
                    was: None,
                };
            }
        }
    }
    /// The same clock and patch with nothing to play. The keys of the song stay
    /// if notes follow them.
    pub(super) fn bare(&self, name: &str, keys: bool) -> Self {
        let mut bare = Self::empty(self.ppq, name);
        (bare.format, bare.patch) = (self.format, self.patch);
        if keys {
            // Something stays in each place, as a file holds no long gaps.
            let keep = |e: &Event| matches!(e.meta, Some(0x51 | 0x58 | 0x59 | 0x2f));
            let empty = |e: &Event| Event {
                tick: e.tick,
                status: 0xff,
                meta: Some(1),
                data: vec![],
                was: None,
            };
            let all = self.events.iter();
            let all = all.map(|e| if keep(e) { e.clone() } else { empty(e) });
            bare.events = Arc::new(all.collect());
        }
        bare
    }
    pub fn empty(ppq: u16, name: &str) -> Self {
        Self {
            patch: Default::default(),
            format: 1,
            ppq,
            events: Arc::new(vec![
                Event {
                    tick: 0,
                    status: 255,
                    meta: Some(3),
                    data: name.as_bytes().to_vec(),
                    was: None,
                },
                Event {
                    tick: 0,
                    status: 255,
                    meta: Some(47),
                    data: vec![],
                    was: None,
                },
            ]),
        }
    }
}

/// Track-local native instrument settings. Envelopes fit within the scored note
/// so bounce length, source trims and repeat boundaries stay deterministic.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wave {
    #[default]
    Sine,
    Triangle,
    Saw,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Patch {
    pub wave: Wave,
    pub attack_ms: u16,
    pub decay_ms: u16,
    pub sustain_percent: u8,
    pub release_ms: u16,
    pub tuning_cents: i16,
}

impl Default for Patch {
    fn default() -> Self {
        Self {
            wave: Wave::Sine,
            attack_ms: 2,
            decay_ms: 0,
            sustain_percent: 100,
            release_ms: 8,
            tuning_cents: 0,
        }
    }
}
impl Patch {
    fn unchanged(&self) -> bool {
        *self == Self::default()
    }
    fn validate(self) -> Result<()> {
        if self.sustain_percent > 100 || self.tuning_cents.unsigned_abs() > 2400 {
            return Err("instrument sustain or tuning outside supported range".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Voice {
    step: u32,
    pub level: f32,
    pub duration: u64,
    attack: u64,
    decay: u64,
    sustain: f32,
    pub release: u64,
    table: usize,
}

impl Voice {
    fn envelope(&self, t: u64) -> f32 {
        let attack = t.min(self.attack) as f32 / self.attack as f32;
        let decay = if self.decay == 0 {
            if t < self.attack { 1. } else { self.sustain }
        } else {
            let fraction = t.saturating_sub(self.attack).min(self.decay) as f32 / self.decay as f32;
            1. + fraction * (self.sustain - 1.)
        };
        let release = (self.duration - t - 1).min(self.release) as f32 / self.release as f32;
        attack * decay * release
    }
}

#[derive(Default)]
pub(super) struct Instrument {
    tables: Vec<Vec<f32>>,
    lookup: BTreeMap<(u8, u8), usize>,
}
impl Instrument {
    /// Select an upper harmonic bound beneath Nyquist. The finite set of
    /// precomputed tables is shared by all tracks and voices in the plan.
    pub fn voice(&mut self, note: &Note, rate: u32, patch: Patch) -> Voice {
        let duration = note.stop - note.start;
        let tune = f64::from(patch.tuning_cents) / 100.;
        let hz = 440.0 * 2.0_f64.powf((f64::from(note.key) - 69. + tune) / 12.);
        let step = (hz * 4294967296. / f64::from(rate)).round() as u32;
        let mut harmonics = 1u8;
        while patch.wave != Wave::Sine
            && harmonics < 64
            && u64::from(step) * u64::from(harmonics) * 2 < (1 << 31)
        {
            harmonics *= 2;
        }
        let table = *self
            .lookup
            .entry((patch.wave as u8, harmonics))
            .or_insert_with(|| {
                let index = self.tables.len();
                self.tables.push(wavetable(patch.wave, harmonics));
                index
            });
        let millis = |ms: u16| {
            (u64::from(rate) * u64::from(ms) / 1000)
                .min(duration / 2)
                .max(1)
        };
        Voice {
            table,
            step,
            duration,
            level: if hz * 2. >= f64::from(rate) {
                0.
            } else {
                f32::from(note.velocity) / 127. * 0.12
            },
            attack: millis(patch.attack_ms),
            decay: u64::from(rate) * u64::from(patch.decay_ms) / 1000,
            sustain: f32::from(patch.sustain_percent) / 100.,
            release: millis(patch.release_ms),
        }
    }
    pub fn mix(
        &self,
        v: &Voice,
        elapsed: u64,
        trim: super::automation::Trim,
        mut curve: super::automation::Curve<'_>,
        out: &mut [Frame],
    ) {
        let wave = &self.tables[v.table];
        let mut phase = v.step.wrapping_mul(elapsed as u32);
        for (i, pair) in out.iter_mut().enumerate() {
            let t = elapsed + i as u64;
            let value = wave[(phase >> 20) as usize] * v.level * v.envelope(t) * curve.sample();
            let gains = trim.at(i + 1);
            pair[0] += value * gains[0];
            pair[1] += value * gains[1];
            phase = phase.wrapping_add(v.step);
        }
    }
}

fn wavetable(shape: Wave, harmonics: u8) -> Vec<f32> {
    let mut table = vec![0f32; 4096];
    for partial in 1..=harmonics {
        let k = f64::from(partial);
        let coefficient = match shape {
            Wave::Sine => 1.,
            Wave::Saw => 1. / k,
            Wave::Square if partial % 2 == 1 => 1. / k,
            Wave::Triangle if partial % 2 == 1 => {
                (if partial % 4 == 1 { 1. } else { -1. }) / (k * k)
            }
            _ => continue,
        };
        for (i, level) in table.iter_mut().enumerate() {
            let phase = std::f64::consts::TAU * (i as f64) * k / 4096.;
            *level += (phase.sin() * coefficient) as f32;
        }
    }
    let peak = table.iter().fold(0f32, |n, s| n.max(s.abs()));
    for level in &mut table {
        *level /= peak;
    }
    table
}
