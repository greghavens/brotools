//! Offline time and pitch processing. A linked pass keeps one guide sample
//! per instant, then reuses the same time decisions for each mono or stereo lane.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shift {
    pub mode: Elastic,
    pub gain_tenths: i16,
    pub cents: i16,
    pub formant: i16,
    pub threshold: Option<i16>,
    pub window_tenths: u16,
    pub follow: bool,
    pub decay: u8,
    pub linked: bool,
}
impl Default for Shift {
    fn default() -> Self {
        Self {
            mode: Elastic::Polyphonic,
            gain_tenths: 0,
            cents: 0,
            formant: 0,
            threshold: Some(-60),
            window_tenths: 180,
            follow: false,
            decay: 100,
            linked: true,
        }
    }
}
impl Shift {
    pub(super) fn check(self) -> Result<()> {
        if !(-60..=0).contains(&self.gain_tenths)
            || !(-2400..=2400).contains(&self.cents)
            || !(-2400..=2400).contains(&self.formant)
            || !(60..=1850).contains(&self.window_tenths)
            || self.threshold.is_some_and(|n| !(-400..=0).contains(&n))
            || !(1..=100).contains(&self.decay)
        {
            return Err("Invalid Time Shift settings".into());
        }
        Ok(())
    }
    fn marks(self, audio: &[Frame], rate: usize, watch: &Watch) -> Result<Vec<usize>> {
        let mut points = Vec::new();
        if !matches!(self.mode, Elastic::Rhythmic | Elastic::Polyphonic) {
            return Ok(points);
        }
        if let Some(level) = self.threshold {
            let floor = 10f32.powf(f32::from(level) / 200.);
            let hop = rate / 1000;
            let mut prior = [0_f32; 2];
            for (index, part) in audio.chunks(hop).enumerate() {
                if index % 128 == 0 {
                    watch.go_on()?;
                }
                let mut first = part.len();
                for side in 0..2 {
                    let max = part.iter().map(|f| f[side].abs()).fold(0., f32::max);
                    if max >= floor && max > prior[side] * 2. {
                        first = first.min(
                            part.iter()
                                .position(|f| f[side].abs() >= floor)
                                .unwrap_or(0),
                        );
                    }
                    prior[side] = max.max(prior[side] * 0.92);
                }
                if first < part.len() {
                    let at = index * hop + first;
                    if at >= points.last().copied().unwrap_or(0) + rate / 50
                        && audio.len() - at >= rate / 50
                    {
                        points.push(at);
                    }
                }
            }
        }
        Ok(points)
    }
    fn plan(
        self,
        fit: TimeFit,
        audio: Vec<Frame>,
        rate: u32,
        watch: &Watch,
        combined: Option<BTreeSet<usize>>,
    ) -> Result<Plan> {
        let mut marks = match combined {
            None => self.marks(&audio, rate as usize, watch)?,
            Some(all) => {
                let mut list = Vec::new();
                for at in all {
                    if at >= list.last().copied().unwrap_or(0) + rate as usize / 50 {
                        list.push(at);
                    }
                }
                list
            }
        };
        if self.mode == Elastic::Rhythmic && marks.is_empty() && self.threshold.is_some() {
            let step = rate as usize * 3;
            marks.extend((step..audio.len()).step_by(step));
        }
        let length = fit.frames as usize;
        let source = audio.len();
        let step = (rate as usize / 250).max(1);
        let levels = if self.mode == Elastic::Polyphonic && self.follow {
            audio.chunks(step).map(peak).collect()
        } else {
            Vec::new()
        };
        let (window, reach) = match self.mode {
            Elastic::Monophonic => (250, rate / u32::from(fit.min_pitch)),
            Elastic::Polyphonic => (self.window_tenths, rate / u32::from(fit.min_pitch)),
            Elastic::Rhythmic => (120, rate / 250),
            Elastic::Varispeed => (0, 0),
        };
        let hop = rate as usize * usize::from(window) / 10000;
        let cents = if self.mode == Elastic::Varispeed {
            0
        } else {
            i32::from(self.cents)
        };
        let formant = (self.mode == Elastic::Monophonic).then_some(i32::from(self.formant));
        let sounds = warped::Sounds::offline(
            audio,
            length,
            (self.mode, cents, formant),
            rate,
            hop,
            reach.into(),
            &marks,
        );
        // A linked envelope must not drift toward the loudest side.
        // Measure the rendered guide once and keep only its gain curve.
        let levels = if levels.is_empty() {
            levels
        } else {
            let guide = sounds.whole(watch)?.pop().ok_or("Missing envelope guide")?;
            let scale = length as f64 / source as f64;
            guide
                .chunks(step)
                .enumerate()
                .map(|(n, part)| {
                    let i = ((n as f64 / scale) as usize).min(levels.len() - 1);
                    (levels[i] / peak(part).max(1e-8)).min(1.)
                })
                .collect()
        };
        marks.insert(0, 0);
        marks.push(source);
        Ok(Plan {
            sounds,
            marks,
            levels,
            step,
        })
    }
}
fn peak(input: &[Frame]) -> f32 {
    input
        .iter()
        .flat_map(|f| f.iter())
        .map(|v| v.abs())
        .fold(0., f32::max)
}

struct Plan {
    sounds: warped::Sounds,
    marks: Vec<usize>,
    levels: Vec<f32>,
    step: usize,
}
impl Plan {
    fn render(&mut self, audio: Vec<Frame>, shift: Shift, watch: &Watch) -> Result<Vec<Frame>> {
        let scale = self.sounds.length as f64 / audio.len() as f64;
        let mut out = self.sounds.next_lane(audio, watch)?;
        if shift.mode == Elastic::Rhythmic && scale > 1. && shift.decay < 100 {
            for pair in self.marks.windows(2) {
                watch.go_on()?;
                let [from, to] = [pair[0], pair[1]].map(|n| (n as f64 * scale).round() as usize);
                let edge = (from + pair[1] - pair[0]).min(to);
                let fade = (to - edge) as f32;
                for (n, frame) in out[edge..to].iter_mut().enumerate() {
                    let gain = (f32::from(shift.decay) / 100.).powf(n as f32 / fade);
                    *frame = frame.map(|v| v * gain);
                }
            }
        }
        if !self.levels.is_empty() {
            let mut last = 1.;
            for (n, part) in out.chunks_mut(self.step).enumerate() {
                if n % 64 == 0 {
                    watch.go_on()?;
                }
                let gain = self.levels[n];
                let step = (gain - last) / part.len() as f32;
                for frame in part {
                    last += step;
                    *frame = frame.map(|v| v * last);
                }
                last = gain;
            }
        }
        Ok(out)
    }
}
#[derive(Default)]
pub(super) struct Analysis {
    guide: Vec<Frame>,
    channels: usize,
    attacks: BTreeSet<usize>,
    plan: Option<Plan>,
}
impl Analysis {
    pub fn include(
        &mut self,
        audio: &[Frame],
        stereo: bool,
        mut shift: Shift,
        rate: u32,
        watch: &Watch,
    ) -> Result<()> {
        self.channels += if stereo { 2 } else { 1 };
        if self.channels > 48 {
            return Err("Time Shift links up to 48 input channels".into());
        }
        // The prepass sees raw samples. Refer the threshold to input gain.
        shift.threshold = shift.threshold.map(|level| level - shift.gain_tenths);
        self.attacks
            .extend(shift.marks(audio, rate as usize, watch)?);
        if self.guide.is_empty() {
            self.guide = silence(audio.len() as u64)?;
        }
        for (block, part) in self.guide.chunks_mut(16384).zip(audio.chunks(16384)) {
            watch.go_on()?;
            for (held, frame) in block.iter_mut().zip(part) {
                for &v in frame {
                    if v.abs() > held[0].abs() {
                        *held = [v; 2];
                    }
                }
            }
        }
        Ok(())
    }
    pub fn render(
        &mut self,
        fit: TimeFit,
        shift: Shift,
        mut audio: Vec<Frame>,
        rate: u32,
        watch: &Watch,
    ) -> Result<Vec<Frame>> {
        let gain = 10f32.powf(f32::from(shift.gain_tenths) / 200.);
        if gain != 1. {
            for part in audio.chunks_mut(16384) {
                watch.go_on()?;
                for frame in part {
                    *frame = frame.map(|v| v * gain);
                }
            }
        }
        if !shift.linked {
            let mut out = silence(fit.frames)?;
            for side in 0..2 {
                let mono = audio.iter().map(|f| [f[side]; 2]).collect::<Vec<_>>();
                let mut plan = shift.plan(fit, mono.clone(), rate, watch, None)?;
                for (frame, own) in out.iter_mut().zip(plan.render(mono, shift, watch)?) {
                    frame[side] = own[0];
                }
            }
            return Ok(out);
        }
        if self.plan.is_none() {
            let mut guide = std::mem::take(&mut self.guide);
            if guide.is_empty() {
                guide = audio.clone();
            } else if gain != 1. {
                for frame in &mut guide {
                    *frame = frame.map(|v| v * gain);
                }
            }
            let combined = (self.channels > 0).then(|| std::mem::take(&mut self.attacks));
            self.plan = Some(shift.plan(fit, guide, rate, watch, combined)?);
        }
        self.plan
            .as_mut()
            .ok_or("Missing time shift plan")?
            .render(audio, shift, watch)
    }
}
