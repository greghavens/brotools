//! The bars and tempos of a session that belong to no track, and Identify Beat.
//! Places that were identified stay on their samples: the tempo between two of
//! them is whatever makes the bars fit.
use super::*;
use midi::{Event, Score};
use std::{collections::BTreeMap, ops::Range};

const TEMPO: u8 = 0x51;
pub(super) const METER: u8 = 0x58;
const KEY: u8 = 0x59;
/// Microseconds in a quarter note. Beyond 1000 BPM the bars were misnamed.
const TEMPOS: Range<u32> = 60_000..1 << 24;

/// Tempo, meter and key changes, and the frame that the first bar begins at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Song {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start: u64,
    pub ppq: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}
impl Song {
    pub(super) fn validate(&self) -> Result<()> {
        let signs = |e: &Event| {
            let known = matches!(e.meta, Some(TEMPO | METER | KEY));
            e.status == 0xff && known && e.valid()
        };
        let sorted = self.events.windows(2).all(|e| e[0].tick <= e[1].tick);
        match (1..=32_767).contains(&self.ppq) && sorted && self.events.iter().all(signs) {
            true => Ok(()),
            false => Err("invalid tempo map".into()),
        }
    }
}
pub(super) fn sign(tick: u64, kind: u8, data: Vec<u8>) -> Event {
    Event {
        tick,
        status: 0xff,
        meta: Some(kind),
        data,
    }
}

/// Beats in a bar, and the note that counts as one: 1, 2, 4 up to 64.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meter {
    pub beats: u8,
    pub unit: u8,
}
impl Default for Meter {
    fn default() -> Self {
        Self { beats: 4, unit: 4 }
    }
}
impl Meter {
    pub(super) fn check(self) -> Result<()> {
        let unit = self.unit.is_power_of_two() && self.unit <= 64;
        match (1..=99).contains(&self.beats) && unit {
            true => Ok(()),
            false => Err("a meter has 1 to 99 beats of a whole to a 64th note".into()),
        }
    }
    /// Ticks in a beat, times 64.
    fn beat(self, ppq: u16) -> u64 {
        u64::from(ppq) * 4 * 64 / u64::from(self.unit.max(1))
    }
    /// Ticks in a bar, times 64.
    pub(super) fn bar(self, ppq: u16) -> u64 {
        self.beat(ppq) * u64::from(self.beats.max(1))
    }
    pub(super) fn data(self) -> Vec<u8> {
        vec![self.beats, self.unit.ilog2() as u8, 24, 8]
    }
    fn read(data: &[u8]) -> Self {
        Self {
            beats: data[0],
            unit: 1 << data[1].min(6),
        }
    }
}
/// Bars and beats count from 1, and a quarter note has 960 ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub bar: u64,
    pub beat: u32,
    pub tick: u32,
}
/// A spot in the audio and the bar and beat that it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beat {
    pub place: Place,
    pub meter: Meter,
}

pub(super) fn meters(song: &Song) -> BTreeMap<u64, Meter> {
    let all = song.events.iter().filter(|e| e.meta == Some(METER));
    all.map(|e| (e.tick, Meter::read(&e.data))).collect()
}
/// The tick of a place. A meter inside a bar cuts that bar short.
pub(super) fn tick_of(meters: &BTreeMap<u64, Meter>, ppq: u16, place: Place) -> Result<u64> {
    const FAR: &str = "this bar is too far away";
    if place.bar == 0 || place.beat == 0 {
        return Err("bars and beats count from 1".into());
    }
    let mut from = (0, 1, Meter::default());
    for (&tick, &meter) in meters {
        let bar = from.1 + ((tick - from.0) * 64).div_ceil(from.2.bar(ppq));
        if bar > place.bar {
            break;
        }
        from = (tick, bar, meter);
    }
    let (at, bar, meter) = from;
    if place.beat > meter.beats.into() {
        return Err(format!("a bar here has {} beats", meter.beats).into());
    }
    let into = u64::from(place.tick) * u64::from(ppq) * 64 / 960;
    if into >= meter.beat(ppq) {
        return Err("a beat here has fewer ticks".into());
    }
    let bars = (place.bar - bar).checked_mul(meter.bar(ppq)).ok_or(FAR)?;
    let beats = u64::from(place.beat - 1) * meter.beat(ppq);
    let ticks = bars.checked_add(beats + into).ok_or(FAR)?.div_ceil(64);
    let tick = at.checked_add(ticks).ok_or(FAR)?;
    let next = meters.range(at + 1..).next();
    match next.is_some_and(|n| tick >= *n.0) {
        true => Err("a new meter begins before this place".into()),
        false => Ok(tick),
    }
}

impl Session {
    /// Ticks in a quarter note, once there are any.
    pub fn ppq(&self) -> Option<u16> {
        let own = self.song.as_ref().map(|s| s.ppq);
        own.or_else(|| self.tracks.iter().find_map(|t| Some(t.midi.as_ref()?.ppq)))
    }
    /// The tempo map as one, whatever tracks its parts are on. Of two changes
    /// at one place the later track wins.
    pub(super) fn gathered(&self) -> Song {
        let signs = self.conductor().into_iter();
        let mut events = signs
            .map(|((kind, tick), data)| sign(tick, kind, data.to_vec()))
            .collect::<Vec<_>>();
        events.sort_by_key(|e| e.tick);
        Song {
            start: self.song.as_ref().map_or(0, |s| s.start),
            ppq: self.ppq().unwrap_or(960),
            events,
        }
    }
    /// Give the session this tempo map in place of what its tracks say.
    pub(super) fn put_song(&mut self, mut song: Song) -> Result<()> {
        song.events.sort_by_key(|e| e.tick);
        for midi in self.tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
            midi.format = 1;
            if midi.events.iter().any(is_sign) {
                Arc::make_mut(&mut midi.events).retain(|e| !is_sign(e));
            }
        }
        self.song = Some(Box::new(song));
        Score::compile(self).map(|_| ())
    }
    /// Say which bar and beat the ends of a range of audio are, or a lone spot
    /// if it is empty. The tempo inside follows, and every other tempo change
    /// stays on its sample and its beat. Notes move along with the bars.
    pub fn identify_beat(&mut self, range: Range<u64>, from: Beat, to: Beat) -> Result<()> {
        let one = range.start == range.end;
        if range.start > range.end {
            return Err("select a range first".into());
        }
        from.meter.check()?;
        to.meter.check()?;
        self.staged(|doc| {
            let mut song = doc.gathered();
            let score = Score::compile(doc)?;
            let ppq = song.ppq;
            let meters = meters(&song);
            let first = tick_of(&meters, ppq, from.place)?;
            if first > 0 && range.start <= song.start {
                return Err("bar 1 would lie before the start of the session".into());
            }
            // The end counts in the new meter.
            let inside = |frame: u64| range.start <= frame && frame <= range.end;
            let spot = |tick: u64| match score.has_clock() {
                true => score.frame_at_tick(tick),
                false => Ok(tick * u64::from(doc.sample_rate) / (2 * u64::from(ppq))),
            };
            let before = meters.range(..first).next_back().map(|m| *m.1);
            let before = before.unwrap_or_default();
            let mut kept = BTreeMap::new();
            for (&tick, &meter) in &meters {
                if tick != first && !inside(spot(tick)?) {
                    kept.insert(tick, meter);
                }
            }
            if before != from.meter || first == 0 {
                if from.place.beat != 1 || from.place.tick != 0 {
                    return Err("a new meter begins at the start of a bar".into());
                }
                kept.insert(first, from.meter);
            }
            let mut last = first;
            if !one {
                let ahead = kept.range(..=first).map(|m| (*m.0, *m.1)).collect();
                last = tick_of(&ahead, ppq, to.place)?;
                if last <= first {
                    return Err("the end must be a later beat than the start".into());
                }
                if kept.range(first + 1..=last).next().is_some() {
                    return Err("a later meter lies on a beat in between".into());
                }
                if to.meter != from.meter {
                    if to.place.beat != 1 || to.place.tick != 0 {
                        return Err("a new meter begins at the start of a bar".into());
                    }
                    kept.insert(last, to.meter);
                }
            }
            // Tempo changes as places that hold still, with the tempo from there.
            let old = score.tempo_events();
            let mut spots = Vec::<(u64, u64, u32, bool)>::new();
            for (tick, micros) in old {
                let frame = spot(tick)?;
                if !inside(frame) && tick != first && tick != last {
                    spots.push((tick, frame, micros, false));
                }
            }
            let tempo = score.tempo_at_tick(first);
            if first > 0 && !spots.iter().any(|s| s.0 == 0) {
                spots.push((0, song.start, score.tempo_at_tick(0), false));
            }
            spots.push((first, range.start, tempo, true));
            if !one {
                spots.push((last, range.end, tempo, true));
            }
            spots.sort_unstable();
            // A step down by one is where a tempo was spread, so it goes with it.
            let spread = |n: usize| n > 0 && !spots[n].3 && spots[n].2 + 1 == spots[n - 1].2;
            let near = |mut around: std::iter::Skip<std::slice::Iter<(u64, u64, u32, bool)>>| {
                around.next().is_some_and(|s| s.3)
            };
            let gone = (0..spots.len())
                .filter(|&n| spread(n) && (spots[n - 1].3 || near(spots.iter().skip(n + 1))))
                .collect::<Vec<_>>();
            for n in gone.into_iter().rev() {
                spots.remove(n);
            }
            if spots
                .windows(2)
                .any(|s| s[1].0 <= s[0].0 || s[1].1 <= s[0].1)
            {
                return Err("another tempo change lies in between, on a later beat".into());
            }
            song.start = spots[0].1;
            let unit = u128::from(ppq) * 1_000_000;
            let rate = u128::from(doc.sample_rate);
            let base = |frame: u64| {
                let past = u128::from(frame - song.start) * unit;
                (past + rate / 2) / rate
            };
            let mut tempos = BTreeMap::new();
            let mut heard = tempo;
            for n in 0..spots.len() {
                let (tick, frame, micros, new) = spots[n];
                let next = spots.get(n + 1);
                let Some(&(end, until, _, moved)) = next.filter(|s| new || s.3) else {
                    // Behind the last place it goes on as before it.
                    let on = if new && next.is_none() { heard } else { micros };
                    tempos.insert(tick, on);
                    continue;
                };
                debug_assert!(new || moved);
                // Whole microseconds rarely fit, so the last one is spread: some
                // ticks take one more, and the end is met exactly.
                let (ticks, time) = (u128::from(end - tick), base(until) - base(frame));
                let (short, more) = (time / ticks, (time % ticks) as u64);
                let fits = |m: u128| u32::try_from(m).ok().filter(|m| TEMPOS.contains(m));
                let error = "no tempo fits. Check the bars and beats";
                let short = fits(short).ok_or(error)?;
                let long = fits(u128::from(short) + 1).ok_or(error)?;
                if more > 0 {
                    tempos.insert(tick, long);
                }
                tempos.insert(tick + more, short);
                let near = if u128::from(more) * 2 >= ticks {
                    long
                } else {
                    short
                };
                heard = near;
            }
            // A meter that stays keeps its bytes.
            song.events.retain(|e| match e.meta {
                Some(METER) => {
                    let stays = kept.get(&e.tick) == Some(&Meter::read(&e.data));
                    stays && kept.remove(&e.tick).is_some()
                }
                kind => kind == Some(KEY),
            });
            let tempos = tempos
                .into_iter()
                .map(|(tick, micros)| sign(tick, TEMPO, micros.to_be_bytes()[1..].to_vec()));
            song.events.extend(tempos);
            let kept = kept.into_iter();
            song.events
                .extend(kept.map(|(tick, m)| sign(tick, METER, m.data())));
            doc.put_song(song)
        })
    }
}
fn is_sign(e: &Event) -> bool {
    e.status == 0xff && matches!(e.meta, Some(TEMPO | METER | KEY))
}
