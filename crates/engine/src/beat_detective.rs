//! Beat Detective: which bar and beat the sounds in a stretch of time fall on,
//! and clips cut there.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// A quarter note, as places are counted.
const TICKS: f64 = 960.;
/// The weakest sound that Sensitivity can reach, below the strongest.
const DEEP: f32 = 60.;

/// What a sound falls on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pulse {
    Bar,
    Beat,
    SubBeat,
}
/// A stretch of time that is so many bars and beats long. The tempo in it is
/// taken to be the same all through.
#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    range: Range<u64>,
    /// In ticks since the first bar.
    from: f64,
    to: f64,
    bar: f64,
    beat: f64,
    /// The smallest part of a beat in it.
    step: f64,
}
impl Passage {
    /// `contains` is a 4th up to a 32nd note, of which a triplet has three in
    /// the time of two.
    pub fn new(
        range: Range<u64>,
        [from, to]: [Place; 2],
        meter: Meter,
        contains: u8,
        triplet: bool,
    ) -> Result<Self> {
        meter.check()?;
        if !matches!(contains, 4 | 8 | 16 | 32) {
            return Err("choose a 4th, 8th, 16th or 32nd note".into());
        }
        if range.is_empty() {
            return Err("select a range first".into());
        }
        let beat = TICKS * 4. / f64::from(meter.unit);
        let bar = beat * f64::from(meter.beats);
        let place = |p: Place| {
            if f64::from(p.tick) >= beat {
                return Err("a beat here has fewer ticks");
            }
            if p.bar == 0 || !(1..=u32::from(meter.beats)).contains(&p.beat) {
                return Err("bars and beats count from 1, up to those of the meter");
            }
            Ok((p.bar - 1) as f64 * bar + f64::from(p.beat - 1) * beat + f64::from(p.tick))
        };
        let (from, to) = (place(from)?, place(to)?);
        if to <= from {
            return Err("the end must be a later beat than the start".into());
        }
        let step = TICKS * 4. / f64::from(contains) * if triplet { 2. / 3. } else { 1. };
        Ok(Self {
            range,
            from,
            to,
            bar,
            beat,
            step,
        })
    }
    pub fn range(&self) -> &Range<u64> {
        &self.range
    }
    /// The line that a frame falls on, in ticks, what it is, and how far off.
    fn line(&self, at: u64) -> (f64, Pulse, f64) {
        let part = at.saturating_sub(self.range.start) as f64;
        let long = (self.range.end - self.range.start) as f64;
        let place = self.from + part * (self.to - self.from) / long;
        let bar = (place / self.bar).floor() * self.bar;
        let into = place - bar;
        // Beats count as well where the smallest part is longer than they are.
        let near = |step: f64| {
            let n = (into / step).floor();
            [n * step, ((n + 1.) * step).min(self.bar)]
        };
        let ([a, b], [c, d]) = (near(self.step), near(self.beat));
        let far = |line: &f64| (line - into).abs();
        let line = [a, b, c, d]
            .into_iter()
            .min_by(|a, b| far(a).total_cmp(&far(b)));
        let line = line.unwrap_or(0.);
        let whole = |of: f64| {
            let rest = line % of;
            rest < 0.5 || of - rest < 0.5
        };
        let pulse = match (whole(self.bar), whole(self.beat)) {
            (true, _) => Pulse::Bar,
            (_, true) => Pulse::Beat,
            _ => Pulse::SubBeat,
        };
        (bar + line, pulse, far(&line))
    }
}

/// Sounds of several tracks as one list. Of those close together the first
/// counts, as loud as the loudest of them.
pub fn beats_of(tracks: Vec<Vec<Transient>>, rate: u32) -> Vec<Transient> {
    let mut all = tracks.concat();
    all.sort_by_key(|t| t.at);
    let mut out = all.clone();
    apart(&mut out, rate, |t| t.at);
    let mut n = 0;
    for t in all {
        while out.get(n + 1).is_some_and(|next| next.at <= t.at) {
            n += 1;
        }
        let own = &mut out[n];
        own.strength = own.strength.max(t.strength);
    }
    out
}
/// The beats that show at a sensitivity in percent, down to this kind. None do
/// at zero, and at 100 all of them.
pub fn triggers(
    all: &[Transient],
    passage: &Passage,
    sensitivity: u8,
    down_to: Pulse,
) -> Vec<(u64, Pulse)> {
    if sensitivity == 0 {
        return vec![];
    }
    let most = all.iter().fold(0_f32, |most, t| most.max(t.strength));
    let below = DEEP * f32::from(sensitivity.min(100)) / 100.;
    let least = match sensitivity {
        100.. => 0.,
        _ => most * 10f32.powf(-below / 20.),
    };
    let mut out = Vec::<(u64, Pulse, f64, f64)>::new();
    for t in all.iter().filter(|t| t.strength >= least) {
        let (line, pulse, far) = passage.line(t.at);
        if pulse > down_to {
            continue;
        }
        // A bar or a beat has one, the nearest to its line.
        match out.last_mut() {
            Some(last) if down_to != Pulse::SubBeat && last.2 == line => {
                if far < last.3 {
                    *last = (t.at, pulse, line, far);
                }
            }
            _ => out.push((t.at, pulse, line, far)),
        }
    }
    out.into_iter().map(|(at, pulse, ..)| (at, pulse)).collect()
}
/// Where to cut for beats in this range, and the beat that is the sync point of
/// the clip behind the cut. The cut lies `pad` frames ahead of it, but never
/// more than halfway to the beat before. Both ends of the range are cut too.
pub fn beat_cuts(
    beats: impl IntoIterator<Item = u64>,
    range: &Range<u64>,
    pad: u64,
) -> BTreeMap<u64, Option<u64>> {
    let mut out = BTreeMap::from([(range.start, None), (range.end, None)]);
    let mut last = None;
    let beats = beats.into_iter().filter(|at| range.contains(at));
    for at in beats.collect::<BTreeSet<_>>() {
        let room = last.map_or(at - range.start, |l| (at - l) / 2);
        let cut = at - pad.min(room);
        out.insert(cut, (cut < at).then_some(at));
        last = Some(at);
    }
    out
}

/// A part of a clip that is heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub clip: usize,
    pub at: Range<u64>,
    /// Where that begins in the recording.
    pub from: u64,
}
impl Track {
    /// What is heard of its clips in a range, in order.
    pub fn heard_in(&self, range: &Range<u64>) -> Vec<Heard> {
        let clips = self.sounding();
        let layers = clips::Layers::new(clips);
        let mut out = Vec::new();
        for (n, clip) in clips.iter().enumerate() {
            if !clip.overlaps(range) {
                continue;
            }
            for part in layers.audible(n) {
                let at = part.start.max(range.start)..part.end.min(range.end);
                if at.start < at.end {
                    out.push(Heard {
                        clip: n,
                        from: (at.start - clip.start).saturating_add(clip.offset),
                        at,
                    });
                }
            }
        }
        out.sort_by_key(|h| (h.at.start, h.clip));
        out
    }
}
impl Session {
    /// Cut these tracks at the same places, which `beat_cuts` gives. The clip
    /// that a beat with a cut ahead of it plays in gets it as its sync point,
    /// unless it is in a clip group.
    pub fn separate_beats(
        &mut self,
        tracks: &BTreeSet<usize>,
        cuts: &BTreeMap<u64, Option<u64>>,
    ) -> Result<()> {
        transients::sensible(cuts.len(), "The selection")?;
        let own = self.linked(tracks.iter().copied());
        let places = cuts.keys().copied().collect::<BTreeSet<_>>();
        self.staged(|doc| {
            doc.separate_at(&own.iter().map(|&t| (t, places.clone())).collect())?;
            for &t in &own {
                for clip in &mut doc.tracks[t].clips {
                    // The clip can also have begun between the cut and the beat.
                    let last = cuts.range(..=clip.start).next_back();
                    let within = |b: &u64| clip.start <= *b && *b < clip.end();
                    let Some(beat) = last.and_then(|c| *c.1).filter(within) else {
                        continue;
                    };
                    let sync = clip.offset + (beat - clip.start);
                    if clip.props.groups.is_empty() && clip.props.sync != Some(sync) {
                        clip.editable()?;
                        clip.props.sync = Some(sync);
                    }
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(bar: u64, beat: u32) -> Place {
        Place { bar, beat, tick: 0 }
    }
    /// Two bars of 4/4 at 120, from frame 1000 on.
    fn passage(contains: u8, triplet: bool) -> Passage {
        let ends = [place(1, 1), place(3, 1)];
        Passage::new(
            1_000..193_000,
            ends,
            Meter { beats: 4, unit: 4 },
            contains,
            triplet,
        )
        .unwrap()
    }
    fn sound(at: u64, strength: f32) -> Transient {
        Transient { at, strength }
    }
    #[test]
    fn sounds_fall_on_the_bars_and_beats_of_the_selection() {
        use Pulse::*;
        let sixteenths = passage(16, false);
        for (at, tick, pulse) in [
            (1_000, 0., Bar),
            (24_500, 960., Beat),
            (26_000, 960., Beat),
            (31_500, 1_200., SubBeat),
            (96_500, 3_840., Bar),
            (97_400, 3_840., Bar),
            (192_999, 7_680., Bar),
        ] {
            let line = sixteenths.line(at);
            assert_eq!((line.0, line.1), (tick, pulse), "{at}");
        }
        // Of a quarter note, a third or a half is the nearest.
        let third = 1_000 + 8_000;
        assert_eq!(passage(8, true).line(third).0, 320.);
        assert_eq!(passage(8, false).line(1_000 + 12_000).0, 480.);
        // It can begin on any beat, in other meters, and be cut short of a bar.
        let meter = Meter { beats: 7, unit: 8 };
        let ends = [place(2, 6), place(3, 2)];
        let odd = Passage::new(0..90_000, ends, meter, 16, false).unwrap();
        assert_eq!(odd.line(60_000).0, 6_720.);
        assert_eq!((odd.line(60_000).1, odd.line(30_000).1), (Bar, Beat));
        // Coarser parts than the beats leave the beats alone.
        let meter = Meter { beats: 3, unit: 8 };
        let ends = [place(1, 1), place(2, 1)];
        let short = Passage::new(0..36_000, ends, meter, 4, false).unwrap();
        assert_eq!((short.line(12_000).0, short.line(12_000).1), (480., Beat));
    }
    #[test]
    fn a_selection_needs_places_in_order() {
        let new = |from, to, contains| {
            let meter = Meter { beats: 4, unit: 4 };
            Passage::new(0..100, [from, to], meter, contains, false)
        };
        assert!(new(place(1, 1), place(1, 2), 16).is_ok());
        assert!(new(place(1, 2), place(1, 2), 16).is_err());
        assert!(new(place(2, 1), place(1, 4), 16).is_err());
        assert!(new(place(0, 1), place(1, 4), 16).is_err());
        assert!(new(place(1, 5), place(3, 1), 16).is_err());
        assert!(new(place(1, 1), place(3, 1), 12).is_err());
        // An eighth note has 480 ticks.
        let late = Place {
            tick: 480,
            ..place(1, 1)
        };
        for (unit, fits) in [(4, true), (8, false)] {
            let ends = [late, place(2, 1)];
            let own = Passage::new(0..100, ends, Meter { beats: 4, unit }, 16, false);
            assert_eq!(own.is_ok(), fits);
        }
        let meter = Meter { beats: 4, unit: 4 };
        let ends = [place(1, 1), place(2, 1)];
        assert!(Passage::new(5..5, ends, meter, 16, false).is_err());
    }
    #[test]
    fn sensitivity_and_resolution_choose_the_beats() {
        use Pulse::*;
        // Beat 2 has a flam, of which the second is nearer to it.
        let all = [
            sound(1_000, 1.),
            sound(23_000, 0.5),
            sound(24_900, 0.5),
            sound(31_100, 0.05),
            sound(97_000, 0.8),
            sound(103_000, 0.0001),
        ];
        let of = |sensitivity, down_to| triggers(&all, &passage(16, false), sensitivity, down_to);
        assert!(of(0, SubBeat).is_empty());
        assert_eq!(of(1, SubBeat), [(1_000, Bar)]);
        assert_eq!(of(100, Bar), [(1_000, Bar), (97_000, Bar)]);
        assert_eq!(of(100, Beat), [(1_000, Bar), (24_900, Beat), (97_000, Bar)]);
        assert_eq!(of(50, SubBeat).len(), 5);
        assert_eq!(of(100, SubBeat).len(), 6);
        // Raising it never takes any away.
        let counts = (0..=100).map(|s| of(s, SubBeat).len()).collect::<Vec<_>>();
        assert!(counts.is_sorted(), "{counts:?}");
        assert!(triggers(&[], &passage(16, false), 100, SubBeat).is_empty());
    }
    #[test]
    fn beats_of_several_tracks_are_the_first_ones() {
        let kick = vec![sound(1_000, 0.9), sound(50_000, 0.7)];
        let above = vec![sound(1_300, 0.2), sound(20_000, 0.3), sound(50_400, 0.95)];
        assert_eq!(
            beats_of(vec![above, kick], 48_000),
            [sound(1_000, 0.9), sound(20_000, 0.3), sound(50_000, 0.95)]
        );
        assert!(beats_of(vec![], 48_000).is_empty());
    }
    #[test]
    fn a_pad_leaves_the_attack_before_alone() {
        let cuts = beat_cuts([1_000, 5_000, 6_000, 9_900], &(990..9_990), 960);
        let all = [
            (990, Some(1_000)),
            (4_040, Some(5_000)),
            (5_500, Some(6_000)),
            (8_940, Some(9_900)),
            (9_990, None),
        ];
        assert_eq!(cuts, BTreeMap::from(all));
        // In any order.
        assert_eq!(
            cuts,
            beat_cuts([9_900, 6_000, 1_000, 5_000, 6_000], &(990..9_990), 960)
        );
        let cuts = beat_cuts([1_000, 5_000, 20_000], &(1_000..9_990), 0);
        assert_eq!(
            cuts,
            BTreeMap::from([(1_000, None), (5_000, None), (9_990, None)])
        );
    }
}
