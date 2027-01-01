//! Plays the recordings of one or two tracks under a hand, forwards and backwards and as
//! fast as it moves. They go through their strips as they do in playback.
use super::*;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

/// The fastest that a shuttle plays.
pub const MOST: f64 = 8.;

/// Where the hand is, or how fast it goes. Whoever plays only ever looks at this.
#[derive(Debug)]
pub struct Aim {
    /// All of them numbers with a point, as their bits.
    place: AtomicU64,
    /// None is no number, and then the place counts.
    speed: AtomicU64,
    heard: AtomicU64,
    selection: Option<(std::ops::Range<u64>, bool)>,
}
impl Aim {
    pub fn new(at: u64) -> Self {
        let place = (at as f64).to_bits();
        Self {
            place: AtomicU64::new(place),
            speed: AtomicU64::new(f64::NAN.to_bits()),
            heard: AtomicU64::new(place),
            selection: None,
        }
    }
    /// A held keypad gesture starts at the appropriate end of a finite selection.
    pub fn selected(range: std::ops::Range<u64>, speed: f64, repeat: bool) -> Result<Self> {
        if range.is_empty()
            || range.end > crate::LATEST
            || !speed.is_finite()
            || speed == 0.
            || repeat && speed != 1.
        {
            return Err("choose a valid shuttle range and speed".into());
        }
        let mut aim = Self::new(if speed < 0. {
            range.end - 1
        } else {
            range.start
        });
        aim.selection = Some((range, repeat));
        aim.run(speed);
        Ok(aim)
    }
    /// Goes to this frame, no faster than it was recorded.
    pub fn follow(&self, place: f64) {
        self.place.store(place.to_bits(), Relaxed);
        self.speed.store(f64::NAN.to_bits(), Relaxed);
    }
    /// Plays so many times as fast as it was recorded, backwards below zero.
    pub fn run(&self, speed: f64) {
        self.speed
            .store(speed.clamp(-MOST, MOST).to_bits(), Relaxed);
    }
    /// The frame that was heard last.
    pub fn heard(&self) -> u64 {
        f64::from_bits(self.heard.load(Relaxed)) as u64
    }
}
/// Reads the recordings where the hand is.
pub(super) struct Reader {
    aim: Arc<Aim>,
    at: f64,
    speed: f64,
    /// Of the next frames, with how loud they are.
    places: [(f64, f32); routing::TILE],
    frames: [u64; routing::TILE],
}
impl Reader {
    /// Where the last frames came from, for all that moves by itself.
    pub fn frames(&self, count: usize) -> &[u64] {
        &self.frames[..count]
    }
    pub fn at(&self) -> u64 {
        self.at as u64
    }
    /// Moves on by one tile at most.
    fn step(&mut self, count: usize, rate: u32, end: u64) {
        let speed = f64::from_bits(self.aim.speed.load(Relaxed));
        let place = f64::from_bits(self.aim.place.load(Relaxed));
        if let Some((range, repeat)) = &self.aim.selection {
            let (start, stop) = (range.start as f64, range.end as f64);
            let by = if *repeat {
                1.
            } else if speed.is_finite() {
                speed
            } else {
                0.
            };
            for (own, frame) in self.places[..count].iter_mut().zip(&mut self.frames) {
                if *repeat && self.at >= stop {
                    self.at = start;
                }
                let inside = (start..stop).contains(&self.at);
                let at = self.at.clamp(start, stop - 1.);
                *frame = at as u64;
                *own = (at, if inside && by != 0. { 1. } else { 0. });
                if inside {
                    self.at += by;
                }
            }
            self.aim
                .heard
                .store(self.at.clamp(start, stop).to_bits(), Relaxed);
            return;
        }
        // It comes to a rest softly, and never jumps.
        let (near, soft) = (0.04 * f64::from(rate), 1. / (0.005 * f64::from(rate)));
        for (own, frame) in self.places[..count].iter_mut().zip(&mut self.frames) {
            let wanted = match speed.is_nan() {
                true => ((place - self.at) / near).clamp(-1., 1.),
                false => speed,
            };
            self.speed += (wanted - self.speed) * soft.min(1.);
            let to = self.at + self.speed;
            self.at = to.clamp(0., end as f64);
            if self.at != to {
                self.speed = 0.;
            }
            // What stands still is silent.
            *frame = self.at as u64;
            *own = (self.at, (self.speed.abs() * 50.).min(1.) as f32);
        }
        self.aim.heard.store(self.at.to_bits(), Relaxed);
    }
    /// Adds the next frames of every track to its buffer.
    pub fn fill(
        &mut self,
        (regions, schedule): (&[Region], &schedule::Schedule),
        buffers: &mut [[Frame; routing::TILE]],
        count: usize,
        (rate, end): (u32, u64),
        (room, lost, live): (&mut [Vec<Frame>; 2], &mut disk::Lost, bool),
    ) {
        self.step(count, rate, end);
        let all = &self.places[..count];
        // A long loop can wrap once in a tile. Short loops already fit in the read buffer.
        let split = match &self.aim.selection {
            Some((range, true)) if range.end - range.start > count as u64 => all
                .windows(2)
                .position(|w| w[1].0 < w[0].0)
                .map_or(count, |i| i + 1),
            _ => count,
        };
        for (offset, places) in [(0, &all[..split]), (split, &all[split..])] {
            let ends = places
                .iter()
                .fold((f64::MAX, 0f64), |(a, b), p| (a.min(p.0), b.max(p.0)));
            // What stands still needs nothing.
            if places.iter().all(|p| p.1 == 0.) {
                continue;
            }
            let [first, second] = room;
            for r in schedule.candidates(regions, ends.0 as u64, ends.1 as u64 + 1) {
                let Source::Audio(left, right) = &r.source else {
                    continue;
                };
                let sides = r.channel.map_or([0, 1], |ch| [ch; 2]);
                // What was cut away beside it is not heard.
                let (low, high) = (r.start.max(ends.0 as u64), r.stop.min(ends.1 as u64 + 1));
                if low >= high {
                    continue;
                }
                let own = |place: u64| (r.offset + (place - r.start)) as usize;
                // With those beside them that a line between two goes through. A tile has no
                // more than a piece, however fast it goes.
                let (first_frame, last_frame) = match &self.aim.selection {
                    Some((range, _)) => (r.start.max(range.start), r.stop.min(range.end)),
                    None => (r.start, r.stop),
                };
                let part = own(low).saturating_sub(1).max(own(first_frame))
                    ..(own(high) + 2).min(own(last_frame));
                let begin = part.start;
                let left = left.take(part.clone(), live, first, lost);
                let right = match right {
                    Some(right) => right.take(part, live, second, lost),
                    None => left,
                };
                for (out, &(place, level)) in buffers[r.track][offset..].iter_mut().zip(places) {
                    let whole = place as u64;
                    if !(r.start..r.stop).contains(&whole) {
                        continue;
                    }
                    let from = r.offset + (whole - r.start);
                    let level = level * r.gain * r.fades.map_or(1., |f| f.level(from));
                    let level = match r.line.is_empty() {
                        true => level,
                        false => level * automation::Curve::new(&r.line, from).sample(),
                    };
                    let part = place.fract() as f32;
                    for (n, audio) in [left, right].into_iter().enumerate() {
                        out[n] += level * between(audio, sides[n], from as usize - begin, part);
                    }
                }
            }
        }
    }
}
/// A smooth line through the four frames around this place, as far as there are any.
fn between(audio: &[Frame], side: usize, from: usize, part: f32) -> f32 {
    let last = audio.len().saturating_sub(1);
    let one = |n: usize| audio.get(n.min(last)).map_or(0., |f| f[side]);
    let [a, b, c, d] = [from.saturating_sub(1), from, from + 1, from + 2].map(one);
    let (first, second) = ((c - a) / 2., (d - b) / 2.);
    let bend = 3. * (c - b) - 2. * first - second;
    b + part * (first + part * (bend + part * (2. * (b - c) + first + second)))
}

impl Session {
    /// These tracks and all that their sound goes through.
    fn fed(&self, tracks: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let mut all = tracks.into_iter().collect::<BTreeSet<_>>();
        let mut left = all.iter().copied().collect::<Vec<_>>();
        while let Some(i) = left.pop() {
            let own = &self.tracks[i].routing;
            let ways = own.sends.iter().map(|s| &s.bus).chain(&own.output);
            for name in ways {
                let bus = |t: &Track| t.routing.auxiliary && t.name == *name;
                if let Some(to) = self.tracks.iter().position(bus)
                    && all.insert(to)
                {
                    left.push(to);
                }
            }
        }
        all
    }
    /// A player for these tracks alone, which goes where `aim` says until it is ended.
    pub fn scrub(
        &self,
        path: &Path,
        pool: &mut MediaPool,
        tracks: &[usize],
        aim: &Arc<Aim>,
    ) -> Result<Player> {
        let own = self.linked(tracks.iter().copied());
        let mut end = self.heard_end(pool.midi_offset)?;
        if let Some((range, _)) = &aim.selection {
            end = end.max(range.end);
        }
        let mut doc = self.clone();
        // It never comes to the end of this one.
        doc.minimum_frames = Some(end + u64::from(self.sample_rate));
        let fed = self.fed(own.iter().copied());
        for (i, track) in doc.tracks.iter_mut().enumerate() {
            if !own.contains(&i) {
                track.clips.clear();
                track.frozen = None;
            }
            if !fed.contains(&i) {
                track.inserts.clear();
            }
            // Clicks would count on. They keep their places among the others.
            let beats = Some(plugins::Role::Beats);
            for click in track.inserts.iter_mut().filter(|i| i.role() == beats) {
                click.bypass = true;
                click.moves.clear();
            }
        }
        let mut player = doc.metered(path, pool)?;
        let at = aim.heard();
        player.seek(at);
        player.reader = Some(Box::new(Reader {
            aim: aim.clone(),
            at: at.min(end) as f64,
            speed: 0.,
            places: [(0., 0.); routing::TILE],
            frames: [at; routing::TILE],
        }));
        player.reach = end;
        Ok(player)
    }
}
