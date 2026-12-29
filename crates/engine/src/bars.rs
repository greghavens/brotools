//! Time put into the bars or taken out of them, and meters for stretches of
//! whole bars. What follows keeps its place in its bar.
use super::*;
use midi::{Event, Score};
use song::{METER, meters, tick_of};
use std::{collections::BTreeSet, ops::Range};

/// What moves with the meters when time is put in or taken out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Realign {
    Meter,
    /// Tempos, keys and MIDI tracks too, and with `samples` the audio tracks
    /// and memory locations.
    Bars {
        samples: bool,
    },
}
/// How far a new meter goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    End,
    /// As many whole bars as come closest to the next change of meter.
    Meter,
    /// This many bars become that many of the new meter.
    Bars {
        old: u64,
        new: u64,
    },
}

impl Session {
    /// The number of bars of a meter that comes closest to these bars.
    pub fn bars_for(&self, bar: u64, count: u64, meter: Meter) -> Result<u64> {
        meter.check()?;
        let song = self.gathered();
        let range = bar_range(&song, bar, count)?;
        Ok(fitting(range.end - range.start, meter, song.ppq))
    }
    /// Give a stretch of bars another meter. What it is longer or shorter by is
    /// put in or taken out at its end. Returns the bar behind the new ones.
    pub fn change_meter(
        &mut self,
        bar: u64,
        meter: Meter,
        reach: Reach,
        realign: Realign,
    ) -> Result<u64> {
        meter.check()?;
        self.staged(|doc| {
            let song = doc.gathered();
            let old = meters(&song);
            let from = tick_of(&old, song.ppq, first(bar))?;
            let next = old.range(from + 1..).next().map(|m| *m.0);
            let (end, new) = match (reach, next) {
                (Reach::End, _) | (Reach::Meter, None) => {
                    doc.set_meters(bar, from..u64::MAX, meter, None)?;
                    return Ok(bar);
                }
                (Reach::Meter, Some(next)) => (next, fitting(next - from, meter, song.ppq)),
                (Reach::Bars { old, new }, _) => (bar_range(&song, bar, old)?.end, new),
            };
            if new == 0 {
                return Err("choose one or more bars".into());
            }
            let there = old.range(..=from).next_back().map(|m| *m.1);
            let one = next.is_none_or(|n| n >= end) && there.unwrap_or_default() == meter;
            if one && matches!(reach, Reach::Bars { old, new } if old == new) {
                return bar.checked_add(new).ok_or(FAR.into());
            }
            // Its bytes say more than the meter does.
            let signs = song.events.iter().filter(|e| e.meta == Some(METER));
            let after = signs.take_while(|e| e.tick <= end).last();
            let after = after.map_or_else(|| Meter::default().data(), |e| e.data.clone());
            let long = new.checked_mul(meter.bar(song.ppq)).ok_or(FAR)?;
            let to = from.checked_add(long.div_ceil(64)).ok_or(FAR)?;
            if to > end {
                doc.put_ticks(end, to - end, realign)?;
            } else if to < end {
                doc.take_ticks(to..end, realign)?;
            }
            doc.set_meters(bar, from..to, meter, Some(after))?;
            doc.bar_behind(bar, new, to)
        })
    }
    /// The bar behind these new ones, if it can begin at this tick.
    fn bar_behind(&self, bar: u64, new: u64, to: u64) -> Result<u64> {
        let behind = bar.checked_add(new).ok_or(FAR)?;
        let song = self.gathered();
        match tick_of(&meters(&song), song.ppq, first(behind)).ok() == Some(to) {
            true => Ok(behind),
            false => Err(NO_TICK.into()),
        }
    }
    /// Put empty time ahead of a place, as long as it is from there to another
    /// one. With a meter it is whole bars of it, between the bars closest to
    /// these places. Returns the new ticks.
    pub fn insert_time(
        &mut self,
        from: Place,
        to: Place,
        meter: Option<Meter>,
        realign: Realign,
    ) -> Result<Range<u64>> {
        meter.map_or(Ok(()), Meter::check)?;
        self.staged(|doc| {
            let mut range = doc.stretch(from, to)?;
            let song = doc.gathered();
            // The meter that counts at a tick, and where it was signed.
            let sign = |tick: u64| {
                let signs = song.events.iter().filter(|e| e.meta == Some(METER));
                signs.take_while(|e| e.tick <= tick).last()
            };
            let Some(meter) = meter else {
                doc.put_ticks(range.start, range.end - range.start, realign)?;
                // The new time is counted as what it goes ahead of.
                let here = sign(range.start).filter(|e| e.tick == range.start && e.tick > 0);
                if let Some(here) = here {
                    let mut song = doc.gathered();
                    song.events.push(here.clone());
                    doc.put_song(song)?;
                }
                return Ok(range);
            };
            let all = meters(&song);
            let near = |place: Place, tick: u64| -> Result<(u64, u64)> {
                let begin = |bar| {
                    Ok::<_, Box<dyn std::error::Error>>((bar, tick_of(&all, song.ppq, first(bar))?))
                };
                let (this, next) = (
                    begin(place.bar)?,
                    begin(place.bar.checked_add(1).ok_or(FAR)?)?,
                );
                Ok(if next.1 - tick <= tick - this.1 {
                    next
                } else {
                    this
                })
            };
            let (bar, start) = near(from, range.start)?;
            let end = near(to, range.end)?.1;
            let new = fitting(end - start, meter, song.ppq);
            let long = new.checked_mul(meter.bar(song.ppq)).ok_or(FAR)?;
            range = start..start.checked_add(long.div_ceil(64)).ok_or(FAR)?;
            let after = sign(start).map_or_else(|| Meter::default().data(), |e| e.data.clone());
            doc.put_ticks(start, range.end - start, realign)?;
            doc.set_meters(bar, range.clone(), meter, Some(after))?;
            doc.bar_behind(bar, new, range.end)?;
            Ok(range)
        })
    }
    /// Take the time between two places out, with what is in it.
    pub fn cut_time(&mut self, from: Place, to: Place, realign: Realign) -> Result<()> {
        self.staged(|doc| {
            let range = doc.stretch(from, to)?;
            doc.take_ticks(range, realign)
        })
    }
    /// The ticks between two places, if time may be put in or taken out.
    fn stretch(&self, from: Place, to: Place) -> Result<Range<u64>> {
        self.tracks.iter().try_for_each(|t| t.thawed())?;
        let song = self.gathered();
        let all = meters(&song);
        let range = tick_of(&all, song.ppq, from)?..tick_of(&all, song.ppq, to)?;
        match range.start < range.end {
            true => Ok(range),
            false => Err("the end must be a later place than the start".into()),
        }
    }
    /// One meter in a range, and another behind it unless one begins there.
    fn set_meters(
        &mut self,
        bar: u64,
        range: Range<u64>,
        meter: Meter,
        after: Option<Vec<u8>>,
    ) -> Result<()> {
        let mut song = self.gathered();
        let all = meters(&song);
        let ahead = all.range(..range.start).map(|m| (*m.0, *m.1));
        let ahead = ahead.collect::<std::collections::BTreeMap<_, _>>();
        let before = ahead.last_key_value().map(|m| *m.1).unwrap_or_default();
        // Behind a bar that was cut short only a sign says where the next begins.
        let falls = tick_of(&ahead, song.ppq, first(bar)).ok() == Some(range.start);
        song.events
            .retain(|e| e.meta != Some(METER) || !range.contains(&e.tick));
        if meter != before || range.start == 0 || !falls {
            song.events.push(meter.sign(range.start));
        }
        // The earlier sign may count in the range, with bytes of its own.
        let signs = song.events.iter().filter(|e| e.meta == Some(METER));
        let own = signs.filter(|e| e.tick < range.end).max_by_key(|e| e.tick);
        let own = own.map_or_else(|| Meter::default().data(), |e| e.data.clone());
        let after = after.filter(|a| *a != own && !all.contains_key(&range.end));
        if let Some(after) = after {
            song.events.push(song::sign(range.end, METER, after));
        }
        self.put_song(song)
    }

    /// Put time into the bars ahead of this tick.
    pub(super) fn put_ticks(&mut self, at: u64, length: u64, realign: Realign) -> Result<()> {
        self.staged(|doc| {
            let mut song = doc.gathered();
            let place = |tick: &mut u64| -> Result<()> {
                // What the session begins with counts for the new time as well.
                if *tick >= at && *tick > 0 {
                    *tick = tick.checked_add(length).ok_or(FAR)?;
                }
                Ok(())
            };
            for e in &mut song.events {
                if realign != Realign::Meter || e.meta == Some(METER) {
                    place(&mut e.tick)?;
                }
            }
            if realign != Realign::Meter {
                song.spread.iter_mut().try_for_each(place)?;
            }
            let Realign::Bars { samples } = realign else {
                return doc.put_song(song);
            };
            let all = doc.gathered();
            doc.put_song(all)?;
            let to = at.checked_add(length).ok_or(FAR)?;
            let from = Score::compile(doc)?.frame_at_tick(at)?;
            doc.slide_ticks(at..at, to)?;
            doc.put_song(song)?;
            let long = Score::compile(doc)?.frame_at_tick(to)? - from;
            doc.put_frames(from, long, samples)
        })
    }
    /// Take these ticks out of the bars. Meters in them go, and what follows
    /// takes the one that counts ahead of them.
    pub(super) fn take_ticks(&mut self, range: Range<u64>, realign: Realign) -> Result<()> {
        self.staged(|doc| {
            let mut song = doc.gathered();
            let length = range.end - range.start;
            let mut events = Vec::new();
            // The last tempo in the range goes on counting behind it.
            let mut last = std::collections::BTreeMap::new();
            for mut e in song.events {
                let goes = realign != Realign::Meter || e.meta == Some(METER);
                if goes && range.contains(&e.tick) {
                    // Nothing counts ahead of what the session begins with.
                    if e.meta == Some(METER) && e.tick > 0 {
                        continue;
                    }
                    e.tick = range.start;
                    last.insert(e.meta, e);
                    continue;
                }
                if goes && e.tick >= range.end {
                    e.tick -= length;
                    if e.tick == range.start {
                        last.remove(&e.meta);
                    }
                }
                events.push(e);
            }
            events.extend(last.into_values());
            song.events = events;
            if realign != Realign::Meter {
                // The step that a tempo ended in is all there is of it now.
                song.spread
                    .retain(|t| !range.contains(t) && *t != range.end);
                let later = song.spread.iter_mut().filter(|t| **t > range.end);
                later.for_each(|t| *t -= length);
            }
            let Realign::Bars { samples } = realign else {
                return doc.put_song(song);
            };
            let all = doc.gathered();
            doc.put_song(all)?;
            let score = Score::compile(doc)?;
            let frames = score.frame_at_tick(range.start)?..score.frame_at_tick(range.end)?;
            doc.slide_ticks(range.clone(), range.start)?;
            doc.put_song(song)?;
            doc.take_frames(frames, samples)
        })
    }
    /// The tracks that move in frames, or only the automation of MIDI tracks.
    fn framed(&self, samples: bool) -> BTreeSet<usize> {
        let all = 0..self.tracks.len();
        all.filter(|&i| samples || self.tracks[i].midi.is_some())
            .collect()
    }
    /// Refuse if a clip that moves is locked, or part of the session would
    /// stay behind.
    fn free_from(&self, tracks: &BTreeSet<usize>, at: u64) -> Result<()> {
        let clips = tracks.iter().flat_map(|&i| &self.tracks[i].clips);
        clips.filter(|c| c.end() > at).try_for_each(|c| c.movable())
    }
    fn put_frames(&mut self, at: u64, length: u64, samples: bool) -> Result<()> {
        if length == 0 {
            return Ok(());
        }
        let tracks = self.framed(samples);
        self.free_from(&tracks, at)?;
        self.make_room(&tracks, at, length)?;
        self.open_automation(&tracks, at, length)?;
        if samples {
            let late = |frame: &mut u64| -> Result<()> {
                *frame = frame.checked_add(length).ok_or(FAR)?;
                Ok(())
            };
            for spot in &mut self.locations {
                if spot.start >= at {
                    late(&mut spot.start)?;
                }
                if let Some(end) = spot.end.as_mut().filter(|e| **e > at) {
                    late(end)?;
                }
            }
            if let Some(least) = self.minimum_frames.as_mut().filter(|m| **m > at) {
                late(least)?;
            }
        }
        Ok(())
    }
    fn take_frames(&mut self, range: Range<u64>, samples: bool) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let tracks = self.framed(samples);
        self.free_from(&tracks, range.end)?;
        self.clear_range(&tracks, range.clone(), true)?;
        self.close_automation(&tracks, range.clone())?;
        if samples {
            let place = |frame: u64| match frame < range.end {
                true => frame.min(range.start),
                false => frame - (range.end - range.start),
            };
            // One goes if all of it was cut.
            self.locations
                .retain(|l| !range.contains(&l.start) || l.end.is_some_and(|end| end > range.end));
            for spot in &mut self.locations {
                spot.start = place(spot.start);
                spot.end = spot.end.map(place);
            }
            self.minimum_frames = self.minimum_frames.map(place);
        }
        Ok(())
    }
}
const NO_TICK: &str = "the notes of this session have no tick where these bars end. \
                       Choose another meter or number of bars";
const FAR: &str = "this goes past the end of time";
fn first(bar: u64) -> Place {
    let (beat, tick) = (1, 0);
    Place { bar, beat, tick }
}
fn bar_range(song: &Song, bar: u64, count: u64) -> Result<Range<u64>> {
    if count == 0 {
        return Err("choose one or more bars".into());
    }
    let all = meters(song);
    let at = |bar| tick_of(&all, song.ppq, first(bar));
    Ok(at(bar)?..at(bar.checked_add(count).ok_or(FAR)?)?)
}
fn fitting(ticks: u64, meter: Meter, ppq: u16) -> u64 {
    let (ticks, bar) = (u128::from(ticks) * 64, u128::from(meter.bar(ppq)));
    u64::try_from((ticks * 2 + bar) / (bar * 2)).map_or(u64::MAX, |n| n.max(1))
}
impl Meter {
    fn sign(self, tick: u64) -> Event {
        song::sign(tick, METER, self.data())
    }
}
