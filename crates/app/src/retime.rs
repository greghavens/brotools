//! Resamples a finished take onto the playback clock when capture ran on its own.
use super::*;
use brotools_engine::{Container, Depth, WavTake};

/// Which captured frame was heard with each playback frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Warp {
    /// Captured frame, with fraction, that belongs at file frame `lead`.
    pub origin: f64,
    pub lead: i64,
    /// Captured frames per playback frame.
    pub step: f64,
}
impl Warp {
    fn source(&self, frame: u64) -> f64 {
        self.origin + (frame as f64 - self.lead as f64) * self.step
    }
    /// Frames by which `total` captured frames slip against playback.
    pub fn slip(&self, total: u64) -> f64 {
        ((self.step - 1.) * total as f64).abs()
    }
    /// Real converters differ by far less. More means a gap in the audio.
    pub fn plausible(&self) -> bool {
        (self.step - 1.).abs() < 0.002
    }
    /// Playback frames between the first captured one and the take.
    pub fn begun(&self) -> i64 {
        (self.origin / self.step).round() as i64
    }
    /// The first captured frame read for the one `ahead` after `lead`.
    pub fn first(&self, ahead: i64) -> i64 {
        let at = self.origin + ahead as f64 * self.step;
        at.floor() as i64 - (TAPS / 2 - 1) as i64
    }
    /// Captured frames read for `span` frames after `lead`.
    pub fn needed(&self, span: u64) -> u64 {
        let last = self.origin + (span as f64 - 1.) * self.step;
        (last.floor() + (TAPS / 2 + 1) as f64) as u64
    }
    pub fn length(&self, total: u64) -> u64 {
        let last = (total as f64 - 1. - self.origin) / self.step + self.lead as f64;
        (last.floor() + 1.).max(0.) as u64
    }
}

const TAPS: usize = 64;
const PHASES: usize = 512;
const RING: usize = 2 * TAPS;

/// Windowed sinc, one row per fraction of a frame and one extra to blend with.
fn kernel() -> Vec<[f32; TAPS]> {
    let row = |phase: usize| {
        let shift = phase as f64 / PHASES as f64;
        let mut row = std::array::from_fn::<f64, TAPS, _>(|n| {
            let x = n as f64 - (TAPS / 2 - 1) as f64 - shift;
            let turn = std::f64::consts::PI * x;
            let sinc = if x == 0. { 1. } else { turn.sin() / turn };
            let w = turn / (TAPS / 2) as f64;
            // Blackman-Harris keeps images below -90 dB.
            let window =
                0.35875 + 0.48829 * w.cos() + 0.14128 * (2. * w).cos() + 0.01168 * (3. * w).cos();
            if x.abs() < (TAPS / 2) as f64 {
                sinc * window
            } else {
                0.
            }
        });
        let sum = row.iter().sum::<f64>();
        row.iter_mut().for_each(|x| *x /= sum);
        row.map(|x| x as f32)
    };
    (0..=PHASES).map(row).collect()
}

/// Write a corrected copy of `path` into `file`. Returns its length.
pub fn retime(path: &Path, file: &std::fs::File, container: Container, warp: Warp) -> Result<u64> {
    let mut wav = brotools_engine::open_audio(path)?;
    let spec = wav.spec();
    let channels = usize::from(spec.channels);
    let total = u64::from(wav.duration());
    let length = warp.length(total);
    if length > record::riff_limit(spec.channels) {
        return Err("the corrected take exceeds one file".into());
    }
    let kernel = kernel();
    // The corrected take stays in the format of the raw one.
    let depth = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => Depth::Float,
        (hound::SampleFormat::Int, 24) => Depth::Int24,
        (hound::SampleFormat::Int, 16) => Depth::Int16,
        _ => return Err("unexpected format of a take".into()),
    };
    let scale = 2f32.powi(1 - i32::from(spec.bits_per_sample));
    let mut samples: Box<dyn Iterator<Item = hound::Result<f32>>> = match depth {
        Depth::Float => Box::new(wav.samples::<f32>()),
        _ => Box::new(wav.samples::<i32>().map(move |x| Ok(x? as f32 * scale))),
    };
    let mut ring = vec![[0f32; RING]; channels];
    let mut read = 0i64;
    let mut out = WavTake::within(container, file, spec.channels, spec.sample_rate, depth)?;
    for frame in 0..length {
        let at = warp.source(frame);
        let whole = at.floor();
        let first = whole as i64 - (TAPS / 2 - 1) as i64;
        while read < first + TAPS as i64 {
            for side in &mut ring {
                let next = samples.next().transpose()?;
                side[read as usize % RING] = next.unwrap_or(0.);
            }
            read += 1;
        }
        let phase = (at - whole) * PHASES as f64;
        let (row, blend) = (phase as usize, phase.fract() as f32);
        let (low, high) = (&kernel[row], &kernel[(row + 1).min(PHASES)]);
        for side in &ring {
            let mut sum = 0.;
            for (n, (a, b)) in low.iter().zip(high).enumerate() {
                let source = first + n as i64;
                if source >= 0 {
                    sum += side[source as usize % RING] * (a + (b - a) * blend);
                }
            }
            out.write_sample(sum)?;
        }
    }
    out.finalize()?;
    file.sync_all()?;
    Ok(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn needed_frames_end_at_the_last_one_read() -> Result<()> {
        let warp = Warp {
            origin: 796.796,
            lead: 797,
            step: 1.001,
        };
        let read = warp.needed(1000);
        assert_eq!(read, 1796 + 33);
        // Only a change before that end can reach the last frame.
        let last = |changed: u64| -> Result<f32> {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("raw.wav");
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut wav = hound::WavWriter::create(&path, spec)?;
            for i in 0..3000 {
                wav.write_sample(if i >= changed { 1e6f32 } else { 0. })?;
            }
            wav.finalize()?;
            let file = tempfile::NamedTempFile::new_in(dir.path())?;
            retime(&path, file.as_file(), Container::Wav, warp)?;
            let mut wav = hound::WavReader::open(file.path())?;
            Ok(wav.samples::<f32>().nth(797 + 999).unwrap()?)
        };
        assert_eq!(last(read)?, 0.);
        assert!(last(read - 1)? != 0.);
        Ok(())
    }
    #[test]
    fn a_corrected_take_keeps_its_bit_depth() -> Result<()> {
        let kinds = Depth::ALL.map(|depth| Container::ALL.map(|kind| (depth, kind)));
        for (depth, kind) in kinds.into_iter().flatten() {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("raw.wav");
            let mut raw = WavTake::within(kind, std::fs::File::create(&path)?, 1, 48000, depth)?;
            for _ in 0..3001 {
                raw.write_sample(0.25)?;
            }
            raw.finalize()?;
            let file = tempfile::NamedTempFile::new_in(dir.path())?;
            let warp = Warp {
                origin: 0.,
                lead: 0,
                step: 1.0001,
            };
            retime(&path, file.as_file(), kind, warp)?;
            let mut wav = brotools_engine::open_audio(file.path())?;
            let bits = wav.spec().bits_per_sample;
            assert_eq!(u32::from(bits), 8 * depth.bytes());
            let middle = match depth {
                Depth::Float => wav.samples::<f32>().nth(1500).unwrap()?,
                _ => {
                    let x = wav.samples::<i32>().nth(1500).unwrap()?;
                    x as f32 / (1u32 << (bits - 1)) as f32
                }
            };
            assert!((middle - 0.25).abs() < 1e-4, "{depth:?}: {middle}");
        }
        Ok(())
    }
    #[test]
    fn a_fast_converter_is_brought_back_to_the_playback_clock() -> Result<()> {
        for ppm in [-300., 100., 1500.] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("raw.wav");
            let spec = hound::WavSpec {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let warp = Warp {
                origin: 700.4,
                lead: 700,
                step: 1. + ppm * 1e-6,
            };
            // Tones as heard at playback frame j, captured at the other rate.
            let tone = |j: f64, hz: f64| (j * hz * std::f64::consts::TAU / 48000.).sin() * 0.5;
            let mut wav = hound::WavWriter::create(&path, spec)?;
            for i in 0..100_000 {
                let j = (f64::from(i) - warp.origin) / warp.step;
                wav.write_sample(tone(j, 997.) as f32)?;
                wav.write_sample(tone(j, 15000.) as f32)?;
            }
            wav.finalize()?;
            let file = tempfile::NamedTempFile::new_in(dir.path())?;
            let length = retime(&path, file.as_file(), Container::Wav, warp)?;
            let mut wav = hound::WavReader::open(file.path())?;
            assert_eq!(u64::from(wav.duration()), length);
            let data = wav.samples::<f32>().collect::<hound::Result<Vec<_>>>()?;
            let mut worst = 0f64;
            for (m, f) in data.as_chunks::<2>().0.iter().enumerate() {
                if m < 100 || m as u64 + 100 > length {
                    continue;
                }
                let j = m as f64 - 700.;
                worst = worst.max((f64::from(f[0]) - tone(j, 997.)).abs());
                worst = worst.max((f64::from(f[1]) - tone(j, 15000.)).abs());
            }
            assert!(worst < 5e-5, "{ppm} ppm: {worst}");
        }
        Ok(())
    }
}
