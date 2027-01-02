//! Pitch analysis belongs to the meter reader. The insert only writes its
//! input to preallocated storage and optionally produces a comparison tone.
use super::{Ending, Frame, Process};
use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

/// The newest 160 ms are read from twice that much history. A slow reader
/// discards an overrun instead of waiting on the audio thread.
pub(super) struct Meter {
    ring: Box<[AtomicU64]>,
    rate: u32,
    written: AtomicUsize,
}
impl Meter {
    pub(super) fn new(rate: u32) -> Self {
        let rate = if (8000..=768000).contains(&rate) {
            rate
        } else {
            0
        };
        let size = (rate as usize * 32 / 100).max(2).next_power_of_two();
        Self {
            rate,
            ring: (0..size).map(|_| AtomicU64::new(0)).collect(),
            written: AtomicUsize::new(0),
        }
    }
    pub(super) fn capture(&self, audio: &[Frame]) {
        let mut n = self.written.load(Relaxed);
        for sample in audio {
            let [a, b] = sample.map(|s| u64::from(s.to_bits()));
            self.ring[n & (self.ring.len() - 1)].store((b << 32) | a, Relaxed);
            n = n.wrapping_add(1);
        }
        self.written.store(n, Release);
    }
    pub(super) fn read(&self) -> (usize, Option<f32>) {
        let end = self.written.load(Acquire);
        let width = self.rate as usize * 16 / 100;
        if width == 0 || end < width {
            return (end, None);
        }
        let first = end - width;
        let mut channels = [Vec::with_capacity(width), Vec::with_capacity(width)];
        let mut energy = [0.; 2];
        for i in first..end {
            let pair = self.ring[i & (self.ring.len() - 1)].load(Relaxed);
            let sample = [
                f32::from_bits(pair as u32),
                f32::from_bits((pair >> 32) as u32),
            ];
            for side in 0..2 {
                channels[side].push(sample[side]);
                energy[side] += sample[side] * sample[side];
            }
        }
        let side = usize::from(energy[1] > energy[0]);
        if self.written.load(Acquire).wrapping_sub(first) > self.ring.len()
            || energy[side] < width as f32 * 1.0e-7
        {
            return (end, None);
        }
        (end, detect(&channels[side], self.rate as f32))
    }
}

/// Keep enough resolution for high pitches and bound the number of lag
/// comparisons on noisy inputs. Refine the period at the original rate.
fn detect(samples: &[f32], rate: f32) -> Option<f32> {
    let count = samples
        .windows(2)
        .filter(|p| p[0] <= 0. && p[1] > 0.)
        .count();
    let rough = rate * count as f32 / samples.len() as f32;
    let stride = (rate / (rough * 12.).max(6000.)).floor().max(1.) as usize;
    let hz = rate / stride as f32;
    let low = (hz / 512.).max(16.);
    let width = (2 * (hz / low).ceil() as usize + 8) * stride;
    let recent = &samples[samples.len().saturating_sub(width)..];
    let reduced = recent
        .chunks_exact(stride)
        .map(|part| part.iter().sum::<f32>() / stride as f32)
        .collect::<Vec<_>>();
    let estimate = crate::transcribe::frequency(&reduced, hz, low)?;
    let period = rate / estimate;
    let repeats = (samples.len() as f32 * 0.45 / period).floor().clamp(1., 8.);
    let center = (period * repeats).round() as usize;
    let radius = (period * 0.24).clamp(1., (stride * 2) as f32) as usize;
    let start = center.saturating_sub(radius).max(2);
    let stop = (center + radius).min(samples.len() - 2);
    let span = samples.len() - stop - 1;
    let step = (span / 1024).max(1);
    let diff = |lag: usize| {
        (0..span)
            .step_by(step)
            .map(|i| {
                let d = samples[i] - samples[i + lag];
                d * d
            })
            .sum::<f32>()
    };
    let lag = (start..=stop)
        .map(|n| (n, diff(n)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let [a, b, c] = [lag - 1, lag, lag + 1].map(diff);
    if b > a || b > c || a + c <= 2. * b {
        return None;
    }
    let precise = lag as f32 + 0.5 * (a - c) / (a + c - 2. * b);
    let hz = rate * repeats / precise;
    (15.5..=8600.).contains(&hz).then_some(hz)
}

pub(super) struct Tone {
    rate: f64,
    step: f64,
    phase: f64,
    wave: u8,
    level: f64,
    ending: Ending,
}
impl Tone {
    pub(super) fn new(rate: f64) -> Self {
        Self {
            rate,
            step: 0.,
            phase: 0.,
            wave: 0,
            level: 0.,
            ending: Ending::default(),
        }
    }
}
impl Process for Tone {
    fn set(&mut self, p: &[f32]) {
        self.wave = if p[4] > 0.5 && p[1] < 0.5 {
            p[3] as u8
        } else {
            0
        };
        self.level = if p[5] <= -90. {
            0.
        } else {
            10f64.powf(f64::from(p[5]) / 20.)
        };
        self.step = f64::from(p[0]) * ((f64::from(p[2].round()) - 69.) / 12.).exp2() / self.rate;
        if self.step >= 0.5 {
            // Keep the input intact if the requested note cannot be sounded.
            self.wave = 0;
        }
    }
    fn run(&mut self, audio: &mut [Frame], _: Option<&[Frame]>) -> f32 {
        if self.wave == 0 {
            return 0.;
        }
        for frame in audio {
            let y = if self.wave == 2 {
                1. - 4. * ((self.phase + 0.25).fract() - 0.5).abs()
            } else {
                (std::f64::consts::TAU * self.phase).sin()
            };
            self.phase = (self.phase + self.step).fract();
            let tone = (y * self.level * self.ending.step()) as f32;
            *frame = if self.wave == 3 {
                frame.map(|v| v * tone)
            } else {
                [tone; 2]
            };
        }
        0.
    }
    fn reset(&mut self) {
        self.phase = 0.;
    }
    fn ending(&mut self, ending: Ending) {
        self.ending = ending;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{Insert, Rack, TILE, spec};
    #[test]
    fn insert_reads_the_louder_side_without_changing_the_audio() {
        for rate in [44100, 48000, 96000] {
            let (mut rack, meters) = Rack::build(&[Insert::new("tuner")], rate, &mut 0, 0);
            let meter = meters[0].as_ref().unwrap();
            let mut at = 0;
            for hz in [0., 27.5, 41.203, 220., 432., 445.2, 880., 3136., 0.] {
                let mut frames = (0..rate / 3)
                    .map(|n| {
                        let phase = std::f64::consts::TAU * hz * f64::from(n) / f64::from(rate);
                        let y = (0.6 * phase.sin() + 0.18 * (2. * phase).sin()) as f32;
                        [-y * 0.4, y]
                    })
                    .collect::<Vec<_>>();
                let original = frames.clone();
                for block in frames.chunks_mut(TILE.min(103)) {
                    rack.run(block, &[], &[], (at, None));
                    at += block.len() as u64;
                }
                assert_eq!(frames, original);
                let (count, detected) = meter.tuning().unwrap();
                assert_eq!(count, at as usize);
                if hz == 0. {
                    assert!(detected.is_none());
                    continue;
                }
                let measured = detected.unwrap_or_else(|| panic!("{rate} · {hz}"));
                let cents = 1200. * (f64::from(measured) / hz).log2();
                assert!(
                    cents.abs() < 1.0,
                    "{rate} · {hz} => {measured} ({cents} cents)"
                );
            }
        }
    }
    #[test]
    fn tone_uses_the_locked_reference_level_and_input() {
        let s = spec("tuner").unwrap();
        let mut tone = Tone::new(48000.);
        let mut insert = Insert::new("tuner");
        let mut set =
            |name: &str, value| insert.set(s.params.iter().find(|p| p.id == name).unwrap(), value);
        set("auto", 0.);
        set("a440", 432.);
        set("target", 57.);
        set("volu", -12.);
        set("playing", 1.);
        for wave in [1., 2., 3.] {
            let mut p = insert.values(s);
            p[3] = wave;
            tone.reset();
            tone.set(&p);
            let mut audio = vec![[0.5, -0.25]; 48000];
            tone.run(&mut audio, None);
            let peak = audio.iter().map(|f| f[0].abs()).fold(0., f32::max);
            let expected = 10f32.powf(-12. / 20.) * if wave == 3. { 0.5 } else { 1. };
            assert!((peak - expected).abs() < 0.001);
            let crossings = audio
                .windows(2)
                .filter(|f| f[0][0] <= 0. && f[1][0] > 0.)
                .count();
            assert_eq!(crossings, 216);
            let ratio = if wave == 3. { -0.5 } else { 1. };
            assert!(audio.iter().all(|f| f[0] * ratio == f[1]));
        }
        let mut low_rate = Tone::new(8000.);
        let mut p = insert.values(s);
        p[2] = 119.;
        p[3] = 1.;
        low_rate.set(&p);
        let mut input = [[0.5, -0.25]; 32];
        low_rate.run(&mut input, None);
        assert_eq!(input, [[0.5, -0.25]; 32]);
    }
}
