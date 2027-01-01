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
pub(super) const DEEP: f32 = 60.;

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
    /// Frames and what they stand for, in ticks since the first bar: both ends,
    /// and what was set between them.
    points: Vec<(u64, f64)>,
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
        let step = TICKS * 4. / f64::from(contains) * if triplet { 2. / 3. } else { 1. };
        let mut new = Self {
            points: vec![],
            range,
            bar,
            beat,
            step,
        };
        let (from, to) = (new.tick(from)?, new.tick(to)?);
        if to <= from {
            return Err("the end must be a later beat than the start".into());
        }
        new.points = vec![(new.range.start, from), (new.range.end, to)];
        Ok(new)
    }
    /// Ticks since the first bar.
    pub(super) fn tick(&self, p: Place) -> Result<f64> {
        if f64::from(p.tick) >= self.beat {
            return Err("a beat here has fewer ticks".into());
        }
        let into = f64::from(p.beat) * self.beat;
        if p.bar == 0 || p.beat == 0 || into > self.bar {
            return Err("bars and beats count from 1, up to those of the meter".into());
        }
        Ok((p.bar - 1) as f64 * self.bar + into - self.beat + f64::from(p.tick))
    }
    /// The place closest to a tick.
    pub(super) fn place(&self, tick: f64) -> Place {
        let tick = tick.round();
        let bar = (tick / self.bar).floor();
        let into = tick - bar * self.bar;
        let beat = (into / self.beat).floor();
        Place {
            bar: bar as u64 + 1,
            beat: beat as u32 + 1,
            tick: (into - beat * self.beat) as u32,
        }
    }
    /// The same with frames whose ticks are known. All must come in order.
    pub(super) fn pinned(&self, known: impl IntoIterator<Item = (u64, f64)>) -> Result<Self> {
        let mut new = self.clone();
        for (at, tick) in known {
            let n = new.points.partition_point(|p| p.0 < at);
            match new.points.get_mut(n) {
                Some(own) if own.0 == at => own.1 = tick,
                _ => new.points.insert(n, (at, tick)),
            }
        }
        match new.points.windows(2).all(|p| p[0].1 < p[1].1) {
            true => Ok(new),
            false => Err("choose a place between those of the beats around it".into()),
        }
    }
    /// Ticks of a bar, of a beat, and of the smallest part of it.
    pub(super) fn grid(&self) -> [f64; 3] {
        [self.bar, self.beat, self.step]
    }
    pub fn range(&self) -> &Range<u64> {
        &self.range
    }
    /// Both ends with their ticks.
    pub(super) fn ends(&self) -> [(u64, f64); 2] {
        [self.points[0], self.points[self.points.len() - 1]]
    }
    /// What a frame stands for, exactly.
    pub(super) fn exact(&self, at: u64) -> f64 {
        let next = self.points.partition_point(|p| p.0 <= at);
        let next = next.clamp(1, self.points.len() - 1);
        let (from, to) = (self.points[next - 1], self.points[next]);
        let part = at.saturating_sub(from.0) as f64 / (to.0 - from.0) as f64;
        from.1 + part * (to.1 - from.1)
    }
    /// The line that a frame falls on, unless that lies on the other side of a
    /// place that was set, or outside. Then it is what it stands for exactly.
    pub(super) fn beside(&self, at: u64, line: f64, set: &[(u64, f64)]) -> f64 {
        let n = set.partition_point(|s| s.0 < at);
        let (last, next) = (n.checked_sub(1).map(|n| set[n].1), set.get(n).map(|s| s.1));
        let ends = self.points[0].1..=self.points[self.points.len() - 1].1;
        let fits = last.is_none_or(|l| l < line) && next.is_none_or(|n| line < n);
        if fits && ends.contains(&line) {
            return line;
        }
        let exact = self.exact(at).round();
        let exact = last.map_or(exact, |l| exact.max(l + 1.));
        next.map_or(exact, |n| exact.min(n - 1.))
    }
    /// The place in ticks that a clip at this frame is meant for, how far it is from
    /// there, and half the way from line to line. The lines are those that sounds
    /// fall on, as far as the clip can `reach` them. Of these notes every other one
    /// swings, by so many percent of a triplet.
    pub(super) fn target(
        &self,
        at: u64,
        swing: Option<(u8, u8)>,
        reach: impl Fn(f64) -> bool,
    ) -> Option<(f64, [f64; 2])> {
        let own = self.exact(at);
        let first = (own / self.bar).floor();
        let shift = |line: f64| match swing {
            Some((note, percent)) => {
                let unit = TICKS * 4. / f64::from(note.max(1));
                let n = (line / unit).round();
                let odd = n % 2. == 1. && (line - n * unit).abs() < 0.5;
                f64::from(u8::from(odd)) * unit / 3. * f64::from(percent) / 100.
            }
            None => 0.,
        };
        let mut best: Option<f64> = None;
        // The first bar from here on that will do as a whole.
        let holds = |n: u64| reach((first + n as f64) * self.bar);
        let far = (0..48).map(|n| 1_u64 << n).find(|n| holds(*n))?;
        let (mut low, mut far) = (0, far);
        while low < far {
            let middle = low + (far - low) / 2;
            match holds(middle) {
                true => far = middle,
                false => low = middle + 1,
            }
        }
        // Its last lines ahead can do as well.
        for n in [0, 1, far.saturating_sub(1), far] {
            let start = (first + n as f64) * self.bar;
            for step in [self.step, self.beat] {
                let lines = (0..).map(|n| f64::from(n) * step);
                for line in lines.take_while(|l| *l < self.bar) {
                    let line = start + line + shift(line);
                    let nearer = best.is_none_or(|b| (line - own).abs() < (b - own).abs());
                    if nearer && reach(line) {
                        best = Some(line);
                    }
                }
            }
        }
        best.map(|line| (line, [(line - own).abs(), self.step / 2.]))
    }
    /// The line that a frame falls on, in ticks, what it is, and how far off.
    pub(super) fn line(&self, at: u64) -> (f64, Pulse, f64) {
        let place = self.exact(at);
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
/// The place this many beats after another.
pub fn beats_later(from: Place, beats: u64, meter: Meter) -> Place {
    let whole = u64::from(from.beat.max(1) - 1) + beats;
    let bar = u64::from(meter.beats.max(1));
    Place {
        bar: from.bar + whole / bar,
        beat: (whole % bar) as u32 + 1,
        tick: from.tick,
    }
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChordBeat {
    #[default]
    First,
    Last,
    Loudest,
    Average,
    Highest,
    Lowest,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attack {
    pub at: u64,
    pub velocity: u8,
    pub key: u8,
    /// The key-down length in ticks at 960 PPQ.
    pub ticks: u64,
}
impl Passage {
    /// A chord spans strictly less than half a grid subdivision from its first attack.
    pub fn chords(&self, mut notes: Vec<Attack>, how: ChordBeat) -> Vec<Attack> {
        notes.sort_by_key(|n| n.at);
        let mut rest = notes.as_slice();
        let mut out = Vec::new();
        while let Some(first) = rest.first() {
            let start = self.exact(first.at);
            let count = rest
                .iter()
                .take_while(|n| self.exact(n.at) - start < self.step / 2.)
                .count();
            let (chord, next) = rest.split_at(count);
            rest = next;
            let last = chord.last().unwrap();
            let loudest = chord.iter().max_by_key(|n| n.velocity).unwrap();
            let selected = match how {
                ChordBeat::First => first,
                ChordBeat::Last => last,
                ChordBeat::Loudest | ChordBeat::Average => loudest,
                ChordBeat::Highest => chord.iter().max_by_key(|n| n.key).unwrap(),
                ChordBeat::Lowest => chord.iter().min_by_key(|n| n.key).unwrap(),
            };
            let at = if how == ChordBeat::Average {
                first.at.midpoint(last.at)
            } else {
                selected.at
            };
            out.push(Attack {
                at,
                velocity: loudest.velocity,
                ..*selected
            });
        }
        out
    }
}
impl Session {
    /// Paired attacks within the selection, excluding muted MIDI clips.
    pub fn note_attacks(
        &self,
        tracks: &BTreeSet<usize>,
        range: &Range<u64>,
    ) -> Result<Vec<Attack>> {
        let mut attacks = Vec::new();
        let played = self.hushed()?;
        let score = midi::Score::compile(&played)?;
        for &t in tracks {
            let track = played.tracks.get(t).ok_or("missing MIDI track")?;
            let Some(sheet) = &track.midi else { continue };
            for note in &score.notes[t] {
                if let Some(off) = note.off
                    && note.start < note.stop
                    && range.contains(&note.start)
                {
                    let length = sheet.events[off]
                        .tick
                        .saturating_sub(sheet.events[note.on].tick);
                    let ppq = u128::from(sheet.ppq);
                    let ticks = u64::try_from((u128::from(length) * 960 + ppq / 2) / ppq)?.max(1);
                    attacks.push(Attack {
                        at: note.start,
                        velocity: note.velocity,
                        key: note.key,
                        ticks,
                    });
                }
            }
        }
        Ok(attacks)
    }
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
    fn beats_are_counted_on_from_a_place() {
        let of = |beats, unit, bar, beat, more| {
            let to = beats_later(place(bar, beat), more, Meter { beats, unit });
            (to.bar, to.beat)
        };
        assert_eq!(of(4, 4, 1, 1, 16), (5, 1));
        assert_eq!(of(4, 4, 2, 3, 3), (3, 2));
        assert_eq!(of(7, 8, 1, 7, 1), (2, 1));
        // A tick and its place are the same, in any meter.
        let odd = Passage::new(
            0..9,
            [place(1, 1), place(9, 1)],
            Meter { beats: 7, unit: 8 },
            16,
            false,
        );
        let odd = odd.unwrap();
        for at in [
            place(1, 1),
            place(3, 7),
            Place {
                tick: 479,
                ..place(8, 7)
            },
        ] {
            assert_eq!(odd.place(odd.tick(at).unwrap()), at);
        }
    }
    #[test]
    fn beats_of_several_tracks_are_the_first_ones() {
        let grid = passage(16, false);
        let chord = [
            (1000, 60, 80),
            (1200, 72, 88),
            (1500, 58, 110),
            (1900, 62, 45),
            (4000, 65, 65),
        ]
        .map(|(at, key, velocity)| Attack {
            at,
            key,
            velocity,
            ticks: 180,
        });
        use ChordBeat::*;
        for (how, at) in [
            (First, 1000),
            (Last, 1900),
            (Loudest, 1500),
            (Average, 1450),
            (Highest, 1200),
            (Lowest, 1500),
        ] {
            let groups = grid.chords(chord.to_vec(), how);
            assert_eq!(groups.len(), 2);
            assert_eq!((groups[0].at, groups[0].velocity), (at, 110));
            assert_eq!(groups[1], chord[4]);
        }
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
