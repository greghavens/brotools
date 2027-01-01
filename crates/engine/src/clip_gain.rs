//! The commands of clip gain. In here a line holds the whole gain of its clip, so that a
//! part of it can be changed. Points count frames of the recording.
use super::*;
use std::{collections::BTreeSet, ops::Range};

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
    /// One curve for each side of a pair.
    sides: Vec<Vec<GainPoint>>,
    frames: u64,
}
/// The volume of a track, and the parts of its clips that are heard.
type Plan = Vec<(usize, Vec<GainPoint>, Vec<(usize, Range<u64>)>)>;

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
/// Two levels at once, as playback multiplies them.
fn product(a: &[GainPoint], b: &[GainPoint], part: &Range<u64>) -> Result<Vec<GainPoint>> {
    let both = vec![within(a, part).into(), within(b, part).into()];
    let (share, points) = automation::Products::default().of(both)?;
    let level = |p: &GainPoint| GainPoint {
        gain: p.gain * share,
        ..*p
    };
    Ok(points.iter().map(level).collect())
}
/// Whether two curves are one in this part.
fn same(a: &[GainPoint], b: &[GainPoint], part: &Range<u64>) -> bool {
    let points = [within(a, part), within(b, part)].concat();
    // A step shows on the frame ahead of the next point.
    let frames = points
        .iter()
        .flat_map(|p| [p.frame.saturating_sub(1).max(part.start), p.frame]);
    // Only rounding may differ, and silence is nothing but silence.
    let close = |x: f32, y: f32| (x - y).abs() <= 1e-5 * x.abs().max(y.abs());
    frames
        .into_iter()
        .all(|f| close(value(a, f).0, value(b, f).0))
}
/// Moves what is in a part. The line around the old and the new place stays.
fn slid(line: &[GainPoint], part: &Range<u64>, start: u64) -> Vec<GainPoint> {
    let to = start..start + (part.end - part.start);
    let free = |frame: &u64| !part.contains(frame) && !to.contains(frame);
    let ends = [part, &to].map(|r| [r.start.checked_sub(1), Some(r.end)]);
    let ends = ends.into_iter().flatten().flatten().filter(free);
    let mut out = ends.map(|frame| at(line, frame)).collect::<Vec<_>>();
    out.extend(line.iter().filter(|p| free(&p.frame)));
    out.extend(moved(&within(line, part), part.start, start));
    out.sort_by_key(|p| p.frame);
    out.dedup_by_key(|p| p.frame);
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
        self.settle_gain()
    }
    fn settle_gain(&mut self) -> Result<()> {
        // Half a step up and down again is no gain.
        if (self.gain - 1.).abs() < 1e-5 {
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
    /// The gain in this time, by the frames of the session.
    fn gain_over(&self, time: &Range<u64>) -> Vec<GainPoint> {
        let part = self.part(time);
        let points = within(&self.gain_curve(), &part);
        moved(&points, part.start, time.start.max(self.start))
    }
    /// Back to 0 dB in this time.
    fn clear_gain(&mut self, time: &Range<u64>) -> Result<()> {
        self.editable()?;
        if self.is_inside(time) {
            self.gain = 1.;
            (self.props.line, self.props.bypassed) = Default::default();
            return Ok(());
        }
        self.in_force()?;
        let part = self.part(time);
        self.put_gain(rewrite(&self.gain_curve(), &part, within(&[], &part)))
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
    /// Louder or softer by a factor. A whole clip keeps all of its points.
    pub fn nudge_clip_gain(&mut self, clips: &Clips, range: &Range<u64>, by: f32) -> Result<()> {
        let (all, parts) = self.whole_clips(clips)?.into_iter().partition(|&(t, c)| {
            let clip = &self.tracks[t].clips[c];
            clip.is_inside(range)
        });
        let (all, parts): (Clips, Clips) = (all, parts);
        self.staged(|doc| {
            for (t, c) in all {
                let clip = &mut doc.tracks[t].clips[c];
                clip.in_force()?;
                clip.gain *= by;
                let rest = clip.gain / MAX_CLIP_GAIN;
                if rest > 1. && !clip.props.line.is_empty() {
                    // The line takes what the one value has no room for.
                    let mut line = clip.props.line.to_vec();
                    line.iter_mut().for_each(|p| p.gain *= rest);
                    (clip.gain, clip.props.line) = (MAX_CLIP_GAIN, line.into());
                }
                clip.settle_gain()?;
            }
            for (t, c) in parts {
                let clip = &mut doc.tracks[t].clips[c];
                if clip.overlaps(range) {
                    clip.in_force()?;
                    let (line, part) = (clip.gain_curve(), clip.part(range));
                    let mut new = within(&line, &part);
                    new.iter_mut().for_each(|p| p.gain *= by);
                    clip.put_gain(rewrite(&line, &part, new))?;
                }
            }
            Ok(())
        })
    }
    /// A point of the line of each of these clips that is heard at this frame, with the
    /// other sides of pairs and the rest of their groups. It changes no level. Returns
    /// whether any is new.
    pub fn add_clip_gain_points(&mut self, clips: &Clips, at: u64) -> Result<bool> {
        let whole = self.whole_clips(clips)?;
        let mut any = false;
        self.staged(|doc| {
            for (t, c) in whole {
                let clip = &mut doc.tracks[t].clips[c];
                if at < clip.start || clip.end() <= at {
                    continue;
                }
                clip.in_force()?;
                clips::loud(clip)?;
                let mut line = clip.props.line.to_vec();
                let frame = clip.offset + (at - clip.start);
                let n = line.partition_point(|p| p.frame < frame);
                if line.get(n).is_none_or(|p| p.frame != frame) {
                    line.insert(n, self::at(&line, frame));
                    (clip.props.line, any) = (line.into(), true);
                }
            }
            Ok(())
        })?;
        Ok(any)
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
            match part.start.checked_add_signed(by) {
                Some(start) => slid(line, part, start),
                None => line.to_vec(),
            }
        })
    }
    /// Back to 0 dB in this time.
    pub fn clear_clip_gain_in(&mut self, clips: &Clips, range: &Range<u64>) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        self.staged(|doc| {
            for (t, c) in whole {
                let clip = &mut doc.tracks[t].clips[c];
                if clip.overlaps(range) {
                    clip.clear_gain(range)?;
                }
            }
            Ok(())
        })
    }
    /// A track with its other side, in the order of the channels.
    fn left_first(&self, track: usize) -> Result<Vec<usize>> {
        let mut sides = self.lanes(&[track].into())?.concat();
        sides.sort_by_key(|&t| self.tracks[t].take.map(|take| take.side));
        Ok(sides)
    }
    /// What Copy takes, from one clip alone with both its sides.
    pub fn copy_clip_gain(&self, clip: (usize, usize), range: &Range<u64>) -> Result<CopiedGain> {
        let one = self.clip(clip)?;
        if range.is_empty() || range.start < one.start || one.end() < range.end {
            return Err("select one clip, or a part of one".into());
        }
        let mut sides = vec![];
        for t in self.left_first(clip.0)? {
            let clip = self.clip((t, clip.1))?;
            if clip.props.bypassed.is_some() {
                return Err("the clip gain is bypassed. Unbypass it first".into());
            }
            sides.push(moved(&clip.gain_over(range), range.start, 0));
        }
        Ok(CopiedGain {
            sides,
            frames: range.end - range.start,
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
        let sides = self.left_first(clip.0)?;
        let first = gain.sides.first().ok_or("copy clip gain first")?;
        if sides.len() != gain.sides.len() && gain.sides.iter().any(|s| s != first) {
            return Err(
                "the two sides of this clip gain differ. Paste it into a stereo clip".into(),
            );
        }
        self.staged(|doc| {
            for (n, t) in sides.into_iter().enumerate() {
                let clip = &mut doc.tracks[t].clips[clip.1];
                clip.in_force()?;
                let start = clip.part(&range).start;
                let end = start.checked_add(gain.frames).ok_or("no time left")?;
                let line = clip.gain_curve();
                let new = moved(gain.sides.get(n).unwrap_or(first), 0, start);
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
    /// What of these clips is heard in this time, by track. Clips that sound at once
    /// share a fader, so all of them have to want the same level of it. `wanted` tells
    /// that from the volume, for a clip that is meant or for another one.
    fn gain_plan(
        &self,
        clips: &Clips,
        range: &Range<u64>,
        wanted: impl Fn(&[GainPoint], Option<&Clip>, &Range<u64>) -> Vec<GainPoint>,
    ) -> Result<Plan> {
        let whole = self.whole_clips(clips)?;
        let mut out = Plan::new();
        for t in whole.iter().map(|c| c.0).collect::<BTreeSet<_>>() {
            let all = &self.tracks[t].clips;
            let layers = clips::Layers::new(all);
            let mut heard = Vec::new();
            for c in (0..all.len()).filter(|&c| all[c].overlaps(range)) {
                let parts = layers.audible(c).into_iter();
                let parts = parts.map(|r| r.start.max(range.start)..r.end.min(range.end));
                heard.extend(parts.filter(|r| !r.is_empty()).map(|r| (c, r)));
            }
            heard.sort_by_key(|h| h.1.start);
            let meant = |c: usize| whole.contains(&(t, c)).then(|| &all[c]);
            if !heard.iter().any(|h| meant(h.0).is_some()) {
                continue;
            }
            let volume = self.tracks[t].volume_curve()?;
            for (n, (a, one)) in heard.iter().enumerate() {
                meant(*a).map_or(Ok(()), Clip::in_force)?;
                let later = heard[n + 1..].iter();
                for (b, two) in later.take_while(|h| h.1.start < one.end) {
                    let both = two.start..one.end.min(two.end);
                    let [x, y] = [*a, *b].map(|c| wanted(&volume, meant(c), &both));
                    if !same(&x, &y, &both) {
                        return Err(format!(
                            "clips that sound at once on {} would need different volumes",
                            self.tracks[t].name
                        )
                        .into());
                    }
                }
            }
            heard.retain(|h| meant(h.0).is_some());
            out.push((t, volume, heard));
        }
        Ok(out)
    }
    /// Move clip gain in this time to the volume automation of the tracks, in place of
    /// what is there or on top of it.
    pub fn clip_gain_to_volume(
        &mut self,
        clips: &Clips,
        range: &Range<u64>,
        on_top: bool,
    ) -> Result<()> {
        let plan = self.gain_plan(clips, range, |volume, clip, time| match clip {
            Some(clip) => clip.gain_over(time),
            None if on_top => within(&[], time),
            None => volume.to_vec(),
        })?;
        self.staged(|doc| {
            for (t, volume, heard) in plan {
                let mut new = volume.clone();
                for (c, time) in heard {
                    let clip = &mut doc.tracks[t].clips[c];
                    let mut level = clip.gain_over(&time);
                    if on_top {
                        level = product(&volume, &level, &time)?;
                    }
                    new = rewrite(&new, &time, level);
                    clip.clear_gain(&time)?;
                }
                doc.tracks[t].put_volume(new)?;
            }
            Ok(())
        })
    }
    /// The other way round. The volume is at 0 dB there then.
    pub fn volume_to_clip_gain(
        &mut self,
        clips: &Clips,
        range: &Range<u64>,
        on_top: bool,
    ) -> Result<()> {
        let plan = self.gain_plan(clips, range, |volume, clip, time| match clip {
            Some(_) => within(&[], time),
            None => volume.to_vec(),
        })?;
        self.staged(|doc| {
            for (t, volume, heard) in plan {
                let mut rest = volume.clone();
                for (c, time) in heard {
                    let clip = &mut doc.tracks[t].clips[c];
                    let part = clip.part(&time);
                    let line = clip.gain_curve();
                    let mut new = moved(&within(&volume, &time), time.start, part.start);
                    if on_top {
                        new = product(&line, &new, &part)?;
                    }
                    clip.put_gain(lay(&line, (&part, clip.is_inside(&time)), new))?;
                    rest = rewrite(&rest, &time, within(&[], &time));
                }
                doc.tracks[t].put_volume(rest)?;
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
        self.print_clips(project, pool, clips, reserved, false)
    }

    /// Print active effects before gain. Retain the prefix so clip gain lines,
    /// fades and sync points still refer to the same source positions.
    pub fn render_clip_effects(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        clips: &Clips,
        reserved: &Reserved,
    ) -> Result<Vec<PathBuf>> {
        self.print_clips(project, pool, clips, reserved, true)
    }

    fn print_clips(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        clips: &Clips,
        reserved: &Reserved,
        effects: bool,
    ) -> Result<Vec<PathBuf>> {
        let whole = self.whole_clips(clips)?;
        let root = parent(project).canonicalize()?;
        let mut files = Vec::new();
        let done = self.staged(|doc| {
            for (t, c) in whole {
                let clip = doc.clip((t, c))?.clone();
                if effects {
                    if clip.props.effects.as_ref().is_none_or(|fx| fx.bypass) {
                        continue;
                    }
                } else {
                    if !clip.has_gain() || clip.props.bypassed.is_some() {
                        continue;
                    }
                    if clip.props.effects.is_some() {
                        return Err(
                            "render or clear Clip Effects before rendering clip gain".into()
                        );
                    }
                }
                clip.editable()?;
                // As much of the recording as the fades count from.
                let (mut from, mut to) = (clip.offset, clip.offset + clip.frames);
                if let Some(f) = clip.fades {
                    (from, to) = (from.min(f.first), to.max(f.end));
                }
                if effects {
                    from = 0;
                }
                let mut lone = Track::blank(&doc.tracks[t].name);
                lone.clips = vec![Clip {
                    start: 0,
                    offset: from,
                    frames: to - from,
                    muted: false,
                    fades: None,
                    gain: if effects { 1. } else { clip.gain },
                    props: Box::new(ClipProps {
                        effects: clip.props.effects.clone(),
                        warp: clip.props.warp.clone(),
                        line: if effects {
                            Default::default()
                        } else {
                            clip.props.line.clone()
                        },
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
                if effects {
                    (clip.props.effects, clip.props.channel, clip.props.warp) = Default::default();
                    continue;
                }
                clip.offset -= from;
                clip.gain = 1.;
                if let Some(f) = &mut clip.fades {
                    (f.first, f.end) = (f.first - from, f.end - from);
                }
                let props = &mut clip.props;
                (props.line, props.channel, props.warp) = Default::default();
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
    /// Points end where a fader does, so the fader takes what is above that.
    fn put_volume(&mut self, mut points: Vec<GainPoint>) -> Result<()> {
        const MAX: f32 = automation::MAX_GAIN;
        let peak = points.iter().map(|p| p.gain).fold(0., f32::max);
        if peak > MAX * MAX {
            return Err("this is louder than the automation can be".into());
        }
        if peak <= MAX {
            (self.gain, self.gain_points) = plain(points);
            return Ok(());
        }
        let share = peak / MAX;
        for p in &mut points {
            p.gain = (p.gain / share).min(MAX);
        }
        (self.gain, self.gain_points) = (share, points.into());
        Ok(())
    }
}
