//! What a recording looks like from any distance.
use super::*;
use std::ops::Range;

/// So many frames have a peak of their own, and as many of those one again.
const BLOCK: usize = 64;

/// Made once for a recording. Any stretch of it can then be measured exactly
/// without going through all of its samples.
pub(super) struct Summary {
    /// Lowest and highest value of both channels, each level for longer blocks.
    peaks: Vec<Vec<[Frame; 2]>>,
    /// The sum of the squares of both channels before each block.
    squares: Vec<[f64; 2]>,
}
fn wider(a: [Frame; 2], b: &[Frame; 2]) -> [Frame; 2] {
    [0, 1].map(|c| [a[c][0].min(b[c][0]), a[c][1].max(b[c][1])])
}
impl Summary {
    pub fn new(audio: &[Frame]) -> Self {
        let mut squares = vec![[0.; 2]];
        let mut sum = [0.; 2];
        let mut first = Vec::new();
        for block in audio.chunks_exact(BLOCK) {
            first.push(peak(block));
            for f in block {
                sum = [0, 1].map(|c| sum[c] + f64::from(f[c]) * f64::from(f[c]));
            }
            squares.push(sum);
        }
        let mut peaks = vec![first];
        while let Some(last) = peaks.last().filter(|l| l.len() > BLOCK) {
            let next = last.chunks_exact(BLOCK);
            let next = next.map(|b| b.iter().fold([[0.; 2]; 2], wider)).collect();
            peaks.push(next);
        }
        Self { peaks, squares }
    }
    fn blocks(&self, level: usize, part: Range<usize>) -> [Frame; 2] {
        let all = &self.peaks[level];
        let fold = |part: Range<usize>| all[part].iter().fold([[0.; 2]; 2], wider);
        let inner = part.start.div_ceil(BLOCK)..part.end / BLOCK;
        if inner.is_empty() || level + 1 == self.peaks.len() {
            return fold(part);
        }
        let ends = wider(
            fold(part.start..inner.start * BLOCK),
            &fold(inner.end * BLOCK..part.end),
        );
        wider(ends, &self.blocks(level + 1, inner))
    }
}
fn peak(audio: &[Frame]) -> [Frame; 2] {
    let one = |f: &Frame| f.map(|x| [x, x]);
    audio.iter().fold([[0.; 2]; 2], |a, f| wider(a, &one(f)))
}

/// One side of a clip as it was when it was loaded, for drawing it.
pub struct Sound {
    audio: Arc<Vec<Frame>>,
    summary: Arc<Summary>,
    part: Range<usize>,
    /// Without one, both channels count.
    side: Option<usize>,
}
impl Sound {
    pub(super) fn new(
        audio: &Arc<Vec<Frame>>,
        summary: &Arc<Summary>,
        clip: &Clip,
        side: Option<usize>,
    ) -> Result<Self> {
        let end = clip.offset.checked_add(clip.frames);
        let end = end.filter(|&end| end <= audio.len() as u64);
        let part = clip.offset as usize..end.ok_or("invalid source range")? as usize;
        if part.is_empty() || side.is_some_and(|n| n > 1) {
            return Err("invalid source range".into());
        }
        Ok(Self {
            audio: audio.clone(),
            summary: summary.clone(),
            part,
            side,
        })
    }
    /// Frames of the clip as frames of the recording, with the whole blocks in them.
    fn place(&self, frames: Range<usize>) -> (Range<usize>, Range<usize>) {
        let at = |n: usize| self.part.start.saturating_add(n).min(self.part.end);
        let part = at(frames.start)..at(frames.end).max(at(frames.start));
        let blocks = part.start.div_ceil(BLOCK)..part.end / BLOCK;
        (part, blocks)
    }
    /// The lowest and highest value between two frames of the clip.
    pub fn peak(&self, frames: Range<usize>) -> Frame {
        let (part, blocks) = self.place(frames);
        let both = if blocks.is_empty() {
            peak(&self.audio[part])
        } else {
            let ends = wider(
                peak(&self.audio[part.start..blocks.start * BLOCK]),
                &peak(&self.audio[blocks.end * BLOCK..part.end]),
            );
            wider(ends, &self.summary.blocks(0, blocks))
        };
        match self.side {
            Some(n) => both[n],
            None => [both[0][0].min(both[1][0]), both[0][1].max(both[1][1])],
        }
    }
    /// The root mean square between two frames of the clip.
    pub fn power(&self, frames: Range<usize>) -> f32 {
        let (part, blocks) = self.place(frames);
        let count = part.len().max(1) as f64;
        let sum = |c: usize| {
            let add = |part: Range<usize>| {
                let squares = self.audio[part].iter().map(|f| f64::from(f[c]).powi(2));
                squares.sum::<f64>()
            };
            if blocks.is_empty() {
                return add(part.clone());
            }
            let inner = &self.summary.squares;
            let ends = add(part.start..blocks.start * BLOCK) + add(blocks.end * BLOCK..part.end);
            ends + (inner[blocks.end][c] - inner[blocks.start][c])
        };
        let mean = match self.side {
            Some(n) => sum(n) / count,
            None => (sum(0) + sum(1)) / count / 2.,
        };
        mean.max(0.).sqrt() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_stretch_measures_as_its_samples_do() {
        let mut seed = 7_u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65_536. - 0.5
        };
        let audio = (0..300_000).map(|n| {
            // Loud and nearly silent stretches take turns.
            let level = if n / 5_000 % 2 == 0 { 1. } else { 1e-3 };
            [next() * level, next() * level * 0.5]
        });
        let audio = Arc::new(audio.collect::<Vec<Frame>>());
        let summary = Arc::new(Summary::new(&audio));
        assert_eq!(summary.peaks.len(), 3);
        let clip = serde_json::json!({"media": "a.wav", "start": 0, "offset": 33,
            "frames": 290_000, "gain": 1.});
        let clip = serde_json::from_value::<Clip>(clip).unwrap();
        for side in [None, Some(0), Some(1)] {
            let sound = Sound::new(&audio, &summary, &clip, side).unwrap();
            let mut parts = vec![0..1, 0..290_000, 30..32, 31..95, 95..289_999, 7..7];
            parts.extend([
                5_000..5_300,
                64..8_256,
                289_990..usize::MAX,
                400_000..500_000,
            ]);
            parts.extend((0..200).map(|n| n * 997..n * 997 + n * n));
            for part in parts {
                let end = part.end.min(290_000);
                let own = &audio[33 + part.start.min(end)..33 + end];
                let own = own
                    .iter()
                    .flat_map(|f| side.map_or(&f[..], |n| &f[n..=n]))
                    .copied()
                    .collect::<Vec<_>>();
                let low = own.iter().copied().fold(0., f32::min);
                let high = own.iter().copied().fold(0., f32::max);
                assert_eq!(sound.peak(part.clone()), [low, high], "{part:?}");
                let mean = own.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
                let mean = (mean / own.len().max(1) as f64).sqrt();
                let off = f64::from(sound.power(part.clone())) - mean;
                assert!(off.abs() < 1e-6, "{part:?} {off}");
            }
        }
    }
    #[test]
    fn a_clip_must_lie_in_its_recording() {
        let audio = Arc::new(vec![[0.; 2]; 100]);
        let summary = Arc::new(Summary::new(&audio));
        let made = |offset: u64, frames: u64| {
            let clip = serde_json::json!({"media": "a.wav", "start": 0, "offset": offset,
                "frames": frames, "gain": 1.});
            let clip = serde_json::from_value::<Clip>(clip).unwrap();
            Sound::new(&audio, &summary, &clip, None).is_ok()
        };
        assert!(made(0, 100) && made(99, 1));
        assert!(!made(0, 101) && !made(10, 0) && !made(u64::MAX, 2));
    }
}
