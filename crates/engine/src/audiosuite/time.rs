//! Duration edits use the session clock only for placement. Grain placement
//! follows the source waveform and both channels take the same cuts.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Treatment {
    Duration,
    Shift(Shift),
    Pitch {
        cents: i16,
        corrected: bool,
        gain_tenths: i16,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimEdge {
    Start,
    End,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeFit {
    pub treatment: Treatment,
    pub frames: u64,
    /// For a TC/E trim, which edge the user dragged.
    pub trim: Option<TrimEdge>,
    pub crossfade_ms: u16,
    pub min_pitch: u16,
    /// 0 favors waveform matching, 100 favors proximity to the original beat.
    pub rhythm: u8,
}
impl TimeFit {
    pub fn new(frames: u64) -> Self {
        Self {
            frames,
            trim: None,
            treatment: Treatment::Duration,
            crossfade_ms: 25,
            min_pitch: 80,
            rhythm: 40,
        }
    }
    pub fn title(self) -> &'static str {
        match self.treatment {
            Treatment::Duration => "Time Compression and Expansion",
            Treatment::Shift(_) => "Time Shift",
            Treatment::Pitch { .. } => "Pitch Shift Legacy",
        }
    }
    pub fn pitch(mut self, source: u64, cents: i16, corrected: bool, gain_tenths: i16) -> Self {
        self.treatment = Treatment::Pitch {
            cents,
            corrected,
            gain_tenths,
        };
        self.frames = if corrected {
            source
        } else {
            (source as f64 * (-f64::from(cents) / 1200.).exp2())
                .round()
                .max(1.) as u64
        };
        self
    }
    pub(super) fn check(self, doc: &Session, target: &Target) -> Result<()> {
        let source = target.range.end.saturating_sub(target.range.start);
        if let Treatment::Shift(shift) = self.treatment {
            shift.check()?;
        }
        if let Treatment::Pitch {
            cents,
            corrected,
            gain_tenths,
        } = self.treatment
            && (!(-1200..=1200).contains(&cents)
                || !(-960..=120).contains(&gain_tenths)
                || self.pitch(source, cents, corrected, gain_tenths).frames != self.frames)
        {
            return Err("Invalid pitch, gain or time correction length".into());
        }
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
        let tail = if self.trim == Some(TrimEdge::Start) {
            if target.clip.is_none() {
                return Err("An anchored trim requires one complete clip".into());
            }
            target
                .range
                .end
                .checked_sub(self.frames)
                .ok_or("Trim starts before the session")?..target.range.start
        } else {
            target.range.end
                ..target
                    .range
                    .start
                    .checked_add(self.frames)
                    .ok_or("Duration exceeds timeline")?
        };
        if target.tracks.iter().any(|&i| i >= doc.tracks.len()) {
            return Err("Missing time processing track".into());
        }
        for i in doc.linked(target.tracks.iter().copied()) {
            let t = doc.tracks.get(i).ok_or("Missing time processing track")?;
            if let Some(edge) = self.trim {
                let c = target
                    .clip
                    .and_then(|n| t.clips.get(n))
                    .ok_or("Missing trim target")?;
                if edge == TrimEdge::Start {
                    c.movable()?;
                }
                if c.start != target.range.start || c.frames != source {
                    return Err("Trim the entire clip first".into());
                }
            }
            for (n, c) in t.clips.iter().enumerate() {
                if !tail.is_empty() && c.overlaps(&tail) {
                    return Err("Leave space beside the selection before expanding it".into());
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
        mut audio: Vec<Frame>,
        rate: u32,
        progress: &Progress,
        analysis: &mut shift::Analysis,
    ) -> Result<Vec<Frame>> {
        let hop = (u64::from(rate) * u64::from(self.crossfade_ms) / 1000) as usize;
        // Search half to one full period either side of the grain center.
        let reach =
            i64::from(rate) * (200 - i64::from(self.rhythm)) / (200 * i64::from(self.min_pitch));
        let pitch = match self.treatment {
            Treatment::Shift(shift) => {
                return analysis.render(self, shift, audio, rate, progress.watch());
            }
            Treatment::Duration => (elastic::Elastic::Monophonic, 0, None),
            Treatment::Pitch {
                cents,
                corrected,
                gain_tenths,
            } => {
                let gain = 10f32.powf(f32::from(gain_tenths) / 200.);
                for block in audio.chunks_mut(16384) {
                    progress.watch().go_on()?;
                    for frame in block {
                        *frame = frame.map(|s| s * gain);
                    }
                }
                if corrected {
                    (elastic::Elastic::Monophonic, i32::from(cents), None)
                } else {
                    (elastic::Elastic::Varispeed, 0, None)
                }
            }
        };
        let sounds =
            warped::Sounds::offline(audio, self.frames as usize, pitch, rate, hop, reach, &[]);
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
        if self.trim == Some(TrimEdge::Start) {
            new.start = new.start + source - self.frames;
        }
    }
}
