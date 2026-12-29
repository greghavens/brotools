//! Notes entered one step at a time. This only keeps count of steps. Who calls
//! it brings the keys, and writes the notes that come out.
use super::*;
use std::collections::BTreeMap;

/// Steps of any note value and tuplet are whole numbers of these, so many of
/// them never drift. It divides by 32 and by everything up to 16.
const QUARTER: u64 = 32 * 720_720;
pub const TUPLET: u8 = 16;

/// How far one step goes, and how much of it sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// 1 to 64, as in 1/4.
    pub note: u8,
    pub shape: Shape,
    /// So many in the time of so many.
    pub tuplet: Option<(u8, u8)>,
    /// Percent of the spacing.
    pub length: u8,
}
impl Default for Step {
    fn default() -> Self {
        Self {
            note: 4,
            shape: Shape::Straight,
            tuplet: None,
            length: 100,
        }
    }
}
impl Step {
    fn spacing(&self) -> Result<u64> {
        if !self.note.is_power_of_two() || self.note > 64 {
            return Err("a step is a whole to a sixty-fourth note".into());
        }
        if !(1..=100).contains(&self.length) {
            return Err("notes last 1 to 100% of a step".into());
        }
        let whole = 4 * QUARTER / u64::from(self.note);
        let (many, time) = match self.shape {
            Shape::Straight => (1, 1),
            Shape::Dotted => (2, 3),
            Shape::Triplet => (3, 2),
        };
        let (own, of) = self.tuplet.unwrap_or((1, 1));
        if !(1..=TUPLET).contains(&own) || !(1..=TUPLET).contains(&of) {
            return Err(format!("a tuplet has 1 to {TUPLET} notes").into());
        }
        // A triplet of a tuplet is the only one that may not divide.
        let units = whole * time * u64::from(of);
        let by = many * u64::from(own);
        match units.is_multiple_of(by) {
            true => Ok(units / by),
            false => Err("use either a triplet or a tuplet".into()),
        }
    }
}
/// A note as it was entered, in ticks of the track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entered {
    pub channel: u8,
    pub key: u8,
    pub velocity: u8,
    pub tick: u64,
    pub length: u64,
}
/// A step that was made: a chord, or a rest without notes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Made {
    from: u64,
    to: u64,
    notes: Vec<Entered>,
}
/// What to do with the track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Write(Vec<Entered>),
    Remove(Vec<Entered>),
}

#[derive(Clone, Debug)]
pub struct Stepper {
    ppq: u16,
    /// The tick it began at, and the steps since.
    first: u64,
    at: u64,
    /// Keys of the chord being played, and how often each is still down. Two
    /// keyboards can hold the same one.
    chord: Vec<(u8, u8, u8)>,
    down: BTreeMap<(u8, u8), usize>,
    /// The steps the chord has lasted for, each with its spacing and length.
    held: Vec<(u64, u8)>,
    made: Vec<Made>,
    undone: Vec<Made>,
    /// The last move, for `cancel`. A new step brings what it made final.
    last: Option<(Turn, Vec<Made>)>,
}
#[derive(Clone, Copy, Debug)]
enum Turn {
    New,
    Undo,
    Redo,
}
impl Stepper {
    pub fn new(ppq: u16, tick: u64) -> Result<Self> {
        if ppq == 0 {
            return Err("a track has at least one tick to a quarter note".into());
        }
        Ok(Self {
            ppq,
            first: tick,
            at: 0,
            chord: vec![],
            down: BTreeMap::new(),
            held: vec![],
            made: vec![],
            undone: vec![],
            last: None,
        })
    }
    fn tick(&self, at: u64) -> Result<u64> {
        let unit = u128::from(QUARTER);
        let ticks = (u128::from(at) * u128::from(self.ppq) + unit / 2) / unit;
        let ticks = u64::try_from(ticks).ok();
        let tick = ticks.and_then(|t| self.first.checked_add(t));
        tick.ok_or_else(|| "the steps go past the end of time".into())
    }
    /// Where the next note goes.
    pub fn place(&self) -> Result<u64> {
        self.tick(self.at)
    }
    /// Whether keys are held, so that steps change their length.
    pub fn holds(&self) -> bool {
        !self.down.is_empty()
    }
    pub fn can_undo(&self) -> bool {
        match self.holds() {
            true => self.held.len() > 1,
            false => !self.made.is_empty(),
        }
    }
    pub fn can_redo(&self) -> bool {
        !self.holds() && !self.undone.is_empty()
    }
    /// A key went down. Keys pressed before the others are up are one chord.
    pub fn press(&mut self, channel: u8, key: u8, velocity: u8, step: &Step) -> Result<()> {
        if channel > 15 || key > 127 || !(1..=127).contains(&velocity) {
            return Err("not a MIDI note".into());
        }
        if self.down.is_empty() {
            let spacing = step.spacing()?;
            self.tick(self.at.checked_add(spacing).ok_or(FAR)?)?;
            self.chord.clear();
            self.held = vec![(spacing, step.length)];
        }
        *self.down.entry((channel, key)).or_default() += 1;
        if !self.chord.iter().any(|n| (n.0, n.1) == (channel, key)) {
            self.chord.push((channel, key, velocity));
        }
        Ok(())
    }
    /// A key went up. The chord is written once all of them are.
    pub fn release(&mut self, channel: u8, key: u8) -> Result<Option<Change>> {
        let Some(times) = self.down.get_mut(&(channel, key)) else {
            return Ok(None);
        };
        *times -= 1;
        if *times == 0 {
            self.down.remove(&(channel, key));
        }
        if !self.down.is_empty() {
            return Ok(None);
        }
        let (from, held) = (self.at, std::mem::take(&mut self.held));
        let chord = std::mem::take(&mut self.chord);
        let to = held.iter().map(|h| h.0).sum::<u64>() + from;
        // Only the last step of a longer note is cut short.
        let (last, part) = held.last().copied().ok_or("no step was made")?;
        let sounds = to - last + (u128::from(last) * u128::from(part) / 100) as u64;
        let tick = self.tick(from)?;
        let length = self.tick(sounds)?.saturating_sub(tick).max(1);
        let notes = chord.into_iter().map(|(channel, key, velocity)| Entered {
            channel,
            key,
            velocity,
            tick,
            length,
        });
        let notes = notes.collect::<Vec<_>>();
        self.go(Made {
            from,
            to,
            notes: notes.clone(),
        });
        Ok(Some(Change::Write(notes)))
    }
    fn go(&mut self, made: Made) {
        self.at = made.to;
        self.made.push(made);
        self.last = Some((Turn::New, std::mem::take(&mut self.undone)));
    }
    /// Takes back the last step, undo or redo, which could not be written.
    pub fn cancel(&mut self) {
        let Some((turn, undone)) = self.last.take() else {
            return;
        };
        let (from, to) = match turn {
            Turn::Undo => (&mut self.undone, &mut self.made),
            _ => (&mut self.made, &mut self.undone),
        };
        let Some(made) = from.pop() else { return };
        self.at = match turn {
            Turn::Undo => made.to,
            _ => made.from,
        };
        match turn {
            Turn::New => self.undone = undone,
            _ => to.push(made),
        }
    }
    /// Lengthen what is held, or leave a rest.
    pub fn next(&mut self, step: &Step) -> Result<()> {
        let spacing = step.spacing()?;
        let held = self.held.iter().map(|h| h.0).sum::<u64>();
        let to = (self.at + held).checked_add(spacing).ok_or(FAR)?;
        self.tick(to)?;
        if self.holds() {
            self.held.push((spacing, step.length));
        } else {
            self.go(Made {
                from: self.at,
                to,
                notes: vec![],
            });
        }
        Ok(())
    }
    /// Take back the last step of what is held, or the last chord or rest.
    pub fn undo(&mut self) -> Option<Change> {
        if self.holds() {
            if self.held.len() > 1 {
                self.held.pop();
            }
            return None;
        }
        let made = self.made.pop()?;
        self.at = made.from;
        let notes = made.notes.clone();
        self.undone.push(made);
        self.last = Some((Turn::Undo, vec![]));
        (!notes.is_empty()).then_some(Change::Remove(notes))
    }
    pub fn redo(&mut self) -> Option<Change> {
        if self.holds() {
            return None;
        }
        let made = self.undone.pop()?;
        self.at = made.to;
        let notes = made.notes.clone();
        self.made.push(made);
        self.last = Some((Turn::Redo, vec![]));
        (!notes.is_empty()).then_some(Change::Write(notes))
    }
    /// Forget what is held, as when the keyboard goes away.
    pub fn let_go(&mut self) {
        self.down.clear();
        self.chord.clear();
        self.held.clear();
    }
}
const FAR: &str = "the steps go past the end of time";
