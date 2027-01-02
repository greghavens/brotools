//! The sound of stretched clips, any part of it on its own. What lies between two warp
//! markers depends on nothing else, so a marker that moves changes only the parts beside
//! it, and a file that is written has the same samples as what is made while it plays.
mod formants;
use super::{Frame, Result, disk::Media, elastic::*, render::Watch};
pub(crate) use formants::Voice;
use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, Mutex, PoisonError, Weak},
};

/// Of a sinc, on each side.
const WINGS: f64 = 16.;
const FINE: f64 = 512.;

/// What lies between two neighbors of a map that is stretched: grains from marker to
/// marker, one in the middle of each of them, so that every marker holds its sound
/// however near they are.
pub(super) struct Part {
    source: (i64, i64),
    long: i64,
    count: i64,
    /// Where the grains from the third to the last but two come from, as far as they are
    /// known by now. Each goes on from the one before.
    found: Mutex<Vec<i64>>,
}
/// What tells one part from others: its recordings, and how they are stretched.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct PartKey {
    pub sides: Vec<usize>,
    pub how: Elastic,
    pub rate: u32,
    pub source: (i64, i64),
    pub long: i64,
}
/// Parts for as long as something is made of them.
pub(super) type Parts = HashMap<PartKey, Weak<Part>>;
impl Part {
    fn centre(&self, n: i64) -> i64 {
        self.long * n / self.count
    }
    /// The same place of the recording if nothing had to fit.
    fn even(&self, at: i64) -> i64 {
        let (from, to) = self.source;
        (from as f64 + at as f64 * (to - from) as f64 / self.long as f64).round() as i64
    }
}
/// Recordings that are stretched as one, all with the same cuts so that they stay in
/// phase.
struct Cuts {
    sides: Vec<Media>,
    map: Map,
    /// One for each two neighbors of the map.
    parts: Vec<Arc<Part>>,
    /// How far a grain may be put off. None where the pitch follows the speed.
    off: Option<i64>,
    /// Offline renders can follow a single channel when the sides cancel.
    guide: Option<usize>,
}
/// Plays it faster or slower, without what is too high for this speed.
struct Speed {
    by: f64,
    /// Frames before that.
    long: usize,
    wing: f64,
    kernel: Vec<f32>,
}
/// Stretched recordings, and shifted ones.
pub(super) struct Sounds {
    cuts: Cuts,
    speed: Option<Speed>,
    envelope: Option<formants::Envelope>,
    pub length: usize,
}
/// How well a sound goes with each of so many places of another one. Eight of them are
/// summed side by side, each in the same order as on its own.
fn fits(one: &[f32], other: &[f32], count: usize, mut told: impl FnMut(usize, f32)) {
    const SIDE: usize = 8;
    for from in (0..count).step_by(SIDE) {
        let wide = SIDE.min(count - from);
        let (mut both, mut own) = ([0f32; SIDE], [1e-9f32; SIDE]);
        let mut add = |a: f32, near: &[f32; SIDE]| {
            for (n, b) in near.iter().enumerate() {
                both[n] += a * b;
                own[n] += b * b;
            }
        };
        let other = &other[from..];
        for (n, a) in one.iter().enumerate() {
            match other[n..].first_chunk::<SIDE>() {
                Some(near) => add(*a, near),
                // Those that are not meant reach beyond the end.
                None => {
                    let mut near = [0.; SIDE];
                    let left = &other[n..];
                    near[..left.len()].copy_from_slice(left);
                    add(*a, &near);
                }
            }
        }
        for n in 0..wide {
            told(from + n, both[n] / own[n].sqrt());
        }
    }
}
/// Frames from there on, with silence where there are none.
fn fetch(side: &Media, from: i64, count: usize) -> Result<Vec<Frame>> {
    let long = side.len() as i64;
    let (first, last) = (from.clamp(0, long), (from + count as i64).clamp(0, long));
    let mut out = vec![[0.; 2]; count];
    if first < last {
        let own = side.part(first as usize..last as usize)?;
        out[(first - from) as usize..][..own.len()].copy_from_slice(&own);
    }
    Ok(out)
}
impl Cuts {
    /// The sum of all sides.
    fn mono(&self, from: i64, count: usize) -> Result<Vec<f32>> {
        if let Some(channel) = self.guide {
            return Ok(fetch(&self.sides[0], from, count)?
                .iter()
                .map(|s| s[channel])
                .collect());
        }
        let sides = self.sides.iter().map(|side| fetch(side, from, count));
        let sides = sides.collect::<Result<Vec<_>>>()?;
        let sum = |n: usize| sides.iter().map(|s| s[n][0] + s[n][1]).sum::<f32>();
        Ok((0..count).map(sum).collect())
    }
    /// Where a grain comes from.
    fn place(&self, part: &Part, n: i64, go_on: &dyn Fn() -> Result<()>) -> Result<i64> {
        if !(0..=part.count).contains(&n) {
            return Err("a grain that is not there".into());
        }
        let at = part.centre(n);
        if n == 0 {
            return Ok(part.source.0);
        }
        // An attack stays whole on both sides of its marker.
        if n >= part.count - 1 {
            return Ok(part.source.1 + at - part.long);
        }
        if n == 1 {
            return Ok(part.source.0 + at);
        }
        let half = (part.long / part.count).max(1);
        let off = self.off.unwrap_or(0);
        loop {
            // One at a time, as others may wait for the first of them.
            let mut found = part.found.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(own) = found.get(n as usize - 2) {
                return Ok(*own);
            }
            let new = found.len() as i64 + 2;
            let at = part.centre(new);
            let (then, last) = match found.last() {
                Some(last) => (part.centre(new - 1), *last),
                None => (part.centre(1), part.source.0 + part.centre(1)),
            };
            // The one near its place that goes on best from the last one.
            let (place, reach) = (part.even(at), off + 7);
            let one = self.mono(last + at - then - half, 2 * half as usize)?;
            let two = self.mono(place - reach - half, 2 * (half + reach) as usize)?;
            let thin = |all: &[f32], step: usize| -> Vec<f32> {
                all.iter().step_by(step).copied().collect()
            };
            let (few, far) = (thin(&one, 8), thin(&two[7..], 8));
            let mut best = (0, f32::NEG_INFINITY);
            fits(&few, &far, off as usize / 4 + 1, |n, fit| {
                if fit.total_cmp(&best.1).is_ge() {
                    best = (n as i64 * 8 - off, fit);
                }
            });
            // Then every frame around that one.
            let rough = (reach + best.0 - 7) as usize;
            let few = thin(&one, 4);
            let mut all = [f32::NEG_INFINITY; 15];
            for phase in 0..4 {
                let far = thin(&two[rough + phase..], 4);
                let count = (15 - phase).div_ceil(4);
                fits(&few, &far, count, |n, fit| all[phase + 4 * n] = fit);
            }
            let all = all.iter().enumerate();
            let near = all.max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |b| b.0);
            found.push(place + best.0 - 7 + near as i64);
            drop(found);
            go_on()?;
        }
    }
    /// A stretched part, counted from its marker.
    fn grains(
        &self,
        side: &Media,
        part: &Part,
        all: Range<i64>,
        out: &mut Vec<Frame>,
    ) -> Result<()> {
        let mut slot = all.start;
        while slot < all.end {
            // From the middle of one grain to that of the next one.
            let mut n = slot * part.count / part.long + 1;
            while part.centre(n) <= slot {
                n += 1;
            }
            while n > 1 && part.centre(n - 1) > slot {
                n -= 1;
            }
            let (from, at) = (part.centre(n - 1), part.centre(n));
            let count = (at.min(all.end) - slot) as usize;
            let places = [n - 1, n].map(|n| self.place(part, n, &|| Ok(())));
            let [last, place] = places;
            let one = fetch(side, last? + slot - from, count)?;
            let two = fetch(side, place? + slot - at, count)?;
            for (i, (one, two)) in one.iter().zip(&two).enumerate() {
                let share = (slot + i as i64 - from) as f64 / (at - from) as f64;
                let new = (0.5 - 0.5 * (std::f64::consts::PI * share).cos()) as f32;
                let mix = |n: usize| one[n] * (1. - new) + two[n] * new;
                out.push([mix(0), mix(1)]);
            }
            slot += count as i64;
        }
        Ok(())
    }
    fn read(&self, own: usize, range: Range<usize>) -> Result<Vec<Frame>> {
        let side = &self.sides[own];
        let mut out = Vec::with_capacity(range.len());
        let source = |at: usize| self.map.source(at as f64);
        if self.off.is_none() {
            let wide = (WINGS * FAR) as i64 + 2;
            let first = source(range.start).floor() as i64 - wide;
            let last = source(range.end + 1).ceil() as i64 + wide;
            let near = fetch(side, first, usize::try_from(last - first)?)?;
            for at in range {
                let place = source(at);
                out.push(between(&near, first, place, source(at + 1) - place));
            }
            return Ok(out);
        }
        let marks = &self.map.0;
        let (mut at, end) = (range.start as i64, range.end as i64);
        while at < end {
            let n = marks.partition_point(|m| m.1 <= at);
            let next = marks.get(n).map_or(end, |m| m.1.min(end));
            let part = n.checked_sub(1).filter(|_| n < marks.len());
            match part.filter(|n| !Map::straight(&marks[*n..=n + 1])) {
                Some(n) => {
                    let from = marks[n].1;
                    self.grains(side, &self.parts[n], at - from..next - from, &mut out)?;
                }
                // All else is the recording itself.
                None => {
                    let from = self.map.source(at as f64).round() as i64;
                    out.extend(fetch(side, from, (next - at) as usize)?);
                }
            }
            at = next;
        }
        Ok(out)
    }
}
impl Sounds {
    /// `known` has the parts that were made before, and gets the new ones.
    pub fn new(
        sides: Vec<Media>,
        map: &Map,
        length: usize,
        (how, cents, formants): (Elastic, i32, Option<i32>),
        rate: u32,
        known: &mut Parts,
    ) -> Self {
        let speed = (cents != 0).then(|| Speed::new(length, cents));
        let map = match &speed {
            None => map.clone(),
            Some(speed) => speed.wide(map, length),
        };
        let (grain, off) = how.grain();
        let hop = (rate as usize * grain as usize / 2000).max(8);
        let off = (how != Elastic::Varispeed).then_some((rate * off / 1000) as i64);
        let marks = |m: &Media| Arc::as_ptr(&m.mark) as usize;
        let own = sides.iter().map(marks).collect::<Vec<_>>();
        let parts = map.0.windows(2).map(|m| {
            let (source, long) = ((m[0].0, m[1].0), m[1].1 - m[0].1);
            let key = PartKey {
                sides: own.clone(),
                how,
                rate,
                source,
                long,
            };
            if let Some(part) = known.get(&key).and_then(Weak::upgrade) {
                return part;
            }
            let part = Arc::new(Part {
                source,
                long,
                count: (long.max(1) as usize).div_ceil(hop) as i64,
                found: Mutex::default(),
            });
            known.insert(key, Arc::downgrade(&part));
            part
        });
        Self {
            cuts: Cuts {
                parts: parts.collect(),
                sides,
                map,
                off,
                guide: None,
            },
            speed,
            envelope: formants
                .filter(|&target| target != cents)
                .map(|target| formants::Envelope::new(rate, cents, target)),
            length,
        }
    }
    /// A single selection with a private grain plan. Never reuse the
    /// part cache of a clip whose overlap or search range may differ.
    pub fn offline(
        audio: Vec<Frame>,
        length: usize,
        pitch: (Elastic, i32, Option<i32>),
        rate: u32,
        hop: usize,
        reach: i64,
        anchors: &[usize],
    ) -> Self {
        let mut points = vec![(0, 0)];
        for &at in anchors {
            let dest = (at as f64 * length as f64 / audio.len() as f64).round() as i64;
            if dest < length as i64 && dest > points.last().unwrap().1 {
                points.push((at as i64, dest));
            }
        }
        points.push((audio.len() as i64, length as i64));
        let map = Map(points);
        let mut sum = 0.;
        let mut side = [0.; 2];
        for &[l, r] in &audio {
            sum += f64::from(l + r).abs();
            side[0] += f64::from(l).abs();
            side[1] += f64::from(r).abs();
        }
        let guide = (sum < (side[0] + side[1]) * 0.1).then(|| usize::from(side[1] > side[0]));
        let media = Media::held(Arc::new(audio));
        let mut out = Self::new(vec![media], &map, length, pitch, rate, &mut Parts::new());
        if out.cuts.off.is_some() {
            out.cuts.guide = guide;
            out.cuts.off = Some(reach);
            for part in &mut out.cuts.parts {
                let part = Arc::get_mut(part).expect("private stretch interval");
                part.count = (part.long.max(1) as usize).div_ceil(hop.max(8)) as i64;
            }
        }
        out
    }
    /// So much of one of them.
    pub fn read(&self, own: usize, range: Range<usize>) -> Result<Vec<Frame>> {
        let fetch = |range| match &self.speed {
            None => self.cuts.read(own, range),
            Some(speed) => speed.read(range, |range| self.cuts.read(own, range)),
        };
        match &self.envelope {
            None => fetch(range),
            Some(envelope) => envelope.read(range, self.length, fetch),
        }
    }
    /// Finish every correlation search before changing the input of a
    /// multi-channel offline render.
    fn locate(&self, watch: &Watch) -> Result<()> {
        let parts = self.cuts.map.0.windows(2).zip(&self.cuts.parts);
        let parts = parts.filter(|(m, _)| self.cuts.off.is_some() && !Map::straight(m));
        // Where there are fewer grains, none is searched for.
        let parts = parts.map(|(_, part)| part).filter(|p| p.count > 3);
        let parts = parts.collect::<Vec<_>>();
        let all = parts.iter().map(|p| p.count).sum::<i64>().max(1);
        let mut done = 0;
        for part in parts {
            let count = std::cell::Cell::new(0);
            self.cuts.place(part, part.count - 2, &|| {
                count.set(count.get() + 1);
                if count.get() % 64 == 1 {
                    watch.reach((done + count.get()) as f32 / all as f32)?;
                }
                Ok(())
            })?;
            done += part.count;
        }
        Ok(())
    }
    /// Reuse only completed positions. Each channel reads its own waveform.
    pub fn next_lane(&mut self, audio: Vec<Frame>, watch: &Watch) -> Result<Vec<Frame>> {
        self.locate(watch)?;
        self.cuts.sides[0] = Media::held(Arc::new(audio));
        let mut out = Vec::new();
        out.try_reserve_exact(self.length)?;
        for from in (0..self.length).step_by(16384) {
            watch.go_on()?;
            out.extend(self.read(0, from..(from + 16384).min(self.length))?);
        }
        Ok(out)
    }
    /// All of each of them.
    pub fn whole(&self, watch: &Watch) -> Result<Vec<Vec<Frame>>> {
        self.locate(watch)?;
        const BLOCK: usize = 1 << 14;
        let one = |own: usize| {
            let mut out = Vec::with_capacity(self.length);
            for from in (0..self.length).step_by(BLOCK) {
                watch.go_on()?;
                out.extend(self.read(own, from..(from + BLOCK).min(self.length))?);
            }
            Ok(out)
        };
        (0..self.cuts.sides.len()).map(one).collect()
    }
}
impl Speed {
    /// The sound is made longer by as much as it goes up, and then played that much
    /// faster.
    fn new(length: usize, cents: i32) -> Self {
        let long = (length as f64 * 2f64.powf(f64::from(cents) / 1200.)).round();
        // Something is always left of what is not empty.
        let long = long.max(length.min(1) as f64);
        let by = long / (length as f64).max(1.);
        let cut = (1. / by).min(1.);
        let wing = WINGS / cut;
        let kernel = (0..=(wing * FINE) as usize + 1).map(|n| {
            let x = n as f64 / FINE;
            let turn = std::f64::consts::PI * x * cut;
            let sinc = if n == 0 { 1. } else { turn.sin() / turn };
            let window = 0.5 + 0.5 * (std::f64::consts::PI * (x / wing).min(1.)).cos();
            (sinc * window * cut) as f32
        });
        Self {
            by,
            long: long as usize,
            wing,
            kernel: kernel.collect(),
        }
    }
    /// All of it is stretched now, also ahead of the first marker and behind the last.
    fn wide(&self, map: &Map, length: usize) -> Map {
        let ends = [0, length as i64].map(|at| (map.source(at as f64).round() as i64, at));
        let mut wide = map.0.clone();
        wide.extend(ends);
        wide.sort_unstable_by_key(|m| m.1);
        wide.dedup_by_key(|m| m.1);
        let place = |at: i64| (at as f64 * self.by).round() as i64;
        let mut wide = wide
            .into_iter()
            .map(|m| (m.0, place(m.1)))
            .collect::<Vec<_>>();
        // Going down, two that are neighbors can meet.
        wide.dedup_by_key(|m| m.1);
        Map(wide)
    }
    fn read(
        &self,
        range: Range<usize>,
        made: impl Fn(Range<usize>) -> Result<Vec<Frame>>,
    ) -> Result<Vec<Frame>> {
        let around = |at: usize| {
            let at = at as f64 * self.by;
            let first = (at - self.wing).ceil().max(0.) as usize;
            let last = ((at + self.wing).floor() as usize + 1).min(self.long);
            (at, first.min(last), last)
        };
        let Some(last) = range.end.checked_sub(1).filter(|_| !range.is_empty()) else {
            return Ok(vec![]);
        };
        let base = around(range.start).1;
        let made = made(base..around(last).2.max(base))?;
        let one = |at: usize| {
            let (at, first, last) = around(at);
            let mut sum = [0f32; 2];
            for (i, frame) in (first..last).zip(&made[first - base..last - base]) {
                let far = (i as f64 - at).abs() * FINE;
                let (n, part) = (far as usize, far.fract() as f32);
                let weight = self.kernel[n] + (self.kernel[n + 1] - self.kernel[n]) * part;
                sum = [sum[0] + frame[0] * weight, sum[1] + frame[1] * weight];
            }
            sum
        };
        Ok(range.map(one).collect())
    }
}
/// The recording between two samples, without what is too high for this speed. `near`
/// is as much of it as is needed, from `first` on.
fn between(near: &[Frame], first: i64, at: f64, speed: f64) -> Frame {
    let get = |i: i64| {
        let own = usize::try_from(i - first).ok().and_then(|i| near.get(i));
        own.copied().unwrap_or([0.; 2])
    };
    let cut = (1. / speed.max(1e-3)).min(1.);
    let wide = (WINGS / cut).min(WINGS * FAR);
    if (speed - 1.).abs() < 1e-12 && (at - at.round()).abs() < 1e-6 {
        return get(at.round() as i64);
    }
    let (mut sum, mut all) = ([0f64; 2], 0f64);
    for i in (at - wide).ceil() as i64..=(at + wide).floor() as i64 {
        let x = i as f64 - at;
        let turn = std::f64::consts::PI * x * cut;
        let sinc = if turn.abs() < 1e-9 {
            1.
        } else {
            turn.sin() / turn
        };
        let window = 0.5 + 0.5 * (std::f64::consts::PI * x / wide).cos();
        let weight = sinc * window;
        all += weight;
        let f = get(i);
        sum = [
            sum[0] + weight * f64::from(f[0]),
            sum[1] + weight * f64::from(f[1]),
        ];
    }
    sum.map(|x| (x / all) as f32)
}
