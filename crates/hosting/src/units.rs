//! What a helper can run by itself: plug-ins for tests, in safe Rust. Their
//! names begin with `test/`, and numbers follow.
use super::{
    Frame, Result,
    wire::{BLOCK, Kind, Knob},
};
use std::{collections::VecDeque, thread, time::Duration};

/// A plug-in inside the helper.
pub trait Unit: Send {
    fn latency(&self) -> u32 {
        0
    }
    /// All its controls.
    fn knobs(&self) -> Vec<Knob> {
        vec![]
    }
    /// Sets one of them, from the next block on.
    fn set(&mut self, _id: u32, _value: f64) {}
    fn run(&mut self, audio: &mut [Frame; BLOCK]);
    fn reset(&mut self) {}
}
/// What happens at a block, counted from zero.
enum At {
    Nothing,
    Crash,
    Hang,
    /// It takes this long.
    Slow(Duration),
    /// Each takes this long from then on.
    Drag(Duration),
    /// It returns what is no number, this once.
    Nonsense,
    /// It wants to be this late from now on.
    Shift(u32),
}
/// Halves the level, and fails as it is told to.
struct Test {
    late: VecDeque<Frame>,
    latency: u32,
    when: u64,
    at: At,
    count: u64,
    /// What it multiplies by.
    level: f64,
}
/// The only control of a plug-in for tests.
pub const LEVEL: u32 = 5;
impl Unit for Test {
    fn knobs(&self) -> Vec<Knob> {
        vec![Knob {
            id: LEVEL,
            name: "Level".into(),
            group: String::new(),
            least: 0.,
            most: 1.,
            start: 0.5,
            kind: Kind {
                automated: true,
                ..Kind::default()
            },
        }]
    }
    fn set(&mut self, id: u32, value: f64) {
        if id == LEVEL {
            self.level = value;
        }
    }
    fn latency(&self) -> u32 {
        self.latency
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) {
        if let At::Drag(time) = self.at
            && self.count >= self.when
        {
            thread::sleep(time);
        }
        if self.count == self.when {
            match self.at {
                At::Nothing | At::Drag(_) => {}
                At::Crash => std::process::abort(),
                At::Hang => loop {
                    thread::sleep(Duration::from_secs(1));
                },
                At::Slow(time) => thread::sleep(time),
                At::Nonsense => {
                    self.count += 1;
                    return audio.fill([f32::NAN; 2]);
                }
                At::Shift(late) => {
                    self.latency = late;
                    self.late.resize(late as usize, [0.; 2]);
                }
            }
        }
        self.count += 1;
        for frame in audio {
            self.late.push_back(frame.map(|x| x * self.level as f32));
            *frame = self.late.pop_front().unwrap_or_default();
        }
    }
    fn reset(&mut self) {
        self.late.iter_mut().for_each(|f| *f = [0.; 2]);
    }
}
pub fn open(id: &str) -> Result<Box<dyn Unit>> {
    let mut words = id.split('/');
    if words.next() != Some("test") {
        return Err(format!("there is no plug-in {id}").into());
    }
    let what = words.next().unwrap_or_default();
    let numbers = words
        .map(str::parse)
        .collect::<std::result::Result<Vec<u64>, _>>()?;
    let number = |n: usize| numbers.get(n).copied().unwrap_or(0);
    let (mut latency, mut at) = (0, At::Nothing);
    match what {
        "half" => {}
        "late" => latency = u32::try_from(number(0))?,
        "crash" => (at, latency) = (At::Crash, u32::try_from(number(1))?),
        "hang" => at = At::Hang,
        "slow" => at = At::Slow(Duration::from_millis(number(1))),
        "drag" => at = At::Drag(Duration::from_millis(number(1))),
        "nonsense" => at = At::Nonsense,
        "shift" => at = At::Shift(u32::try_from(number(1))?),
        // Before it says that it is ready.
        "stillborn" => std::process::abort(),
        "asleep" => loop {
            thread::sleep(Duration::from_secs(1));
        },
        _ => return Err(format!("there is no plug-in {id}").into()),
    }
    let shifted = if let At::Shift(late) = at { late } else { 0 };
    if latency.max(shifted) > super::wire::LATEST {
        return Err("it is too late".into());
    }
    Ok(Box::new(Test {
        late: vec![[0.; 2]; latency as usize].into(),
        latency,
        when: number(0),
        at,
        count: 0,
        level: 0.5,
    }))
}
