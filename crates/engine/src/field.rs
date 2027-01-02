//! Field recorder channels. All disk access is on the control side.
use super::*;
use std::fs;

#[derive(Default)]
struct Tags([Option<String>; 6]);
impl Tags {
    fn load(path: &Path) -> Self {
        wav::ixml(path)
            .ok()
            .flatten()
            .and_then(|bytes| Self::parse(&bytes))
            .unwrap_or_default()
    }
    fn parse(bytes: &[u8]) -> Option<Self> {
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
        let mut tracks = 0;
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
                        tracks += 1;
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
                    } else if stack == ["BWFXML", "TRACK_LIST", "TRACK"] && tracks == 1 {
                        ["NAME", "CHANNEL_INDEX"]
                            .iter()
                            .position(|k| *k == key)
                            .map(|i| i + 4)
                    } else {
                        None
                    };
                    if let Some(i) = field {
                        if !leaf || tags.0[i].is_some() || value.len() > 1024 {
                            return None;
                        }
                        tags.0[i] = Some(value.trim().into());
                    }
                    leaf = false;
                }
                _ => {}
            }
        }
        if tracks != 1 {
            tags.0[4..].fill(None);
        }
        Some(tags)
    }
}
struct Channel {
    tags: Tags,
    path: PathBuf,
    digest: String,
    offset: u64,
    frames: u64,
}

/// Candidates have compatible timing. Only the user can confirm a performance.
pub struct FieldMatches {
    guide: Clip,
    tags: Tags,
    project: PathBuf,
    rate: u32,
    source: String,
    channels: Vec<Channel>,
    pub unreadable: usize,
}

fn timing(path: &Path, rate: u32) -> Result<Option<(u64, u64)>> {
    let Some(bwf) = broadcast(path)? else {
        return Ok(None);
    };
    let (spec, frames) = inspect_wav(path)?;
    Ok((spec.channels == 1 && spec.sample_rate == rate).then_some((bwf.time_reference, frames)))
}

impl Clip {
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
            || self.props.channel.is_some()
            || self.props.warp.is_some()
            || !self.props.groups.is_empty()
        {
            return Err("select one ungrouped mono guide clip without Elastic Audio".into());
        }
        self.movable()?;
        let guide = parent(project).join(&self.media).canonicalize()?;
        let (stamp, long) = timing(&guide, rate)?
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
                || path == guide
                || !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("wav") || e.eq_ignore_ascii_case("bwf"))
            {
                continue;
            }
            let (time, frames) = match timing(&path, rate) {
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
            if digest != source {
                channels.push(Channel {
                    tags: Tags::load(&path),
                    path,
                    digest,
                    offset,
                    frames,
                });
            }
        }
        channels.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(FieldMatches {
            guide: self.clone(),
            tags: Tags::load(&guide),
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
        let channel = self
            .channels
            .get(index)
            .ok_or("choose a matching channel")?;
        if self.project != project || self.rate != doc.sample_rate || doc.clip(at)? != &self.guide {
            return Err("the guide changed. Search again".into());
        }
        if doc.whole_clips(&[at].into())?.len() != 1 {
            return Err("choose a single mono guide".into());
        }
        doc.tracks[at.0].thawed()?;
        self.guide.movable()?;
        let source = parent(project).join(&self.guide.media);
        let (guide, _) = timing(&source, self.rate)?.ok_or("missing guide time")?;
        let (other, frames) = timing(&channel.path, self.rate)?.ok_or("missing channel time")?;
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
        doc.tracks[at.0].clips[at.1] = next;
        Ok(())
    }
}
