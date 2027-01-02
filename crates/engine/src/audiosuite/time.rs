//! Duration edits use the session clock only for placement. Grain placement
//! follows the source waveform and both channels take the same cuts.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeFit {
    pub frames: u64,
    pub crossfade_ms: u16,
    pub min_pitch: u16,
    /// 0 favors waveform matching, 100 favors proximity to the original beat.
    pub rhythm: u8,
}
impl TimeFit {
    pub fn new(frames: u64) -> Self {
        Self {
            frames,
            crossfade_ms: 25,
            min_pitch: 80,
            rhythm: 40,
        }
    }
    pub(super) fn check(self, doc: &Session, target: &Target) -> Result<()> {
        let source = target.range.end.saturating_sub(target.range.start);
        if source == 0
            || self.frames == 0
            || self.frames > (u32::MAX as u64 - 128) / 8
            || self.frames < source.div_ceil(4)
            || self.frames > source.saturating_mul(4)
        {
            return Err("Choose 25–400% of the selection and a length that fits a WAV file".into());
        }
        if !(8000..=768000).contains(&doc.sample_rate)
            || !(1..=100).contains(&self.crossfade_ms)
            || !(40..=1000).contains(&self.min_pitch)
            || self.rhythm > 100
        {
            return Err("Invalid time processing settings or sample rate".into());
        }
        let tail = target.range.end
            ..target
                .range
                .start
                .checked_add(self.frames)
                .ok_or("Duration exceeds timeline")?;
        for &i in &target.tracks {
            let t = doc.tracks.get(i).ok_or("Missing time processing track")?;
            for (n, c) in t.clips.iter().enumerate() {
                if !tail.is_empty() && c.overlaps(&tail) {
                    return Err("Leave space after the selection before expanding it".into());
                }
                if c.overlaps(&target.range)
                    && target.clip.is_none_or(|k| k == n)
                    && (!c.props.groups.is_empty() || !c.props.ungrouped.is_empty())
                {
                    return Err(
                        "Select ungrouped audio without regroup history for duration edits".into(),
                    );
                }
            }
        }
        Ok(())
    }
    pub(super) fn process(
        self,
        audio: Vec<Frame>,
        rate: u32,
        progress: &Progress,
    ) -> Result<Vec<Frame>> {
        let hop = (u64::from(rate) * u64::from(self.crossfade_ms) / 1000) as usize;
        // Search one to one and a half half-periods on either side of the
        // desired grain center. Even the shortest search spans a full cycle.
        let reach =
            i64::from(rate) * (200 - i64::from(self.rhythm)) / (200 * i64::from(self.min_pitch));
        let pitch = (elastic::Elastic::Monophonic, 0, None);
        let sounds = warped::Sounds::offline(audio, self.frames as usize, pitch, rate, hop, reach);
        sounds
            .whole(progress.watch())?
            .pop()
            .ok_or_else(|| "Missing time processing output".into())
    }
    pub(super) fn place(self, new: &mut Clip, old: &Clip, source: u64) {
        let scale = |at: u64| {
            ((u128::from(at) * u128::from(self.frames) + u128::from(source / 2))
                / u128::from(source))
            .min(u128::from(self.frames - 1)) as u64
        };
        let within = |at: u64| {
            let frame = (i128::from(old.start) - i128::from(old.offset) + i128::from(at))
                - i128::from(new.start);
            u64::try_from(frame).ok().filter(|&n| n < source).map(scale)
        };
        new.frames = self.frames;
        new.props.effects = None;
        new.props.sync = old.props.sync.and_then(within);
        new.props.events = old
            .props
            .events
            .iter()
            .copied()
            .filter_map(within)
            .collect();
        if let Some(g) = &mut new.props.bypassed {
            let mut line = Vec::new();
            for p in g.line.iter().take_while(|p| p.frame < source) {
                let frame = scale(p.frame);
                if line.last().is_some_and(|v: &GainPoint| v.frame == frame) {
                    line.pop();
                }
                line.push(GainPoint { frame, ..*p });
            }
            g.line = line.into();
        }
    }
}
