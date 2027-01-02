//! Field recorder channels. All disk access is on the control side.
use super::*;
use std::fs;

#[derive(Clone, Default)]
struct Tags([Option<String>; 6]);
impl Tags {
    fn load(path: &Path, width: u16) -> Vec<Self> {
        wav::ixml(path)
            .ok()
            .flatten()
            .and_then(|bytes| Self::parse(&bytes, width))
            .unwrap_or_else(|| vec![Self::default(); width.into()])
    }
    fn parse(bytes: &[u8], width: u16) -> Option<Vec<Self>> {
        use xml::reader::{EventReader, XmlEvent};
        let text = std::str::from_utf8(bytes)
            .ok()?
            .trim_end_matches(char::from(0));
        if text.contains("<!DOCTYPE") || text.contains(char::from(0)) {
            return None;
        }
        let mut stack: Vec<String> = Vec::new();
        let mut tags = Self::default();
        let mut value = String::new();
        let mut tracks = Vec::<[Option<String>; 3]>::new();
        let mut leaf = true;
        for event in EventReader::from_str(text) {
            match event.ok()? {
                XmlEvent::StartElement { name, .. } => {
                    if stack.len() >= 32 || name.namespace.is_some() {
                        return None;
                    }
                    stack.push(name.local_name);
                    if stack[0] != "BWFXML" {
                        return None;
                    }
                    if stack == ["BWFXML", "TRACK_LIST", "TRACK"] {
                        if tracks.len() >= 32 {
                            return None;
                        }
                        tracks.push(Default::default());
                    }
                    value.clear();
                    leaf = true;
                }
                XmlEvent::Characters(part) | XmlEvent::CData(part) | XmlEvent::Whitespace(part) => {
                    value.push_str(&part)
                }
                XmlEvent::EndElement { .. } => {
                    let key = stack.pop()?;
                    let field = if stack == ["BWFXML"] {
                        ["PROJECT", "TAPE", "SCENE", "TAKE"]
                            .iter()
                            .position(|k| *k == key)
                    } else if stack == ["BWFXML", "TRACK_LIST", "TRACK"] {
                        ["NAME", "CHANNEL_INDEX", "INTERLEAVE_INDEX"]
                            .iter()
                            .position(|k| *k == key)
                            .map(|i| i + 4)
                    } else {
                        None
                    };
                    if let Some(i) = field {
                        let to = if i < 4 {
                            &mut tags.0[i]
                        } else {
                            &mut tracks.last_mut()?[i - 4]
                        };
                        if !leaf || to.is_some() || value.len() > 1024 {
                            return None;
                        }
                        *to = Some(value.trim().into());
                    }
                    leaf = false;
                }
                _ => {}
            }
        }
        // Missing or ambiguous interleave numbers disable channel fields,
        // without discarding the project/scene/take tags shared by all sides.
        let mut result = vec![tags; width.into()];
        if tracks.len() == result.len() {
            if width > 1 {
                let index =
                    |t: &[Option<String>; 3]| t[2].as_deref().and_then(|s| s.parse::<usize>().ok());
                tracks.sort_by_key(index);
                if tracks
                    .iter()
                    .enumerate()
                    .any(|(i, t)| index(t) != Some(i + 1))
                {
                    return Some(result);
                }
            }
            for (channel, t) in result.iter_mut().zip(tracks) {
                channel.0[4..].clone_from_slice(&t[..2]);
            }
        }
        Some(result)
    }
}
struct Channel {
    width: u16,
    side: Option<u8>,
    tags: Tags,
    path: PathBuf,
    digest: String,
    offset: u64,
    frames: u64,
}

/// Candidates have compatible timing. Only the user can confirm a performance.
pub struct FieldMatches {
    original: Option<Box<Clip>>,
    guide: Clip,
    tags: Tags,
    project: PathBuf,
    rate: u32,
    source: String,
    channels: Vec<Channel>,
    pub unreadable: usize,
}

fn timing(path: &Path, rate: u32) -> Result<Option<(u64, u64, u16)>> {
    let Some(bwf) = broadcast(path)? else {
        return Ok(None);
    };
    let (spec, frames) = inspect_wav(path)?;
    Ok(
        (matches!(spec.channels, 1..=32) && spec.sample_rate == rate).then_some((
            bwf.time_reference,
            frames,
            spec.channels,
        )),
    )
}

impl Clip {
    /// Search by the original time of only the selected part of the guide.
    pub fn field_matches_in(
        &self,
        range: std::ops::Range<u64>,
        project: &Path,
        rate: u32,
        folder: &Path,
        watch: &Watch,
    ) -> Result<FieldMatches> {
        let piece = self.field_segment(range)?;
        let mut found = piece.field_matches(project, rate, folder, watch)?;
        if piece.frames != self.frames {
            found.original = Some(Box::new(self.clone()));
        }
        Ok(found)
    }
    /// Use only the intersection with the edit selection for timestamp and
    /// media coverage. Keep the guide itself for the later identity check.
    fn field_segment(&self, range: std::ops::Range<u64>) -> Result<Clip> {
        let mut part = takes::portion(self, range)?.ok_or("select a portion of the guide")?;
        if part.frames == self.frames {
            return Ok(part);
        }
        if !part.props.ungrouped.is_empty() {
            return Err("Clear regroup history before a partial field edit".into());
        }
        let from = part.offset;
        let to = from
            .checked_add(part.frames)
            .ok_or("guide offset overflow")?;
        let inside = from..to;
        part.props.sync = part.props.sync.filter(|n| inside.contains(n));
        part.props.events.retain(|n| inside.contains(n));
        for line in part
            .props
            .bypassed
            .iter_mut()
            .map(|b| &mut b.line)
            .chain([&mut part.props.line])
        {
            if line.is_empty() {
                continue;
            }
            let point = |frame: u64| {
                let before = line.partition_point(|p| p.frame <= frame);
                GainPoint {
                    frame,
                    gain: automation::Curve::new(line, frame).sample(),
                    step: before > 0 && line[before - 1].step,
                }
            };
            let mut visible = vec![point(from)];
            visible.extend(
                line.iter()
                    .copied()
                    .filter(|p| p.frame > from && p.frame < to - 1),
            );
            if to - from > 1 {
                visible.push(point(to - 1));
            }
            *line = visible.into();
        }
        if let Some(mut f) = part.fades {
            let rising = f.first.checked_add(f.fade_in).ok_or("invalid fade-in")?;
            let falling = f.end.checked_sub(f.fade_out).ok_or("invalid fade-out")?;
            if from >= rising {
                f.fade_in = 0;
            }
            if to <= falling {
                f.fade_out = 0;
            }
            // Keep each audible ramp complete even if a selection cuts it.
            // The normal channel check refuses a source without those handles.
            if f.fade_in == 0 {
                f.first = from.min(falling);
            }
            if f.fade_out == 0 {
                f.end = to.max(rising);
            }
            part.fades = (f.fade_in > 0 || f.fade_out > 0).then_some(f);
        }
        Ok(part)
    }

    /// Search one directory without following links or using the clip's timeline placement.
    pub fn field_matches(
        &self,
        project: &Path,
        rate: u32,
        folder: &Path,
        watch: &Watch,
    ) -> Result<FieldMatches> {
        if rate == 0 || self.frames == 0 {
            return Err("invalid guide length or rate".into());
        }
        if self.holds_notes()
            || self.right.is_some()
            || self.props.warp.is_some()
            || !self.props.groups.is_empty()
        {
            return Err("select one ungrouped mono guide clip without Elastic Audio".into());
        }
        self.movable()?;
        let guide = parent(project).join(&self.media).canonicalize()?;
        let (stamp, long, guide_width) = timing(&guide, rate)?
            .filter(|&(_, _, n)| matches!((n, self.props.channel), (1, None) | (2, Some(0 | 1))))
            .ok_or("the guide needs a mono broadcast WAV at the session rate")?;
        if self
            .offset
            .checked_add(self.frames)
            .is_none_or(|end| end > long)
        {
            return Err("the guide extends beyond its recording".into());
        }
        let start = stamp
            .checked_add(self.offset)
            .ok_or("guide time overflow")?;
        let source = watch.hash(&guide)?;
        if self.sha256.as_ref().is_some_and(|hash| hash != &source) {
            return Err("the guide recording has changed".into());
        }
        let mut channels = Vec::new();
        let mut unreadable = 0;
        for entry in fs::read_dir(folder.canonicalize()?)? {
            watch.go_on()?;
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file()
                || (path == guide && self.props.channel.is_none())
                || !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("bwf"))
            {
                continue;
            }
            let (time, frames, width) = match timing(&path, rate) {
                Ok(Some(pair)) => pair,
                Ok(None) => continue,
                Err(_) => {
                    unreadable += 1;
                    continue;
                }
            };
            let Some(offset) = start.checked_sub(time) else {
                continue;
            };
            if offset
                .checked_add(self.frames)
                .is_none_or(|end| end > frames)
            {
                continue;
            }
            let digest = watch.hash(&path)?;
            for (n, tags) in Tags::load(&path, width).into_iter().enumerate() {
                let side = (width > 1).then_some(n as u8);
                if digest == source && side == self.props.channel {
                    continue;
                }
                channels.push(Channel {
                    side,
                    tags,
                    width,
                    path: path.clone(),
                    digest: digest.clone(),
                    offset,
                    frames,
                });
            }
        }
        channels.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(FieldMatches {
            original: None,
            guide: self.clone(),
            tags: Tags::load(&guide, guide_width)
                .remove(usize::from(self.props.channel.unwrap_or_default())),
            project: project.to_owned(),
            rate,
            source,
            channels,
            unreadable,
        })
    }
}

impl FieldMatches {
    /// Compare the first N characters of the recording names. Zero means time only.
    pub fn choices(&self, prefix: usize) -> impl Iterator<Item = (usize, &Path, u64)> {
        self.filtered(prefix, [false; 6], false)
    }
    pub const FIELDS: [&'static str; 6] = [
        "Project",
        "Tape",
        "Scene",
        "Take",
        "Channel name",
        "Channel number",
    ];
    pub fn guide_tags(&self) -> &[Option<String>; 6] {
        &self.tags.0
    }
    pub fn side(&self, index: usize) -> Option<u8> {
        self.channels.get(index)?.side
    }
    pub fn filtered(
        &self,
        prefix: usize,
        fields: [bool; 6],
        any: bool,
    ) -> impl Iterator<Item = (usize, &Path, u64)> {
        let stem = self
            .guide
            .media
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        let head = stem.chars().take(prefix).collect::<String>();
        let enough = head.chars().count() == prefix;
        self.channels.iter().enumerate().filter_map(move |(i, c)| {
            let name = c.path.file_stem()?.to_string_lossy();
            let file = (prefix > 0).then(|| enough && name.starts_with(&head));
            let selected = fields.iter().enumerate().filter(|(_, on)| **on);
            let mut checks = selected
                .map(|(n, _)| {
                    self.tags.0[n]
                        .as_ref()
                        .is_some_and(|v| !v.is_empty() && Some(v) == c.tags.0[n].as_ref())
                })
                .chain(file);
            let matched = if any && (prefix > 0 || fields.contains(&true)) {
                checks.any(|m| m)
            } else {
                checks.all(|m| m)
            };
            matched.then_some((i, c.path.as_path(), c.offset))
        })
    }

    /// Recheck identity and timing before changing the session. No media is written.
    pub fn replace(
        &self,
        doc: &mut Session,
        project: &Path,
        at: (usize, usize),
        index: usize,
        watch: &Watch,
    ) -> Result<()> {
        let parts = self.replacement(doc, project, at, index, watch)?;
        doc.tracks[at.0].clips.splice(at.1..=at.1, parts);
        Ok(())
    }
    /// Prepare a replacement on a worker thread. The caller must verify that
    /// the same guide and range are still selected before committing.
    pub fn replacement(
        &self,
        doc: &Session,
        project: &Path,
        at: (usize, usize),
        index: usize,
        watch: &Watch,
    ) -> Result<Vec<Clip>> {
        if self.needs_extraction(index) {
            return Err("Use Extract and Replace for a polyphonic recording".into());
        }
        self.plan(doc, project, at, index, watch)
    }

    pub fn needs_extraction(&self, index: usize) -> bool {
        self.channels.get(index).is_some_and(|c| c.width > 2)
    }
    /// Make a full-length mono channel copy on a worker. The caller owns
    /// the new file and must discard it if the edit is abandoned.
    pub fn extract(
        &self,
        doc: &Session,
        project: &Path,
        at: (usize, usize),
        index: usize,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<(Vec<Clip>, NewFile)> {
        if !self.needs_extraction(index) {
            return Err("Choose a polyphonic recording".into());
        }
        let mut parts = self.plan(doc, project, at, index, watch)?;
        let next = parts
            .iter_mut()
            .find(|c| c.start == self.guide.start)
            .ok_or("missing replacement")?;
        let channel = &self.channels[index];
        let side = channel.side.ok_or("missing channel")?;
        let reference = time_reference(&channel.path)?.ok_or("missing channel time")?;
        let reader = wav::open(&channel.path)?;
        let spec = reader.spec();
        if channel.width != spec.channels || spec.sample_rate != self.rate {
            return Err("the recording changed. Search again".into());
        }
        use hound::SampleFormat::{Float, Int};
        let samples: Box<dyn Iterator<Item = hound::Result<f32>>> =
            match (spec.sample_format, spec.bits_per_sample) {
                (Float, 32) => Box::new(reader.into_samples::<f32>()),
                (Int, bits @ (16 | 24)) => {
                    let scale = 2f32.powi(1 - i32::from(bits));
                    Box::new(
                        reader
                            .into_samples::<i32>()
                            .map(move |n| n.map(|v| v as f32 * scale)),
                    )
                }
                _ => return Err("Extraction requires 16/24-bit PCM or 32-bit float".into()),
            };
        let root = parent(project).canonicalize()?;
        let folder = root.join("Audio Files");
        fs::create_dir_all(&folder)?;
        if folder.canonicalize()? != folder {
            return Err("Audio Files must be a directory in this session".into());
        }
        let temp = tempfile::Builder::new()
            .suffix(".wav")
            .tempfile_in(&folder)?;
        let mut out = WavTake::new(temp.as_file(), 1, self.rate)?;
        let mut total = 0u64;
        for x in samples {
            if total.is_multiple_of(65536) {
                watch.go_on()?;
            }
            let x = x?;
            if total % u64::from(channel.width) == u64::from(side) {
                if !x.is_finite() {
                    return Err("non-finite sample in selected channel".into());
                }
                out.write_sample(x)?;
            }
            total += 1;
        }
        if total != channel.frames * u64::from(channel.width)
            || watch.hash(&channel.path)? != channel.digest
            || watch.hash(&root.join(&self.guide.media))? != self.source
        {
            return Err("the recording changed. Search again".into());
        }
        out.finalize()?;
        drop(out);
        stamp(temp.as_file(), reference)?;
        next.sha256 = Some(watch.hash(temp.path())?);
        next.props.channel = None;
        let stem = channel
            .path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .take(40)
            .collect::<String>();
        let made = render::keep(
            temp,
            &folder,
            &format!("{stem} Ch {}", side + 1),
            (reserved, watch),
        )?;
        next.media = portable_path(&made, &root);
        Ok((parts, made))
    }

    fn plan(
        &self,
        doc: &Session,
        project: &Path,
        at: (usize, usize),
        index: usize,
        watch: &Watch,
    ) -> Result<Vec<Clip>> {
        let original = self.original.as_deref().unwrap_or(&self.guide);
        let channel = self
            .channels
            .get(index)
            .ok_or("choose a matching channel")?;
        if self.project != project || self.rate != doc.sample_rate || doc.clip(at)? != original {
            return Err("the guide changed. Search again".into());
        }
        if doc.whole_clips(&[at].into())?.len() != 1 {
            return Err("choose a single mono guide".into());
        }
        doc.tracks[at.0].thawed()?;
        self.guide.movable()?;
        let source = parent(project).join(&self.guide.media);
        let (guide, _, _) = timing(&source, self.rate)?.ok_or("missing guide time")?;
        let (other, frames, _) = timing(&channel.path, self.rate)?.ok_or("missing channel time")?;
        if frames != channel.frames
            || guide.checked_add(self.guide.offset) != other.checked_add(channel.offset)
            || watch.hash(&source)? != self.source
            || watch.hash(&channel.path)? != channel.digest
        {
            return Err("a recording changed. Search again".into());
        }
        let mut next = self.guide.clone();
        let by = i128::from(channel.offset) - i128::from(next.offset);
        let shift = |n: u64| -> Result<u64> {
            let value = u64::try_from(i128::from(n) + by)
                .ok()
                .filter(|&x| x <= frames);
            value.ok_or_else(|| "a clip edit would fall outside the matching recording".into())
        };
        if let Some(f) = &mut next.fades {
            f.first = shift(f.first)?;
            f.end = shift(f.end)?;
        }
        let props = &mut next.props;
        props.sync = props.sync.map(shift).transpose()?;
        props.events = props
            .events
            .iter()
            .copied()
            .map(shift)
            .collect::<Result<_>>()?;
        if let Some(stamp) = &mut props.user_stamp {
            *stamp = (i128::from(*stamp) - by).rem_euclid(i128::from(self.rate) * 86400) as u64;
        }
        for line in props
            .bypassed
            .iter_mut()
            .map(|b| &mut b.line)
            .chain([&mut props.line])
        {
            for p in Arc::make_mut(line) {
                p.frame = shift(p.frame)?;
            }
        }
        next.media = portable_path(&channel.path, &parent(project).canonicalize()?);
        next.sha256 = Some(channel.digest.clone());
        next.offset = channel.offset;
        next.props.channel = channel.side;
        next.props.recorded_on = None;
        watch.go_on()?;
        if self.original.is_none() {
            return Ok(vec![next]);
        }
        let mut parts = Vec::with_capacity(3);
        parts.extend(takes::portion(original, 0..next.start)?);
        let end = next
            .start
            .checked_add(next.frames)
            .ok_or("field edit end overflow")?;
        parts.push(next);
        parts.extend(takes::portion(original, end..u64::MAX)?);
        Ok(parts)
    }
}
