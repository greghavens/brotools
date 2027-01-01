//! Where bar 1 begins and what number it has: Move Song Start and Renumber
//! Bars.
use super::*;
use bars::{FAR, by, narrow, widen};
use midi::Score;
use song::{METER, meters};
use std::ops::Bound;

/// The numbers that the first bar can have.
const NUMBERS: std::ops::RangeInclusive<i64> = -999_999..=999_999;

/// What goes along with the song start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Along {
    /// Everything stays where it is heard, and only the bars are counted from
    /// another place. That is a whole number of bars away.
    Nothing,
    /// Meters, tempos, keys and MIDI tracks, and with `samples` the audio
    /// tracks and memory locations.
    Bars { samples: bool },
}

impl Session {
    /// Begin the bars at another sample, and give the first one this number.
    pub fn move_song_start(&mut self, to: u64, along: Along, number: Option<i64>) -> Result<()> {
        self.staged(|doc| {
            if let Some(number) = number {
                doc.number(number)?;
            }
            let from = doc.song.as_ref().map_or(0, |s| s.start);
            if to == from {
                return Ok(());
            }
            doc.tracks.iter().try_for_each(|t| t.thawed())?;
            let mut song = doc.gathered();
            let Along::Bars { samples } = along else {
                doc.put_song(song)?;
                return if to < from {
                    doc.start_earlier(to)
                } else {
                    doc.start_later(to)
                };
            };
            song.start = to;
            doc.put_song(song)?;
            // The automation of MIDI tracks is in samples.
            let tracks = doc.framed(true, samples);
            if to > from {
                return doc.put_frames(0, to - from, &tracks, samples);
            }
            let lost = from - to;
            for track in tracks.iter().map(|&i| &doc.tracks[i]) {
                let what = if track.clips.iter().any(|c| c.start < lost) {
                    "a clip"
                } else if track.changes_ahead(lost) {
                    "automation"
                } else {
                    continue;
                };
                let name = &track.name;
                return Err(format!("{what} on {name} would lie before the session").into());
            }
            if samples
                && doc
                    .locations
                    .iter()
                    .any(|l| l.start < lost && !l.general.timeless)
            {
                return Err("a memory location would lie before the session".into());
            }
            doc.take_frames(0..lost, &tracks, samples)
        })
    }
    /// Count from the closest bar behind the start. What is ahead of it goes,
    /// apart from what counts there.
    fn start_later(&mut self, to: u64) -> Result<()> {
        let mut song = self.gathered();
        let score = Score::compile(self)?;
        // All places here are in 64ths of a tick, where every bar is whole,
        // and all times in one exact unit from the first tick on.
        let tempos = score.tempo_events();
        let hz = u128::from(self.sample_rate);
        let now = u128::from(to - song.start) * u128::from(song.ppq) * 64_000_000;
        let time = |place: u128| {
            let own = tempos.partition_point(|t| u128::from(t.0) * 64 <= place) - 1;
            let (tick, base, tempo) = tempos[own];
            (base * 64 + (place - u128::from(tick) * 64) * u128::from(tempo)) * hz
        };
        let own = tempos.partition_point(|t| t.1 * 64 * hz <= now) - 1;
        let (tick, base, tempo) = tempos[own];
        let since = now - base * 64 * hz;
        let place = u128::from(tick) * 64 + since / (u128::from(tempo) * hz);
        let tick = u64::try_from(place / 64)?;
        let all = meters(&song);
        let four = (&0, &Meter::default());
        let (&from, meter) = all.range(..=tick).next_back().unwrap_or(four);
        let (from, long) = (u128::from(from) * 64, u128::from(meter.bar(song.ppq)));
        let here = from + (place - from) / long * long;
        // A new meter begins a bar, however short the one ahead of it is.
        let later = (Bound::Excluded(tick), Bound::Unbounded);
        let next = all.range(later).next().map(|m| u128::from(*m.0) * 64);
        let next = (here + long).min(next.unwrap_or(u128::MAX));
        let there = match time(next) - now <= now - time(here) {
            true => next,
            false => here,
        };
        if there == 0 {
            return Err(NEAR.into());
        }
        if !there.is_multiple_of(64) {
            return Err(NO_TICK.into());
        }
        let there = u64::try_from(there / 64)?;
        let cut = 0..there;
        for (track, notes) in self.tracks.iter().zip(&score.notes) {
            let Some(midi) = &track.midi else { continue };
            let what = if notes.iter().any(|n| cut.contains(&midi.events[n.on].tick)) {
                "notes"
            } else if midi
                .events
                .iter()
                .any(|e| e.tick < there && phrases::is_mark(e))
            {
                "markers or lyrics"
            } else {
                continue;
            };
            let name = &track.name;
            return Err(format!("{what} on {name} would lie ahead of the song start").into());
        }
        let signs = song.events.iter().filter(|e| e.meta == Some(METER));
        let sign = signs.take_while(|e| e.tick <= there).last().cloned();
        let heard = self.lasting(&cut, &(0..self.tracks.len()).collect())?;
        narrow(&mut song, &cut, true);
        if let Some(mut sign) = sign {
            song.events.retain(|e| e.meta != Some(METER) || e.tick > 0);
            sign.tick = 0;
            song.events.push(sign);
        }
        song.start = score.frame_at_tick(there)?;
        let all = 0..self.tracks.len();
        self.slide_ticks(cut, by(there, 0), &all.clone().collect(), true)?;
        self.set_placed(all);
        self.put_song(song)?;
        self.sounds(&heard)
    }
    /// Count from a whole number of bars ahead of the start. They have the
    /// opening meter and tempo.
    fn start_earlier(&mut self, to: u64) -> Result<()> {
        let mut song = self.gathered();
        let score = Score::compile(self)?;
        let meter = meters(&song).get(&0).copied().unwrap_or_default();
        let bar = u128::from(meter.bar(song.ppq));
        // Samples and ticks, times what makes both whole.
        let sample = u128::from(song.ppq) * 1_000_000;
        let tick = u128::from(score.tempo_at_tick(0)) * u128::from(self.sample_rate);
        let ahead = |samples: u64| u128::from(samples) * sample * 64;
        let long = bar * tick;
        let most = ahead(song.start) / long;
        let bars = ((ahead(song.start - to) * 2 + long) / (long * 2)).min(most);
        if bars == 0 {
            return Err(NEAR.into());
        }
        if !(bars * bar).is_multiple_of(64) {
            return Err(NO_TICK.into());
        }
        let ticks = u64::try_from(bars * bar / 64)?;
        let samples = (u128::from(ticks) * tick * 2 + sample) / (sample * 2);
        song.start -= u64::try_from(samples)?.min(song.start);
        let heard = self.lasting(&(0..0), &Default::default())?;
        widen(&mut song, 0, ticks, true)?;
        let all = 0..self.tracks.len();
        self.slide_ticks(0..0, by(0, ticks), &all.clone().collect(), true)?;
        self.set_placed(all);
        self.put_song(song)?;
        self.sounds(&heard)
    }
    /// Give the bar with one number another, and all others along with it.
    /// Nothing else changes.
    pub fn renumber_bars(&mut self, from: i64, to: i64) -> Result<()> {
        let first = self.first_bar();
        if from < first {
            return Err(format!("the first bar is number {first}").into());
        }
        let number = to.checked_sub(from).and_then(|by| first.checked_add(by));
        self.number(number.ok_or(FAR)?)
    }
    /// The number of the first bar.
    pub fn first_bar(&self) -> i64 {
        self.bar_offset.saturating_add(1)
    }
    fn number(&mut self, first: i64) -> Result<()> {
        match NUMBERS.contains(&first) {
            true => self.bar_offset = first - 1,
            false => return Err(NUMBER.into()),
        }
        Ok(())
    }
    pub(super) fn check_number(&self) -> Result<()> {
        match NUMBERS.contains(&self.first_bar()) {
            true => Ok(()),
            false => Err(NUMBER.into()),
        }
    }
}
impl Track {
    /// Whether any of its automation changes in the first samples. What it
    /// opens with is no change.
    fn changes_ahead(&self, of: u64) -> bool {
        let own = |frame: u64| frame > 0 && frame < of;
        let gains = |all: &[GainPoint]| all.iter().any(|p| own(p.frame));
        let pans = |all: &[PanPoint]| all.iter().any(|p| own(p.frame));
        let mutes = |all: &[crate::MutePoint]| all.iter().any(|p| own(p.frame));
        let mut sends = self.routing.sends.iter();
        let places = self.routing.sends.iter().map(|s| &s.surround);
        let places = places.chain([&self.props.surround]).flatten();
        let moves = |s: &crate::Surround| crate::Axis::ALL.iter().any(|a| gains(&s.line(*a)));
        gains(&self.gain_points)
            || places.into_iter().any(|s| moves(s))
            || pans(&self.pan_points)
            || mutes(&self.mute_points)
            || sends.any(|s| gains(&s.gain_points) || pans(&s.pan_points) || mutes(&s.mute_points))
            || self
                .inserts
                .iter()
                .any(|i| i.moves.values().any(|p| gains(p)))
    }
}
pub(super) fn is_zero(n: &i64) -> bool {
    *n == 0
}
const NUMBER: &str = "the first bar can have a number from -999999 to 999999";
const NO_TICK: &str = "the notes of this session have no tick where such a bar begins";
const NEAR: &str = "on its own the song start moves by whole bars. \
                    Choose a place closer to another bar";
