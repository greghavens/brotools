//! Where sounds begin. A recording is searched once as a whole, away from the
//! audio thread, and every clip of it takes its part from what was found.
use super::*;
use clips::Layers;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// For a search that nobody ends early.
static GO_ON: AtomicBool = AtomicBool::new(false);

/// Steps in a second. Each is measured as one.
const STEPS: u32 = 750;
/// Steps that a sound has to stand out from, 30 ms. That holds a whole wave of
/// the lowest notes, whose level goes up and down within it.
const BEFORE: usize = 23;
/// What comes this soon after a transient, in parts of a second, belongs to it.
const APART: u64 = 50;
/// Cuts on one track that are still quick to make and to show.
const MOST: usize = 10_000;
/// The energy rises at least this many times, which is 6 dB.
const RISE: f32 = 4.;
/// What lies this far below the loudest energy, or below this one, is noise.
const FLOOR: f32 = 1e-5;
const LEAST: f32 = 1e-7;

/// Which part of a sound to go by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Emphasis {
    /// Cymbals and hi-hats.
    High,
    /// Bass drums, basses and most notes.
    Low,
    /// All of it, as for mixes and loops.
    #[default]
    Full,
}
/// Lets one side of a pitch pass, 12 dB an octave from there on.
#[derive(Clone, Copy)]
struct Filter {
    /// Of the input and of what came out.
    ins: [f32; 3],
    outs: [f32; 2],
    was: [[[f32; 2]; 2]; 2],
}
impl Filter {
    fn new(how: Emphasis, rate: u32) -> Option<Self> {
        let (hz, high) = match how {
            Emphasis::High => (2_500., true),
            Emphasis::Low => (150., false),
            Emphasis::Full => return None,
        };
        let turn = (hz / rate as f32).min(0.4) * std::f32::consts::TAU;
        let (wide, cos) = (turn.sin() * std::f32::consts::FRAC_1_SQRT_2, turn.cos());
        let whole = 1. + wide;
        let (middle, side) = match high {
            true => (-1. - cos, (1. + cos) / 2.),
            false => (1. - cos, (1. - cos) / 2.),
        };
        Some(Self {
            ins: [side, middle, side].map(|x| x / whole),
            outs: [-2. * cos, 1. - wide].map(|x| x / whole),
            was: Default::default(),
        })
    }
    fn pass(&mut self, frame: Frame) -> Frame {
        std::array::from_fn(|c| {
            let [ins, outs] = &mut self.was[c];
            let new = self.ins[0] * frame[c] + self.ins[1] * ins[0] + self.ins[2] * ins[1]
                - self.outs[0] * outs[0]
                - self.outs[1] * outs[1];
            *ins = [frame[c], ins[0]];
            *outs = [new, outs[0]];
            new
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transient {
    /// The frame of the recording just ahead of the attack.
    pub at: u64,
    /// How much higher the samples go than right before, up to one.
    pub strength: f32,
}
/// A recording to search, or one side of it.
#[derive(Clone)]
pub struct Recorded {
    pub(super) audio: disk::Media,
    pub(super) side: Option<usize>,
}
impl Recorded {
    /// Tells recordings apart for as long as it is kept.
    pub fn audio(&self) -> &Arc<()> {
        &self.audio.mark
    }
    pub fn side(&self) -> Option<usize> {
        self.side
    }
    /// All transients of the recording, in order. This goes through every
    /// sample, so it is nothing for the audio thread or a window.
    pub fn transients(&self, rate: u32) -> Result<Vec<Transient>> {
        Ok(find(
            &self.audio.part(0..self.audio.len())?,
            self.side,
            rate,
            Emphasis::Full,
            &GO_ON,
        ))
    }
    /// Where sounds begin in all of it, read in blocks. Once `stop` is set this fails.
    pub(super) fn begins(&self, rate: u32, stop: &AtomicBool) -> Result<Vec<u64>> {
        let hop = (rate / STEPS).max(1) as usize;
        let (long, block) = (self.audio.len(), hop << 14);
        let starts = || (0..long).step_by(block);
        let go_on = || match stop.load(Relaxed) {
            true => Err(Cancelled),
            false => Ok(()),
        };
        // What counts as noise goes by the loudest of all.
        let mut most = [0_f32; 2];
        for from in starts() {
            go_on()?;
            let part = self.audio.part(from..(from + block).min(long))?;
            for step in measure(&part, self.side, hop, None, stop) {
                most = [0, 1].map(|b| most[b].max(step[b]));
            }
        }
        let mut out = Vec::new();
        for from in starts() {
            go_on()?;
            // With enough on both sides to tell a sound that lies at the edge.
            let first = from.saturating_sub(64 * hop);
            let part = self
                .audio
                .part(first..(from + block + 64 * hop).min(long))?;
            let found = find_above(&part, self.side, rate, Emphasis::Full, stop, most);
            let found = found.iter().map(|t| t.at + first as u64);
            out.extend(found.filter(|at| (from as u64..(from + block) as u64).contains(at)));
        }
        go_on()?;
        apart(&mut out, rate, |at| *at);
        Ok(out)
    }
    /// The same within a part of it. A sound that began right before the part
    /// counts as beginning with it, if it can still be heard there. Once `stop`
    /// is set the search ends, and what it returns means nothing.
    pub fn transients_in(
        &self,
        range: &Range<u64>,
        rate: u32,
        how: Emphasis,
        stop: &AtomicBool,
    ) -> Result<Vec<Transient>> {
        let long = self.audio.len();
        let place = |at: u64| usize::try_from(at).unwrap_or(long).min(long);
        let (from, to) = (place(range.start), place(range.end));
        // What went before tells whether a sound begins here or goes on.
        let lead = from.saturating_sub(rate as usize / 10);
        let part = &*self.audio.part(lead..to.max(lead))?;
        let (begin, near) = (from - lead, u64::from(rate) / APART);
        let hop = (rate / STEPS).max(2) as usize;
        // What is heard first, and what went before it.
        let mut filter = Filter::new(how, rate);
        let start = part[..(begin + 16 * hop).min(part.len())].iter();
        let start = start.map(|f| filter.as_mut().map_or(*f, |filter| filter.pass(*f)));
        let start = start.collect::<Vec<_>>();
        let level = |part: Range<usize>| {
            let own = |f: &Frame| self.side.map_or(f[0].abs().max(f[1].abs()), |s| f[s].abs());
            let end = part.end.min(start.len());
            start[part.start.min(end)..end]
                .iter()
                .map(own)
                .fold(0_f32, f32::max)
        };
        let hidden = find(&part[..start.len()], self.side, rate, how, stop);
        let hidden = hidden.into_iter().rfind(|t| t.at < begin as u64);
        // A stretch from its loudest point on in which it is all but silent. It
        // is long enough that no low note is that quiet when it crosses zero.
        let short = (hop / 4).max(1);
        let gap = |t: &Transient| {
            let one = |n: usize| level(n..n + 1);
            let own = t.at as usize..begin;
            let loudest = own.max_by(|a, b| one(*a).total_cmp(&one(*b)))?;
            let least = one(loudest) / 50.;
            let mut all = (loudest..(begin + hop).saturating_sub(short)).step_by(short.div_ceil(2));
            let from = all.find(|n| level(*n..n + short) < least)?;
            Some(from..from + short)
        };
        // Behind the attack itself, up to where the part begins.
        let tail = |t: &Transient| (t.at as usize + hop < begin).then(|| begin - hop..begin);
        let rings = |t: &Transient| {
            let least = level(t.at as usize..begin) / 8.;
            let goes_on = |part: Range<usize>| level(part) >= least;
            let own = tail(t).is_none_or(goes_on) && goes_on(begin..begin + hop);
            // Exact silence at the cut is distinct from a low point in a
            // sustained tone. A gap entirely after the cut cannot hide an
            // attack that still sounds on the first sample.
            let first = level(begin..begin + 1);
            let second = level(begin + 1..begin + 2);
            let separated = first == 0. && (second == 0. || second >= least);
            begin < part.len()
                && own
                && !separated
                && gap(t).is_none_or(|quiet| quiet.start > begin && first >= least)
        };
        let fresh = |t: &Transient| begin - t.at as usize <= rate as usize / 100;
        let mut all = Vec::new();
        let rest = match hidden {
            // It begins right before, and can still be heard.
            Some(t) if rings(&t) && fresh(&t) => {
                all.push(Transient {
                    at: begin as u64,
                    strength: level(begin..begin + 16 * hop).min(1.),
                });
                find(part, self.side, rate, how, stop)
            }
            // It is over. What comes next is not measured against it, but
            // against the quietest there is around the edge, there and back
            // again. A new sound can begin right behind it.
            Some(t) if begin < part.len() && !rings(&t) => {
                let mut part = part.to_vec();
                let first = begin..begin + hop.min(part.len() - begin);
                let silent = (level(begin..begin + 1) == 0.).then_some(begin..begin + 1);
                let all = [silent, Some(first.clone()), tail(&t), gap(&t)]
                    .into_iter()
                    .flatten();
                let all = all.map(|own| own.start..own.end.min(part.len()));
                let own = all
                    .filter(|own| !own.is_empty())
                    .min_by(|a, b| level(a.clone()).total_cmp(&level(b.clone())));
                let own = part[own.unwrap_or(first)].to_vec();
                for n in 1..=begin {
                    let to = (n - 1) % (2 * own.len());
                    part[begin - n] = own[to.min(2 * own.len() - 1 - to)];
                }
                find(&part, self.side, rate, how, stop)
            }
            _ => find(part, self.side, rate, how, stop),
        };
        let first = all.first().map_or(begin as u64, |t| t.at + near + 1);
        all.extend(rest.into_iter().filter(|t| t.at >= first));
        if let Some(at) = all.first_mut()
            && at.at < (begin + hop) as u64
            && level(begin..at.at as usize + 1) == 0.
            && let Some(n) =
                (at.at as usize + 1..(begin + hop).min(start.len())).find(|&n| level(n..n + 1) > 0.)
        {
            at.at = n as u64;
        }
        all.iter_mut().for_each(|t| t.at += lead as u64);
        Ok(all)
    }
}

/// Mean energy of the samples and of the steps between them. A soft click on a
/// loud low note only shows in the second.
fn measure(
    audio: &[Frame],
    side: Option<usize>,
    hop: usize,
    mut filter: Option<Filter>,
    stop: &AtomicBool,
) -> Vec<[f32; 2]> {
    let mut last = match filter {
        Some(_) => [0.; 2],
        None => audio.first().copied().unwrap_or_default(),
    };
    let step = |part: &[Frame]| {
        let mut sums = [0.; 2];
        for frame in part {
            let frame = filter.as_mut().map_or(*frame, |f| f.pass(*frame));
            for c in side.map_or(0..2, |n| n..n + 1) {
                sums[0] += frame[c] * frame[c];
                sums[1] += (frame[c] - last[c]).powi(2);
            }
            last = frame;
        }
        sums.map(|sum| sum / part.len() as f32)
    };
    let parts = audio.chunks(hop).take_while(|_| !stop.load(Relaxed));
    parts.map(step).collect()
}
fn find(
    audio: &[Frame],
    side: Option<usize>,
    rate: u32,
    how: Emphasis,
    stop: &AtomicBool,
) -> Vec<Transient> {
    find_above(audio, side, rate, how, stop, [0.; 2])
}
/// `loudest` is that of a recording of which this is a part.
fn find_above(
    audio: &[Frame],
    side: Option<usize>,
    rate: u32,
    how: Emphasis,
    stop: &AtomicBool,
    loudest: [f32; 2],
) -> Vec<Transient> {
    let hop = (rate / STEPS).max(1) as usize;
    let filter = Filter::new(how, rate);
    let steps = measure(audio, side, hop, filter, stop);
    let floor = [0, 1].map(|b| {
        let most = steps.iter().fold(loudest[b], |most, s| most.max(s[b]));
        (most * FLOOR).max(LEAST)
    });
    let near = u64::from(rate) / APART;
    // Low notes take longer to rise.
    let slow = if how == Emphasis::Low { 5 } else { 1 };
    let mut out = Vec::<Transient>::new();
    for (n, now) in steps.iter().enumerate() {
        if stop.load(Relaxed) {
            return vec![];
        }
        // The steps right before may hold the beginning already.
        let quiet = n.saturating_sub(slow);
        let before = &steps[n.saturating_sub(BEFORE).min(quiet)..quiet];
        let rise = [0, 1].map(|b| {
            let most = before.iter().fold(floor[b], |most, s| most.max(s[b]));
            now[b] / most
        });
        if rise[0].max(rise[1]) < RISE {
            continue;
        }
        if out
            .last()
            .is_some_and(|l| ((n + 6) * hop) as u64 <= l.at + near)
        {
            continue;
        }
        // Only what lies around it is filtered once more.
        let base = n.saturating_sub(9 + slow) * hop;
        let end = ((n + 23) * hop).min(audio.len());
        let audio = match filter {
            None => Cow::Borrowed(&audio[base..end]),
            Some(mut filter) => {
                let lead = base.saturating_sub(rate as usize / 20);
                let all = audio[lead..end].iter().map(|f| filter.pass(*f));
                Cow::Owned(all.skip(base - lead).collect::<Vec<_>>())
            }
        };
        let loud = |n: usize| match side {
            Some(c) => audio[n][c].abs(),
            None => audio[n][0].abs().max(audio[n][1].abs()),
        };
        let edge = |n: usize| {
            let step = |c: usize| (audio[n][c] - audio[n.saturating_sub(1)][c]).abs();
            side.map_or_else(|| step(0).max(step(1)), step)
        };
        let sharp = rise[1] > rise[0];
        let level = |n: usize| if sharp { edge(n) } else { loud(n) };
        let highest =
            |part: Range<usize>, of: &dyn Fn(usize) -> f32| part.map(of).fold(0_f32, f32::max);
        let from = quiet * hop - base;
        let to = ((n + 6) * hop - base).min(audio.len());
        let quiet = highest(from.saturating_sub(8 * hop)..from, &level);
        let top = highest(from..to, &level);
        let over = quiet + (top - quiet).max(0.) * 0.1;
        let found = (from..to).find(|&n| level(n) > over);
        let mut at = found.unwrap_or(from);
        // Back to where the wave that crossed it began, but not along the slope
        // of an older sound.
        let (least, steep) = (at.saturating_sub(hop), edge(at) * 0.1);
        while at > least && loud(at - 1) < loud(at) && edge(at) >= steep {
            at -= 1;
        }
        // Counted from the last one that is kept, however many lie between.
        let place = (base + at) as u64;
        if out.last().is_some_and(|l| place <= l.at + near) {
            continue;
        }
        let after = highest(at..(at + 16 * hop).min(audio.len()), &loud);
        let ahead = highest(at.saturating_sub(8 * hop)..at, &loud);
        out.push(Transient {
            at: place,
            strength: (after - ahead).clamp(0., 1.),
        });
    }
    out
}

/// Refuses more cuts than can be made in a moment.
pub(super) fn sensible(count: usize, whose: &str) -> Result<()> {
    match count > MOST {
        true => Err(format!(
            "{whose} has {count} transients here, and {MOST} is the most. Select less."
        )
        .into()),
        false => Ok(()),
    }
}
/// Leaves out what comes right after another one, in a list in order. The first
/// of them counts.
pub fn apart<T>(all: &mut Vec<T>, rate: u32, at: impl Fn(&T) -> u64) {
    let near = u64::from(rate) / APART;
    let mut last = None;
    all.retain(|one| {
        let own = last.is_none_or(|l| at(one) - l > near);
        if own {
            last = Some(at(one));
        }
        own
    });
}

impl Session {
    /// Where to cut each track so that a clip begins `ahead` frames before each
    /// transient in this range. `found` holds, for each track, the transients of
    /// the recordings of its clips. Every track is cut at its own, but both
    /// sides of a stereo pair at the same places.
    pub fn transient_cuts<T: AsRef<[Transient]>>(
        &self,
        found: &BTreeMap<usize, Vec<Vec<T>>>,
        range: &Range<u64>,
        ahead: u64,
    ) -> Result<BTreeMap<usize, BTreeSet<u64>>> {
        let mut out = BTreeMap::new();
        for &i in found.keys() {
            if out.contains_key(&i) {
                continue;
            }
            let sides = self.linked([i]);
            let mut all = Vec::new();
            for t in &sides {
                let own = found.get(t).map_or(&[][..], |f| f);
                all.extend(self.tracks[*t].heard(own));
            }
            all.sort_by_key(|(_, t)| t.at);
            apart(&mut all, self.sample_rate, |(_, t)| t.at);
            // A clip that begins with the sound needs no cut, and the one
            // before it keeps its end.
            let cuts = all.iter().filter(|(_, t)| range.contains(&t.at));
            let cuts = cuts.filter_map(|(start, t)| {
                let at = t.at.checked_sub(ahead)?;
                (at > range.start.max(*start)).then_some(at)
            });
            let cuts = cuts.collect::<BTreeSet<_>>();
            sensible(cuts.len(), &self.tracks[i].name)?;
            out.extend(sides.into_iter().map(|t| (t, cuts.clone())));
        }
        out.retain(|_, cuts| !cuts.is_empty());
        Ok(out)
    }
}
impl Track {
    /// The transients that can be heard of its clips, on the timeline and in
    /// order. `found` holds those of the recordings of each clip that sounds.
    pub fn transients<T: AsRef<[Transient]>>(&self, found: &[Vec<T>]) -> Vec<Transient> {
        let mut out = self.heard(found);
        out.sort_by_key(|(_, t)| t.at);
        out.into_iter().map(|(_, t)| t).collect()
    }
    /// The same in no order, each with where the clip begins to be heard.
    fn heard<T: AsRef<[Transient]>>(&self, found: &[Vec<T>]) -> Vec<(u64, Transient)> {
        let clips = self.sounding();
        let layers = Layers::new(clips);
        let mut out = Vec::new();
        for (c, (clip, sides)) in clips.iter().zip(found).enumerate() {
            for part in layers.audible(c) {
                // Of the recording.
                let place = |at: u64| (at - clip.start).saturating_add(clip.offset);
                let (first, last) = (place(part.start), place(part.end));
                for &at in clip.props.events.range(first..last) {
                    out.push((
                        part.start,
                        Transient {
                            at: part.start + (at - first),
                            strength: 1.,
                        },
                    ));
                }
                let (from, to) = (clip.searched(first), clip.searched(last));
                for all in sides {
                    let all = all.as_ref();
                    let ahead = all.partition_point(|t| t.at < from);
                    let all = all[ahead..].iter().take_while(|t| t.at < to);
                    out.extend(all.filter_map(|t| {
                        let at = clip.found(t.at).clamp(first, last);
                        if clip.props.events.contains(&at) {
                            return None;
                        }
                        Some((
                            part.start,
                            Transient {
                                at: at - first + part.start,
                                ..*t
                            },
                        ))
                    }));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RATE: u32 = 48_000;

    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 16) as f32 / 32_768. - 1.
    }
    /// A struck drum: a low tone or noise that dies away.
    fn hit(audio: &mut [Frame], at: usize, level: f32, hz: Option<f32>, seconds: f32) {
        let mut seed = 7;
        for (n, frame) in audio[at..].iter_mut().enumerate() {
            let time = n as f32 / RATE as f32;
            let wave = match hz {
                Some(hz) => (time * hz * std::f32::consts::TAU).cos(),
                None => noise(&mut seed),
            };
            let x = wave * level * (-time / seconds * 5.).exp();
            frame.iter_mut().for_each(|s| *s += x);
        }
    }
    fn places(audio: &[Frame]) -> Vec<u64> {
        find(audio, None, RATE, Emphasis::Full, &GO_ON)
            .iter()
            .map(|t| t.at)
            .collect()
    }
    /// Each found just ahead of where it is, and nothing else.
    fn same(found: &[u64], wanted: &[usize]) {
        let near = |(f, w): (&u64, &usize)| {
            let w = *w as u64;
            *f <= w && w - f < 5
        };
        let all = found.len() == wanted.len() && found.iter().zip(wanted).all(near);
        assert!(all, "{found:?} {wanted:?}");
    }
    #[test]
    fn every_kind_of_drum_is_found_where_it_begins() {
        for (hz, seconds) in [
            (Some(50.), 0.4),
            (Some(200.), 0.2),
            (None, 0.15),
            (None, 0.03),
        ] {
            let mut audio = vec![[0.; 2]; 3 * RATE as usize];
            let at = [4_001, 28_013, 52_777, 76_500, 131_071];
            for (n, at) in at.iter().enumerate() {
                let level = [0.8, 0.1, 0.5, 0.05, 0.9][n];
                hit(&mut audio, *at, level, hz, seconds);
            }
            same(&places(&audio), &at);
        }
    }
    #[test]
    fn a_click_on_a_loud_low_note_is_found() {
        let mut audio = vec![[0.; 2]; 2 * RATE as usize];
        for (n, frame) in audio.iter_mut().enumerate() {
            let time = n as f32 / RATE as f32;
            *frame = [(time * 45. * std::f32::consts::TAU).sin() * 0.7; 2];
        }
        hit(&mut audio, 50_000, 0.15, None, 0.02);
        let found = places(&audio);
        // The note itself begins at the start.
        same(&found[1..], &[50_000]);
        assert!(found[0] < 48, "{found:?}");
    }
    #[test]
    fn what_goes_on_has_no_transients() {
        let mut seed = 3;
        let long = 4 * RATE as usize;
        let tone = |hz: f32| {
            (0..long).map(move |n| {
                let turn = (n as f32 * hz / RATE as f32).fract();
                (turn * std::f32::consts::TAU).sin() * 0.5
            })
        };
        let hiss = (0..long)
            .map(|_| noise(&mut seed) * 0.3)
            .collect::<Vec<_>>();
        // Louder and softer again within two seconds each.
        let swell = tone(220.).enumerate().map(|(n, x)| {
            let part = n as f32 / long as f32;
            x * (part * std::f32::consts::PI).sin()
        });
        for (name, all) in [
            ("hiss", hiss),
            ("low", tone(30.).collect()),
            ("high", tone(5_000.).collect()),
            ("swell", swell.collect()),
        ] {
            let audio = all.iter().map(|x| [*x; 2]).collect::<Vec<_>>();
            let found = places(&audio);
            assert!(found.iter().all(|at| *at < 480), "{name} {found:?}");
        }
        assert!(places(&vec![[0.; 2]; long]).is_empty());
        assert!(places(&vec![[1e-5; 2]; long]).is_empty());
        assert!(places(&[]).is_empty());
        assert_eq!(places(&[[0.5; 2]]).len(), 1);
    }
    #[test]
    fn a_second_hit_right_behind_the_first_counts() {
        for (gap, both) in [(1_920, true), (1_280, true), (1_100, true), (480, false)] {
            let mut audio = vec![[0.; 2]; RATE as usize];
            audio[6_400] = [0.2; 2];
            audio[6_400 + gap] = [0.9; 2];
            let wanted = [6_400, 6_400 + gap];
            same(&places(&audio), if both { &wanted } else { &wanted[..1] });
        }
        // One that swells within 60 ms is one.
        let mut audio = vec![[0.; 2]; RATE as usize];
        for (n, frame) in audio[9_000..].iter_mut().enumerate() {
            let level = (n as f32 / 2_880.).min(1.) * 0.5;
            *frame = [(n as f32 * 0.03).sin() * level; 2];
        }
        assert_eq!(places(&audio).len(), 1);
    }
    #[test]
    fn a_hit_that_belongs_to_another_hides_no_later_one() {
        let hits = [(6_463, 0.1), (7_360, 0.3), (8_192, 0.9)];
        let mut audio = vec![[0.; 2]; RATE as usize];
        for (at, level) in hits {
            audio[at] = [level; 2];
        }
        // The second is 19 ms after the first, and the third 36 ms.
        same(&places(&audio), &[6_463, 8_192]);
        // The same as on tracks of their own.
        let mut all = vec![];
        for (at, level) in hits {
            let mut audio = vec![[0.; 2]; RATE as usize];
            audio[at] = [level; 2];
            all.extend(places(&audio));
        }
        apart(&mut all, RATE, |at| *at);
        same(&all, &[6_463, 8_192]);
    }
    fn heard(audio: &[Frame], how: Emphasis) -> Vec<u64> {
        find(audio, None, RATE, how, &GO_ON)
            .iter()
            .map(|t| t.at)
            .collect()
    }
    /// Each within two milliseconds of where it is.
    fn close(found: &[u64], wanted: &[usize]) {
        let near = |(f, w): (&u64, &usize)| f.abs_diff(*w as u64) < 96;
        let all = found.len() == wanted.len() && found.iter().zip(wanted).all(near);
        assert!(all, "{found:?} {wanted:?}");
    }
    #[test]
    fn each_emphasis_hears_its_own_instruments() {
        let mut audio = vec![[0.; 2]; 3 * RATE as usize];
        let (kicks, hats) = ([20_000, 68_000, 116_000], [32_000, 44_000, 56_000, 92_000]);
        for at in kicks {
            // Without a click at the start.
            for (n, frame) in audio[at..].iter_mut().enumerate() {
                let time = n as f32 / RATE as f32;
                let x = (time * 60. * std::f32::consts::TAU).sin() * (-time * 15.).exp() * 0.7;
                frame.iter_mut().for_each(|s| *s += x);
            }
        }
        // Hiss without low notes, as of a cymbal.
        let mut seed = 5;
        for at in hats {
            let mut last = 0.;
            for (n, frame) in audio[at..].iter_mut().enumerate().take(6_000) {
                let new = noise(&mut seed);
                let x = (new - last) * 0.1 * (-(n as f32) / 1_200.).exp();
                last = new;
                frame.iter_mut().for_each(|s| *s += x);
            }
        }
        // The others are 20 dB below at least, if they are heard at all.
        let strong = |how| {
            let all = find(&audio, None, RATE, how, &GO_ON);
            let most = all.iter().fold(0_f32, |most, t| most.max(t.strength));
            let all = all.iter().filter(|t| t.strength > most / 10.);
            all.map(|t| t.at).collect::<Vec<_>>()
        };
        close(&strong(Emphasis::Low), &kicks);
        close(&strong(Emphasis::High), &hats);
        let mut all = [&kicks[..], &hats[..]].concat();
        all.sort_unstable();
        close(&heard(&audio, Emphasis::Full), &all);
    }
    #[test]
    fn hits_stand_out_from_a_sustained_bass() {
        let bass = |audio: &mut [Frame]| {
            for (n, frame) in audio.iter_mut().enumerate() {
                let time = n as f32 / RATE as f32;
                let rise = (time * 4.).min(1.);
                let x = (time * 55. * std::f32::consts::TAU).sin() * 0.3 * rise;
                frame.iter_mut().for_each(|s| *s += x);
            }
        };
        let hits = [60_000, 84_000, 120_000];
        for (how, hz) in [
            (Emphasis::Full, None),
            (Emphasis::High, None),
            (Emphasis::Low, Some(70.)),
        ] {
            let mut audio = vec![[0.; 2]; 3 * RATE as usize];
            bass(&mut audio);
            for at in hits {
                hit(&mut audio, at, 0.9, hz, 0.08);
            }
            let found = heard(&audio, how);
            // The bass itself begins softly at the start.
            let later = found.iter().copied().filter(|at| *at > 20_000);
            close(&later.collect::<Vec<_>>(), &hits);
        }
    }
    #[test]
    fn quiet_hits_and_flams_are_found() {
        let mut audio = vec![[0.; 2]; 3 * RATE as usize];
        let hits = [(9_000, 0.9), (48_000, 0.01), (60_000, 0.02), (100_000, 0.8)];
        for (at, level) in hits {
            hit(&mut audio, at, level, None, 0.05);
        }
        same(&places(&audio), &hits.map(|h| h.0));
        // A grace note 30 ms ahead of the hit is one of its own, and one 12 ms
        // ahead is the beginning of the same.
        for (gap, both) in [(1_440, true), (576, false)] {
            let mut audio = vec![[0.; 2]; RATE as usize];
            hit(&mut audio, 20_000, 0.15, None, 0.02);
            hit(&mut audio, 20_000 + gap, 0.9, None, 0.1);
            let wanted = [20_000, 20_000 + gap];
            same(&places(&audio), if both { &wanted } else { &wanted[..1] });
        }
    }
    #[test]
    fn a_part_is_searched_like_the_whole() {
        let mut audio = vec![[0.; 2]; 2 * RATE as usize];
        let hits = [10_000, 30_000, 50_000, 70_000];
        for at in hits {
            hit(&mut audio, at, 0.7, Some(120.), 0.4);
        }
        let whole = Recorded {
            audio: disk::Media::held(Arc::new(audio)),
            side: None,
        };
        let of = |range: Range<u64>, how| {
            let all = whole.transients_in(&range, RATE, how, &GO_ON).unwrap();
            all.iter().map(|t| t.at).collect::<Vec<_>>()
        };
        for how in [Emphasis::Full, Emphasis::Low] {
            close(&of(0..96_000, how), &hits);
            // In the middle of a note nothing begins.
            close(&of(12_000..60_000, how), &hits[1..3]);
            assert!(of(33_000..45_000, how).is_empty());
        }
        // Cut right behind the attack it begins there, and never earlier.
        assert_eq!(of(30_100..45_000, Emphasis::Full), [30_100]);
        assert!(of(96_000..99_000, Emphasis::Full).is_empty());
        assert!(of(5..5, Emphasis::Full).is_empty());
    }
    #[test]
    fn a_sound_that_is_over_before_a_part_is_no_beat_of_it() {
        for how in [Emphasis::Full, Emphasis::High] {
            // Over within 2 ms, and only shows up 5 ms later.
            let mut audio = vec![[0.; 2]; RATE as usize];
            hit(&mut audio, 20_000, 0.9, None, 0.0002);
            hit(&mut audio, 40_000, 0.5, None, 0.05);
            let own = Recorded {
                audio: disk::Media::held(Arc::new(audio)),
                side: None,
            };
            let found = own
                .transients_in(&(20_240..48_000), RATE, how, &GO_ON)
                .unwrap();
            close(&found.iter().map(|t| t.at).collect::<Vec<_>>(), &[40_000]);
            let whole = own.transients_in(&(0..48_000), RATE, how, &GO_ON).unwrap();
            assert_eq!(whole.len(), 2);
            // One that nobody waits for any more finds nothing.
            let stop = AtomicBool::new(true);
            let none = own.transients_in(&(0..48_000), RATE, how, &stop).unwrap();
            assert!(none.is_empty());
            assert!(measure(&own.audio.whole().unwrap(), None, 48, None, &stop).is_empty());
        }
    }
    #[test]
    fn a_short_tail_at_the_cut_differs_from_a_new_hit_after_silence() {
        for (tail, next, expected) in [
            (3, None, 20_000),
            (0, Some(1), 20_001),
            (0, Some(8), 20_008),
        ] {
            let mut audio = vec![[0.; 2]; RATE as usize];
            audio[19_970..20_000 + tail].fill([0.8; 2]);
            if let Some(gap) = next {
                audio[20_000 + gap..20_070].fill([0.5; 2]);
            }
            let own = Recorded {
                audio: disk::Media::held(Arc::new(audio)),
                side: None,
            };
            let found = own
                .transients_in(&(20_000..48_000), RATE, Emphasis::Full, &GO_ON)
                .unwrap();
            assert_eq!(found.iter().map(|t| t.at).collect::<Vec<_>>(), [expected]);
        }
    }
    #[test]
    fn a_hit_after_a_hidden_one_is_found_where_it_is() {
        // 5 ms ahead of what can be heard, and 8 ms after its start. Also one
        // that would come within 20 ms of a hidden hit further back.
        // Or right behind the edge.
        for (hidden, next) in [(240, 384), (720, 100), (240, 32), (30, 32), (700, 8)] {
            let mut audio = vec![[0.; 2]; RATE as usize];
            let from = 20_000;
            audio[from - hidden] = [0.8; 2];
            hit(&mut audio, from + next, 0.5, None, 0.002);
            let own = Recorded {
                audio: disk::Media::held(Arc::new(audio)),
                side: None,
            };
            let range = from as u64..48_000;
            let found = own
                .transients_in(&range, RATE, Emphasis::Full, &GO_ON)
                .unwrap();
            same(
                &found.iter().map(|t| t.at).collect::<Vec<_>>(),
                &[from + next],
            );
        }
        // A low note that began there and goes on is a beat of the part.
        let mut audio = vec![[0.; 2]; RATE as usize];
        for (n, frame) in audio[19_800..].iter_mut().enumerate() {
            let time = n as f32 / RATE as f32;
            *frame = [(time * 50. * std::f32::consts::TAU).sin() * (-time * 8.).exp(); 2];
        }
        let own = Recorded {
            audio: disk::Media::held(Arc::new(audio)),
            side: None,
        };
        for how in [Emphasis::Full, Emphasis::Low] {
            let found = own
                .transients_in(&(20_000..48_000), RATE, how, &GO_ON)
                .unwrap();
            assert_eq!((found.len(), found[0].at), (1, 20_000), "{how:?}");
        }
    }
    #[test]
    fn a_side_is_searched_by_itself() {
        let mut audio = vec![[0.; 2]; RATE as usize];
        hit(&mut audio, 30_000, 0.5, None, 0.1);
        audio.iter_mut().for_each(|f| f[0] = 0.);
        assert!(find(&audio, Some(0), RATE, Emphasis::Full, &GO_ON).is_empty());
        assert_eq!(find(&audio, Some(1), RATE, Emphasis::Full, &GO_ON).len(), 1);
        assert_eq!(find(&audio, None, RATE, Emphasis::Full, &GO_ON).len(), 1);
        // Any rate works, and says how strong it is.
        for rate in [1, 8_000, 44_100, 192_000] {
            let found = find(&audio, Some(1), rate, Emphasis::Full, &GO_ON);
            assert!(found.iter().all(|t| t.strength > 0.), "{rate} {found:?}");
        }
    }
    #[test]
    fn clips_show_the_transients_of_their_part() {
        let found = [100, 200, 300, 400].map(|at| Transient { at, strength: 1. });
        let clip = |start, offset, frames, layer| Clip {
            start,
            offset,
            frames,
            props: Box::new(ClipProps {
                layer,
                ..Default::default()
            }),
            ..test_clip()
        };
        let mut track = Track::auxiliary("Drums".into());
        // The second lies on the first and hides its transient at 300.
        track.clips = vec![clip(1_000, 150, 250, 0), clip(1_100, 395, 60, 1)];
        let all = [vec![found.to_vec()], vec![found.to_vec()]];
        let at = track
            .transients(&all)
            .iter()
            .map(|t| t.at)
            .collect::<Vec<_>>();
        assert_eq!(at, [1_050, 1_105]);
        track.clips[0]
            .props
            .events
            .extend([120, 175, 200, 300, 400]);
        let marked = track.transients(&all);
        assert_eq!(
            marked.iter().map(|e| e.at).collect::<Vec<_>>(),
            [1025, 1050, 1105]
        );
    }
    fn test_clip() -> Clip {
        serde_json::from_str(r#"{"media":"a.wav","start":0,"offset":0,"frames":1,"gain":1}"#)
            .unwrap()
    }
}
