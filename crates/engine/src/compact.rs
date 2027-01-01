//! Clip List compaction. All placements of a row share the same new recording.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

struct Copies<'a> {
    root: PathBuf,
    folder: PathBuf,
    rate: u32,
    reserved: &'a Reserved,
    watch: &'a Watch,
    files: Vec<NewFile>,
    made: BTreeMap<(PathBuf, u64, u64), (PathBuf, String, String)>,
}
impl Copies<'_> {
    fn slice(
        &mut self,
        media: &mut PathBuf,
        hash: &mut Option<String>,
        start: u64,
        end: u64,
    ) -> Result<()> {
        let source = self.root.join(&*media);
        let id = (source.clone(), start, end);
        if !self.made.contains_key(&id) {
            let before = self.watch.hash(&source)?;
            if hash.as_ref().is_some_and(|h| h != &before) {
                return Err("source recording has changed".into());
            }
            let mut reader = wav::open(&source)?;
            let spec = reader.spec();
            if spec.sample_rate != self.rate
                || !(1..=2).contains(&spec.channels)
                || end > u64::from(reader.duration())
                || start >= end
            {
                return Err("the compacted range does not fit its recording".into());
            }
            if start == 0 && end == u64::from(reader.duration()) {
                return Ok(());
            }
            let depth = match (spec.sample_format, spec.bits_per_sample) {
                (hound::SampleFormat::Int, 16) => Depth::Int16,
                (hound::SampleFormat::Int, 24) => Depth::Int24,
                (hound::SampleFormat::Float, 32) => Depth::Float,
                _ => return Err("Compact needs 16 or 24 bit PCM or 32 bit float audio".into()),
            };
            let mut tmp = tempfile::NamedTempFile::new_in(&self.folder)?;
            let mut writer =
                WavTake::with_depth(tmp.as_file_mut(), spec.channels, self.rate, depth)?;
            let count = u64::from(spec.channels);
            let mut samples: Box<dyn Iterator<Item = hound::Result<f32>> + '_> =
                match spec.sample_format {
                    hound::SampleFormat::Float => Box::new(reader.samples::<f32>()),
                    hound::SampleFormat::Int => {
                        let scale = 2f32.powi(1 - i32::from(spec.bits_per_sample));
                        Box::new(
                            reader
                                .samples::<i32>()
                                .map(move |v| v.map(|n| n as f32 * scale)),
                        )
                    }
                };
            for n in 0..end * count {
                if n % 8192 == 0 {
                    self.watch.go_on()?;
                }
                let value = samples.next().ok_or("recording ended too early")??;
                if n >= start * count {
                    if !value.is_finite() {
                        return Err("non-finite audio".into());
                    }
                    writer.write_sample(value)?;
                }
            }
            writer.finalize()?;
            drop(writer);
            if let Some(stamp) = wav::time_reference(&source)? {
                let day = wav::day(self.rate);
                if stamp >= day {
                    return Err("invalid original time stamp".into());
                }
                wav::stamp(tmp.as_file(), (stamp + start) % day)?;
            }
            if self.watch.hash(&source)? != before {
                return Err("source changed while compacting".into());
            }
            tmp.as_file().sync_all()?;
            let digest = self.watch.hash(tmp.path())?;
            let stem = media.file_stem().unwrap_or_default().to_string_lossy();
            for n in 1..=100000 {
                let path = self.folder.join(format!("{stem}-Compact-{n:02}.wav"));
                if self.reserved.contains(&path) {
                    continue;
                }
                match NewFile::publish(tmp, path) {
                    Ok(file) => {
                        self.made.insert(
                            id.clone(),
                            (portable_path(&file, &self.root), digest, before),
                        );
                        self.files.push(file);
                        break;
                    }
                    Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => tmp = e.file,
                    Err(e) => return Err(e.error.into()),
                }
            }
        }
        let (path, digest, before) = self
            .made
            .get(&id)
            .ok_or("no free name for compacted recording")?;
        if hash.as_ref().is_some_and(|h| h != before) {
            return Err("conflicting source identities".into());
        }
        media.clone_from(path);
        *hash = Some(digest.clone());
        Ok(())
    }
    fn change(&mut self, clip: &mut Clip, start: u64, end: u64) -> Result<()> {
        clip.editable()?;
        if clip.holds_notes() || clip.props.warp.is_some() {
            return Err("choose audio clips without Elastic Audio".into());
        }
        let name = clip.listed_name();
        let old = clip.media.clone();
        let other = clip.right.clone();
        self.slice(&mut clip.media, &mut clip.sha256, start, end)?;
        if let Some(r) = &mut clip.right {
            self.slice(&mut r.media, &mut r.sha256, start, end)?;
        }
        if old == clip.media && other == clip.right {
            return Ok(());
        }
        clip.props.name = Some(name);
        clip.offset -= start;
        if start != 0 {
            clip.props.events = clip.props.events.iter().map(|p| p - start).collect();
        }
        if let Some(f) = &mut clip.fades {
            f.first -= start;
            f.end -= start;
        }
        if let Some(sync) = &mut clip.props.sync {
            *sync -= start;
        }
        if let Some(stamp) = &mut clip.props.user_stamp {
            let day = wav::day(self.rate);
            *stamp = (*stamp % day + start) % day;
        }
        for p in Arc::make_mut(&mut clip.props.line) {
            p.frame -= start;
        }
        if let Some(b) = &mut clip.props.bypassed {
            for p in Arc::make_mut(&mut b.line) {
                p.frame -= start;
            }
        }
        Ok(())
    }
}
impl Fetched {
    /// Reduce the copies prepared for an import to the selected source spans.
    /// On failure remove only files created by this import.
    pub fn consolidate_import(
        mut self,
        project: &Path,
        folder: &Path,
        what: &SessionData,
        handles: u64,
        reserved: &Reserved,
        watch: &Watch,
    ) -> Result<Self> {
        let mut copies = Copies {
            root: editor::whole(parent(project)),
            folder: editor::whole(folder),
            rate: self.session.sample_rate,
            reserved,
            watch,
            files: vec![],
            made: BTreeMap::new(),
        };
        let mut run = || -> Result<()> {
            watch.go_on()?;
            if what.main == MainPlaylist::Leave && !what.data.contains(&TrackData::Media) {
                return Ok(());
            }
            if !self.missing.is_empty() {
                return Err("consolidation needs all selected recordings online".into());
            }
            for i in self.session.chosen_tracks(what) {
                let track = &mut self.session.tracks[i];
                for clip in &mut track.clips {
                    watch.go_on()?;
                    if clip.holds_notes() {
                        continue;
                    }
                    let mut start = clip.offset.saturating_sub(handles);
                    let mut end = clip
                        .offset
                        .checked_add(clip.frames)
                        .ok_or("invalid clip length")?;
                    let mut available = u64::MAX;
                    for (path, _) in clip.sources() {
                        let reader = wav::open(&copies.root.join(path))?;
                        available = available.min(u64::from(reader.duration()));
                    }
                    if end > available {
                        return Err("clip exceeds its recording".into());
                    }
                    end = end.saturating_add(handles).min(available);
                    if clip.props.effects.is_some() {
                        start = 0;
                    }
                    if let Some(f) = clip.fades {
                        start = start.min(f.first);
                        end = end.max(f.end);
                    }
                    let points = clip
                        .props
                        .line
                        .iter()
                        .chain(clip.props.bypassed.iter().flat_map(|b| b.line.iter()));
                    for at in points.map(|p| p.frame).chain(clip.props.sync) {
                        start = start.min(at);
                        end = end.max(at.saturating_add(1));
                    }
                    for &event in &clip.props.events {
                        start = start.min(event);
                        end = end.max(event.saturating_add(1));
                    }
                    // Keep the complete fetched recordings if an edit extends past
                    // the playable span. Never truncate or relocate that edit.
                    if end > available {
                        continue;
                    }
                    copies.change(clip, start, end)?;
                }
            }
            watch.go_on()
        };
        let result = run();
        self.files.extend(copies.files);
        if let Err(e) = result {
            return Err(discard(&self.files, e));
        }
        let paths = self.session.session_media(what);
        let (keep, unused): (Vec<_>, Vec<_>) = self
            .files
            .into_iter()
            .partition(|file| paths.contains(&portable_path(file, &copies.root)));
        let left = discard(&unused, "".into()).to_string();
        if !left.is_empty() {
            return Err(discard(
                &keep,
                format!("Could not clean up import copies{left}").into(),
            ));
        }
        self.files = keep;
        Ok(self)
    }
}
impl Session {
    /// Give each selected row a recording of its own. Keep previous paths usable
    /// by saved sessions, other placements and undo history.
    pub fn name_recordings(
        &mut self,
        project: &Path,
        named: &BTreeMap<Row, String>,
        reserved: &Reserved,
    ) -> Result<Vec<NewFile>> {
        let root = parent(project).canonicalize()?;
        let folder = root.join("Audio Files");
        std::fs::create_dir_all(&folder)?;
        let folder = folder.canonicalize()?;
        let mut next = self.clone();
        next.rename_listed(named)?;
        let all = self.clip_list();
        let mut files = vec![];
        let mut taken = BTreeSet::new();
        let mut run = || -> Result<()> {
            for (row, name) in named {
                let name = name.trim();
                if name.is_empty()
                    || name.ends_with('.')
                    || !name
                        .chars()
                        .all(|c| c.is_alphanumeric() || " _-().".contains(c))
                {
                    return Err(format!("choose a portable file name for {name}").into());
                }
                let item = all.get(row).ok_or("clip is no longer listed")?;
                let mut made = BTreeMap::<PathBuf, (PathBuf, String)>::new();
                let mut copy = |path: &mut PathBuf, hash: &mut Option<String>| -> Result<()> {
                    if !made.contains_key(path) {
                        let suffix = if row.right.as_ref().is_none_or(|r| r == &row.media) {
                            ""
                        } else if path == &row.media {
                            ".L"
                        } else {
                            ".R"
                        };
                        let ext = path
                            .extension()
                            .and_then(|s| s.to_str())
                            .filter(|e| {
                                !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric())
                            })
                            .ok_or("recording needs a file extension")?;
                        let to = folder.join(format!("{name}{suffix}.{ext}"));
                        if reserved.contains(&to)
                            || !taken.insert(to.to_string_lossy().to_lowercase().to_uppercase())
                        {
                            return Err(format!(
                                "recording name is already in use: {}",
                                to.display()
                            )
                            .into());
                        }
                        let from = root.join(&*path);
                        let mut tmp = tempfile::NamedTempFile::new_in(&folder)?;
                        let digest =
                            assets::drain(&std::fs::File::open(&from)?, &from, tmp.as_file_mut())?;
                        tmp.as_file().sync_all()?;
                        {
                            let reader = wav::open(tmp.path())?;
                            if reader.spec().sample_rate != self.sample_rate
                                || row.offset.saturating_add(row.frames)
                                    > u64::from(reader.duration())
                            {
                                return Err(
                                    "recording does not fit this clip or session rate".into()
                                );
                            }
                        }
                        let file = NewFile::publish(tmp, to).map_err(|e| e.error)?;
                        made.insert(path.clone(), (portable_path(&file, &root), digest));
                        files.push(file);
                    }
                    let (to, digest) = made.get(path).ok_or("missing recording copy")?;
                    if hash.as_ref().is_some_and(|h| h != digest) {
                        return Err("recording has changed".into());
                    }
                    path.clone_from(to);
                    *hash = Some(digest.clone());
                    Ok(())
                };
                let mut change = |clip: &mut Clip| -> Result<()> {
                    clip.editable()?;
                    if clip.holds_notes() || clip.props.warp.is_some() {
                        return Err("choose audio clips without Elastic Audio".into());
                    }
                    clip.props.name = Some(name.into());
                    copy(&mut clip.media, &mut clip.sha256)?;
                    if let Some(right) = &mut clip.right {
                        copy(&mut right.media, &mut right.sha256)?;
                    }
                    Ok(())
                };
                for &(i, j) in item.spots.iter().chain(&item.aside) {
                    self.tracks[i].thawed()?;
                    change(&mut next.tracks[i].clips[j])?;
                }
                for &i in &item.loose {
                    change(&mut next.loose[i])?;
                }
            }
            if files.is_empty() || next.clip_list().len() != all.len() {
                return Err("choose recordings that keep the same clip grouping".into());
            }
            Ok(())
        };
        if let Err(error) = run() {
            return Err(discard(&files, error));
        }
        *self = next;
        Ok(files)
    }
    /// Preserve all source material needed by fades, sync points and clip gain.
    pub fn compact_listed(
        &mut self,
        project: &Path,
        rows: &BTreeSet<Row>,
        reserved: &Reserved,
    ) -> Result<Vec<NewFile>> {
        let root = parent(project).canonicalize()?;
        let folder = root.join("Audio Files");
        std::fs::create_dir_all(&folder)?;
        let mut copies = Copies {
            root,
            folder: folder.canonicalize()?,
            rate: self.sample_rate,
            reserved,
            watch: &Watch::default(),
            files: vec![],
            made: BTreeMap::new(),
        };
        let mut next = self.clone();
        let all = self.clip_list();
        let mut run = || -> Result<()> {
            for row in rows {
                let item = all
                    .get(row)
                    .ok_or("the selected clip is no longer listed")?;
                let places = || item.spots.iter().chain(&item.aside);
                let clips = places()
                    .map(|&(t, c)| &self.tracks[t].clips[c])
                    .chain(item.loose.iter().map(|&n| &self.loose[n]));
                let (mut start, mut end) = (
                    row.offset,
                    row.offset
                        .checked_add(row.frames)
                        .ok_or("source range overflow")?,
                );
                for clip in clips {
                    if clip.props.effects.is_some() {
                        start = 0;
                    }
                    if let Some(f) = clip.fades {
                        start = start.min(f.first);
                        end = end.max(f.end);
                    }
                    let points = clip
                        .props
                        .line
                        .iter()
                        .chain(clip.props.bypassed.iter().flat_map(|b| b.line.iter()));
                    for at in points
                        .map(|p| p.frame)
                        .chain(clip.props.sync)
                        .chain(clip.props.events.iter().copied())
                    {
                        start = start.min(at);
                        end = end.max(at.saturating_add(1));
                    }
                }
                for &(i, j) in places() {
                    self.tracks[i].thawed()?;
                    copies.change(&mut next.tracks[i].clips[j], start, end)?;
                }
                for &n in &item.loose {
                    copies.change(&mut next.loose[n], start, end)?;
                }
            }
            if copies.files.is_empty() {
                return Err("the selected clips already use their full recordings".into());
            }
            if next.clip_list().len() != all.len() {
                return Err("compacting would change the clip list grouping".into());
            }
            Ok(())
        };
        if let Err(e) = run() {
            return Err(discard(&copies.files, e));
        }
        *self = next;
        Ok(copies.files)
    }
}
