//! One take from the first inputs of the chosen device, as the editor uses it.
use super::*;
use brotools_engine::Depth;
use multitrack::{Armed, Multitrack, TrackTake};

/// One continuous recording, cut into a fixed number of equal timeline passes.
#[derive(Clone, Copy, Debug)]
pub struct Passes {
    pub frames: u64,
    pub count: u32,
}

impl Passes {
    /// The most passes one take can hold.
    pub const MOST: u32 = 999;
    /// As many as fit a file of this width, beside what has to be spared for a
    /// take of that length.
    pub fn endless(frames: u64, channels: u16, spare: impl Fn(u64) -> u64) -> Self {
        let room = riff_limit(channels);
        let count = (room / frames.max(1)).clamp(1, u64::from(Self::MOST));
        let mut passes = Self {
            frames,
            count: count as u32,
        };
        let fits = |p: Self| p.total().saturating_add(spare(p.total())) <= room;
        while passes.count > 1 && !fits(passes) {
            passes.count -= 1;
        }
        passes
    }
    pub(crate) fn total(self) -> u64 {
        self.frames.saturating_mul(u64::from(self.count))
    }
    pub(crate) fn limit(self, channels: u16) -> Result<u64> {
        let total = self
            .frames
            .checked_mul(u64::from(self.count))
            .ok_or("loop take length overflow")?;
        if self.frames == 0
            || !(1..=Self::MOST).contains(&self.count)
            || !(1..=2).contains(&channels)
            || total > riff_limit(channels)
        {
            let most = Self::MOST;
            return Err(format!("choose 1–{most} passes fitting a single recording").into());
        }
        Ok(total)
    }
}

/// Frames one file can hold beside its header, which has room for the capture
/// time.
pub(crate) fn riff_limit(channels: u16) -> u64 {
    (u64::from(u32::MAX) - 128 - u64::from(brotools_engine::HEAD)) / (4 * u64::from(channels))
}

pub struct Take {
    pub path: PathBuf,
    pub start: u64,
    pub rate: u32,
    pub passes: Option<Passes>,
    pub partial: bool,
    pub cause: String,
    pub kept: u64,
    pub notices: String,
}
impl Take {
    /// Where on the timeline the recording has ended. The end of the last pass
    /// is not the start of another.
    pub fn end(&self) -> u64 {
        let before = self.passes.map_or(0, |p| {
            (self.kept / p.frames.max(1)).min(u64::from(p.count.max(1) - 1)) * p.frames
        });
        self.start.saturating_add(self.kept - before)
    }
    fn placed(&self) -> TrackTake {
        TrackTake {
            track: 0,
            path: self.path.clone(),
            right: None,
            warp: None,
            original: None,
            start: self.start,
            lead: 0,
            span: self.passes.map_or(u64::MAX, Passes::total),
            rate: self.rate,
            passes: self.passes,
            partial: self.partial,
            cause: self.cause.clone(),
            kept: self.kept,
            notices: self.notices.clone(),
        }
    }
    pub fn session(&self, project: &Path) -> Result<Session> {
        self.placed().session(project)
    }
    pub fn recover(&self) -> Result<PathBuf> {
        self.placed().recover()
    }
}

pub struct Recording {
    pub input_label: String,
    pub start: u64,
    pub rate: u32,
    path: PathBuf,
    inner: Multitrack,
}
impl Recording {
    pub fn begin(
        path: PathBuf,
        hz: Option<u32>,
        start: u64,
        setup: &audio_io::Setup,
        passes: Option<Passes>,
        depth: Depth,
    ) -> Result<Self> {
        let device = audio_io::resolve(setup.input.as_deref(), true)?;
        let default = device.default_input_config()?;
        let rate = hz.unwrap_or(default.sample_rate());
        let (_, pick) = audio_io::choose_input(
            device.supported_input_configs()?,
            rate,
            setup.block,
            setup.input_pick,
            default.channels(),
        )
        .ok_or("input cannot record at the project rate and requested buffer size")?;
        let armed = Armed {
            track: 0,
            inputs: pick.into(),
            path: path.clone(),
            // The name was chosen for one file.
            right: None,
            depth,
        };
        let inner = Multitrack::on(&device, &[armed], rate, start, setup.block, passes)?;
        Ok(Self {
            input_label: format!("{} · In {pick}", inner.input_label),
            start,
            rate,
            path,
            inner,
        })
    }
    pub fn reserve(&self, names: brotools_engine::Reserved) {
        self.inner.reserve(names);
    }
    pub fn clock(&self, code: brotools_engine::timecode::Timecode) {
        self.inner.clock(code);
    }
    pub fn frames(&self) -> u64 {
        self.inner.frames()
    }
    pub fn reached_out(&self) -> bool {
        self.inner.reached_out()
    }
    pub fn pass_position(&self) -> (u64, Option<(u32, u32)>) {
        self.inner.pass_position()
    }
    pub fn peak(&self) -> f32 {
        let [left, right] = self.inner.peaks(0);
        left.max(right)
    }
    pub fn failed(&self) -> bool {
        self.inner.failed()
    }
    pub fn notices(&self) -> String {
        self.inner.notices()
    }
    pub fn high_water_percent(&self) -> u64 {
        self.inner.high_water_percent()
    }
    pub fn finish(self) -> Result<Take> {
        let mut done = self.inner.finish();
        let Some(take) = done.takes.pop() else {
            let cause = done.errors.pop().map_or("no output".into(), |e| e.1);
            return Err(format!(
                "{} at frame {} ({} Hz): {cause}",
                self.path.display(),
                self.start,
                self.rate
            )
            .into());
        };
        Ok(Take {
            path: take.path,
            start: take.start,
            rate: take.rate,
            passes: take.passes,
            partial: take.partial,
            cause: take.cause,
            kept: take.kept,
            notices: take.notices,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_loop_always_leaves_what_the_recorder_reserves() {
        for rate in [32000, 44100, 48000, 96000, 192_000] {
            for (seconds, delay) in [(1, 0), (7, 4096), (87, 0), (87, 300_000), (1800, 0)] {
                for channels in [1, 2] {
                    let spare = |total| crate::overdub::spare(rate, delay, true, total, [0; 2]);
                    let p = Passes::endless(seconds * u64::from(rate), channels, spare);
                    let room = riff_limit(channels);
                    assert!(p.total() + spare(p.total()) <= room || p.count == 1);
                    // And not one pass fewer than would fit.
                    let more = p.total() + p.frames;
                    assert!(p.count == Passes::MOST || more + spare(more) > room);
                }
            }
        }
        let spare = |total| crate::overdub::spare(32000, 0, true, total, [0; 2]);
        assert_eq!(Passes::endless(87 * 32000, 1, spare).count, 384);
    }
    #[test]
    fn planned_pass_length_obeys_wav_and_count_limits() {
        for (frames, count) in [
            (0, 1),
            (1, 0),
            (1, Passes::MOST + 1),
            (u64::MAX, 2),
            (riff_limit(2) + 1, 1),
        ] {
            assert!(Passes { frames, count }.limit(2).is_err());
        }
        assert_eq!(
            Passes {
                frames: riff_limit(2),
                count: 1
            }
            .limit(2)
            .unwrap(),
            riff_limit(2)
        );
    }
}
