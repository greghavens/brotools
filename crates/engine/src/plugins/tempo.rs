//! Musical time for plug-ins that follow the session. Where a frame lies in beats and
//! bars comes from that frame alone, never from what was played before it.
use super::{Insert, Param, Spec};

/// From here on tempo and meter stay the same.
#[derive(Clone, Copy, Debug)]
pub struct Stretch {
    /// The frame, which can lie between two samples.
    pub from: f64,
    /// Quarter notes in a frame, in a beat and in a bar.
    pub pace: f64,
    pub beat: f64,
    pub bar: f64,
    /// How many have passed: quarters since the meter began, and beats and bars in all.
    pub quarters: f64,
    pub beats: f64,
    pub bars: f64,
    /// The number of its meter.
    pub meter: u32,
}
/// All stretches of a session, in order and at least one.
#[derive(Debug)]
pub struct Map(pub Vec<Stretch>);
/// A frame in its stretch.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub on: Stretch,
    into: f64,
}
impl Map {
    pub fn place(&self, frame: u64) -> Place {
        let frame = frame as f64;
        let next = self.0.partition_point(|s| s.from <= frame);
        let on = self.0[next.saturating_sub(1)];
        Place {
            on,
            into: frame - on.from,
        }
    }
    /// The first frame behind this one that lies in another stretch.
    pub fn next(&self, frame: u64) -> u64 {
        let next = self.0.partition_point(|s| s.from <= frame as f64);
        self.0.get(next).map_or(u64::MAX, |s| s.from.ceil() as u64)
    }
    /// The frames at which that changes, and those right ahead of them.
    pub fn changes(&self) -> impl Iterator<Item = u64> + '_ {
        let all = self.0.iter().skip(1).map(|s| s.from.max(0.).ceil() as u64);
        all.flat_map(|f| [f.saturating_sub(1), f])
    }
}
impl Place {
    /// How many cycles have passed some samples later, if so many of these make one, and
    /// how many are added with each sample. The same frame always gives the same.
    pub fn cycles(&self, unit: Unit, sample: usize) -> f64 {
        let (start, step) = self.pace(unit);
        start + (self.into + sample as f64) * step
    }
    pub fn pace(&self, unit: Unit) -> (f64, f64) {
        let s = &self.on;
        match unit {
            Unit::Quarters(n) => (s.quarters / n, s.pace / n),
            Unit::Beats(n) => (s.beats / n, s.pace / s.beat / n),
            Unit::Bars(n) => (s.bars / n, s.pace / s.bar / n),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    Quarters(f64),
    Beats(f64),
    Bars(f64),
}

/// Quarter notes in a whole note, a half and so on.
fn quarters(note: f32) -> f64 {
    4. / f64::from(1u32 << (note as u32).min(5))
}
/// A delay time that comes from a note value while the tempo is followed, by the places
/// of its controls.
#[derive(Clone, Copy, Debug)]
pub struct Echo {
    pub time: usize,
    note: usize,
    feel: usize,
    groove: Option<usize>,
}
impl Insert {
    /// Goes by the tempo and the meter of the session.
    pub(crate) fn follows_tempo(&self) -> bool {
        let sync = |s: &Spec| s.params.iter().any(|p| p.id == SYNC && self.value(p) > 0.5);
        self.foreign.is_none() && self.spec().is_some_and(sync)
    }
    /// Another control has taken the place of this one for now.
    pub fn rests(&self, p: &Param) -> bool {
        let own = match self.plugin.as_str() {
            "autopan" => p.id == "tempo",
            "moddelay" => matches!(p.id, "l_delay" | "r_delay"),
            "tapeecho" => p.id == "delay",
            _ => false,
        };
        own && self.follows_tempo()
    }
}
/// The switch that all of them have.
pub const SYNC: &str = "sync";
impl Echo {
    /// Those of a plug-in.
    pub fn all(spec: &Spec) -> Vec<Self> {
        let at = |id: &str| spec.params.iter().position(|p| p.id == id);
        let one = |side: &str| {
            Some(Self {
                time: at(&format!("{side}delay"))?,
                note: at(&format!("{side}note"))?,
                feel: at(&format!("{side}feel"))?,
                groove: at(&format!("{side}groove")),
            })
        };
        ["", "l_", "r_"].into_iter().filter_map(one).collect()
    }
    /// Milliseconds with these settings at the tempo there. One that is too long for the
    /// plug-in is halved until it is not, and stays on the beat.
    pub fn time(&self, set: &[f32], place: &Place, rate: f64, most: f32) -> f32 {
        let feel = match set[self.feel] as u8 {
            0 => 1.,
            1 => 1.5,
            _ => 2. / 3.,
        };
        let quarter = 1000. / (place.on.pace * rate);
        let mut time = quarters(set[self.note]) * feel * quarter;
        let most = f64::from(most);
        while time > most {
            time /= 2.;
        }
        // Parts of a quarter of the beat.
        let groove = self.groove.map_or(0., |n| f64::from(set[n]) / 100.);
        (time + groove * place.on.beat / 4. * quarter).clamp(0., most) as f32
    }
}
