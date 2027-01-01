//! Groove templates: where the beats of a performance lay beside the lines of a
//! bar, and how loud they were. Ticks are those of the counters, 960 to a quarter.
use super::*;
use beat_detective::Passage;
use performance::Notes;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use transients::Transient;

const QUARTER: f64 = 960.;
/// The parts of a tick in which the clock of the session counts here.
const PARTS: u128 = 16;
/// The most lines of a template, and the letters of what is said about it.
const MOST: usize = 65_536;
pub const COMMENT: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hit {
    /// Ticks behind its line, or ahead of it.
    pub offset: i32,
    pub velocity: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Groove {
    pub version: u32,
    pub bars: u32,
    pub beats: u8,
    pub unit: u8,
    /// Ticks from line to line.
    pub step: u32,
    pub comment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<GrooveOptions>,
    /// One for each line, from the first downbeat on.
    pub hits: Vec<Hit>,
}
/// Saved controls include slider positions even when switched off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrooveOptions {
    pub timing: (bool, u16),
    pub duration: (bool, u16),
    pub velocity: (bool, u16),
    pub pre: bool,
}
/// How much a template does, up to 200 percent of the way to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Feel {
    pub timing: Option<u16>,
    pub duration: Option<u16>,
    pub velocity: Option<u16>,
    /// To the nearest 16th note first.
    pub pre: bool,
}
impl Feel {
    fn check(&self) -> Result<()> {
        let all = [self.timing, self.duration, self.velocity];
        match all.iter().flatten().all(|p| *p <= 200) {
            true => Ok(()),
            false => Err("choose up to 200 percent of a groove".into()),
        }
    }
}
fn toward(from: f64, to: f64, percent: u16) -> f64 {
    from + (to - from) * f64::from(percent) / 100.
}
impl Groove {
    pub(super) fn project_note(
        &self,
        note: &mut phrases::Held,
        ticks: f64,
        feel: &Feel,
    ) -> Result<()> {
        let place = note.start as f64 / ticks;
        let (to, level, duration) = self.target(feel.first(place));
        let long = note.stop - note.start;
        // Audio tells no lengths, so each is half of a line's.
        let target_length = duration.map_or(f64::from(self.step) / 2., |n| n as f64);
        let long = match feel.duration {
            None | Some(0) => long,
            Some(p) => toward(long as f64, target_length * ticks, p)
                .round()
                .max(1.) as u64,
        };
        // No note begins ahead of the song.
        note.start = (feel.moved(place, to).max(0.) * ticks).round() as u64;
        let stop = note.start.checked_add(long);
        note.stop = stop.ok_or("a note ends beyond the timeline")?;
        if let Some(p) = feel.velocity {
            let new = toward(note.velocity.into(), level.into(), p);
            note.velocity = new.round().clamp(1., 127.) as u8;
        }

        Ok(())
    }
    pub(super) fn playback_feel(&self) -> Feel {
        self.options.map_or(
            Feel {
                timing: Some(100),
                ..Default::default()
            },
            |o| Feel {
                timing: o.timing.0.then_some(o.timing.1),
                duration: o.duration.0.then_some(o.duration.1),
                velocity: o.velocity.0.then_some(o.velocity.1),
                pre: o.pre,
            },
        )
    }
    /// Whether a file holds one that makes sense.
    pub fn check(&self) -> Result<()> {
        if self.version != 1 {
            return Err("it needs another version of Bro Tools".into());
        }
        if let Some(o) = self.options
            && [o.timing, o.duration, o.velocity].iter().any(|v| v.1 > 200)
        {
            return Err("groove options exceed 200 percent".into());
        }
        let meter = song::Meter {
            beats: self.beats,
            unit: self.unit,
        };
        meter.check()?;
        let long = 3840 / u64::from(self.unit) * u64::from(self.beats) * u64::from(self.bars);
        let fits = self.step > 0
            && self.hits.len() <= MOST
            && self.hits.len() as u64 * u64::from(self.step) == long
            && long > 0;
        let hit = |h: &Hit| {
            h.duration != Some(0)
                && h.offset.unsigned_abs() <= self.step
                && (1..128).contains(&h.velocity)
        };
        if !fits || !self.hits.iter().all(hit) || self.comment.chars().count() > COMMENT {
            return Err("it is damaged".into());
        }
        Ok(())
    }
    /// The bars and the meter.
    pub fn about(&self) -> String {
        let bars = if self.bars == 1 { "bar" } else { "bars" };
        format!("{} {bars} of {}/{}", self.bars, self.beats, self.unit)
    }
    /// Where something at this tick of the session goes, and how loud. The template
    /// begins with the song and comes again and again.
    fn target(&self, at: f64) -> (f64, u8, Option<u64>) {
        let step = f64::from(self.step);
        let n = (at / step).round();
        let hit = self.hits[n.rem_euclid(self.hits.len() as f64) as usize];
        (n * step + f64::from(hit.offset), hit.velocity, hit.duration)
    }
    /// The template of beats that were found: the frame, tick of the line and level
    /// of each. Lines without a beat go by those of their kind.
    pub(super) fn of(
        passage: &Passage,
        meter: song::Meter,
        beats: &[(u64, f64, f32)],
        attacks: &[Attack],
        comment: &str,
    ) -> Result<Self> {
        let ([start, end], [bar, beat, step]) = (passage.ends(), passage.grid());
        let long = end.1 - start.1;
        if start.1 % bar != 0. || long % bar != 0. {
            return Err("select whole bars, from one downbeat to another".into());
        }
        if long % step != 0. || long / step > MOST as f64 {
            return Err("these bars have no whole number of the notes in Contains".into());
        }
        let count = (long / step) as usize;
        let mut lengths = vec![None; count];
        let mut found = vec![None::<(f64, f64)>; count];
        for &(at, line, level) in beats {
            let n = ((line - start.1) / step).round();
            // The end is the downbeat of the bar behind.
            let Some(own) = found.get_mut(n as usize).filter(|_| n >= 0.) else {
                continue;
            };
            let off = passage.exact(at) - start.1 - n * step;
            if off.abs() <= step && own.is_none_or(|o| off.abs() < o.0.abs()) {
                *own = Some((off, f64::from(level) * 127.));
                lengths[n as usize] = attacks
                    .binary_search_by_key(&at, |a| a.at)
                    .ok()
                    .map(|i| attacks[i].ticks);
            }
        }
        if found.iter().all(Option::is_none) {
            return Err("no beats are found in the selection".into());
        }
        let kind = |n: usize| match n as f64 * step {
            at if at % bar == 0. => 0,
            at if at % beat == 0. => 1,
            _ => 2,
        };
        // The sums of offsets and of levels, with their counts, of each kind and of
        // all. Beats that were drawn by hand have no level.
        let mut sums = [[(0., 0.); 2]; 4];
        for (n, (offset, level)) in found
            .iter()
            .enumerate()
            .filter_map(|(n, f)| Some((n, (*f)?)))
        {
            for own in [kind(n), 3] {
                for (sum, x) in sums[own]
                    .iter_mut()
                    .zip([Some(offset), (level > 0.).then_some(level)])
                {
                    if let Some(x) = x {
                        *sum = (sum.0 + x, sum.1 + 1.);
                    }
                }
            }
        }
        let near = |n: usize, what: usize| {
            let all = [sums[kind(n)][what], sums[3][what]];
            let own = all.into_iter().find(|(_, count)| *count > 0.);
            own.map(|(sum, count)| sum / count)
        };
        let hits = found.iter().enumerate().map(|(n, own)| {
            let offset = own.map(|o| o.0).or_else(|| near(n, 0));
            let velocity = own.map(|o| o.1).filter(|v| *v > 0.);
            let velocity = velocity.or_else(|| near(n, 1));
            Hit {
                duration: lengths[n],
                offset: offset.unwrap_or(0.).round() as i32,
                velocity: velocity.unwrap_or(100.).round().clamp(1., 127.) as u8,
            }
        });
        let new = Self {
            version: 1,
            options: None,
            bars: (long / bar) as u32,
            beats: meter.beats,
            unit: meter.unit,
            step: step as u32,
            comment: comment.chars().take(COMMENT).collect(),
            hits: hits.collect(),
        };
        new.check()?;
        Ok(new)
    }
}
impl Session {
    /// How far each clip goes to the beats of a template. With `pre` they go to the
    /// bars and beats first. The passage tells what a clip stands for, and the tempo
    /// map of the session where that is.
    pub fn groove_moves(
        &self,
        clips: &Clips,
        passage: &Passage,
        pre: Option<&Conform>,
        (groove, timing): (&Groove, Option<u16>),
        frame: impl Fn(Place) -> u64,
    ) -> Result<ClipMoves> {
        groove.check()?;
        let clock = midi::Score::compile(self)?.timing(self.sample_rate);
        let ticks = f64::from(self.gathered().ppq) / QUARTER;
        // The bars ahead of the passage can have other meters than it has.
        let from = passage.ends()[0].1;
        let first = clock.place(frame(passage.place(from)), PARTS)?;
        let shift = (first as f64 / PARTS as f64 / ticks).round() - from;
        let to = |tick: f64| -> Result<u64> {
            let place = (tick * ticks * PARTS as f64).round() as i128;
            Ok(clock.frame_at(place, PARTS)?.unwrap_or(0))
        };
        let part = |from: u64, to: u64, percent: u16| {
            toward(from as f64, to as f64, percent).round().max(0.) as u64
        };
        self.moves_to(clips, |at, ahead| {
            let (mut own, mut new) = (passage.exact(at), at);
            let reach = |line| to(line + shift).is_ok_and(|f| f >= ahead);
            let aim = pre.and_then(|how| Some((how, passage.target(at, how.swing, reach)?)));
            if let Some((how, (line, [far, half]))) = aim {
                let near = |p: u8| far.round() * 100. <= half * f64::from(p);
                if !how.exclude.is_some_and(near) {
                    own = toward(own, line, how.strength.into());
                    // As Standard Conform rounds.
                    new = crate::quantize::toward(at, to(line + shift)?, how.strength);
                }
            }
            if let Some(timing) = timing {
                new = part(new, to(groove.target(own + shift).0)?, timing);
            }
            Ok(new.max(ahead))
        })
    }
    /// The same for the tempo map of the session.
    pub fn groove_quantize_moves(
        &self,
        clips: &Clips,
        groove: &Groove,
        feel: &Feel,
    ) -> Result<ClipMoves> {
        groove.check()?;
        feel.check()?;
        let clock = midi::Score::compile(self)?.timing(self.sample_rate);
        let ticks = f64::from(self.gathered().ppq) / QUARTER;
        self.moves_to(clips, |at, ahead| {
            let place = clock.place(at, PARTS)? as f64 / PARTS as f64 / ticks;
            let new = feel.moved(place, groove.target(feel.first(place)).0);
            if new == place {
                return Ok(at);
            }
            let place = (new * ticks * PARTS as f64).round() as i128;
            Ok(clock.frame_at(place, PARTS)?.unwrap_or(0).max(ahead))
        })
    }
    /// The same for the sounds within clips on Elastic Audio tracks, as
    /// `quantize_events` has it.
    pub fn groove_events<T: AsRef<[Transient]>>(
        &self,
        area: (&Clips, &std::ops::Range<u64>),
        found: &BTreeMap<usize, Vec<Vec<T>>>,
        groove: &Groove,
        feel: &Feel,
    ) -> Result<(WarpMoves, usize)> {
        groove.check()?;
        feel.check()?;
        let clock = midi::Score::compile(self)?.timing(self.sample_rate);
        let ticks = f64::from(self.gathered().ppq) / QUARTER;
        let frame = |tick: f64| -> Result<u64> {
            let place = (tick.max(0.) * ticks * PARTS as f64).round() as i128;
            Ok(clock.frame_at(place, PARTS)?.unwrap_or(0))
        };
        self.events_to(area, found, |at| {
            let place = clock.place(at, PARTS)? as f64 / PARTS as f64 / ticks;
            let first = feel.first(place);
            let line = (first / f64::from(groove.step)).round() as i128;
            let to = groove.target(first).0;
            Ok(Some((line, frame(to)?, frame(feel.moved(place, to))?)))
        })
    }
    pub fn groove_audio(&mut self, clips: &Clips, groove: &Groove, feel: &Feel) -> Result<()> {
        self.displace_noted(&self.groove_quantize_moves(clips, groove, feel)?)
    }
    /// Gives notes the timing, the lengths and the levels of a template. Returns
    /// where they are now.
    pub fn groove_notes(&mut self, notes: &Notes, groove: &Groove, feel: &Feel) -> Result<Notes> {
        groove.check()?;
        feel.check()?;
        let score = midi::Score::compile(self)?;
        self.perform_on(notes, |_, ppq, sheet, all| {
            let (old, before) = quantize::heard(&score, sheet)?;
            let ticks = f64::from(ppq) / QUARTER;
            for &n in all {
                let note = &mut sheet.notes[n];
                groove.project_note(note, ticks, feel)?;
            }
            let free = all.iter().copied().collect::<BTreeSet<_>>();
            quantize::settle(&score, sheet, all, (&old, &before), free, BTreeSet::new())?;
            Ok(())
        })
    }
}
impl Feel {
    /// Where something is before a template takes it.
    fn first(&self, place: f64) -> f64 {
        const SIXTEENTH: f64 = QUARTER / 4.;
        match self.pre {
            true => (place / SIXTEENTH).round() * SIXTEENTH,
            false => place,
        }
    }
    fn moved(&self, place: f64, to: f64) -> f64 {
        let first = self.first(place);
        self.timing.map_or(first, |p| toward(first, to, p))
    }
}
