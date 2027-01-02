//! Speaker order is explicit. The insert still sees two samples per frame.
//! Wider sources are streamed offline and never enter the audio callback.
use super::filter::gain;
use crate::{Result, Watch, open_audio};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

pub const LAYOUTS: &[(&str, &[&str])] = &[
    ("Stereo", &["L", "R"]),
    ("LCR", &["L", "C", "R"]),
    ("LCRS", &["L", "C", "R", "S"]),
    ("5.0", &["L", "C", "R", "Ls", "Rs"]),
    ("5.1", &["L", "C", "R", "Ls", "Rs", "LFE"]),
    (
        "7.1 DTS",
        &["L", "C", "R", "Lss", "Rss", "Lsr", "Rsr", "LFE"],
    ),
    ("7.1 SDDS", &["L", "Lc", "C", "Rc", "R", "Ls", "Rs", "LFE"]),
    (
        "7.0.2",
        &["L", "C", "R", "Lss", "Rss", "Lsr", "Rsr", "Lts", "Rts"],
    ),
    (
        "7.1.2",
        &[
            "L", "C", "R", "Lss", "Rss", "Lsr", "Rsr", "LFE", "Lts", "Rts",
        ],
    ),
];

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Trim {
    pub level: f32,
    pub mute: bool,
    pub invert: bool,
}

impl Trim {
    pub(super) fn scale(self, output: f32) -> f64 {
        let sign = if self.invert { -1. } else { 1. };
        let open = if self.mute { 0. } else { sign };
        gain(f64::from(self.level) + f64::from(output)) * open
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub layout: String,
    /// One interleaved file, or one mono file per speaker in layout order.
    pub files: Vec<PathBuf>,
    #[serde(default)]
    pub trims: BTreeMap<String, Trim>,
    pub output: f32,
}

#[derive(Debug, Serialize)]
pub struct Peaks {
    pub frames: u32,
    pub input: BTreeMap<String, f32>,
    pub output: Vec<f32>,
}

type Samples = Box<dyn Iterator<Item = hound::Result<f32>>>;

impl Plan {
    pub fn speakers(&self) -> Result<&'static [&'static str]> {
        LAYOUTS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&self.layout))
            .map(|(_, channels)| *channels)
            .ok_or_else(|| format!("unknown downmix layout {}", self.layout).into())
    }
    fn matrix(&self, speakers: &[&str]) -> Result<Vec<[f64; 2]>> {
        let valid = |v: f32| (-45.0..=12.).contains(&v);
        if !valid(self.output) || self.trims.values().any(|t| !valid(t.level)) {
            return Err("downmix levels must be between -45 and +12 dB".into());
        }
        if let Some(name) = self.trims.keys().find(|s| !speakers.contains(&s.as_str())) {
            return Err(format!("{name} is not in {}", self.layout).into());
        }
        Ok(speakers
            .iter()
            .map(|&name| {
                let g = self
                    .trims
                    .get(name)
                    .copied()
                    .unwrap_or_default()
                    .scale(self.output);
                match name {
                    _ if speakers.len() == 2 => [g, 0.],
                    "C" | "S" | "LFE" => [g, g],
                    _ if name.starts_with('L') => [g, 0.],
                    _ => [0., g],
                }
            })
            .collect())
    }

    /// Print floating-point WAV to a new name only, preserving peaks above full scale.
    pub fn render(&self, base: &Path, dest: &Path, watch: &Watch) -> Result<Peaks> {
        let speakers = self.speakers()?;
        let matrix = self.matrix(speakers)?;
        let count = speakers.len();
        if self.files.len() != 1 && self.files.len() != count {
            return Err(format!("choose one interleaved file or {count} mono files").into());
        }
        if !dest
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        {
            return Err("choose a .wav output filename".into());
        }
        if dest.try_exists()? {
            return Err("choose a new output filename".into());
        }
        let width = count / self.files.len();
        let mut format = None;
        let mut streams = Vec::<Samples>::new();
        for path in &self.files {
            watch.go_on()?;
            let reader = open_audio(&base.join(path))?;
            let spec = reader.spec();
            // Read interleaved samples in file order. The explicit plan is
            // authoritative even for WAVEFORMATEXTENSIBLE speaker masks.
            match (spec.sample_format, spec.bits_per_sample) {
                (hound::SampleFormat::Float, 32) | (hound::SampleFormat::Int, 8 | 16 | 24 | 32) => {
                    ()
                }
                _ => return Err("expected 8/16/24/32-bit PCM or 32-bit float samples".into()),
            }
            let timing = (spec.sample_rate, reader.duration());
            if usize::from(spec.channels) != width
                || !(1..=1_920_000).contains(&timing.0)
                || timing.1 == 0
                || *format.get_or_insert(timing) != timing
            {
                return Err(format!(
                    "{} needs {width} channels, matching sample rate and frame count",
                    path.display()
                )
                .into());
            }
            match spec.sample_format {
                hound::SampleFormat::Float => streams.push(Box::new(reader.into_samples::<f32>())),
                hound::SampleFormat::Int => {
                    let scale = 2.0f32.powi(1 - i32::from(spec.bits_per_sample));
                    streams.push(Box::new(
                        reader
                            .into_samples::<i32>()
                            .map(move |n| n.map(|x| x as f32 * scale)),
                    ));
                }
            }
        }
        let (sample_rate, frames) = format.ok_or("missing input")?;
        let channels: u16 = if count == 2 { 1 } else { 2 };
        if u64::from(channels) * u64::from(frames) * 4 + 128 > u64::from(u32::MAX) {
            return Err("downmix exceeds WAV size limit".into());
        }
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let mut buffer = BufWriter::new(temp.as_file_mut());
        let mut writer = hound::WavWriter::new(
            &mut buffer,
            hound::WavSpec {
                channels,
                sample_rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        let mut inputs = vec![0f32; count];
        let mut output = vec![0f32; usize::from(channels)];
        for frame in 0..frames {
            if frame.is_multiple_of(4096) {
                watch.reach(frame as f32 / frames as f32)?;
            }
            let mut sum = [0f64; 2];
            for (index, weights) in matrix.iter().enumerate() {
                let x = streams[index / width]
                    .next()
                    .ok_or("short downmix input")??;
                if !x.is_finite() {
                    return Err("non-finite downmix input".into());
                }
                inputs[index] = inputs[index].max(x.abs());
                for (s, w) in sum.iter_mut().zip(weights) {
                    *s += f64::from(x) * w;
                }
            }
            for (peak, x) in output.iter_mut().zip(sum) {
                let value = x as f32;
                if !value.is_finite() {
                    return Err("downmix output overflow".into());
                }
                *peak = peak.max(value.abs());
                writer.write_sample(value)?;
            }
        }
        writer.finalize()?;
        buffer.flush()?;
        drop(buffer);
        temp.as_file().sync_all()?;
        watch.reach(1.)?;
        temp.persist_noclobber(dest)?;
        Ok(Peaks {
            frames,
            input: speakers.iter().map(|&s| s.to_owned()).zip(inputs).collect(),
            output,
        })
    }
}
