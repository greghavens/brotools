//! What a recording looks like from any distance.
use super::*;
use disk::Media;
use std::ops::Range;

/// So many frames are measured as one, and as many of those as one again.
const BLOCK: usize = 32;

/// Of both channels.
#[derive(Clone, Copy, Default)]
struct Measure {
    /// Lowest and highest value.
    peaks: [Frame; 2],
    /// The sum of the squares.
    squares: [f64; 2],
}
impl Measure {
    fn of(audio: &[Frame]) -> Self {
        let mut out = Self::default();
        for f in audio {
            for (c, x) in f.iter().enumerate() {
                let [lo, hi] = out.peaks[c];
                out.peaks[c] = [lo.min(*x), hi.max(*x)];
                out.squares[c] += f64::from(*x) * f64::from(*x);
            }
        }
        out
    }
    fn and(self, b: &Self) -> Self {
        let peak = |c: usize| {
            let (a, b) = (self.peaks[c], b.peaks[c]);
            [a[0].min(b[0]), a[1].max(b[1])]
        };
        Self {
            peaks: [0, 1].map(peak),
            squares: [0, 1].map(|c| self.squares[c] + b.squares[c]),
        }
    }
    fn all(parts: &[Self]) -> Self {
        parts.iter().fold(Self::default(), Self::and)
    }
}
/// Made once for a recording. Any stretch of it can then be measured without
/// going through all of its samples. Each level has longer blocks.
pub(super) struct Summary(Vec<Vec<Measure>>);
/// The first level of one, made piece by piece. Each piece but the last has whole blocks.
#[derive(Default)]
pub(super) struct Gathering(Vec<Measure>);
impl Gathering {
    pub fn add(&mut self, audio: &[Frame]) {
        let blocks = audio.as_chunks::<BLOCK>().0.iter();
        self.0.extend(blocks.map(|b| Measure::of(b)));
    }
    pub fn finish(self) -> Summary {
        Summary::over(self.0)
    }
}
impl Summary {
    pub fn new(audio: &[Frame]) -> Self {
        let mut all = Gathering::default();
        all.add(audio);
        all.finish()
    }
    fn over(first: Vec<Measure>) -> Self {
        let mut levels = vec![first];
        while let Some(last) = levels.last().filter(|l| l.len() > BLOCK) {
            let next = last.as_chunks::<BLOCK>().0.iter();
            let next = next.map(|b| Measure::all(b)).collect();
            levels.push(next);
        }
        Self(levels)
    }
    fn blocks(&self, level: usize, part: Range<usize>) -> Measure {
        let all = &self.0[level];
        let inner = part.start.div_ceil(BLOCK)..part.end / BLOCK;
        if inner.is_empty() || level + 1 == self.0.len() {
            return Measure::all(&all[part]);
        }
        Measure::all(&all[part.start..inner.start * BLOCK])
            .and(&self.blocks(level + 1, inner.clone()))
            .and(&Measure::all(&all[inner.end * BLOCK..part.end]))
    }
}

/// One side of a clip as it was when it was loaded, for drawing it.
pub struct Sound {
    audio: Media,
    summary: Arc<Summary>,
    part: Range<usize>,
    /// What it is stretched by while it plays. The recording is drawn that way.
    map: Option<elastic::Map>,
    /// Without one, both channels count.
    side: Option<usize>,
}
impl Sound {
    pub(super) fn new(
        audio: &Media,
        summary: &Arc<Summary>,
        clip: &Clip,
        side: Option<usize>,
    ) -> Result<Self> {
        let end = clip.offset.checked_add(clip.frames);
        let long = clip
            .live()
            .map_or(audio.len() as u64, |(_, live)| live.frames);
        let end = end.filter(|&end| end <= long);
        let part = clip.offset as usize..end.ok_or("invalid source range")? as usize;
        if part.is_empty() || side.is_some_and(|n| n > 1) {
            return Err("invalid source range".into());
        }
        Ok(Self {
            audio: audio.clone(),
            summary: summary.clone(),
            part,
            map: clip.live_map(),
            side,
        })
    }
    /// All of its recording, to search it for transients.
    pub fn source(&self) -> transients::Recorded {
        transients::Recorded {
            audio: self.audio.clone(),
            side: self.side,
        }
    }
    /// Drawing goes on without what cannot be read.
    fn shown(&self, part: Range<usize>) -> std::borrow::Cow<'_, [Frame]> {
        let count = part.len();
        let own = self.audio.part(part);
        own.unwrap_or_else(|_| vec![[0.; 2]; count].into())
    }
    /// With the number of frames there are.
    fn measure(&self, frames: Range<usize>) -> (Measure, usize) {
        let at = |n: usize| self.part.start.saturating_add(n).min(self.part.end);
        let mut part = at(frames.start)..at(frames.end).max(at(frames.start));
        if let Some(map) = self.map.as_ref().filter(|_| !part.is_empty()) {
            let long = self.audio.len();
            let from = map.source(part.start as f64).floor().max(0.) as usize;
            let to = map.source(part.end as f64).ceil().max(0.) as usize;
            part = from.min(long)..to.min(long).max(from.min(long));
        }
        let count = part.len();
        let blocks = part.start.div_ceil(BLOCK)..part.end / BLOCK;
        if blocks.is_empty() {
            return (Measure::of(&self.shown(part)), count);
        }
        if !self.audio.is_held() {
            // A few frames at the edges are not worth going to the disk for each point.
            return (self.summary.blocks(0, blocks.clone()), blocks.len() * BLOCK);
        }
        let all = Measure::of(&self.shown(part.start..blocks.start * BLOCK))
            .and(&self.summary.blocks(0, blocks.clone()))
            .and(&Measure::of(&self.shown(blocks.end * BLOCK..part.end)));
        (all, count)
    }
    /// The lowest and highest value between two frames of the clip.
    pub fn peak(&self, frames: Range<usize>) -> Frame {
        let [left, right] = self.measure(frames).0.peaks;
        match self.side {
            Some(n) => [left, right][n],
            None => [left[0].min(right[0]), left[1].max(right[1])],
        }
    }
    /// The root mean square between two frames of the clip.
    pub fn power(&self, frames: Range<usize>) -> f32 {
        let (all, count) = self.measure(frames);
        let count = count.max(1) as f64;
        let mean = match self.side {
            Some(n) => all.squares[n] / count,
            None => all.squares.iter().sum::<f64>() / count / 2.,
        };
        mean.sqrt() as f32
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
        assert_eq!(summary.0.len(), 3);
        let clip = serde_json::json!({"media": "a.wav", "start": 0, "offset": 33,
            "frames": 290_000, "gain": 1.});
        let clip = serde_json::from_value::<Clip>(clip).unwrap();
        for side in [None, Some(0), Some(1)] {
            let sound = Sound::new(&Media::held(audio.clone()), &summary, &clip, side).unwrap();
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
    fn quiet_sound_after_loud_sound_keeps_its_power() {
        let quiet = 2_f32.powi(-17);
        let mut audio = vec![[1.; 2]; 1 << 20];
        audio.extend([[quiet; 2]; 64]);
        let summary = Arc::new(Summary::new(&audio));
        let audio_len = audio.len();
        let clip = serde_json::json!({"media": "a.wav", "start": 0, "offset": 0,
            "frames": audio_len, "gain": 1.});
        let clip = serde_json::from_value::<Clip>(clip).unwrap();
        let sound = Sound::new(&Media::held(Arc::new(audio)), &summary, &clip, None).unwrap();
        for part in [1 << 20..(1 << 20) + 64, (1 << 20) + 32..(1 << 20) + 64] {
            assert_eq!(sound.power(part), quiet);
        }
        assert_eq!(sound.power(0..1 << 20), 1.);
        // Far above full scale, as float files allow.
        let huge = Arc::new(vec![[2_f32.powi(62); 2]; audio_len]);
        let summary = Arc::new(Summary::new(&huge));
        let sound = Sound::new(&Media::held(huge), &summary, &clip, Some(0)).unwrap();
        assert_eq!(sound.power(0..4_096), 2_f32.powi(62));
    }
    #[test]
    fn a_clip_must_lie_in_its_recording() {
        let audio = Arc::new(vec![[0.; 2]; 100]);
        let summary = Arc::new(Summary::new(&audio));
        let made = |offset: u64, frames: u64| {
            let clip = serde_json::json!({"media": "a.wav", "start": 0, "offset": offset,
                "frames": frames, "gain": 1.});
            let clip = serde_json::from_value::<Clip>(clip).unwrap();
            Sound::new(&Media::held(audio.clone()), &summary, &clip, None).is_ok()
        };
        assert!(made(0, 100) && made(99, 1));
        assert!(!made(0, 101) && !made(10, 0) && !made(u64::MAX, 2));
    }
}
