//! Windowed spectral-envelope matching for elastic pitch edits. Windows are
//! anchored to the recording, so rendering a range gives the same samples as a
//! seek. Stereo is packed into one complex transform, with one gain for each
//! pair of mirrored bins to keep both channels in phase.
use super::{Frame, Range, Result};
use std::f64::consts::PI;

pub(super) struct Envelope {
    shift: f64,
    width: usize,
    window: Vec<f64>,
    turns: Vec<[f64; 2]>,
}
impl Envelope {
    pub fn new(rate: u32, pitch: i32, target: i32) -> Self {
        let shift = 2f64.powf(f64::from(pitch - target) / 1200.);
        let size = (rate as usize / 50).clamp(256, 4096).next_power_of_two();
        // Smooth over adjacent harmonics before moving the envelope.
        let width = (200. * size as f64 / f64::from(rate))
            .round()
            .clamp(2., 32.) as usize;
        let window = (0..size)
            .map(|n| (PI * (n as f64 + 0.5) / size as f64).sin())
            .collect();
        let turns = (0..size / 2)
            .map(|k| {
                let (sin, cos) = (2. * PI * k as f64 / size as f64).sin_cos();
                [cos, sin]
            })
            .collect();
        Self {
            shift,
            width,
            window,
            turns,
        }
    }
    fn transform(&self, bins: &mut [[f64; 2]], inverse: bool) {
        let size = bins.len();
        for n in 0..size {
            let k = n.reverse_bits() >> (usize::BITS - size.trailing_zeros());
            if n < k {
                bins.swap(n, k);
            }
        }
        let mut span = 2;
        while span <= size {
            for group in bins.chunks_exact_mut(span) {
                let (left, right) = group.split_at_mut(span / 2);
                for (n, (a, b)) in left.iter_mut().zip(right).enumerate() {
                    let [c, s] = self.turns[n * (size / span)];
                    let s = if inverse { s } else { -s };
                    let u = b[0] * c - b[1] * s;
                    let v = b[1] * c + b[0] * s;
                    *b = [a[0] - u, a[1] - v];
                    *a = [a[0] + u, a[1] + v];
                }
            }
            span *= 2;
        }
    }
    fn adjust(&self, bins: &mut [[f64; 2]], envelope: &mut [f64], sum: &mut [f64]) {
        let size = bins.len();
        let last = size / 2;
        self.transform(bins, false);
        let power = |[a, b]: [f64; 2]| a * a + b * b;
        for (n, v) in envelope.iter_mut().enumerate() {
            *v = (power(bins[n]) + power(bins[(size - n) % size])).sqrt();
        }
        for _ in 0..2 {
            for (n, v) in envelope.iter().enumerate() {
                sum[n + 1] = sum[n] + v;
            }
            for (n, v) in envelope.iter_mut().enumerate() {
                let first = n.saturating_sub(self.width);
                let end = (n + self.width + 1).min(last + 1);
                *v = (sum[end] - sum[first]) / (end - first) as f64;
            }
        }
        let floor = 1e-9 + envelope.iter().copied().fold(0., f64::max) * 0.001;
        for (k, bin) in bins.iter_mut().enumerate() {
            let n = k.min(size - k);
            let from = n as f64 * self.shift;
            let target = if from > last as f64 {
                0.
            } else {
                let i = from as usize;
                envelope[i] + (envelope[(i + 1).min(last)] - envelope[i]) * from.fract()
            };
            let gain = ((target + floor) / (envelope[n] + floor)).clamp(0.125, 8.);
            bin[0] *= gain;
            bin[1] *= gain;
        }
        self.transform(bins, true);
    }
    pub fn read(
        &self,
        range: Range<usize>,
        length: usize,
        fetch: impl FnOnce(Range<usize>) -> Result<Vec<Frame>>,
    ) -> Result<Vec<Frame>> {
        if range.is_empty() {
            return Ok(vec![]);
        }
        let size = self.window.len();
        let hop = size / 2;
        let first = (range.start / hop) * hop;
        let last = range.end.div_ceil(hop) * hop;
        let base = first.saturating_sub(hop);
        let data = fetch(base..(last + hop).min(length))?;
        let mut out = vec![[0.; 2]; range.len()];
        let mut bins = vec![[0.; 2]; size];
        let mut envelope = vec![0.; hop + 1];
        let mut sum = vec![0.; hop + 2];
        for centre in (first..=last).step_by(hop) {
            for (n, bin) in bins.iter_mut().enumerate() {
                let frame = (centre + n)
                    .checked_sub(hop + base)
                    .and_then(|n| data.get(n))
                    .copied()
                    .unwrap_or_default();
                *bin = frame.map(|s| f64::from(s) * self.window[n]);
            }
            self.adjust(&mut bins, &mut envelope, &mut sum);
            for at in centre.saturating_sub(hop).max(range.start)..(centre + hop).min(range.end) {
                let n = at + hop - centre;
                let add = bins[n].map(|x| (x * self.window[n] / size as f64) as f32);
                let frame = &mut out[at - range.start];
                frame[0] += add[0];
                frame[1] += add[1];
            }
        }
        Ok(out)
    }
}
