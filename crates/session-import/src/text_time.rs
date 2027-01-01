//! An export has one time scale across all tracks. Durations begin at zero,
//! including when a timecode position has a nonzero session origin.
use brotools_engine::{
    Result,
    timecode::{Rate, Timecode},
};
use serde::Serialize;

#[derive(Default)]
pub(super) struct Header<'a> {
    format: Option<&'a str>,
    rate: Option<&'a str>,
    start: Option<&'a str>,
}

impl<'a> Header<'a> {
    pub fn set(&mut self, key: &str, value: &'a str) -> Result<()> {
        let slot = match key {
            "TIME FORMAT" => &mut self.format,
            "TIMECODE FORMAT" => &mut self.rate,
            "SESSION START TIMECODE" => &mut self.start,
            _ => return Err("unknown time header".into()),
        };
        if slot.replace(value).is_some() {
            return Err(format!("ambiguous {key}").into());
        }
        Ok(())
    }

    pub fn scale(&self, first: &str, hz: u32) -> Result<Scale> {
        let format = match self.format {
            Some(s) => s.to_ascii_lowercase(),
            None if digits(first) => "samples".into(),
            None if first.matches([':', ';']).count() == 3 => "timecode".into(),
            None if first.contains(':') && first.contains('.') => "min:secs".into(),
            None => return Err("use integer samples, minutes:seconds or full timecode".into()),
        };
        match format.as_str() {
            "samples" => Ok(Scale::Samples),
            "min:secs" | "min:sec" | "minutes:seconds" => Ok(Scale::Minutes),
            "timecode" => {
                let value = self
                    .rate
                    .ok_or("timecode requires TIMECODE FORMAT")?
                    .to_ascii_lowercase();
                let (fps, suffix) = value.split_once(' ').unwrap_or((&value, ""));
                let name = match suffix.trim() {
                    "" | "frame" | "frames" | "fps" | "non-drop frame" | "non-drop" | "ndf" => {
                        fps.to_owned()
                    }
                    "drop" | "drop frame" | "df" => format!("{fps} drop"),
                    _ => return Err("unsupported TIMECODE FORMAT".into()),
                };
                let rate = Rate::try_from(name)?;
                let origin = self
                    .start
                    .ok_or("timecode requires SESSION START TIMECODE")?;
                let (start, part) = read_label(rate, origin)?;
                if part != 0 || rate.exact_sample(start, 0, hz).is_none() {
                    return Err(
                        "session start must be both a whole timecode frame and a whole sample"
                            .into(),
                    );
                }
                Ok(Scale::Timecode(Timecode { rate, start }))
            }
            _ => Err(format!("unsupported TIME FORMAT {format}").into()),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "format", content = "clock")]
pub(super) enum Scale {
    Samples,
    Minutes,
    Timecode(Timecode),
}
impl Scale {
    pub fn clock(self) -> Timecode {
        match self {
            Self::Timecode(code) => code,
            _ => Timecode::default(),
        }
    }
    pub fn samples(self, value: &str, hz: u32, duration: bool) -> Result<u64> {
        match self {
            Self::Samples if digits(value) => Ok(value.parse()?),
            Self::Samples => Err("expected integer samples".into()),
            Self::Minutes => elapsed(value, hz),
            Self::Timecode(code) => {
                let (frame, part) = read_label(code.rate, value)?;
                let at = code
                    .rate
                    .exact_sample(frame, part, hz)
                    .ok_or("timecode falls between samples")?;
                let origin = if duration { 0 } else { code.origin(hz) };
                at.checked_sub(origin)
                    .ok_or_else(|| "timecode precedes session start or crosses midnight".into())
            }
        }
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Minutes are unbounded. With a separate hour field, minutes are 00 through 59.
fn elapsed(value: &str, hz: u32) -> Result<u64> {
    let invalid = "expected M:SS.sss or H:MM:SS.sss";
    let (whole, frac) = value.split_once('.').ok_or(invalid)?;
    if frac.len() > 9 || !digits(frac) {
        return Err(invalid.into());
    }
    let (leading, seconds) = whole.rsplit_once(':').ok_or(invalid)?;
    let sexagesimal = |part: &str| -> Result<u128> {
        if part.len() != 2 || !digits(part) {
            return Err(invalid.into());
        }
        let n = part.parse()?;
        if n >= 60 {
            return Err(invalid.into());
        }
        Ok(n)
    };
    let (high, minutes) = match leading.split_once(':') {
        Some((h, m)) => (h, Some(sexagesimal(m)?)),
        None => (leading, None),
    };
    if !digits(high) {
        return Err(invalid.into());
    }
    let high = u128::from(high.parse::<u64>()?);
    let minutes = minutes.map_or(high, |m| high * 60 + m);
    let rate = u128::from(hz);
    let sub = frac.parse::<u128>()? * rate;
    let divisor = 10u128.pow(frac.len() as u32);
    if !sub.is_multiple_of(divisor) {
        return Err("elapsed time falls between samples".into());
    }
    let samples = (minutes * 60 + sexagesimal(seconds)?) * rate + sub / divisor;
    Ok(u64::try_from(samples)?)
}

/// A full label is mandatory. Its separators must agree with the declared rate.
fn read_label(rate: Rate, value: &str) -> Result<(u64, u8)> {
    let invalid = "invalid timecode label or frame separator";
    let (label, part) = match value.split_once('.') {
        Some((label, s)) if s.len() == 2 && digits(s) => (label, s.parse()?),
        Some(_) => return Err("expected hundredths of a frame".into()),
        None => (value, 0),
    };
    let frame = rate.read(label).ok_or(invalid)?;
    if rate.show(frame) != label {
        return Err(invalid.into());
    }
    Ok((frame, part))
}
