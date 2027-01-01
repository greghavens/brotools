//! The bars and tempos of a session that belong to no track, and Identify Beat.
//! Places that were identified stay on their samples: the tempo between two of
//! them is whatever makes the bars fit.
use super::*;
use midi::{Event, Score};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::{Bound, Range},
};

const TEMPO: u8 = 0x51;
pub(super) const METER: u8 = 0x58;
const KEY: u8 = 0x59;
/// Microseconds in a quarter note. Beyond 1000 BPM the bars were misnamed.
const TEMPOS: Range<u32> = 60_000..1 << 24;

/// Tempo and meter changes, and the frame that the first bar begins at.
#[derive(Clone, Debug, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Song {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start: u64,
    pub ppq: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
    /// Ticks of tempos that are no change of their own. They make the one ahead
    /// end on its sample.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spread: Vec<u64>,
    /// Earlier tempos that tracks still have their places from, each once. They change
    /// nothing that is heard.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub was: Vec<Arc<timebase::Tempo>>,
}
#[cfg(debug_assertions)]
thread_local! {
    /// How often two tempo maps were compared event by event, for tests of what
    /// must not do so. Two that are shared are the same without that.
    #[doc(hidden)]
    pub static SONGS_COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
impl PartialEq for Song {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(debug_assertions)]
        SONGS_COMPARED.set(SONGS_COMPARED.get() + 1);
        let Self {
            start,
            ppq,
            events,
            spread,
            was: _,
        } = self;
        (start, ppq) == (&other.start, &other.ppq)
            && *events == other.events
            && *spread == other.spread
    }
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}
impl Song {
    pub(super) fn validate(&self) -> Result<()> {
        let signs = |e: &Event| {
            let known = matches!(e.meta, Some(TEMPO | METER));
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
        was: None,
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
    pub(super) fn beat(self, ppq: u16) -> u64 {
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
            // Beyond this no such note exists.
            unit: 1 << data[1].min(7),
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
        let past = u128::from(tick - from.0) * 64;
        let bar = from.1 + past.div_ceil(from.2.bar(ppq).into());
        if bar > place.bar.into() {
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
    let bars = (u128::from(place.bar) - bar).checked_mul(meter.bar(ppq).into());
    let beat = u128::from(u64::from(place.beat - 1) * meter.beat(ppq));
    let beat = bars.and_then(|b| b.checked_add(beat)).ok_or(FAR)?;
    let ticks = beat.checked_add(into.into()).ok_or(FAR)?.div_ceil(64);
    // The counter has to read the same there.
    let shown = (ticks * 64 - beat) * 960 / (64 * u128::from(ppq));
    if shown != place.tick.into() {
        return Err(
            "the notes of this session have no tick at this place. Choose one next to it".into(),
        );
    }
    let tick = u64::try_from(ticks).ok().and_then(|t| at.checked_add(t));
    let tick = tick.ok_or(FAR)?;
    let after = (Bound::Excluded(at), Bound::Unbounded);
    let next = meters.range(after).next();
    match next.is_some_and(|n| tick >= *n.0) {
        true => Err("a new meter begins before this place".into()),
        false => Ok(tick),
    }
}

/// A tempo that begins at a tick and a frame.
#[derive(Clone, Copy)]
struct Spot {
    tick: u64,
    frame: u64,
    /// The time up to it, as the clock counts it, unless it is a new place.
    base: Option<u128>,
}
/// What the tempos between places come to.
struct Fitted {
    start: u64,
    tempos: BTreeMap<u64, u32>,
    spread: Vec<u64>,
}
/// Lay tempos between places so that each is on its frame. Where neither end
/// is new, they stay as they were. `late` rounds the time of what stays behind
/// a new start up.
fn fit(spots: &[Spot], song: &Song, score: &Score, rate: u32, late: bool) -> Result<Fitted> {
    const NONE: &str = "no tempo fits. Check the bars and beats";
    let old = score.tempo_events();
    let spread = song.spread.iter().collect::<BTreeSet<_>>();
    let start = spots[0].frame;
    let unit = u128::from(song.ppq) * 1_000_000;
    let rate = u128::from(rate);
    let base = |spot: &Spot| match spot.base {
        None => Ok((u128::from(spot.frame - start) * unit + rate / 2) / rate),
        Some(base) => {
            // Counted from the old start.
            let time = base * rate + u128::from(song.start) * unit;
            let time = time.checked_sub(u128::from(start) * unit).ok_or(NONE)?;
            Ok::<_, Box<dyn std::error::Error>>(time / rate + u128::from(late && time % rate > 0))
        }
    };
    let mut out = Fitted {
        start,
        tempos: BTreeMap::new(),
        spread: vec![],
    };
    let mut heard = score.tempo_at_tick(
        spots
            .iter()
            .find(|s| s.base.is_none())
            .map_or(0, |s| s.tick),
    );
    for (n, spot) in spots.iter().enumerate() {
        let next = spots.get(n + 1);
        let new = |s: &Spot| s.base.is_none();
        let Some(end) = next.filter(|s| new(spot) || new(s)) else {
            if new(spot) {
                // Behind the last place it goes on as before it.
                out.tempos.insert(spot.tick, heard);
                continue;
            }
            let until = next.map_or(u64::MAX, |s| s.tick);
            let first = old.partition_point(|s| s.0 < spot.tick);
            for s in old[first..].iter().take_while(|s| s.0 < until) {
                out.tempos.insert(s.0, s.2);
                if spread.contains(&s.0) {
                    out.spread.push(s.0);
                }
            }
            continue;
        };
        // Whole microseconds rarely fit, so the last one is spread: some ticks
        // take one more, and the end is met exactly.
        let ticks = u128::from(end.tick - spot.tick);
        let time = base(end)?.checked_sub(base(spot)?).ok_or(NONE)?;
        let more = (time % ticks) as u64;
        let fits = |m: u128| u32::try_from(m).ok().filter(|m| TEMPOS.contains(m));
        let short = fits(time / ticks).ok_or(NONE)?;
        let long = fits(u128::from(short) + 1).ok_or(NONE)?;
        if more > 0 {
            out.tempos.insert(spot.tick, long);
            out.spread.push(spot.tick + more);
        }
        out.tempos.insert(spot.tick + more, short);
        heard = match u128::from(more) * 2 >= ticks {
            true => long,
            false => short,
        };
    }
    Ok(out)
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
            .filter(|((kind, _), _)| *kind != KEY)
            .map(|((kind, tick), data)| sign(tick, kind, data.to_vec()))
            .collect::<Vec<_>>();
        events.sort_by_key(|e| e.tick);
        let own = self.song.as_ref();
        Song {
            start: own.map_or(0, |s| s.start),
            ppq: self.ppq().unwrap_or(960),
            events,
            spread: own.map_or(vec![], |s| s.spread.clone()),
            was: own.map_or(vec![], |s| s.was.clone()),
        }
    }
    /// The meters as clicks follow them. Each one begins a bar, even if it is
    /// the same as the one before.
    pub(super) fn accents(&self) -> Vec<(u64, Meter)> {
        let mut out = vec![(0, Meter::default())];
        for ((_, tick), data) in self.conductor().range((METER, 0)..=(METER, u64::MAX)) {
            let meter = Meter::read(data);
            if *tick == 0 {
                out[0].1 = meter;
            } else {
                out.push((*tick, meter));
            }
        }
        out
    }
    /// Give the session this tempo map in place of what its tracks say. Keys
    /// stay on their tracks.
    pub(super) fn put_song(&mut self, mut song: Song) -> Result<()> {
        song.events.sort_by_key(|e| e.tick);
        for midi in self.tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
            midi.format = 1;
            if midi.events.iter().any(is_sign) {
                Arc::make_mut(&mut midi.events).retain(|e| !is_sign(e));
            }
        }
        self.song = Some(Arc::new(song));
        Score::compile(self).map(|_| ())
    }
    /// Say which bar and beat the ends of a range of audio are, or a lone spot
    /// if it is empty. The tempo inside follows, and every other tempo change
    /// stays on its sample and its tick. Notes move along with the bars. Later
    /// meters stay on their ticks as well, so the numbers of later bars change
    /// if the new meter is longer or shorter.
    pub fn identify_beat(&mut self, range: Range<u64>, from: Beat, to: Beat) -> Result<()> {
        self.identify(range, from, to, &[])
    }
    /// The same for beats in order, each at its frame, of which the first and
    /// the last are the ends. The bars have this meter up to the last beat, where
    /// one that began there before still does. With `stay` notes are heard where
    /// they were, to the closest tick, and get other bars and beats.
    pub fn mark_beats(&mut self, marks: &[(u64, Place)], meter: Meter, stay: bool) -> Result<()> {
        self.require_conductor()?;
        let [first, between @ .., last] = marks else {
            return Err("there are too few beats for a tempo".into());
        };
        let beat = |(_, place): &(u64, Place), meter| Beat {
            place: *place,
            meter,
        };
        self.staged(|doc| {
            let song = doc.gathered();
            doc.put_song(song.clone())?;
            let old = Score::compile(doc)?;
            let heard = doc.lasting(&(0..0), &BTreeSet::new())?;
            let mut after = meter;
            for (tick, own) in meters(&song) {
                if old.frame_at_tick(tick)? == last.0 {
                    after = own;
                }
            }
            let ends = (beat(first, meter), beat(last, after));
            doc.identify(first.0..last.0, ends.0, ends.1, between)?;
            if stay {
                let new = Score::compile(doc)?;
                let all = 0..doc.tracks.len();
                doc.slide_ticks(0..0, held(&old, &new)?, &all.clone().collect(), false)?;
                doc.set_placed(all);
            }
            doc.sounds(&heard)
        })
    }
    fn identify(
        &mut self,
        range: Range<u64>,
        from: Beat,
        to: Beat,
        between: &[(u64, Place)],
    ) -> Result<()> {
        self.require_conductor()?;
        let one = range.start == range.end;
        if range.start > range.end {
            return Err("select a range first".into());
        }
        from.meter.check()?;
        to.meter.check()?;
        let to = if one { from } else { to };
        self.staged(|doc| {
            let mut song = doc.gathered();
            doc.put_song(song.clone())?;
            let score = Score::compile(doc)?;
            let ppq = song.ppq;
            // Places count from the meters ahead. Those in the range go.
            let (mut kept, mut later) = (BTreeMap::new(), BTreeMap::new());
            for e in song.events.iter().filter(|e| e.meta == Some(METER)) {
                let frame = score.frame_at_tick(e.tick)?;
                if frame < range.start {
                    kept.insert(e.tick, Meter::read(&e.data));
                } else if frame > range.end {
                    later.insert(e.tick, Meter::read(&e.data));
                }
            }
            let first = tick_of(&kept, ppq, from.place)?;
            if first > 0 && range.start <= song.start {
                return Err("the first bar would lie before the start of the session".into());
            }
            if kept.last_key_value().is_some_and(|m| *m.0 > first) {
                return Err("an earlier meter lies on a later beat".into());
            }
            kept.remove(&first);
            let before = kept.last_key_value().map(|m| *m.1).unwrap_or_default();
            let opens = |b: Beat| match b.place.beat == 1 && b.place.tick == 0 {
                true => Ok(()),
                false => Err("a new meter begins at the start of a bar"),
            };
            if before != from.meter || first == 0 {
                opens(from)?;
                kept.insert(first, from.meter);
            }
            let last = if one {
                first
            } else {
                tick_of(&kept, ppq, to.place)?
            };
            if !one && last <= first {
                return Err("the end must be a later beat than the start".into());
            }
            if to.meter != from.meter {
                opens(to)?;
                kept.insert(last, to.meter);
            }
            for (tick, meter) in later {
                if tick < last || tick == last && meter != to.meter {
                    return Err("a later meter lies on a beat in between".into());
                }
                kept.insert(tick, meter);
            }
            for (beat, tick) in [(from, first), (to, last)] {
                if tick_of(&kept, ppq, beat.place).ok() != Some(tick) {
                    return Err("the meters around leave no such bar".into());
                }
            }

            // Tempo changes are places that hold still.
            let mut spots = Vec::new();
            let spread = song.spread.iter().copied().collect::<BTreeSet<_>>();
            for (tick, base, _) in score.tempo_events() {
                let frame = score.frame_at_tick(tick)?;
                let inside = range.start <= frame && frame <= range.end;
                let named = tick == first || tick == last;
                if !inside && !named && !spread.contains(&tick) {
                    let base = Some(base);
                    spots.push(Spot { tick, frame, base });
                }
            }
            let mut new = vec![(first, range.start), (last, range.end)];
            new.dedup();
            for (frame, place) in between {
                new.push((tick_of(&kept, ppq, *place)?, *frame));
            }
            let base = None;
            spots.extend(
                new.into_iter()
                    .map(|(tick, frame)| Spot { tick, frame, base }),
            );
            spots.sort_by_key(|s| (s.tick, s.frame));
            if spots
                .windows(2)
                .any(|s| s[1].tick <= s[0].tick || s[1].frame <= s[0].frame)
            {
                return Err("another tempo change lies in between, on a later beat".into());
            }

            // A meter that stays keeps its bytes.
            song.events.retain(|e| {
                let stays =
                    e.meta == Some(METER) && kept.get(&e.tick) == Some(&Meter::read(&e.data));
                stays && kept.remove(&e.tick).is_some()
            });
            let new = kept
                .into_iter()
                .map(|(tick, m)| sign(tick, METER, m.data()));
            song.events.extend(new);
            for late in [false, true] {
                let fitted = fit(&spots, &doc.gathered(), &score, doc.sample_rate, late)?;
                let mut song = song.clone();
                (song.start, song.spread) = (fitted.start, fitted.spread);
                let tempos = fitted.tempos.into_iter();
                song.events.extend(
                    tempos.map(|(tick, micros)| {
                        sign(tick, TEMPO, micros.to_be_bytes()[1..].to_vec())
                    }),
                );
                let mut next = doc.clone();
                next.put_song(song)?;
                let made = Score::compile(&next)?;
                let held = |s: &Spot| made.frame_at_tick(s.tick).ok() == Some(s.frame);
                if spots.iter().all(held) {
                    *doc = next;
                    return Ok(());
                }
            }
            Err("the other tempo changes cannot keep their places".into())
        })
    }
}
/// Where ticks of the old bars go in the new ones to be heard at the same time.
/// Halfway between two ticks it is the later one, unless a note that begins
/// there would then have no length.
pub(super) fn held<'a>(old: &'a Score, new: &'a Score) -> Result<impl Fn(u64) -> Result<u64> + 'a> {
    let start = new.frame_at_tick(0)?;
    let near = move |frame: u64| match frame <= start {
        true => Ok(0),
        false => new.tick_at_frame(frame),
    };
    let mut early = BTreeSet::new();
    let notes = old.notes.iter().flatten().filter(|n| n.start < n.stop);
    let mut notes = notes.map(|n| (n.start, n.stop)).collect::<Vec<_>>();
    // From the last one on, so that what begins at a release is settled by then.
    notes.sort_unstable_by(|a, b| b.cmp(a));
    for (from, to) in notes {
        if from < start {
            return Err("notes would lie ahead of the first bar".into());
        }
        let tick = near(from)?;
        let release = near(to)? - u64::from(early.contains(&to));
        // Nothing that is heard before goes to the later tick, so all stay in order.
        if tick == 0 || release > tick || near(from - 1)? == tick {
            continue;
        }
        let (last, next) = (new.frame_at_tick(tick - 1)?, new.frame_at_tick(tick)?);
        if from.abs_diff(last) == from.abs_diff(next) {
            early.insert(from);
        }
    }
    Ok(move |tick| {
        let frame = old.frame_at_tick(tick)?;
        Ok(near(frame)? - u64::from(early.contains(&frame)))
    })
}
fn is_sign(e: &Event) -> bool {
    e.status == 0xff && matches!(e.meta, Some(TEMPO | METER))
}
