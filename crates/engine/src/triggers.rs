//! The lines of Beat Detective: which of the sounds that were found count as
//! beats, and what was changed about them by hand.
use super::*;
use beat_detective::{DEEP, Passage, Pulse};
use transients::Transient;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Trigger {
    at: u64,
    strength: f32,
    /// Shows at any sensitivity but zero, and at any resolution.
    kept: bool,
    /// The bar and beat that were typed for it, in ticks since the first bar.
    set: Option<f64>,
}
/// One that shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub at: u64,
    pub pulse: Pulse,
    /// The bar and beat that it stands for.
    pub place: Place,
}
/// Everything that can show, in order, each at a frame of its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Triggers {
    all: Vec<Trigger>,
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SavedBeat {
    at: u64,
    strength_bits: u32,
    pin_bits: Option<u64>,
    pass: usize,
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BeatCollection {
    pub range: std::ops::Range<u64>,
    pub sample_rate: u32,
    beats: Vec<SavedBeat>,
}
impl BeatCollection {
    pub(super) fn validate(&self) -> Result<()> {
        if self.sample_rate == 0
            || self.beats.is_empty()
            || !self.beats.windows(2).all(|w| w[0].at < w[1].at)
            || self.beats.iter().any(|b| {
                !self.range.contains(&b.at)
                    || !f32::from_bits(b.strength_bits).is_finite()
                    || b.pin_bits.is_some_and(|bits| {
                        !f64::from_bits(bits).is_finite() || f64::from_bits(bits) < 0.
                    })
            })
        {
            return Err("invalid Beat Detective collection".into());
        }
        Ok(())
    }
    pub fn restore(&self) -> Result<(Triggers, std::collections::BTreeMap<u64, usize>)> {
        self.validate()?;
        let all = self
            .beats
            .iter()
            .map(|b| Trigger {
                at: b.at,
                strength: f32::from_bits(b.strength_bits),
                kept: true,
                set: b.pin_bits.map(f64::from_bits),
            })
            .collect();
        Ok((
            Triggers { all },
            self.beats.iter().map(|b| (b.at, b.pass)).collect(),
        ))
    }
}
impl Triggers {
    pub fn snapshot(
        &self,
        range: std::ops::Range<u64>,
        sample_rate: u32,
        passes: &std::collections::BTreeMap<u64, usize>,
    ) -> Result<BeatCollection> {
        let mut beats = Vec::new();
        for t in &self.all {
            beats.push(SavedBeat {
                at: t.at,
                strength_bits: t.strength.to_bits(),
                pin_bits: t.set.map(f64::to_bits),
                pass: *passes.get(&t.at).ok_or("missing beat color")?,
            });
        }
        let saved = BeatCollection {
            range,
            sample_rate,
            beats,
        };
        saved.validate()?;
        Ok(saved)
    }

    pub fn new(found: &[Transient]) -> Self {
        let own = |t: &Transient| Trigger {
            at: t.at,
            strength: t.strength,
            kept: false,
            set: None,
        };
        let mut all = found.iter().map(own).collect::<Vec<_>>();
        all.dedup_by_key(|t| t.at);
        Self { all }
    }
    /// Takes in those of another analysis that show. Of any this near to each other
    /// the first stays, or with `unique` the one that was here before.
    /// Bars and beats that were typed for the same beat have to agree.
    pub fn collect(&mut self, from: &Self, shown: &[Line], near: u64, unique: bool) -> Result<()> {
        let there = self.all.iter().map(|t| t.at).collect::<Vec<_>>();
        let close = |at: u64| {
            let n = there.partition_point(|t| *t < at);
            let both = there[n.saturating_sub(1)..].iter().take(2);
            both.into_iter().any(|t| t.abs_diff(at) <= near)
        };
        let shows = |at: u64| shown.binary_search_by_key(&at, |l| l.at).is_ok();
        let new = from.all.iter().filter(|t| shows(t.at));
        let new = new.filter(|t| !unique || !close(t.at));
        let mut all = self.all.clone();
        all.extend(new.map(|t| Trigger { kept: true, ..*t }));
        all.sort_by_key(|t| t.at);
        let mut agree = true;
        all.dedup_by(|next, last| {
            let gone = next.at - last.at <= near;
            if gone {
                agree &= last.set.zip(next.set).is_none_or(|(a, b)| a == b);
                last.set = last.set.or(next.set);
            }
            gone
        });
        if !agree {
            return Err("one beat has a different bar and beat here than in the collection".into());
        }
        self.all = all;
        Ok(())
    }
    /// The frames of all of them.
    pub fn places(&self) -> impl Iterator<Item = u64> + '_ {
        self.all.iter().map(|t| t.at)
    }
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    fn get(&mut self, at: u64) -> Option<&mut Trigger> {
        let n = self.all.binary_search_by_key(&at, |t| t.at).ok()?;
        self.all.get_mut(n)
    }
    /// One that was not found. Any this near that do not show give way to it.
    pub fn insert(&mut self, at: u64, near: u64) {
        self.all.retain(|t| t.at.abs_diff(at) > near);
        let n = self.all.partition_point(|t| t.at < at);
        let new = Trigger {
            at,
            strength: 0.,
            kept: true,
            set: None,
        };
        self.all.insert(n, new);
    }
    pub fn remove(&mut self, at: u64) {
        self.all.retain(|t| t.at != at);
    }
    /// Where it was put it stays, also away from the beats that show. One with a
    /// bar and beat of its own can only go where that still comes in order.
    pub fn shift(&mut self, from: u64, to: u64, passage: &Passage) -> Result<()> {
        let mut new = self.clone();
        let own = *new.get(from).ok_or("this beat is no longer there")?;
        new.all.retain(|t| t.at != from && t.at != to);
        let n = new.all.partition_point(|t| t.at < to);
        new.all.insert(
            n,
            Trigger {
                at: to,
                kept: true,
                ..own
            },
        );
        let fits = new.pinned(passage);
        fits.map_err(|_| "the bar and beat of this line do not fit there")?;
        *self = new;
        Ok(())
    }
    /// Keep it when the sensitivity goes down.
    pub fn keep(&mut self, at: u64) {
        if let Some(own) = self.get(at) {
            own.kept = true;
        }
    }
    /// Say which bar and beat it is. Those around it are counted from there.
    pub fn set(&mut self, at: u64, place: Place, passage: &Passage) -> Result<()> {
        let tick = passage.tick(place)?;
        let mut new = self.clone();
        let own = new.get(at).ok_or("this beat is no longer there")?;
        (own.kept, own.set) = (true, Some(tick));
        new.pinned(passage)?;
        *self = new;
        Ok(())
    }
    /// The passage with the bars and beats that were typed.
    pub fn pinned(&self, passage: &Passage) -> Result<Passage> {
        passage.pinned(self.all.iter().filter_map(|t| Some((t.at, t.set?))))
    }
    /// Those that show at a sensitivity in percent, down to this kind. None do
    /// at zero, and at 100 all of them.
    pub fn lines(&self, passage: &Passage, sensitivity: u8, down_to: Pulse) -> Result<Vec<Line>> {
        let passage = self.pinned(passage)?;
        let set = self.all.iter().filter_map(|t| Some((t.at, t.set?)));
        let set = set.collect::<Vec<_>>();
        if sensitivity == 0 {
            return Ok(vec![]);
        }
        let most = self.all.iter().fold(0_f32, |most, t| most.max(t.strength));
        let below = DEEP * f32::from(sensitivity.min(100)) / 100.;
        let least = match sensitivity {
            100.. => 0.,
            _ => most * 10f32.powf(-below / 20.),
        };
        // With the line of the grid that each falls on, and how far from it.
        let mut out = Vec::<(&Trigger, f64, Pulse, f64)>::new();
        for t in self.all.iter().filter(|t| t.kept || t.strength >= least) {
            let (tick, pulse, far) = passage.line(t.at);
            if pulse > down_to && !t.kept {
                continue;
            }
            let new = (t, tick, pulse, far);
            // A bar or a beat has one, the nearest to its line. Those that are
            // kept all stay.
            match out.last_mut() {
                Some(last) if down_to != Pulse::SubBeat && last.1 == tick => {
                    match (last.0.kept, t.kept) {
                        (true, true) => out.push(new),
                        (false, true) => *last = new,
                        (false, false) if far < last.3 => *last = new,
                        _ => {}
                    }
                }
                _ => out.push(new),
            }
        }
        let line = |(t, tick, pulse, _): (&Trigger, f64, Pulse, f64)| Line {
            at: t.at,
            pulse,
            place: passage.place(t.set.unwrap_or_else(|| passage.beside(t.at, tick, &set))),
        };
        Ok(out.into_iter().map(line).collect())
    }
    /// The groove of the lines that show. The passage is that of the selection, as if
    /// it were played in time.
    pub fn groove(
        &self,
        passage: &Passage,
        lines: &[Line],
        meter: Meter,
        comment: &str,
    ) -> Result<Groove> {
        self.groove_with_notes(passage, lines, meter, comment, &[])
    }
    /// Supply the chronological chord attacks when extracting from MIDI.
    pub fn groove_with_notes(
        &self,
        passage: &Passage,
        lines: &[Line],
        meter: Meter,
        comment: &str,
        attacks: &[Attack],
    ) -> Result<Groove> {
        let beat = |line: &Line| {
            let own = self.all.binary_search_by_key(&line.at, |t| t.at);
            let strength = own.map_or(0., |n| self.all[n].strength);
            Ok((line.at, passage.tick(line.place)?, strength))
        };
        let beats = lines.iter().map(beat).collect::<Result<Vec<_>>>()?;
        Groove::of(passage, meter, &beats, attacks, comment)
    }
    /// The frames of the bars and beats that these lines stand for, between both
    /// ends of the passage. Frames and places rise: of several lines for one place
    /// the closest counts, and one that meets an end gives way to it.
    pub fn marks(&self, passage: &Passage, lines: &[Line]) -> Result<Vec<(u64, Place)>> {
        // A place that was typed right at an end is that of the end.
        let passage = self.pinned(passage)?;
        let [start, end] = passage.ends();
        let far = |(at, tick): (u64, f64)| (passage.exact(at) - tick).abs();
        let mut out = vec![start];
        for line in lines {
            let new = (line.at, passage.tick(line.place)?);
            if new.0 <= start.0 || new.0 >= end.0 || new.1 <= start.1 || new.1 >= end.1 {
                continue;
            }
            match out[..] {
                [.., before, last] if new.1 <= last.1 => {
                    if new.1 > before.1 && far(new) < far(last) {
                        out.pop();
                        out.push(new);
                    }
                }
                _ => out.push(new),
            }
        }
        out.push(end);
        let mark = |(at, tick)| (at, passage.place(tick));
        Ok(out.into_iter().map(mark).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(bar: u64, beat: u32) -> Place {
        Place { bar, beat, tick: 0 }
    }
    /// Two bars of 4/4 at 120, from frame 1000 on.
    fn passage() -> Passage {
        let ends = [place(1, 1), place(3, 1)];
        let meter = Meter { beats: 4, unit: 4 };
        Passage::new(1_000..193_000, ends, meter, 16, false).unwrap()
    }
    fn found(all: &[(u64, f32)]) -> Triggers {
        let one = |&(at, strength): &(u64, f32)| Transient { at, strength };
        Triggers::new(&all.iter().map(one).collect::<Vec<_>>())
    }
    fn at(t: &Triggers, sensitivity: u8, down_to: Pulse) -> Vec<u64> {
        let all = t.lines(&passage(), sensitivity, down_to).unwrap();
        all.iter().map(|l| l.at).collect()
    }
    #[test]
    fn sensitivity_and_resolution_choose_the_beats() {
        use Pulse::*;
        // Beat 2 has a flam, of which the second is nearer to it.
        let all = found(&[
            (1_000, 1.),
            (23_000, 0.5),
            (24_900, 0.5),
            (31_100, 0.05),
            (97_000, 0.8),
            (103_000, 0.0001),
        ]);
        let of = |sensitivity, down_to| {
            let all = all.lines(&passage(), sensitivity, down_to).unwrap();
            all.iter().map(|l| (l.at, l.pulse)).collect::<Vec<_>>()
        };
        assert!(of(0, SubBeat).is_empty());
        assert_eq!(of(1, SubBeat), [(1_000, Bar)]);
        assert_eq!(of(100, Bar), [(1_000, Bar), (97_000, Bar)]);
        assert_eq!(of(100, Beat), [(1_000, Bar), (24_900, Beat), (97_000, Bar)]);
        assert_eq!(of(50, SubBeat).len(), 5);
        assert_eq!(of(100, SubBeat).len(), 6);
        // Raising it never takes any away.
        let counts = (0..=100).map(|s| of(s, SubBeat).len()).collect::<Vec<_>>();
        assert!(counts.is_sorted(), "{counts:?}");
        assert!(at(&found(&[]), 100, SubBeat).is_empty());
    }
    #[test]
    fn beats_that_are_kept_stay_at_any_sensitivity_but_zero() {
        let mut all = found(&[(1_000, 1.), (25_100, 0.01), (49_000, 0.01), (55_000, 0.01)]);
        assert_eq!(at(&all, 10, Pulse::Beat), [1_000]);
        all.keep(25_100);
        all.keep(55_000);
        all.insert(73_500, 960);
        assert_eq!(at(&all, 1, Pulse::Bar), [1_000, 25_100, 55_000, 73_500]);
        assert!(at(&all, 0, Pulse::SubBeat).is_empty());
        // One that is kept takes the beat from one that is only nearer.
        let mut two = found(&[(24_000, 0.5), (24_990, 0.5)]);
        assert_eq!(at(&two, 100, Pulse::Beat), [24_990]);
        two.keep(24_000);
        assert_eq!(at(&two, 100, Pulse::Beat), [24_000]);
        // What is not there changes nothing.
        let same = two.clone();
        two.keep(7);
        two.remove(7);
        assert!(two.shift(7, 9, &passage()).is_err());
        assert!(two == same);
    }
    #[test]
    fn beats_are_inserted_moved_and_removed() {
        let mut all = found(&[(1_000, 1.), (25_000, 0.5), (48_500, 0.001)]);
        // A weak one next to it that does not show gives way.
        all.insert(49_000, 960);
        assert_eq!(at(&all, 100, Pulse::SubBeat), [1_000, 25_000, 49_000]);
        let shift = |all: &mut Triggers, from, to| all.shift(from, to, &passage()).unwrap();
        shift(&mut all, 25_000, 60_000);
        assert_eq!(at(&all, 100, Pulse::SubBeat), [1_000, 49_000, 60_000]);
        shift(&mut all, 60_000, 49_000);
        assert_eq!(at(&all, 100, Pulse::SubBeat), [1_000, 49_000]);
        // What was moved shows wherever it is, like one that was inserted.
        shift(&mut all, 49_000, 56_000);
        for down_to in [Pulse::Bar, Pulse::Beat, Pulse::SubBeat] {
            assert_eq!(at(&all, 1, down_to), [1_000, 56_000]);
        }
        shift(&mut all, 56_000, 49_000);
        all.remove(1_000);
        all.remove(49_000);
        assert!(all.is_empty());
    }
    #[test]
    fn a_beat_with_a_bar_of_its_own_moves_what_is_counted_around_it() {
        let ends = [place(1, 1), place(3, 1)];
        let meter = Meter { beats: 4, unit: 4 };
        let quarters = Passage::new(1_000..193_000, ends, meter, 4, false).unwrap();
        // The second bar was played early, at beat 4 and a half.
        let mut all = found(&[(1_000, 1.), (45_000, 1.), (84_000, 1.), (139_000, 1.)]);
        let places = |t: &Triggers| {
            let all = t.lines(&quarters, 100, Pulse::Beat).unwrap();
            all.iter()
                .map(|l| (l.place.bar, l.place.beat))
                .collect::<Vec<_>>()
        };
        assert_eq!(places(&all), [(1, 1), (1, 3), (1, 4), (2, 3)][..]);
        all.set(84_000, place(2, 1), &quarters).unwrap();
        // From there to the end is a bar still, and so is what lies before.
        assert_eq!(places(&all), [(1, 1), (1, 3), (2, 1), (2, 3)][..]);
        // It takes its place along, and has it typed exactly.
        all.shift(84_000, 85_500, &quarters).unwrap();
        let exact = Place {
            tick: 7,
            ..place(2, 1)
        };
        all.set(85_500, exact, &quarters).unwrap();
        let lines = all.lines(&quarters, 100, Pulse::Beat).unwrap();
        assert_eq!((lines[2].place, lines[2].pulse), (exact, Pulse::Bar));
        // Places come in the order of the beats, within the selection.
        let was = all.clone();
        for (at, wrong) in [
            (139_000, place(2, 1)),
            (139_000, place(1, 4)),
            (139_000, place(3, 1)),
            (45_000, place(1, 1)),
            (45_000, place(2, 2)),
            (45_000, place(1, 5)),
            (44_000, place(1, 2)),
        ] {
            assert!(all.set(at, wrong, &quarters).is_err(), "{at} {wrong:?}");
        }
        assert!(all == was);
        // The first beat can be another than the selection says.
        all.set(1_000, place(1, 2), &quarters).unwrap();
        assert_eq!(places(&all)[0], (1, 2));
    }
    #[test]
    fn a_beat_with_a_bar_of_its_own_only_goes_where_that_fits() {
        // Right at the start, where it says the same as the selection.
        let mut all = found(&[(1_000, 1.), (49_000, 1.)]);
        all.set(1_000, place(1, 1), &passage()).unwrap();
        let was = all.clone();
        assert!(all.shift(1_000, 1_900, &passage()).is_err());
        assert!(all == was && at(&all, 100, Pulse::SubBeat).len() == 2);
        // As any other it can.
        all.set(
            1_000,
            Place {
                tick: 30,
                ..place(1, 1)
            },
            &passage(),
        )
        .unwrap();
        all.shift(1_000, 1_900, &passage()).unwrap();
        assert_eq!(at(&all, 100, Pulse::SubBeat), [1_900, 49_000]);
    }
    #[test]
    fn places_come_in_the_order_of_the_beats() {
        // Around one that stands ten ticks behind its beat, and at an end in the
        // middle of a beat.
        let ends = [
            place(1, 1),
            Place {
                tick: 700,
                ..place(2, 4)
            },
        ];
        let meter = Meter { beats: 4, unit: 4 };
        let quarters = Passage::new(1_000..185_500, ends, meter, 4, false).unwrap();
        let mut all = found(&[(24_800, 1.), (25_300, 1.), (25_500, 1.), (185_000, 1.)]);
        let to = Place {
            tick: 10,
            ..place(1, 2)
        };
        all.set(25_300, to, &quarters).unwrap();
        let lines = all.lines(&quarters, 100, Pulse::SubBeat).unwrap();
        let all = lines
            .iter()
            .map(|l| (l.place.bar, l.place.beat, l.place.tick));
        let all = all.collect::<Vec<_>>();
        assert!(all.len() == 4 && all.is_sorted_by(|a, b| a < b), "{all:?}");
        assert!(all[3] < (2, 4, 700), "{all:?}");
        assert_eq!(all[1], (1, 2, 10));
    }
}
