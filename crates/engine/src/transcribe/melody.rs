//! Monophonic pitch and level in ten millisecond steps. Audio is read in
//! short overlapping pages so a sustained note crosses page boundaries.
use super::{Found, Recorded, Result, Watch};
use std::ops::Range;

/// Compare a fixed span against delayed copies, choosing the first strong
/// minimum of the cumulative mean normalized squared difference. Interpolate
/// the lag between samples before rounding it to a semitone.
pub(crate) fn frequency(data: &[f32], rate: f32, low: f32) -> Option<f32> {
    let longest = (rate / low).ceil() as usize;
    let width = data.len().checked_sub(longest + 1)?;
    if width < longest {
        return None;
    }
    let mut sum = 0.;
    let (mut a, mut b) = (1., 1.);
    for delay in 1..=longest + 1 {
        let diff = data[..width]
            .iter()
            .zip(&data[delay..])
            .map(|(x, y)| (x - y) * (x - y))
            .sum::<f32>();
        sum += diff;
        let c = if sum > 0. {
            diff * delay as f32 / sum
        } else {
            1.
        };
        if b < 0.16 && b < a && b <= c && delay > 3 {
            let lag = (delay - 1) as f32 + 0.5 * (a - c) / (a + c - 2. * b);
            return Some(rate / lag);
        }
        (a, b) = (b, c);
    }
    None
}

fn key(data: &[f32], rate: f32) -> Option<u8> {
    let hz = frequency(data, rate, 55.)?;
    (54.5..=1650.)
        .contains(&hz)
        .then(|| (69. + 12. * (hz / 440.).log2()).round() as u8)
}

#[derive(Default)]
struct Voice {
    candidate: Option<u8>,
    since: u64,
    peak: f32,
}
impl Voice {
    /// Require at least 40 ms at the same pitch. A short uncertain transition
    /// between two runs of the same note does not retrigger the instrument.
    fn hear(
        &mut self,
        at: Range<u64>,
        pitch: Option<u8>,
        level: f32,
        rate: u64,
        notes: &mut Vec<Found>,
    ) {
        if self.candidate != pitch {
            self.candidate = pitch;
            self.since = at.start;
            self.peak = 0.;
        }
        let Some(key) = pitch else { return };
        self.peak = self.peak.max(level);
        if at.end - self.since < rate * 4 / 100 {
            return;
        }
        if let Some(last) = notes.last_mut()
            && last.key == key
            && self.since <= last.end + rate / 50
        {
            last.end = at.end;
            last.level = last.level.max(self.peak);
        } else {
            notes.push(Found {
                start: self.since,
                end: at.end,
                key,
                level: self.peak,
            });
        }
    }
}

pub(super) fn detect(
    sources: &[Recorded],
    range: Range<u64>,
    rate: u32,
    watch: &Watch,
) -> Result<Vec<Found>> {
    let step = (rate / 8000).max(1) as usize;
    let reduced = rate as f32 / step as f32;
    let rate = u64::from(rate);
    let hop = rate / 100;
    let mut first = range.start;
    let mut voice = Voice::default();
    let mut notes = Vec::new();
    while first < range.end {
        watch.go_on()?;
        let end = (first + 200 * hop).min(range.end);
        let from = first.saturating_sub(3 * hop).max(range.start);
        let to = (end + 3 * hop).min(range.end);
        let mut channels = Vec::new();
        for source in sources {
            let frames = source.audio.part(from as usize..to as usize)?;
            let side = source.side.unwrap_or(0);
            // Average before reducing the rate. Keep sides separate so opposite
            // polarities cannot cancel the melody.
            let data = frames
                .chunks_exact(step)
                .map(|x| x.iter().map(|f| f[side]).sum::<f32>() / step as f32);
            channels.push(data.collect::<Vec<_>>());
        }
        for at in (first..end).step_by(hop as usize) {
            watch.go_on()?;
            let index = |n: u64| (n.saturating_sub(from) as usize) / step;
            let stop = (at + hop).min(end);
            let loudest = channels
                .iter()
                .map(|data| {
                    let here = &data[index(at)..index(stop)];
                    let power = here.iter().map(|x| x * x).sum::<f32>() / here.len().max(1) as f32;
                    (power, data)
                })
                .max_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((power, data)) = loudest {
                let width = ((reduced * 0.05) as usize).min(data.len());
                let left = index(at.saturating_sub(2 * hop)).min(data.len() - width);
                let pitch = if power > 0.000004 {
                    key(&data[left..left + width], reduced)
                } else {
                    None
                };
                voice.hear(
                    at..stop,
                    pitch,
                    power.sqrt() * std::f32::consts::SQRT_2,
                    rate,
                    &mut notes,
                );
            }
        }
        super::limit(notes.len())?;
        first = end;
    }
    Ok(notes)
}
