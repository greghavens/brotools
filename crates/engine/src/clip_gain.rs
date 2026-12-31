//! The commands of clip gain. In here a line holds the whole gain of its clip, so that a
//! part of it can be changed. Points count frames of the recording.
use super::*;
use std::ops::Range;

/// The clip gain that Bypass has taken out of force.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bypassed {
    pub gain: f32,
    #[serde(default, skip_serializing_if = "<[GainPoint]>::is_empty")]
    pub line: Arc<[GainPoint]>,
}
/// Clip gain on the clipboard, counted from where it was copied.
#[derive(Clone, Debug, PartialEq)]
pub struct CopiedGain {
    points: Vec<GainPoint>,
    frames: u64,
}
/// How much louder a track can be made.
const TOP: f32 = automation::MAX_GAIN;

/// The level at a frame, and whether it holds there until the next point.
fn value(points: &[GainPoint], frame: u64) -> (f32, bool) {
    let next = points.partition_point(|p| p.frame <= frame);
    let behind = next.checked_sub(1).map(|n| points[n]);
    match (behind, points.get(next)) {
        (None, None) => (1., false),
        (Some(a), None) => (a.gain, a.step),
        (None, Some(b)) => (b.gain, false),
        (Some(a), Some(_)) if a.step => (a.gain, true),
        (Some(a), Some(b)) => {
            let part = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
            (a.gain + (b.gain - a.gain) * part as f32, false)
        }
    }
}
fn at(points: &[GainPoint], frame: u64) -> GainPoint {
    let (gain, step) = value(points, frame);
    GainPoint { frame, gain, step }
}
/// What there is in a part, with a point at both ends of it.
fn within(points: &[GainPoint], part: &Range<u64>) -> Vec<GainPoint> {
    let last = part.end.saturating_sub(1).max(part.start);
    let own = points
        .iter()
        .filter(|p| part.start < p.frame && p.frame < last);
    let mut out = vec![at(points, part.start)];
    out.extend(own);
    out.extend((last > part.start).then(|| at(points, last)));
    out
}
/// Puts new points into a part. Everything around it stays what it was.
fn rewrite(points: &[GainPoint], part: &Range<u64>, new: Vec<GainPoint>) -> Vec<GainPoint> {
    let before = part.start.checked_sub(1);
    let mut out = points
        .iter()
        .filter(|p| before.is_some_and(|b| p.frame < b))
        .copied()
        .collect::<Vec<_>>();
    out.extend(before.map(|b| at(points, b)));
    out.extend(new);
    out.push(at(points, part.end));
    out.extend(points.iter().filter(|p| p.frame > part.end));
    out
}
/// The same, or the new points alone if they are for all that plays.
fn lay(
    points: &[GainPoint],
    (part, all): (&Range<u64>, bool),
    new: Vec<GainPoint>,
) -> Vec<GainPoint> {
    match all {
        true => new,
        false => rewrite(points, part, new),
    }
}
/// Points on one level say nothing, and one of several on a level is enough.
fn plain(mut points: Vec<GainPoint>) -> (f32, Arc<[GainPoint]>) {
    let first = points.first().map_or(1., |p| p.gain);
    if points.iter().all(|p| p.gain == first) {
        return (first, Default::default());
    }
    let mut n = 1;
    while n + 1 < points.len() {
        let [a, b, c] = [points[n - 1], points[n], points[n + 1]];
        match a.gain == b.gain && b.gain == c.gain {
            true => drop(points.remove(n)),
            false => n += 1,
        }
    }
    (1., points.into())
}
/// Two levels at once. Between points that both move the product bends, which these
/// follow closely.
fn product(a: &[GainPoint], b: &[GainPoint], part: &Range<u64>) -> Vec<GainPoint> {
    let mut frames = [within(a, part), within(b, part)].concat();
    frames.sort_by_key(|p| p.frame);
    frames.dedup_by_key(|p| p.frame);
    let mut out = Vec::new();
    for (n, from) in frames.iter().enumerate() {
        let long = frames.get(n + 1).map_or(1, |to| to.frame - from.frame);
        let still = value(a, from.frame).1 || value(b, from.frame).1;
        let parts = if still { 1 } else { long.min(8) };
        for k in 0..parts {
            let frame = from.frame + long * k / parts;
            let ((x, one), (y, two)) = (value(a, frame), value(b, frame));
            out.push(GainPoint {
                frame,
                gain: x * y,
                step: one && two,
            });
        }
    }
    out
}
fn moved(points: &[GainPoint], from: u64, to: u64) -> Vec<GainPoint> {
    let place = |p: &GainPoint| {
        let frame = u64::try_from(i128::from(p.frame) - i128::from(from) + i128::from(to)).ok()?;
        Some(GainPoint { frame, ..*p })
    };
    points.iter().filter_map(place).collect()
}
impl Clip {
    /// The whole gain as one line.
    fn gain_curve(&self) -> Vec<GainPoint> {
        let level = |p: &GainPoint| GainPoint {
            gain: p.gain * self.gain,
            ..*p
        };
        match self.props.line.is_empty() {
            true => vec![GainPoint {
                frame: self.offset,
                gain: self.gain,
                step: false,
            }],
            false => self.props.line.iter().map(level).collect(),
        }
    }
    fn put_gain(&mut self, points: Vec<GainPoint>) -> Result<()> {
        (self.gain, self.props.line) = plain(points);
        // Half a step up and down again is no gain.
        if self.props.line.is_empty() && (self.gain - 1.).abs() < 1e-5 {
            self.gain = 1.;
        }
        clips::loud(self)
    }
    /// The part of the recording that plays in this time.
    fn part(&self, range: &Range<u64>) -> Range<u64> {
        let from = range.start.max(self.start) - self.start;
        let to = range.end.min(self.end()).saturating_sub(self.start);
        self.offset + from..self.offset + to.max(from)
    }
    fn is_inside(&self, range: &Range<u64>) -> bool {
        range.start <= self.start && self.end() <= range.end
    }
    fn in_force(&self) -> Result<()> {
        self.editable()?;
        match self.props.bypassed {
            Some(_) => Err("the clip gain is bypassed. Unbypass it first".into()),
            None => Ok(()),
        }
    }
    fn has_gain(&self) -> bool {
        self.gain != 1. || !self.props.line.is_empty()
    }
}

impl Session {
    /// Change the gain of these clips, with the other sides of pairs and the rest of
    /// their groups, as far as it lies in this time.
    fn regain(
        &mut self,
        clips: &Clips,
        range: &Range<u64>,
        edit: impl Fn(&[GainPoint], (&Range<u64>, bool)) -> Vec<GainPoint>,
    ) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        self.staged(|doc| {
            for (t, c) in whole {
                let clip = &mut doc.tracks[t].clips[c];
                if !clip.overlaps(range) {
                    continue;
                }
                clip.in_force()?;
                let all = clip.is_inside(range);
                let new = edit(&clip.gain_curve(), (&clip.part(range), all));
                clip.put_gain(new)?;
            }
            Ok(())
        })
    }
    /// Louder or softer by a factor.
    pub fn nudge_clip_gain(&mut self, clips: &Clips, range: &Range<u64>, by: f32) -> Result<()> {
        self.regain(clips, range, |line, (part, all)| {
            let mut new = if all {
                line.to_vec()
            } else {
                within(line, part)
            };
            new.iter_mut().for_each(|p| p.gain *= by);
            lay(line, (part, all), new)
        })
    }
    /// Move what is drawn in this time earlier or later inside its clips.
    pub fn slide_clip_gain(&mut self, clips: &Clips, range: &Range<u64>, by: i64) -> Result<()> {
        self.regain(clips, range, |line, (part, all)| {
            if all {
                let to = i128::from(part.start) + i128::from(by);
                return match u64::try_from(to) {
                    Ok(to) => moved(&within(line, part), part.start, to),
                    Err(_) => line.to_vec(),
                };
            }
            let own = within(line, part);
            let left = line.iter().filter(|p| !part.contains(&p.frame));
            let mut left = left.copied().collect::<Vec<_>>();
            if left.is_empty() {
                left.push(at(line, part.start));
            }
            let Some(start) = part.start.checked_add_signed(by) else {
                return line.to_vec();
            };
            let to = start..start + (part.end - part.start);
            rewrite(&left, &to, moved(&own, part.start, start))
        })
    }
    /// Back to 0 dB in this time.
    pub fn clear_clip_gain_in(&mut self, clips: &Clips, range: &Range<u64>) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        let mut covered = Clips::new();
        for &at in &whole {
            let clip = self.clip(at)?;
            if clip.is_inside(range) {
                covered.insert(at);
            }
        }
        let rest = whole.difference(&covered).copied().collect::<Clips>();
        self.staged(|doc| {
            if !covered.is_empty() {
                doc.clear_clip_gain(&covered)?;
            }
            if rest.is_empty() {
                return Ok(());
            }
            doc.regain(&rest, range, |line, (part, _)| {
                rewrite(line, part, within(&[], part))
            })
        })
    }
    /// What Copy takes, from one clip alone.
    pub fn copy_clip_gain(&self, clip: (usize, usize), range: &Range<u64>) -> Result<CopiedGain> {
        let clip = self.clip(clip)?;
        if range.is_empty() || range.start < clip.start || clip.end() < range.end {
            return Err("select one clip, or a part of one".into());
        }
        if clip.props.bypassed.is_some() {
            return Err("the clip gain is bypassed. Unbypass it first".into());
        }
        let part = clip.part(range);
        Ok(CopiedGain {
            points: moved(&within(&clip.gain_curve(), &part), part.start, 0),
            frames: part.end - part.start,
        })
    }
    /// Put it into a clip from here on. What reaches past its end shows once the clip is
    /// drawn out.
    pub fn paste_clip_gain(
        &mut self,
        clip: (usize, usize),
        from: u64,
        gain: &CopiedGain,
    ) -> Result<()> {
        let one = self.clip(clip)?;
        if from < one.start || one.end() <= from {
            return Err("place the cursor in a clip".into());
        }
        let range = from..one.end();
        let sides = self.linked([clip.0]).into_iter().map(|t| (t, clip.1));
        self.staged(|doc| {
            for (t, c) in sides {
                let clip = &mut doc.tracks[t].clips[c];
                clip.in_force()?;
                let start = clip.part(&range).start;
                let end = start.checked_add(gain.frames).ok_or("no time left")?;
                let line = clip.gain_curve();
                let new = moved(&gain.points, 0, start);
                let all = from == clip.start && end >= clip.offset + clip.frames;
                clip.put_gain(lay(&line, (&(start..end), all), new))?;
            }
            Ok(())
        })
    }
    /// Play these clips without their gain, or with it again if all are bypassed. The
    /// settings stay. Returns whether they are bypassed now.
    pub fn bypass_clip_gain(&mut self, clips: &Clips) -> Result<bool> {
        let whole = self.whole_clips(clips)?;
        let all = |clip: &Clip| clip.props.bypassed.is_some() || !clip.has_gain();
        let mut off = false;
        for &at in &whole {
            self.clip(at)?.editable()?;
            off |= !all(self.clip(at)?);
        }
        for (t, c) in whole {
            let clip = &mut self.tracks[t].clips[c];
            match (off, clip.props.bypassed.take()) {
                (false, Some(old)) => (clip.gain, clip.props.line) = (old.gain, old.line),
                (true, None) if clip.has_gain() => {
                    clip.props.bypassed = Some(Box::new(Bypassed {
                        gain: std::mem::replace(&mut clip.gain, 1.),
                        line: std::mem::take(&mut clip.props.line),
                    }));
                }
                (_, old) => clip.props.bypassed = old,
            }
        }
        Ok(off)
    }
    /// Move clip gain in this time to the volume automation of the tracks, in place of
    /// what is there or on top of it.
    pub fn clip_gain_to_volume(
        &mut self,
        clips: &Clips,
        range: &Range<u64>,
        on_top: bool,
    ) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        self.staged(|doc| {
            for &(t, c) in &whole {
                let clip = doc.clip((t, c))?.clone();
                if !clip.overlaps(range) {
                    continue;
                }
                clip.in_force()?;
                let time = range.start.max(clip.start)..range.end.min(clip.end());
                let part = clip.part(range);
                let gain = within(&clip.gain_curve(), &part);
                let gain = moved(&gain, part.start, time.start);
                let volume = doc.tracks[t].volume_curve()?;
                let mut new = match on_top {
                    true => product(&volume, &gain, &time),
                    false => gain,
                };
                // A fader ends there.
                new.iter_mut().for_each(|p| p.gain = p.gain.min(TOP));
                doc.tracks[t].put_volume(rewrite(&volume, &time, new));
            }
            doc.clear_clip_gain_in(clips, range)
        })
    }
    /// The other way round. The volume is at 0 dB there then.
    pub fn volume_to_clip_gain(
        &mut self,
        clips: &Clips,
        range: &Range<u64>,
        on_top: bool,
    ) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        self.staged(|doc| {
            let old = doc.clone();
            for &(t, c) in &whole {
                let clip = &mut doc.tracks[t].clips[c];
                if !clip.overlaps(range) {
                    continue;
                }
                clip.in_force()?;
                let time = range.start.max(clip.start)..range.end.min(clip.end());
                let part = clip.part(range);
                let volume = within(&old.tracks[t].volume_curve()?, &time);
                let volume = moved(&volume, time.start, part.start);
                let line = clip.gain_curve();
                let new = match on_top {
                    true => product(&line, &volume, &part),
                    false => volume,
                };
                let all = clip.is_inside(range);
                clip.put_gain(lay(&line, (&part, all), new))?;
                let track = &mut doc.tracks[t];
                let volume = track.volume_curve()?;
                track.put_volume(rewrite(&volume, &time, within(&[], &time)));
            }
            Ok(())
        })
    }
    /// Write clips with their gain into new files, which play at 0 dB. Fades stay
    /// fades. Returns the files.
    pub fn render_clip_gain(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        clips: &Clips,
        reserved: &Reserved,
    ) -> Result<Vec<PathBuf>> {
        let whole = self.whole_clips(clips)?;
        let root = parent(project).canonicalize()?;
        let mut files = Vec::new();
        let done = self.staged(|doc| {
            for (t, c) in whole {
                let clip = doc.clip((t, c))?.clone();
                if !clip.has_gain() || clip.props.bypassed.is_some() {
                    continue;
                }
                clip.editable()?;
                // As much of the recording as the fades count from.
                let (mut from, mut to) = (clip.offset, clip.offset + clip.frames);
                if let Some(f) = clip.fades {
                    (from, to) = (from.min(f.first), to.max(f.end));
                }
                let mut lone = Track::blank(&doc.tracks[t].name);
                lone.clips = vec![Clip {
                    start: 0,
                    offset: from,
                    frames: to - from,
                    muted: false,
                    fades: None,
                    props: Box::new(ClipProps {
                        line: clip.props.line.clone(),
                        channel: clip.props.channel,
                        ..Default::default()
                    }),
                    ..clip.clone()
                }];
                let (file, sha256) =
                    doc.print_range((project, &root), pool, lone, 0..to - from, reserved)?;
                files.push(file.clone());
                let clip = &mut doc.tracks[t].clips[c];
                clip.media = portable_path(&file, &root);
                (clip.sha256, clip.right) = (Some(sha256), None);
                clip.offset -= from;
                clip.gain = 1.;
                if let Some(f) = &mut clip.fades {
                    (f.first, f.end) = (f.first - from, f.end - from);
                }
                let props = &mut clip.props;
                (props.line, props.channel) = Default::default();
                props.sync = props.sync.and_then(|s| s.checked_sub(from));
                let back = i64::try_from(from)?;
                for group in props.groups.iter_mut().chain(&mut props.ungrouped) {
                    group.start -= back;
                    if let Some(origin) = &mut group.cut_from {
                        origin.start -= back;
                    }
                }
            }
            Ok(())
        });
        match done {
            Ok(()) => Ok(files),
            Err(e) => {
                // Only files made just now, which nothing refers to.
                for file in &files {
                    let _ = std::fs::remove_file(file);
                }
                Err(e)
            }
        }
    }
}
impl Track {
    fn volume_curve(&self) -> Result<Vec<GainPoint>> {
        self.thawed()?;
        if self.is_automation_off() {
            return Err(format!(
                "{} has its automation off. Set it to read first.",
                self.name
            )
            .into());
        }
        let level = |p: &GainPoint| GainPoint {
            gain: p.gain * self.gain,
            ..*p
        };
        Ok(match self.gain_points.is_empty() {
            true => vec![GainPoint {
                frame: 0,
                gain: self.gain,
                step: false,
            }],
            false => self.gain_points.iter().map(level).collect(),
        })
    }
    fn put_volume(&mut self, points: Vec<GainPoint>) {
        (self.gain, self.gain_points) = plain(points);
    }
}
