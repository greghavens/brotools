//! Timecode: frame rates, drop frame counting and where a session starts.
use crate::{Result, Session};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Frames in a second as they are numbered, whether they run at 1000/1001 of
/// that speed, and whether numbers are skipped to keep up with the clock.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub struct Rate {
    count: u32,
    pulled: bool,
    drop: bool,
}

const fn rate(count: u32, pulled: bool, drop: bool) -> Rate {
    Rate {
        count,
        pulled,
        drop,
    }
}

impl Default for Rate {
    fn default() -> Self {
        rate(30, false, false)
    }
}

impl Rate {
    pub const ALL: [(Self, &str); 19] = [
        (rate(24, true, false), "23.976"),
        (rate(24, false, false), "24"),
        (rate(25, false, false), "25"),
        (rate(30, true, false), "29.97"),
        (rate(30, true, true), "29.97 drop"),
        (rate(30, false, false), "30"),
        (rate(30, false, true), "30 drop"),
        (rate(48, true, false), "47.952"),
        (rate(48, false, false), "48"),
        (rate(50, false, false), "50"),
        (rate(60, true, false), "59.94"),
        (rate(60, true, true), "59.94 drop"),
        (rate(60, false, false), "60"),
        (rate(60, false, true), "60 drop"),
        (rate(100, false, false), "100"),
        (rate(120, true, false), "119.88"),
        (rate(120, true, true), "119.88 drop"),
        (rate(120, false, false), "120"),
        (rate(120, false, true), "120 drop"),
    ];

    pub fn name(self) -> &'static str {
        let known = Self::ALL.iter().find(|(r, _)| *r == self);
        known.map_or("", |(_, name)| name)
    }

    pub fn drops(self) -> bool {
        self.drop
    }

    /// Frames numbered in a second.
    pub fn count(self) -> u32 {
        self.count
    }

    /// Numbers skipped at the start of every minute but each tenth.
    fn skipped(self) -> u64 {
        if self.drop {
            u64::from(self.count / 15)
        } else {
            0
        }
    }

    /// Frames from midnight to midnight.
    pub fn day(self) -> u64 {
        144 * self.ten_minutes()
    }

    fn ten_minutes(self) -> u64 {
        u64::from(self.count) * 600 - 9 * self.skipped()
    }

    /// Frames in a sample, as a fraction.
    fn ratio(self, hz: u32) -> (u128, u128) {
        let (up, down) = if self.pulled { (1000, 1001) } else { (1, 1) };
        (u128::from(self.count) * up, u128::from(hz.max(1)) * down)
    }

    /// The frame that is showing at a sample.
    pub fn frame_at(self, sample: u64, hz: u32) -> u64 {
        let (up, down) = self.ratio(hz);
        u64::try_from(u128::from(sample) * up / down).unwrap_or(u64::MAX)
    }

    /// The first sample at which a frame shows.
    pub fn sample_of(self, frame: u64, hz: u32) -> u64 {
        let (up, down) = self.ratio(hz);
        u64::try_from((u128::from(frame) * down).div_ceil(up)).unwrap_or(u64::MAX)
    }

    /// Convert a frame and its hundredths only when the boundary is on a sample.
    pub fn exact_sample(self, frame: u64, hundredths: u8, hz: u32) -> Option<u64> {
        if hz == 0 || hundredths >= 100 {
            return None;
        }
        let (up, down) = self.ratio(hz);
        let numerator = (u128::from(frame) * 100 + u128::from(hundredths)) * down;
        let denominator = up * 100;
        if !numerator.is_multiple_of(denominator) {
            return None;
        }
        u64::try_from(numerator / denominator).ok()
    }

    /// Hours, minutes, seconds and frames. It starts over at midnight.
    pub fn label(self, frame: u64) -> [u32; 4] {
        let frame = frame % self.day();
        let skipped = self.skipped();
        let count = u64::from(self.count);
        let (tens, rest) = (frame / self.ten_minutes(), frame % self.ten_minutes());
        // The first of ten minutes is whole, and the others are shorter.
        let minutes = rest.saturating_sub(skipped) / (count * 60 - skipped);
        let n = frame + skipped * (9 * tens + minutes);
        [
            n / (count * 3600),
            n / (count * 60) % 60,
            n / count % 60,
            n % count,
        ]
        .map(|v| v as u32)
    }

    /// The frame with this number, unless there is none.
    pub fn frame(self, [h, m, s, f]: [u32; 4]) -> Option<u64> {
        let skipped = self.skipped();
        if h > 23
            || m > 59
            || s > 59
            || f >= self.count
            || (s == 0 && !m.is_multiple_of(10) && u64::from(f) < skipped)
        {
            return None;
        }
        let minutes = u64::from(h) * 60 + u64::from(m);
        let whole = (minutes * 60 + u64::from(s)) * u64::from(self.count) + u64::from(f);
        Some(whole - skipped * (minutes - minutes / 10))
    }

    /// The second that a frame is numbered in, counted from the first midnight.
    pub fn second(self, frame: u64) -> u64 {
        let [h, m, s, _] = self.label(frame).map(u64::from);
        frame / self.day() * 86_400 + h * 3600 + m * 60 + s
    }

    /// The first frame that is numbered in a second.
    pub fn second_starts(self, second: u64) -> Option<u64> {
        let label = |f| [second / 3600 % 24, second / 60 % 60, second % 60, f].map(|v| v as u32);
        let count = u64::from(self.count);
        let frame = (0..count).find_map(|f| self.frame(label(f)))?;
        (second / 86_400)
            .checked_mul(self.day())?
            .checked_add(frame)
    }

    /// Drop frame rates are written with a semicolon ahead of the frames.
    pub fn show(self, frame: u64) -> String {
        let [h, m, s, f] = self.label(frame);
        let mark = if self.drop { ';' } else { ':' };
        let wide = if self.count > 100 { 3 } else { 2 };
        format!("{h:02}:{m:02}:{s:02}{mark}{f:0wide$}")
    }

    /// Reads what `show` writes. Leading fields may be left out.
    pub fn read(self, text: &str) -> Option<u64> {
        let mut label = [0; 4];
        let parts = text.trim().split([':', ';', '.']).collect::<Vec<_>>();
        let skip = label.len().checked_sub(parts.len())?;
        for (to, part) in label[skip..].iter_mut().zip(parts) {
            let part = part.trim();
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *to = part.parse().ok()?;
        }
        self.frame(label)
    }
}

impl TryFrom<String> for Rate {
    type Error = String;
    fn try_from(name: String) -> std::result::Result<Self, String> {
        let known = Self::ALL.iter().find(|(_, n)| *n == name);
        known
            .map(|(rate, _)| *rate)
            .ok_or_else(|| format!("unknown timecode rate {name}"))
    }
}

impl From<Rate> for String {
    fn from(rate: Rate) -> Self {
        rate.name().into()
    }
}

/// The 35 mm four-perforation counter counts 16 frames per foot. The
/// offset is the signed position of sample zero, in film frames. Neither
/// this offset nor the projector rate changes the session timecode.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Film {
    pub rate: Rate,
    pub offset: i64,
}

impl Default for Film {
    fn default() -> Self {
        Self {
            rate: rate(24, false, false),
            offset: 0,
        }
    }
}

impl Film {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// The film frame visible here, possibly before the reel zero.
    pub fn at(self, sample: u64, hz: u32) -> i128 {
        i128::from(self.rate.frame_at(sample, hz)) + i128::from(self.offset)
    }

    pub fn spot(self, frame: i128, hz: u32) -> Option<u64> {
        let n = u64::try_from(frame.checked_sub(i128::from(self.offset))?).ok()?;
        let sample = self.rate.sample_of(n, hz);
        (self.rate.frame_at(sample, hz) == n).then_some(sample)
    }

    /// Reach a whole number of film frames away, keeping the position
    /// within the frame. Reel zero has no bearing on a length.
    pub fn step(self, sample: u64, by: i64, hz: u32) -> Option<u64> {
        let target = self.rate.frame_at(sample, hz).checked_add_signed(by)?;
        let next = Timecode {
            rate: self.rate,
            start: 0,
        }
        .step(sample, by, hz)?;
        (self.rate.frame_at(next, hz) == target).then_some(next)
    }

    /// Snap a position for the redefine dialog, breaking ties forward.
    pub fn nearest(self, sample: u64, hz: u32) -> u64 {
        let n = self.rate.frame_at(sample, hz);
        let from = self.rate.sample_of(n, hz);
        let to = self.rate.sample_of(n.saturating_add(1), hz);
        if self.rate.frame_at(to, hz) == n
            || sample.saturating_sub(from) < to.saturating_sub(sample)
        {
            from
        } else {
            to
        }
    }

    pub fn redefined(self, sample: u64, hz: u32, desired: i128) -> Option<Self> {
        let frame = self.rate.frame_at(self.nearest(sample, hz), hz);
        let offset = i64::try_from(desired.checked_sub(i128::from(frame))?).ok()?;
        Some(Self { offset, ..self })
    }

    pub fn label(frame: i128) -> String {
        let sign = if frame < 0 { "-" } else { "" };
        let n = frame.unsigned_abs();
        format!("{sign}{}+{:02}", n / 16, n % 16)
    }

    /// A sign applies to the entire length, including the frames.
    pub fn read(text: &str) -> Option<i128> {
        let text = text.trim();
        let negative = text.starts_with('-');
        let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
        let (feet, frames) = digits.split_once('+').unwrap_or((digits, "0"));
        let number = |part: &str| {
            let part = part.trim();
            if !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u64>().ok()
        };
        let feet = i128::from(number(feet)?);
        let frames = number(frames)?;
        if frames >= 16 {
            return None;
        }
        let value = feet * 16 + i128::from(frames);
        Some(if negative { -value } else { value })
    }
}

/// How a session counts frames.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Timecode {
    pub rate: Rate,
    /// The frame at the start of the timeline, counted from midnight.
    #[serde(default)]
    pub start: u64,
}

impl Timecode {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<()> {
        if self.start >= self.rate.day() {
            return Err("the session starts after the last timecode of the day".into());
        }
        Ok(())
    }

    /// Where the timeline starts, in samples from midnight. Everything counts
    /// from midnight, so that rounding never depends on the start.
    pub fn origin(&self, hz: u32) -> u64 {
        self.rate.sample_of(self.start, hz)
    }

    /// The frame at a place of the timeline, counted from midnight.
    pub fn at(&self, sample: u64, hz: u32) -> u64 {
        self.rate
            .frame_at(self.origin(hz).saturating_add(sample), hz)
    }

    /// Where such a frame begins, unless that is ahead of the timeline.
    pub fn spot(&self, frame: u64, hz: u32) -> Option<u64> {
        self.rate.sample_of(frame, hz).checked_sub(self.origin(hz))
    }

    /// This many frames on or back, at the same place inside the frame.
    pub fn step(&self, sample: u64, by: i64, hz: u32) -> Option<u64> {
        u64::try_from(self.reach(sample, by, hz)?).ok()
    }
    /// The same, also ahead of the timeline, but not of midnight.
    pub fn reach(&self, sample: u64, by: i64, hz: u32) -> Option<i128> {
        let from = self.at(sample, hz);
        let to = from.checked_add_signed(by)?;
        let place = self.origin(hz).checked_add(sample)?;
        let inside = place - self.rate.sample_of(from, hz);
        // Frames can differ by a sample.
        let last = self.rate.sample_of(to.checked_add(1)?, hz) - 1;
        let place = self.rate.sample_of(to, hz).checked_add(inside)?.min(last);
        Some(i128::from(place) - i128::from(self.origin(hz)))
    }

    /// The time of day at a place of the timeline, as recordings keep it.
    /// Beyond the first day it would point to an earlier place, so there is none.
    pub fn stamp(&self, sample: u64, hz: u32) -> Option<u64> {
        let day = crate::day(hz);
        let sample = Some(sample).filter(|s| *s < day)?;
        Some((self.origin(hz) + sample) % day)
    }

    /// Where a time of day falls on the timeline.
    pub fn place(&self, stamp: u64, hz: u32) -> Result<u64> {
        let origin = self.origin(hz);
        let day = crate::day(hz);
        let after = stamp.checked_sub(origin).or_else(|| {
            // Past midnight, unless it is nearer to the time before the start.
            let next = (stamp + day).checked_sub(origin)?;
            (next < day / 2).then_some(next)
        });
        after.ok_or_else(|| {
            let start = self.rate.show(self.start);
            format!("recorded before the session starts at {start}").into()
        })
    }

    pub fn show(&self, sample: u64, hz: u32) -> String {
        self.rate.show(self.at(sample, hz))
    }

    /// Where a timecode falls on the timeline. One ahead of the start is
    /// after midnight, if the session starts late in the day.
    pub fn sample(&self, text: &str, hz: u32) -> Option<u64> {
        let frame = self.rate.read(text)?;
        let next = if frame < self.start {
            self.rate.day()
        } else {
            0
        };
        self.spot(frame + next, hz)
    }

    /// The same start time at another rate, as near as its numbers allow.
    pub fn at_rate(&self, rate: Rate) -> Self {
        let [h, m, s, f] = self.rate.label(self.start);
        let f = (f * rate.count / self.rate.count).min(rate.count - 1);
        // A skipped number gives way to the first one that exists.
        let start = (f..rate.count).find_map(|f| rate.frame([h, m, s, f]));
        Self {
            rate,
            start: start.unwrap_or(0),
        }
    }
}

impl Session {
    /// Count from another start. Everything stays where it is on the timeline,
    /// or keeps its timecode, which takes a start that is not later.
    pub fn set_timecode(&mut self, to: Timecode, keep: bool) -> Result<u64> {
        to.validate()?;
        let mut by = 0;
        if keep {
            if to.rate != self.timecode.rate {
                return Err("change the rate and the start one after the other".into());
            }
            let hz = self.sample_rate;
            let added = self.timecode.origin(hz).checked_sub(to.origin(hz));
            by = added.ok_or("a later start leaves no room for the clips")?;
            self.delay_all(by)?;
        }
        self.timecode = to;
        Ok(by)
    }
    /// Move all there is on the timeline later. Nothing changes its place among
    /// the rest, so locked clips and frozen audio come along.
    fn delay_all(&mut self, by: u64) -> Result<()> {
        // Notes follow the bars. Those of a session with a tempo map of its own
        // move with its first bar, and others count from the start.
        let own = |e: &crate::midi::Event| e.meta.is_none() || e.tick > 0 && e.meta != Some(0x2f);
        let mut all = self.tracks.iter().filter_map(|t| t.midi.as_ref());
        if by > 0 && self.song.is_none() && all.any(|m| m.events.iter().any(own)) {
            return Err(
                "notes and tempo changes follow the bars and cannot keep their \
                        timecode. Maintain the relative position instead."
                    .into(),
            );
        }
        let mut next = self.clone();
        let late = |at: &mut u64| -> Result<()> {
            *at = at.checked_add(by).ok_or("the session would be too long")?;
            Ok(())
        };
        // Moved audio is another freeze, or the guard of frozen tracks would
        // take it for an edit. Sides of one freeze stay together.
        let fresh = self.free_stamp()?;
        let mut stamps = std::collections::BTreeMap::new();
        for track in &mut next.tracks {
            if let Some(frozen) = &mut track.frozen {
                let count = stamps.len() as u64;
                let stamp = fresh.checked_add(count).ok_or("freeze limit")?;
                frozen.made = *stamps.entry(frozen.made).or_insert(stamp);
            }
            for point in Arc::make_mut(&mut track.gain_points) {
                late(&mut point.frame)?;
            }
            for point in Arc::make_mut(&mut track.mute_points) {
                late(&mut point.frame)?;
            }
            for point in Arc::make_mut(&mut track.pan_points) {
                late(&mut point.frame)?;
            }
            for send in &mut track.routing.sends {
                for point in Arc::make_mut(&mut send.gain_points) {
                    late(&mut point.frame)?;
                }
                for point in Arc::make_mut(&mut send.mute_points) {
                    late(&mut point.frame)?;
                }
                for point in Arc::make_mut(&mut send.pan_points) {
                    late(&mut point.frame)?;
                }
            }
            let places = track.routing.sends.iter_mut().map(|s| &mut s.surround);
            let places = places.chain([&mut track.props.surround]).flatten();
            let places = places.filter(|s| s.is_ridden());
            let places = places.flat_map(|s| s.every_line());
            let moves = track.inserts.iter_mut().flat_map(|i| i.moves.values_mut());
            for point in moves.chain(places).flat_map(Arc::make_mut) {
                late(&mut point.frame)?;
            }
            let frozen = track.frozen.iter_mut().flat_map(|f| f.every_mut());
            for clip in track.clips.iter_mut().chain(frozen) {
                late(&mut clip.start)?;
                let end = clip.start.checked_add(clip.frames);
                end.ok_or("the session would be too long")?;
            }
        }
        if let Some(song) = next.song.as_mut().map(std::sync::Arc::make_mut) {
            late(&mut song.start)?;
        }
        for spot in next.locations.iter_mut().filter(|l| !l.general.timeless) {
            late(&mut spot.start)?;
            spot.end.as_mut().map_or(Ok(()), late)?;
        }
        next.minimum_frames.as_mut().map_or(Ok(()), late)?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Rate {
        Rate::try_from(name.to_string()).unwrap()
    }

    #[test]
    fn every_frame_of_a_day_has_its_own_number() {
        for (rate, name) in Rate::ALL {
            let mut last = None;
            // Every frame of eleven minutes, then a spread over the day.
            let hour = rate.day() / 24;
            let near = hour * 11 / 60;
            for n in (0..near).chain((0..rate.day()).step_by(997)) {
                let label = rate.label(n);
                assert_eq!(rate.frame(label), Some(n), "{name} {label:?}");
                assert_eq!(rate.read(&rate.show(n)), Some(n), "{name}");
                if n > 0 {
                    assert!(last < Some(label), "{name} {label:?}");
                }
                last = Some(label);
            }
            assert_eq!(rate.label(rate.day()), [0; 4], "{name}");
            assert_eq!(rate.label(hour), [1, 0, 0, 0], "{name}");
        }
    }

    #[test]
    fn drop_frame_skips_numbers_but_not_each_tenth_minute() {
        let rate = named("29.97 drop");
        assert_eq!(rate.show(1799), "00:00:59;29");
        assert_eq!(rate.show(1800), "00:01:00;02");
        assert_eq!(rate.show(17_982), "00:10:00;00");
        assert_eq!(rate.read("00:01:00;01"), None);
        assert_eq!(rate.day(), 2_589_408);
        assert_eq!(named("59.94 drop").show(3600), "00:01:00;04");
        assert_eq!(named("119.88 drop").show(7200), "00:01:00;008");
        assert_eq!(named("29.97").show(1800), "00:01:00:00");
    }

    #[test]
    fn samples_and_frames_agree() {
        for (rate, name) in Rate::ALL {
            for hz in [44_100, 48_000, 88_200, 96_000, 192_000] {
                for n in (0..5000).chain((0..rate.day()).step_by(99_991)) {
                    let at = rate.sample_of(n, hz);
                    assert_eq!(rate.frame_at(at, hz), n, "{name} {hz}");
                    if at > 0 {
                        assert_eq!(rate.frame_at(at - 1, hz), n - 1, "{name} {hz}");
                    }
                }
            }
        }
        // A thousand seconds of pulled down numbers last 1001 seconds.
        assert_eq!(named("23.976").sample_of(24_000, 48_000), 1001 * 48_000);
        // Drop frame keeps to the clock within two frames an hour.
        let hour = named("29.97 drop").sample_of(107_892, 48_000);
        assert!(hour.abs_diff(3600 * 48_000) < 3200, "{hour}");
    }

    #[test]
    fn a_session_counts_from_its_start() {
        let rate = named("25");
        let start = rate.read("23:59:59:00").unwrap();
        let code = Timecode { rate, start };
        code.validate().unwrap();
        assert_eq!(code.show(0, 48_000), "23:59:59:00");
        assert_eq!(code.show(48_000, 48_000), "00:00:00:00");
        assert_eq!(code.sample("00:00:01:00", 48_000), Some(96_000));
        for bad in ["", "x", "1:2:3:4:5", "+1", "00:00:00:25", "24:00:00:00"] {
            assert_eq!(code.sample(bad, 48_000), None, "{bad}");
        }
        assert_eq!(rate.read("10:5"), Some(255));
        let start = rate.day();
        assert!(Timecode { rate, start }.validate().is_err());
    }

    #[test]
    fn a_start_keeps_its_number_at_another_rate() {
        let rate = named("30");
        let start = rate.read("01:01:00:00").unwrap();
        let code = Timecode { rate, start };
        for (to, name) in Rate::ALL {
            let new = code.at_rate(to);
            new.validate().unwrap();
            let want = if to.drops() { to.count() / 15 } else { 0 };
            assert_eq!(to.label(new.start), [1, 1, 0, want], "{name}");
        }
    }

    #[test]
    fn an_earlier_start_can_keep_every_timecode() {
        let text = r#"{"version":1,"sample_rate":48000,"minimum_frames":900,
            "locations":[{"number":1,"name":"A","start":5,"end":9}],
            "timecode":{"rate":"25","start":90000},
            "tracks":[{"name":"T","gain":1,"balance":0,"mute":false,
                "gain_points":[{"frame":0,"gain":1},{"frame":7,"gain":0.5}],
                "clips":[{"media":"a.wav","start":100,"offset":0,"frames":10,"gain":1,
                    "props":{"lock":{"time":true}}}],
                "frozen":{"made":3,"inserts":0,"clips":[{"media":"f.wav","start":0,
                    "offset":0,"frames":10,"gain":1}]}}]}"#;
        let old: Session = serde_json::from_str(text).unwrap();
        let (rate, hz) = (old.timecode.rate, 48_000);
        let to = |start| Timecode { rate, start };
        let mut doc = old.clone();
        // One minute earlier.
        assert_eq!(doc.set_timecode(to(88_500), true).unwrap(), 60 * 48_000);
        let (a, b) = (&old.tracks[0], &doc.tracks[0]);
        for (a, b) in [
            (a.clips[0].start, b.clips[0].start),
            (a.gain_points[1].frame, b.gain_points[1].frame),
            (old.locations[0].start, doc.locations[0].start),
            (old.locations[0].end.unwrap(), doc.locations[0].end.unwrap()),
        ] {
            assert_eq!(old.timecode.show(a, hz), doc.timecode.show(b, hz));
            assert_eq!(b, a + 60 * 48_000);
        }
        assert_eq!(doc.minimum_frames, Some(900 + 60 * 48_000));
        let frozen = b.frozen.as_ref().unwrap();
        assert_eq!(frozen.clips[0].start, 60 * 48_000);
        old.check_frozen(&doc).unwrap();
        doc.check_frozen(&old).unwrap();

        let mut doc = old.clone();
        assert_eq!(doc.set_timecode(to(88_500), false).unwrap(), 0);
        assert_eq!(doc.tracks, old.tracks);
        assert_eq!(doc.timecode, to(88_500));
        // Without room for the clips nothing changes at all.
        let mut doc = old.clone();
        assert!(doc.set_timecode(to(90_001), true).is_err());
        doc.minimum_frames = Some(u64::MAX);
        let full = doc.clone();
        assert!(doc.set_timecode(to(0), true).is_err());
        assert_eq!(doc, full);
    }

    #[test]
    fn everything_keeps_its_timecode_however_often_the_start_moves() {
        let hz = 48_000;
        for (rate, name) in Rate::ALL {
            let mut old =
                serde_json::from_str::<Session>(r#"{"version":1,"sample_rate":48000,"tracks":[]}"#)
                    .unwrap();
            let start = rate.day() / 2 + 1;
            old.timecode = Timecode { rate, start };
            // On, just ahead of and just behind the edge of a frame.
            let edge = old.timecode.spot(start + 1, hz).unwrap();
            let spots = [edge - 1, edge, edge + 1];
            for spot in spots {
                let mut doc = old.clone();
                doc.minimum_frames = Some(spot);
                let shown = doc.timecode.show(spot, hz);
                for n in [1, 2, 5, 1000, start - 9, start] {
                    let start = start - n;
                    doc.set_timecode(Timecode { rate, start }, true).unwrap();
                    let now = doc.minimum_frames.unwrap();
                    assert_eq!(doc.timecode.show(now, hz), shown, "{name} {n}");
                }
            }
        }
    }

    #[test]
    fn steps_go_from_frame_to_frame() {
        for (rate, name) in Rate::ALL {
            for start in [0, 7] {
                let code = Timecode { rate, start };
                for from in [0, 3204, 4805, 4806, 100_001] {
                    for by in [1, 2, 30, 1801] {
                        let to = code.step(from, by, 48_000).unwrap();
                        let (a, b) = (code.at(from, 48_000), code.at(to, 48_000));
                        assert_eq!(b - a, by as u64, "{name} {from} {by}");
                        let back = code.step(to, -by, 48_000).unwrap();
                        assert!(back.abs_diff(from) <= 1, "{name} {from} {back}");
                    }
                    assert_eq!(code.step(from, -9_999_999, 48_000), None);
                }
            }
        }
        let code = Timecode {
            rate: named("29.97"),
            start: 0,
        };
        assert_eq!(code.step(3204, 1, 48_000), Some(4805));
    }

    #[test]
    fn recordings_keep_the_time_of_day() {
        let rate = named("30");
        let hour = |h: u64| Timecode {
            rate,
            start: h * 108_000,
        };
        assert_eq!(hour(1).place(172_800_000, 48_000).unwrap(), 0);
        assert!(hour(1).place(172_799_999, 48_000).is_err());
        for (code, at) in [(hour(0), 5), (hour(1), 5), (hour(23), 2 * 172_800_000)] {
            let stamp = code.stamp(at, 48_000).unwrap();
            assert!(stamp < crate::day(48_000));
            assert_eq!(code.place(stamp, 48_000).unwrap(), at);
        }
        assert_eq!(hour(23).stamp(172_800_000, 48_000), Some(0));
        // A day of these frames is longer than a day of the clock.
        let rate = named("29.97");
        let late = Timecode {
            rate,
            start: rate.day() - 1,
        };
        assert!(late.origin(48_000) > crate::day(48_000));
        for at in [0, 5, crate::day(48_000) - 1] {
            assert!(late.stamp(at, 48_000).unwrap() < crate::day(48_000));
        }
        assert_eq!(
            late.place(late.stamp(5, 48_000).unwrap(), 48_000).unwrap(),
            5
        );
        for at in [crate::day(48_000), u64::MAX] {
            assert_eq!(hour(0).stamp(at, 48_000), None);
            assert_eq!(hour(23).stamp(at, 48_000), None);
        }
    }

    #[test]
    fn the_grid_holds_whole_frames() {
        use crate::midi::{Grid, Score};
        let score = Score::default();
        for (rate, name) in Rate::ALL {
            for start in [0, 15, rate.day() - 40] {
                let code = Timecode { rate, start };
                for at in [48_000, 48_801, 60 * 48_000, 7_654_321] {
                    let to = score.snap(at, 48_000, Grid::Frame(code));
                    assert_eq!(code.spot(code.at(to, 48_000), 48_000), Some(to), "{name}");
                    assert!(to.abs_diff(at) <= 1002, "{name} {at} {to}");

                    let to = score.snap(at, 48_000, Grid::Second(code));
                    let [_, m, s, f] = rate.label(code.at(to, 48_000));
                    let skips = rate.drops() && s == 0 && m % 10 != 0;
                    let first = if skips { rate.count() / 15 } else { 0 };
                    assert_eq!(f, first, "{name} {at}");
                    assert_eq!(code.spot(code.at(to, 48_000), 48_000), Some(to), "{name}");
                    assert!(to.abs_diff(at) <= 24_050, "{name} {at} {to}");
                }
            }
        }
        let start = 15;
        let code = Timecode {
            rate: named("30"),
            start,
        };
        // The first whole second is half a second in, and none is before it.
        assert_eq!(score.snap(0, 48_000, Grid::Second(code)), 24_000);
        let code = Timecode {
            rate: named("29.97 drop"),
            start: 0,
        };
        let to = score.snap(61 * 48_048, 48_000, Grid::Second(code));
        assert_eq!(code.show(to, 48_000), "00:01:01;00");
    }

    #[test]
    fn feet_redefine_a_reel_without_changing_its_pace() {
        let film = Film::default();
        assert_eq!(film.step(0, i64::MAX, 48000), None);
        assert_eq!(film.nearest(u64::MAX, 48000), u64::MAX / 2000 * 2000);
        assert_eq!(film.at(31999, 48000), 15);
        assert_eq!(film.at(32000, 48000), 16);
        assert_eq!(film.nearest(32999, 48000), 32000);
        let shifted = film.redefined(33000, 48000, 0).unwrap();
        assert_eq!(shifted.offset, -17);
        assert_eq!(Film::label(shifted.at(0, 48000)), "-1+01");
        assert_eq!(shifted.spot(-18, 48000), None);
        assert_eq!(shifted.spot(-1, 48000), Some(32000));
        assert_eq!(shifted.step(32117, 1, 48000), Some(34117));
        assert_eq!(Film::read(" +2+03 "), Some(35));
        assert_eq!(Film::read("-0+01"), Some(-1));
        for bad in [
            "",
            "-",
            "1+16",
            "1+-1",
            "2++2",
            "2+3+4",
            "0+",
            "1000000000000000000000",
        ] {
            assert_eq!(Film::read(bad), None, "{bad}");
        }
        for (rate, _) in Rate::ALL.into_iter().filter(|(r, _)| !r.drops()) {
            let film = Film { rate, offset: -140 };
            for hz in [44100, 48000, 192000] {
                for sample in [0, 1, 1000, 40829, 123456789, u64::MAX] {
                    let pos = film.at(sample, hz);
                    assert_eq!(Film::read(&Film::label(pos)), Some(pos));
                    let here = film.spot(pos, hz).unwrap();
                    assert!(here <= sample);
                    assert_eq!(film.at(here, hz), pos);
                }
            }
        }
    }

    #[test]
    fn rates_are_stored_by_name() {
        for (rate, name) in Rate::ALL {
            let code = Timecode { rate, start: 7 };
            let text = serde_json::to_string(&code).unwrap();
            assert!(text.contains(&format!("\"{name}\"")), "{text}");
            assert_eq!(serde_json::from_str::<Timecode>(&text).unwrap(), code);
        }
        assert!(serde_json::from_str::<Timecode>("{\"rate\":\"31\"}").is_err());
    }
}
