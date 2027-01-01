//! Native links connect two adjacent tempo events. BPM varies linearly
//! with musical position, so elapsed time is the integral of its reciprocal.
use super::{Clock, Result, Score};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Curve {
    pub tick: u64,
    pub base: u128,
    pub span: u64,
    first: u32,
    last: u32,
}
impl Curve {
    fn growth(self) -> f64 {
        (f64::from(self.first) - f64::from(self.last)) / f64::from(self.last)
    }
    /// Time in microseconds times PPQ, relative to the first event.
    pub fn time(self, ticks: f64) -> f64 {
        let k = self.growth();
        let span = self.span as f64;
        span * f64::from(self.first) * (k * (ticks / span)).ln_1p() / k
    }
    /// The inverse uses expm1 to retain precision for nearly level ramps.
    pub fn ticks(self, time: f64) -> f64 {
        let k = self.growth();
        let span = self.span as f64;
        let x = (time / span / f64::from(self.first) * k).exp_m1() / k;
        span * x.clamp(0., 1.)
    }
    pub fn micros(self, ticks: f64) -> f64 {
        f64::from(self.first) / (1. + self.growth() * (ticks / self.span as f64).clamp(0., 1.))
    }
}

impl Clock {
    /// Link validation includes silent maps when Manual Tempo is active.
    pub(crate) fn interpolate(&mut self) -> Result<()> {
        if self.links.is_empty() {
            return Ok(());
        }
        let mut links = self.links.iter().peekable();
        let mut residual = 0.;
        for i in 0..self.segments.len().saturating_sub(1) {
            let (tick, base, first) = self.segments[i];
            let (end, _, last) = self.segments[i + 1];
            let span = end - tick;
            let linked = links.next_if(|link| **link == [tick, end]).is_some();
            let elapsed = if linked && first != last {
                let curve = Curve {
                    tick,
                    base,
                    span,
                    first,
                    last,
                };
                let exact = curve.time(span as f64) + residual;
                residual = exact - exact.round();
                exact.round() as u128
            } else {
                u128::from(span) * u128::from(first)
            };
            self.segments[i + 1].1 = base + elapsed;
        }
        if links.next().is_some() {
            return Err("Continuous tempo needs two adjacent events for every interval. Replace the ramp with stepped events before moving its boundaries.".into());
        }
        Ok(())
    }
    pub(crate) fn curve(&self, i: usize) -> Option<Curve> {
        if self.links.is_empty() {
            return None;
        }
        let (tick, base, first) = self.segments[i];
        let &(end, _, last) = self.segments.get(i + 1)?;
        (first != last && self.links.binary_search(&[tick, end]).is_ok()).then_some(Curve {
            tick,
            base,
            span: end - tick,
            first,
            last,
        })
    }
}

impl Score {
    pub fn interpolates(&self) -> bool {
        self.clock.as_ref().is_some_and(|c| !c.links.is_empty())
    }

    /// Move a fractional number of ticks from the exact sample, including
    /// negative positions used to check earlier edits against the session.
    pub fn curve_reach(&self, frame: u64, many: u64, parts: u32, later: bool) -> Option<i128> {
        let clock = self.clock.as_ref()?;
        if parts == 0 || clock.links.is_empty() {
            return None;
        }
        let parts = u128::from(parts) << 20;
        let from = clock.place(frame, parts).ok()?;
        let by = i128::from(many) << 20;
        let to = if later {
            from.checked_add(by)?
        } else {
            from.checked_sub(by)?
        };
        if to < 0 {
            let micros = i128::from(clock.segments[0].2);
            let unit = i128::from(clock.ppq) * 1_000_000 * (parts as i128);
            let time = to.checked_mul(micros)?.checked_mul(clock.rate.into())?;
            return Some(i128::from(clock.start) + (time + unit / 2).div_euclid(unit));
        }
        clock.frame_at(to, parts).ok()?.map(i128::from)
    }
    pub fn changing_in(&self, frames: &std::ops::Range<u64>) -> bool {
        let Some(clock) = &self.clock else {
            return false;
        };
        let from = self.tick_at_frame(frames.start).unwrap_or(0);
        let first = clock.links.partition_point(|l| l[1] < from);
        clock.links[first..]
            .iter()
            .take_while(|l| clock.frame(l[0]).is_ok_and(|at| at < frames.end))
            .any(|l| {
                clock.frame(l[1]).is_ok_and(|at| at > frames.start)
                    && self.tempo_at_tick(l[0]) != self.tempo_at_tick(l[1])
            })
    }
}
