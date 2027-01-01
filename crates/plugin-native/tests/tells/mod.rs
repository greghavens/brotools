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
/// They are instruments, and sound their notes.
#[allow(dead_code)]
pub fn plays() -> bool {
    wanted("plays")
}
/// The notes that sound, as a level that changes at the very sample of each start and end.
#[derive(Clone, Debug, Default)]
pub struct Keys {
    /// Channel, key and velocity, and whether only the pedal holds it.
    held: Vec<([u8; 3], bool)>,
    pedals: [bool; 16],
    /// One more controller, the bend, the pressure and the sound.
    other: [u8; 4],
}
#[allow(dead_code)]
impl Keys {
    pub const fn new() -> Self {
        Self {
            held: vec![],
            pedals: [false; 16],
            other: [0, 64, 0, 0],
        }
    }
    /// Whether that made sense. A note only ends once.
    pub fn midi(&mut self, [status, key, value]: [u8; 3]) -> bool {
        let channel = status & 15;
        let pedal = &mut self.pedals[usize::from(channel)];
        match (status >> 4, key) {
            (9, _) => self.held.push(([channel, key, value], false)),
            (8, _) => {
                let same = |h: &([u8; 3], bool)| h.0[..2] == [channel, key] && !h.1;
                let Some(n) = self.held.iter().position(same) else {
                    return false;
                };
                match *pedal {
                    true => self.held[n].1 = true,
                    false => _ = self.held.remove(n),
                }
            }
            (11, 64 | 121) => {
                *pedal = key == 64 && value >= 64;
                if !*pedal {
                    self.held.retain(|h| h.0[0] != channel || !h.1);
                }
                if key == 121 && channel == 0 {
                    (self.other[1], self.other[2]) = (64, 0);
                }
            }
            (11, 74) => self.other[0] = value,
            (11, 120) => self.held.retain(|h| h.0[0] != channel),
            (11, 123) => match *pedal {
                true => {
                    let own = self.held.iter_mut().filter(|h| h.0[0] == channel);
                    own.for_each(|h| h.1 = true);
                }
                false => self.held.retain(|h| h.0[0] != channel),
            },
            (14, _) => self.other[1] = value,
            (13, _) => self.other[2] = key,
            (12, _) => self.other[3] = key,
            _ => {}
        }
        true
    }
    pub fn level(&self) -> f32 {
        let note = |([c, key, v], _): &([u8; 3], bool)| {
            u32::from(*key) * u32::from(*v) * (1 + u32::from(*c))
        };
        let notes = self.held.iter().map(note).sum::<u32>();
        let [other, bend, press, program] = self.other.map(u32::from);
        let more = other * 3 + (bend + 1) * 5 + press * 7 + program * 11;
        (notes + more) as f32 / (1 << 20) as f32
    }
}
fn wanted(what: &str) -> bool {
    std::env::var("BROTOOLS_TEST_PLUGIN").is_ok_and(|all| all.split(',').any(|w| w == what))
}
