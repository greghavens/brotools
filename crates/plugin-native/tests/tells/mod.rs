//! How the plug-ins for the tests say what they were told of the session: as their audio,
//! one thing with each sample, by the number of its frame.

/// So many things go around.
pub const THINGS: i64 = 9;
/// What all of it is divided by, to be no louder than audio can be.
pub const SCALE: f64 = 1024.;
/// Said by those that were told nothing.
pub const NOTHING: f64 = -1.;

#[derive(Clone, Copy, Debug, Default)]
pub struct Heard {
    pub frame: i64,
    pub quarter: f64,
    pub tempo: f64,
    pub bar: f64,
    pub bars: i64,
    pub meter: [f64; 2],
    pub plays: bool,
    pub records: bool,
    /// In quarter notes.
    pub cycle: Option<[f64; 2]>,
}
impl Heard {
    /// What is said so many samples after that was told.
    pub fn says(&self, after: i64) -> f64 {
        let frame = self.frame + after;
        let [from, to] = self.cycle.unwrap_or_default();
        let quarter = self.quarter + after as f64 * self.tempo / 60. / 48_000.;
        // Bars go by while nobody tells.
        let long = 4. * self.meter[0] / self.meter[1];
        let past = ((quarter - self.bar) / long + 1e-7).floor();
        match frame.rem_euclid(THINGS) {
            0 => quarter,
            1 => self.tempo,
            2 => self.bar + past * long,
            3 => self.bars as f64 + past,
            4 => self.meter[0],
            5 => self.meter[1],
            6 => f64::from(u8::from(self.plays)) + 2. * f64::from(u8::from(self.records)),
            7 => frame as f64 / 1000.,
            _ => from + to * 16.,
        }
    }
}
#[allow(dead_code)]
pub fn said(told: Option<&Heard>, after: i64) -> f32 {
    (told.map_or(NOTHING, |t| t.says(after)) / SCALE) as f32
}
#[allow(dead_code)]
pub fn asked() -> bool {
    wanted("tells")
}
/// They have a key input, and add to their own sound what comes in there.
#[allow(dead_code)]
pub fn keyed() -> bool {
    wanted("key")
}
/// The VST3 one has programs, each with another level.
#[allow(dead_code)]
pub fn programs() -> bool {
    wanted("programs")
}
fn wanted(what: &str) -> bool {
    std::env::var("BROTOOLS_TEST_PLUGIN").is_ok_and(|all| all.split(',').any(|w| w == what))
}
