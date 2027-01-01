//! Changes to many notes at once: how hard they are played, how long they last
//! and how high they are. Lengths are given in ticks of the counter, of which a
//! quarter note has 960, whatever resolution the session has.
use super::*;
use midi::{Event, Score};
use phrases::Sheet;
use std::{collections::BTreeSet, ops::Range};

/// Notes by track and the place of the event that begins them.
pub type Notes = BTreeSet<(usize, usize)>;

/// From the first note to the last. The curve goes from -99, late, to 99, early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ramp<T> {
    pub from: T,
    pub to: T,
    pub curve: i8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Set(u8),
    Add(u8),
    Subtract(u8),
    /// In percent.
    Scale(u16),
    Smooth(Ramp<u8>),
    SmoothScale(Ramp<u16>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Velocity {
    pub on: bool,
    pub off: bool,
    pub how: Level,
    /// The lowest and the highest that may come out.
    pub limit: Option<(u8, u8)>,
    /// In percent, half of it up and half down.
    pub random: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Length {
    Set(u64),
    Add(u64),
    Subtract(u64),
    /// In percent.
    Scale(u16),
    Smooth(Ramp<u64>),
    SmoothScale(Ramp<u16>),
    /// Up to the next note, short of it by this much or, below zero, beyond it.
    Legato(i64),
    /// End a note this far ahead of the next one of its key, if it lasts longer.
    Part(u64),
    /// As long as the sustain pedal holds it. The pedal can go then.
    Pedal {
        delete: bool,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Duration {
    pub how: Length,
    pub limit: Option<(u64, u64)>,
    pub random: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pitch {
    /// Semitones.
    By(i16),
    To(u8),
    /// Steps of the scale that the key signature gives.
    InKey(i8),
}

/// Notes that begin within this many counter ticks make a chord.
const CHORD: u64 = 32;
pub(super) const PEDAL: u8 = 64;
const NONE: &str = "select notes first";
const UNMATCHED: &str = "choose MIDI notes that begin and end";

/// Ticks of the session for ticks of the counter.
fn own(ticks: u64, ppq: u16) -> u64 {
    let ticks = (u128::from(ticks) * u128::from(ppq) * 2 + 960) / 1920;
    u64::try_from(ticks).unwrap_or(u64::MAX)
}
/// The same numbers for the same seed, on any machine.
pub(super) struct Dice(pub(super) u64);
impl Dice {
    /// From -1 to 1.
    pub(super) fn roll(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) as f64 / u64::MAX as f64 * 2. - 1.
    }
    /// Up to half of these percent away.
    fn vary(&mut self, value: f64, percent: u8) -> f64 {
        match percent {
            0 => value,
            _ => value * (1. + self.roll() * f64::from(percent) / 200.),
        }
    }
}
impl<T: Copy + Into<f64>> Ramp<T> {
    fn at(&self, part: f64) -> f64 {
        let (from, to) = (self.from.into(), self.to.into());
        from + (to - from) * bent(part, self.curve)
    }
}
fn bent(part: f64, curve: i8) -> f64 {
    part.powf(4f64.powf(-f64::from(curve.clamp(-99, 99)) / 99.))
}
fn percent(all: &[u16]) -> Result<()> {
    match all.iter().all(|by| (1..=400).contains(by)) {
        true => Ok(()),
        false => Err("scale by 1 to 400 percent".into()),
    }
}
impl Velocity {
    fn changed(&self, old: u8, part: f64, dice: &mut Dice) -> u8 {
        let was = f64::from(old);
        let new = match self.how {
            Level::Set(to) => f64::from(to),
            Level::Add(by) => was + f64::from(by),
            Level::Subtract(by) => was - f64::from(by),
            Level::Scale(percent) => was * f64::from(percent) / 100.,
            Level::Smooth(ramp) => ramp.at(part),
            Level::SmoothScale(ramp) => was * ramp.at(part) / 100.,
        };
        let new = dice.vary(new.clamp(1., 127.), self.random).round();
        let (low, high) = self.limit.unwrap_or((1, 127));
        new.clamp(f64::from(low), f64::from(high)) as u8
    }
}

impl Session {
    /// Change only the playback switch of the selected notes, keeping release events intact.
    pub fn mute_notes(&mut self, notes: &Notes, muted: bool) -> Result<Notes> {
        self.perform_on(notes, |_, _, sheet, all| {
            for &n in all {
                let state = &mut sheet.notes[n].was;
                let mut data = state.take().unwrap_or_default();
                data.muted = muted;
                *state = data.boxed();
            }
            Ok(())
        })
    }
    /// The notes that begin in this range.
    pub fn notes_in(&self, tracks: &BTreeSet<usize>, range: Range<u64>) -> Result<Notes> {
        let score = Score::compile(self)?;
        let all = tracks
            .iter()
            .filter_map(|&i| Some((i, score.notes.get(i)?)));
        let all = all.flat_map(|(i, notes)| notes.iter().map(move |n| (i, n)));
        let all = all.filter(|(_, n)| n.off.is_some() && range.contains(&n.start));
        Ok(all.map(|(i, n)| (i, n.on)).collect())
    }
    /// Play notes harder or softer. Returns where they are now, as all of these do.
    pub fn change_velocity(&mut self, notes: &Notes, to: Velocity, seed: u64) -> Result<Notes> {
        if !to.on && !to.off {
            return Err("choose note on or note off velocities".into());
        }
        if to
            .limit
            .is_some_and(|(low, high)| low < 1 || low > high || high > 127)
        {
            return Err("limit velocities to a range from 1 to 127".into());
        }
        match to.how {
            Level::Scale(by) => percent(&[by])?,
            Level::SmoothScale(ramp) => percent(&[ramp.from, ramp.to])?,
            _ => {}
        }
        let mut dice = Dice(seed);
        let span = self.first_to_last(notes)?;
        self.perform_on(notes, |_, _, sheet, all| {
            for &n in all {
                let note = &mut sheet.notes[n];
                let part = part_of(note.start, &span);
                if to.on {
                    note.velocity = to.changed(note.velocity, part, &mut dice);
                }
                if to.off {
                    // A note on without velocity ends notes too, but has none.
                    note.off = (0x80, to.changed(note.off.1, part, &mut dice));
                }
            }
            Ok(())
        })
    }
    /// Make notes longer or shorter. They keep their beginnings, and each lasts
    /// a tick at least.
    pub fn change_duration(&mut self, notes: &Notes, to: Duration, seed: u64) -> Result<Notes> {
        if to.limit.is_some_and(|(low, high)| low > high) {
            return Err("the shortest duration is above the longest".into());
        }
        match to.how {
            Length::Scale(by) => percent(&[by])?,
            Length::SmoothScale(ramp) => percent(&[ramp.from, ramp.to])?,
            _ => {}
        }
        let mut dice = Dice(seed);
        let span = self.first_to_last(notes)?;
        self.perform_on(notes, |name, ppq, sheet, all| {
            let own = |ticks| own(ticks, ppq);
            let ends = match to.how {
                Length::Legato(gap) => legato(sheet, all, gap, ppq),
                Length::Part(gap) => parted(sheet, all, own(gap)),
                Length::Pedal { delete } => pedalled(sheet, all, delete, name)?,
                _ => BTreeMap::new(),
            };
            for &n in all {
                let note = &mut sheet.notes[n];
                let part = part_of(note.start, &span);
                let long = note.stop - note.start;
                if long == 0 {
                    // Restore Performance could not bring that back.
                    let text = "begins and ends at once. Trim its end first";
                    return Err(format!("a note on {name} {text}").into());
                }
                let was = long as f64;
                let ramp = |ramp: Ramp<u64>| {
                    let (from, to) = (own(ramp.from) as f64, own(ramp.to) as f64);
                    from + (to - from) * bent(part, ramp.curve)
                };
                let new = match to.how {
                    Length::Set(to) => own(to) as f64,
                    Length::Add(by) => was + own(by) as f64,
                    Length::Subtract(by) => was - own(by) as f64,
                    Length::Scale(percent) => was * f64::from(percent) / 100.,
                    Length::Smooth(to) => ramp(to),
                    Length::SmoothScale(ramp) => was * ramp.at(part) / 100.,
                    _ => ends.get(&n).map_or(was, |end| (end - note.start) as f64),
                };
                let mut new = dice.vary(new.max(0.), to.random).round() as u64;
                if let Some((low, high)) = to.limit {
                    new = new.clamp(own(low), own(high));
                }
                let stop = note.start.checked_add(new.max(1));
                note.stop = stop.ok_or("the notes go past the end of time")?;
            }
            Ok(())
        })
    }
    /// Play notes higher or lower.
    pub fn transpose_notes(&mut self, notes: &Notes, to: Pitch) -> Result<Notes> {
        let in_key = self.steps_in_key();
        self.perform_on(notes, |name, _, sheet, all| {
            for &n in all {
                let note = &mut sheet.notes[n];
                let key = i32::from(note.key.1);
                let key = match to {
                    Pitch::By(by) => key + i32::from(by),
                    Pitch::To(key) => i32::from(key),
                    Pitch::InKey(steps) => in_key(key, note.start, i32::from(steps)),
                };
                note.key.1 = u8::try_from(key).ok().filter(|k| *k < 128).ok_or_else(|| {
                    format!("a note on {name} would be out of the range of MIDI notes")
                })?;
            }
            Ok(())
        })
    }
    /// Where a key goes by so many steps of the scale that is in force at a tick. Without a
    /// key signature that is C major.
    pub fn steps_in_key(&self) -> impl Fn(i32, u64, i32) -> i32 + use<> {
        let keys = self.scales_by_tick();
        move |key, tick, steps| {
            let tonic = keys.range(..=tick).next_back();
            stepped(key, tonic.map_or(0, |k| *k.1), steps)
        }
    }
    /// The tonic of the major scale with the signs of the key, from each tick.
    fn scales_by_tick(&self) -> BTreeMap<u64, i32> {
        let midi = self.tracks.iter().filter_map(|t| t.midi.as_ref());
        let keys = midi.flat_map(|m| m.events.iter());
        let keys = keys.filter(|e| phrases::is_key(e));
        keys.map(|e| (e.tick, (i32::from(e.data[0] as i8) * 7).rem_euclid(12)))
            .collect()
    }
    /// The ticks where the first and the last of these notes begin.
    fn first_to_last(&self, notes: &Notes) -> Result<Range<u64>> {
        let ticks = notes.iter().map(|&(track, on)| {
            let midi = self.tracks.get(track)?.midi.as_ref()?;
            Some(midi.events.get(on)?.tick)
        });
        let ticks = ticks.collect::<Option<BTreeSet<_>>>().ok_or(NONE)?;
        let (first, last) = (ticks.first().ok_or(NONE)?, ticks.last().ok_or(NONE)?);
        Ok(*first..*last)
    }
    /// Change these notes, all or none.
    pub(super) fn perform_on(
        &mut self,
        notes: &Notes,
        mut change: impl FnMut(&str, u16, &mut Sheet, &BTreeSet<usize>) -> Result<()>,
    ) -> Result<Notes> {
        if notes.is_empty() {
            return Err(NONE.into());
        }
        let midi = |track: usize| self.tracks.get(track).is_some_and(|t| t.midi.is_some());
        if !notes.iter().all(|n| midi(n.0)) {
            return Err(UNMATCHED.into());
        }
        let names = self.tracks.iter().map(|t| t.name.clone());
        let names = names.collect::<Vec<_>>();
        let mut now = Notes::new();
        // The events that begin and end each note.
        let mut pairs = Vec::new();
        let tracks = notes.iter().map(|n| n.0).collect();
        self.staged(|doc| {
            doc.each_sheet(&tracks, |track, ppq, sheet| {
                let mut all = BTreeSet::new();
                for &(_, on) in notes.range((track, 0)..=(track, usize::MAX)) {
                    let note = sheet.events.get(on).filter(|(e, _)| e.on());
                    all.insert(note.and_then(|x| x.1).ok_or(UNMATCHED)?);
                }
                let old = all.iter().map(|&n| (n, sheet.notes[n].clone()));
                let old = old.collect::<Vec<_>>();
                change(&names[track], ppq, sheet, &all)?;
                for (n, old) in &old {
                    sheet.notes[*n].remember(old);
                }
                sheet.renew(&all);
                let events = sheet.events.iter().enumerate();
                let ons =
                    events.filter(|(_, (e, n))| e.on() && n.is_some_and(|n| all.contains(&n)));
                now.extend(ons.map(|(i, _)| (track, i)));
                let mut own = BTreeMap::<usize, [usize; 2]>::new();
                for (i, (e, n)) in sheet.events.iter().enumerate() {
                    if let Some(n) = n {
                        own.entry(*n).or_default()[usize::from(!e.on())] = i;
                    }
                }
                pairs.push((track, own.into_values().collect::<BTreeSet<_>>()));
                Ok(())
            })?;
            // Notes that never end can take the end of another.
            let score = Score::compile(doc)?;
            for (track, own) in &pairs {
                let made = score.notes[*track].iter();
                let made = made
                    .filter_map(|n| Some([n.on, n.off?]))
                    .collect::<BTreeSet<_>>();
                if made != *own {
                    let name = &names[*track];
                    return Err(format!("a note on {name} would end another of its key").into());
                }
            }
            Ok(())
        })?;
        Ok(now)
    }
}

fn part_of(at: u64, span: &Range<u64>) -> f64 {
    match span.end - span.start {
        0 => 0.,
        long => (at - span.start) as f64 / long as f64,
    }
}
/// Another step of a major scale. What lies between two steps stays as far
/// above the lower one.
pub(super) fn stepped(key: i32, tonic: i32, steps: i32) -> i32 {
    const SCALE: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
    let (octave, within) = ((key - tonic).div_euclid(12), (key - tonic).rem_euclid(12));
    let step = SCALE.iter().rposition(|s| *s <= within).unwrap_or(0);
    let to = octave * 7 + step as i32 + steps;
    let place = to.div_euclid(7) * 12 + SCALE[to.rem_euclid(7) as usize];
    tonic + place + within - SCALE[step]
}
/// Where notes end that last until the next one, or chord, begins.
pub(super) fn legato(
    sheet: &Sheet,
    all: &BTreeSet<usize>,
    gap: i64,
    ppq: u16,
) -> BTreeMap<usize, u64> {
    // The first note of a chord says what belongs to it.
    let near = |a: u64, b: u64| u128::from(b - a) * 960 <= u128::from(CHORD) * u128::from(ppq);
    let mut starts = BTreeSet::<u64>::new();
    let every = all.iter().map(|&n| sheet.notes[n].start);
    for start in every.collect::<BTreeSet<_>>() {
        if starts.last().is_none_or(|first| !near(*first, start)) {
            starts.insert(start);
        }
    }
    let far = own(gap.unsigned_abs(), ppq);
    let ends = all.iter().filter_map(|&n| {
        let start = sheet.notes[n].start;
        let next = starts.range(start.checked_add(1)?..).next()?;
        let end = match gap {
            0.. => next.saturating_sub(far),
            _ => next.saturating_add(far),
        };
        Some((n, end.max(start + 1)))
    });
    ends.collect()
}
/// Where notes end that would last into the next one of their key.
fn parted(sheet: &Sheet, all: &BTreeSet<usize>, gap: u64) -> BTreeMap<usize, u64> {
    let mut own = all
        .iter()
        .map(|&n| (n, &sheet.notes[n]))
        .collect::<Vec<_>>();
    own.sort_by_key(|(_, x)| (x.key, x.start));
    let pairs = own.windows(2).filter_map(|w| {
        let ((n, a), (_, b)) = (w[0], w[1]);
        let over = a.key == b.key && a.start < b.start && a.stop > b.start;
        over.then(|| (n, b.start.saturating_sub(gap).max(a.start + 1)))
    });
    pairs.collect()
}
/// Where notes end that the pedal holds, as a player hears them.
fn pedalled(
    sheet: &mut Sheet,
    all: &BTreeSet<usize>,
    delete: bool,
    name: &str,
) -> Result<BTreeMap<usize, u64>> {
    let pedal = |e: &Event| e.status >> 4 == 0xb && e.data[0] == PEDAL;
    // Events and notes of each channel since the pedal went down.
    let mut down: [Option<(Vec<usize>, Vec<usize>)>; 16] = Default::default();
    let mut ends = BTreeMap::new();
    let mut gone = BTreeSet::new();
    let mut up = |held: (Vec<usize>, Vec<usize>), at: u64| -> Result<()> {
        let (events, notes) = held;
        let meant = notes.iter().filter(|n| all.contains(n)).count();
        ends.extend(notes.iter().filter(|n| all.contains(n)).map(|n| (*n, at)));
        if delete && meant > 0 {
            if meant < notes.len() {
                return Err(format!(
                    "the pedal on {name} holds other notes too. Select them as well, or keep it"
                )
                .into());
            }
            gone.extend(events);
        }
        Ok(())
    };
    for (i, (e, n)) in sheet.events.iter().enumerate() {
        let own = &mut down[usize::from(e.status & 15)];
        if pedal(e) {
            match (own.as_mut(), e.data[1] >= 64) {
                (None, true) => *own = Some((vec![i], vec![])),
                (Some(own), true) => own.0.push(i),
                (Some(_), false) => {
                    let mut held = own.take().unwrap_or_default();
                    held.0.push(i);
                    up(held, e.tick)?;
                }
                (None, false) => {}
            }
        } else if let (Some(n), Some(own)) = (n, own)
            && !e.on()
        {
            own.1.push(*n);
        }
    }
    let end = sheet.end.tick;
    for held in down.into_iter().flatten() {
        up(held, end)?;
    }
    let mut i = 0;
    sheet.events.retain(|_| {
        i += 1;
        !gone.contains(&(i - 1))
    });
    Ok(ends)
}
