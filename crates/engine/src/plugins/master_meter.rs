//! Master output analysis. A non-audio thread owns the meters and event lists.
use crate::Result;
use std::f64::consts::PI;

pub const LIMIT: usize = 2000;
const HALF: usize = 15;
const TAPS: usize = 2 * HALF + 1;
type Pair = [f32; 2];

/// A contiguous interval at or above threshold on one side. Positions count
/// ticks at the stream's own rate and end is exclusive. Levels are magnitudes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub side: usize,
    pub start: u64,
    pub end: u64,
    pub min: f32,
    pub max: f32,
}

#[derive(Default)]
pub struct Trace {
    events: Vec<Event>,
    active: [Option<usize>; 2],
    pub peak: Pair,
    pub lights: [bool; 2],
    live: Pair,
}

impl Trace {
    pub fn events(&self) -> &[Event] {
        &self.events
    }
    /// The highest magnitudes since the last display update.
    pub fn take_live(&mut self) -> Pair {
        std::mem::take(&mut self.live)
    }
    fn update(&mut self, frame: Pair, at: u64, threshold: f32) {
        for (side, sample) in frame.into_iter().enumerate() {
            let value = sample.abs();
            self.live[side] = self.live[side].max(value);
            self.peak[side] = self.peak[side].max(value);
            if value < threshold {
                self.active[side] = None;
                continue;
            }
            self.lights[side] = true;
            if let Some(i) = self.active[side] {
                let event = &mut self.events[i];
                event.end = at + 1;
                event.min = event.min.min(value);
                event.max = event.max.max(value);
            } else if self.events.len() < LIMIT {
                self.active[side] = Some(self.events.len());
                self.events.push(Event {
                    side,
                    start: at,
                    end: at + 1,
                    min: value,
                    max: value,
                });
            }
        }
    }
}

// Normalize each Blackman-Harris windowed sinc phase for unity gain at DC.
// Phase zero is the actual sample. No audio is delayed by this analysis.
fn phase(fraction: f64) -> [f32; TAPS] {
    let weights: [f64; TAPS] = std::array::from_fn(|i| {
        let t = PI * (i as f64 - HALF as f64 - fraction);
        let angle = PI * i as f64 / HALF as f64;
        let window = 0.35875 - 0.48829 * angle.cos() + 0.14128 * (2. * angle).cos()
            - 0.01168 * (3. * angle).cos();
        window * t.sin() / t
    });
    let dc = weights.iter().sum::<f64>();
    weights.map(|x| (x / dc) as f32)
}

pub struct Meter {
    pub sample: Trace,
    pub reconstructed: Trace,
    weights: Vec<[f32; TAPS]>,
    threshold: f32,
    held: [Pair; TAPS * 2],
    next: usize,
    primed: usize,
    position: u64,
}

impl Meter {
    pub fn new(rate: u32, clip_db: f32) -> Result<Self> {
        if rate == 0 || !(-120.0..=0.).contains(&clip_db) {
            return Err("choose a positive sample rate and threshold from −120 to 0 dBFS".into());
        }
        let factor = if rate <= 48000 {
            8
        } else if rate <= 96000 {
            4
        } else {
            2
        };
        Ok(Self {
            sample: Trace::default(),
            reconstructed: Trace::default(),
            weights: (1..factor)
                .map(|n| phase(n as f64 / factor as f64))
                .collect(),
            threshold: 10.0f32.powf(clip_db / 20.),
            held: [[0.; 2]; TAPS * 2],
            next: 0,
            primed: 0,
            position: 0,
        })
    }
    pub fn factor(&self) -> u64 {
        self.weights.len() as u64 + 1
    }
    pub fn clear(&mut self) {
        self.sample = Trace::default();
        self.reconstructed = Trace::default();
        self.reset_filter();
        self.position = 0;
    }
    fn reset_filter(&mut self) {
        self.held.fill([0.; 2]);
        self.next = 0;
        self.primed = 0;
        self.sample.active = [None; 2];
        self.reconstructed.active = [None; 2];
    }
    /// Advance over missing audio without joining events across a discontinuity.
    /// Pass zero at the end of a finite stream to include its final 15 frames.
    pub fn gap(&mut self, missing: u64) {
        if self.primed != 0 {
            for i in 0..HALF {
                self.filter([0.; 2], self.position + i as u64);
            }
        }
        self.reset_filter();
        self.position += missing;
    }
    pub fn push(&mut self, frames: &[Pair]) {
        for &frame in frames {
            let clean = frame.map(|v| if v.is_finite() { v } else { 0. });
            self.sample.update(clean, self.position, self.threshold);
            self.filter(clean, self.position);
            self.position += 1;
        }
    }

    fn filter(&mut self, frame: Pair, at: u64) {
        self.held[self.next] = frame;
        self.held[self.next + TAPS] = frame;
        self.next = (self.next + 1) % TAPS;
        if self.primed < HALF {
            self.primed += 1;
            return;
        }
        let first = (at - HALF as u64) * self.factor();
        let window = &self.held[self.next..self.next + TAPS];
        self.reconstructed
            .update(window[HALF], first, self.threshold);
        for (index, taps) in self.weights.iter().enumerate() {
            let mut value = [0.; 2];
            for (pair, &gain) in window.iter().zip(taps) {
                value[0] += pair[0] * gain;
                value[1] += pair[1] * gain;
            }
            self.reconstructed
                .update(value, first + index as u64 + 1, self.threshold);
        }
    }
}
