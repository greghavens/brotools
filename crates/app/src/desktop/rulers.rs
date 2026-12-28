//! Musical and clock positions, and the rulers above the tracks.
use super::*;
use brotools_engine::midi::Score;

/// Ticks in a quarter note on every counter, whatever the file uses.
const TICKS: u64 = 960;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Units {
    #[default]
    Bars,
    Minutes,
    Samples,
}
impl Units {
    pub const ALL: [(Self, &str); 3] = [
        (Self::Bars, "Bars|Beats"),
        (Self::Minutes, "Min:Secs"),
        (Self::Samples, "Samples"),
    ];
}

/// One time signature and the bar it begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Meter {
    tick: u64,
    bar: u64,
    pub beats: u8,
    pub unit: u32,
}
/// Bars and beats of a session. Without a tempo map it counts 4/4 at 120.
pub(super) struct Bars<'a> {
    score: &'a Score,
    rate: u32,
    ppq: u64,
    pub meters: Vec<Meter>,
}
impl<'a> Bars<'a> {
    pub fn new(doc: &Session, score: &'a Score) -> Self {
        let mut ppq = TICKS;
        let mut found = std::collections::BTreeMap::from([(0, (4u8, 4u32))]);
        for m in doc.tracks.iter().filter_map(|t| t.midi.as_ref()) {
            ppq = u64::from(m.ppq);
            for e in m.events.iter().filter(|e| e.meta == Some(0x58)) {
                // Beyond this no such note exists.
                found.insert(e.tick, (e.data[0], 1 << e.data[1].min(7)));
            }
        }
        let mut meters: Vec<Meter> = Vec::new();
        for (tick, (beats, unit)) in found {
            let bar = meters.last().map_or(1, |m| {
                // A signature inside a bar cuts that bar short.
                m.bar + (tick - m.tick).div_ceil(m.length(ppq))
            });
            meters.push(Meter {
                tick,
                bar,
                beats,
                unit,
            });
        }
        Self {
            score,
            rate: doc.sample_rate,
            ppq,
            meters,
        }
    }
    fn tick(&self, frame: u64) -> u64 {
        self.score.tick_at_frame(frame).unwrap_or_else(|_| {
            let second = u128::from(self.rate.max(1));
            let ticks = u128::from(frame) * u128::from(self.ppq) * 2;
            u64::try_from((ticks + second / 2) / second).unwrap_or(u64::MAX)
        })
    }
    pub fn frame(&self, tick: u64) -> u64 {
        self.score.frame_at_tick(tick).unwrap_or_else(|_| {
            let frames = u128::from(tick) * u128::from(self.rate) / (2 * u128::from(self.ppq));
            u64::try_from(frames).unwrap_or(u64::MAX)
        })
    }
    pub fn start(&self, meter: &Meter) -> u64 {
        self.frame(meter.tick)
    }
    fn first(&self, bar: u64) -> u64 {
        let at = self.meters.partition_point(|m| m.bar <= bar).max(1) - 1;
        let m = &self.meters[at];
        let tick = m.tick + bar.saturating_sub(m.bar) * m.length(self.ppq);
        self.frame(tick)
    }
    fn place(&self, frame: u64) -> (u64, u64, u64) {
        let tick = self.tick(frame);
        let at = self.meters.partition_point(|m| m.tick <= tick).max(1) - 1;
        let m = &self.meters[at];
        let (bar, rest) = {
            let past = tick - m.tick;
            (past / m.length(self.ppq), past % m.length(self.ppq))
        };
        let beat = m.beat(self.ppq);
        (m.bar + bar, rest / beat + 1, rest % beat * TICKS / self.ppq)
    }
    pub fn written(&self, frame: u64) -> String {
        let (bar, beat, tick) = self.place(frame);
        format!("{bar}|{beat}|{tick:03}")
    }
    /// A length has no first bar.
    pub fn length(&self, from: u64, to: u64) -> String {
        let ticks = self.tick(to).saturating_sub(self.tick(from));
        let m = self.meters[self
            .meters
            .partition_point(|m| m.tick <= self.tick(from))
            .max(1)
            - 1];
        let (bars, rest) = (ticks / m.length(self.ppq), ticks % m.length(self.ppq));
        let beat = m.beat(self.ppq);
        format!(
            "{bars}|{}|{:03}",
            rest / beat,
            rest % beat * TICKS / self.ppq
        )
    }
    /// Bars in view, thinned so their numbers never touch.
    pub fn lines(&self, view: std::ops::Range<u64>, most: usize) -> Vec<(u64, u64)> {
        let (first, last) = (self.place(view.start).0, self.place(view.end).0);
        let count = last - first + 1;
        let mut step = 1;
        while count / step > most.max(1) as u64 {
            step *= 2;
        }
        let from = (first - 1) / step * step + 1;
        (from..=last)
            .step_by(step as usize)
            .map(|bar| (bar, self.first(bar)))
            .collect()
    }
}
impl Meter {
    fn beat(&self, ppq: u64) -> u64 {
        (ppq * 4 / u64::from(self.unit)).max(1)
    }
    fn length(&self, ppq: u64) -> u64 {
        self.beat(ppq) * u64::from(self.beats)
    }
}

pub(super) fn minutes(frame: u64, rate: u32) -> String {
    let ms = u128::from(frame) * 1000 / u128::from(rate.max(1));
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}
pub(super) fn show(units: Units, frame: u64, bars: &Bars) -> String {
    match units {
        Units::Bars => bars.written(frame),
        Units::Minutes => minutes(frame, bars.rate),
        Units::Samples => frame.to_string(),
    }
}
pub(super) fn show_length(units: Units, from: u64, to: u64, bars: &Bars) -> String {
    match units {
        Units::Bars => bars.length(from, to),
        other => show(other, to - from, bars),
    }
}
/// Round clock distances in view: whole seconds, or tenths when zoomed in.
pub(super) fn seconds(view: std::ops::Range<u64>, rate: u32, most: usize) -> Vec<(u64, String)> {
    let rate = u64::from(rate.max(1));
    let span = view.end - view.start;
    let steps = [
        (1, 1000),
        (1, 100),
        (1, 10),
        (1, 2),
        (1, 1),
        (2, 1),
        (5, 1),
        (10, 1),
        (30, 1),
        (60, 1),
        (300, 1),
        (600, 1),
        (3600, 1),
    ];
    let fits = |(n, d): &(u64, u64)| span * d / (rate * n) <= most.max(1) as u64;
    let (n, d) = steps.into_iter().find(fits).unwrap_or((36_000, 1));
    let first = view.start * d / (rate * n);
    let last = view.end * d / (rate * n);
    (first..=last)
        .map(|k| {
            let at = k * n * rate / d;
            let text = minutes(at + rate / 10_000, rate as u32);
            let short = if d == 1 {
                &text[..text.len() - 4]
            } else {
                &text
            };
            (at, short.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::midi::Event;

    fn session(signatures: &[(u64, u8, u8)]) -> Session {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        let mut doc = studio.doc.take().unwrap();
        let m = doc.tracks[0].midi.as_mut().unwrap();
        let events = std::sync::Arc::make_mut(&mut m.events);
        let last = signatures.last().map_or(0, |s| s.0);
        events.last_mut().unwrap().tick = last.max(100_000);
        for &(tick, beats, power) in signatures {
            let at = events.partition_point(|e| e.tick <= tick);
            let at = at.min(events.len() - 1);
            events.insert(
                at,
                Event {
                    tick,
                    status: 0xff,
                    meta: Some(0x58),
                    data: vec![beats, power, 24, 8],
                },
            );
        }
        doc
    }
    #[test]
    fn counts_from_bar_one_at_a_hundred_and_twenty() {
        let doc = session(&[]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let second = u64::from(doc.sample_rate);
        assert_eq!(bars.written(0), "1|1|000");
        assert_eq!(bars.written(second / 2), "1|2|000");
        assert_eq!(bars.written(second * 2), "2|1|000");
        assert_eq!(bars.written(second / 4), "1|1|480");
        assert_eq!(bars.length(0, second * 2), "1|0|000");
    }
    #[test]
    fn the_same_without_any_tempo_map() {
        let mut doc = session(&[]);
        doc.tracks.clear();
        let score = Score::default();
        let bars = Bars::new(&doc, &score);
        let second = u64::from(doc.sample_rate);
        assert_eq!(bars.written(second * 5 / 2), "2|2|000");
        assert_eq!(bars.first(3), second * 4);
    }
    #[test]
    fn a_new_signature_starts_a_new_bar() {
        let ppq = u64::from(session(&[]).tracks[0].midi.as_ref().unwrap().ppq);
        // Two bars of 4/4, then 6/8, whose beat is an eighth.
        let doc = session(&[(ppq * 8, 6, 3)]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let at = |quarters: u64| bars.frame(quarters * ppq);
        assert_eq!(bars.written(at(8)), "3|1|000");
        assert_eq!(bars.written(at(9)), "3|3|000");
        assert_eq!(bars.written(at(11)), "4|1|000");
        assert_eq!(bars.first(4), at(11));
    }
    #[test]
    fn lines_thin_out_and_stay_in_step() {
        let doc = session(&[]);
        let score = Score::compile(&doc).unwrap();
        let bars = Bars::new(&doc, &score);
        let minute = u64::from(doc.sample_rate) * 60;
        let lines = bars.lines(0..minute, 10);
        assert!(lines.len() <= 11);
        assert_eq!(lines[0], (1, 0));
        assert_eq!((lines[1].0 - 1) % 4, 0);
        let marks = seconds(0..minute, doc.sample_rate, 10);
        assert_eq!(marks[1].1, "0:10");
    }
}
