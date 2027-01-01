//! Prints what the clips of a range play into one new file per track.
use super::*;
use std::{collections::BTreeSet, ops::Range};

impl Session {
    /// Print the Clip List sound of each clip, retaining its channel count even
    /// when both channels carry identical samples. No track processing is used.
    pub fn export_listed(
        &self,
        project: &Path,
        clips: &[Clip],
        folder: &Path,
        reserved: &Reserved,
    ) -> Result<Vec<NewFile>> {
        if clips.is_empty() {
            return Err("select audio clips first".into());
        }
        let root = folder.canonicalize()?;
        let mut made = Vec::new();
        let render = |clip: &Clip| -> Result<NewFile> {
            if clip.holds_notes() {
                return Err("choose audio clips to export".into());
            }
            let wide = clip.is_wide(project)?;
            let mut one = clip.off_track();
            one.start = 0;
            let mut track = Track::blank(&clip.listed_name());
            track.clips.push(one);
            let lone = Session {
                version: self.version,
                sample_rate: self.sample_rate,
                tracks: vec![track],
                minimum_frames: Some(clip.frames),
                locations: vec![],
                grouping: Default::default(),
                timecode: Default::default(),
                pan_depth: Default::default(),
                bit_depth: Default::default(),
                song: None,
                split_stereo: false,
                bar_offset: 0,
                container: Default::default(),
                outputs: vec![],
                loose: vec![],
                video: None,
            };
            lone.print(
                project,
                &mut MediaPool::default(),
                &root,
                0..clip.frames,
                wide,
                reserved,
            )
        };
        for clip in clips {
            match render(clip) {
                Ok(file) => made.push(file),
                Err(e) => return Err(discard(&made, e)),
            }
        }
        Ok(made)
    }
    /// Replace everything in this range by one clip per track, blank space
    /// included. Clip gain, fades and clip mutes are printed, the mixer and its
    /// automation are not. The new files sit beside the session, and existing
    /// ones are never written to. Names in `reserved` belong to files that undo
    /// may still need, present or not. Returns the new files.
    pub fn consolidate_clips(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        reserved: &Reserved,
    ) -> Result<Vec<PathBuf>> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        let root = parent(project).canonicalize()?;
        let mut files = Vec::new();
        let done = self.staged(|doc| {
            let lanes = doc.lanes(tracks)?;
            let heard = |lane: &&Vec<usize>| {
                let clips = &doc.tracks[lane[0]].clips;
                clips.iter().any(|c| c.overlaps(&range))
            };
            let lanes = lanes.iter().filter(heard).flatten();
            let lanes = lanes.copied().collect::<BTreeSet<_>>();
            if lanes.is_empty() {
                return Err("select clips to consolidate".into());
            }
            // Refuses locked clips before any audio is rendered.
            let mut next = doc.clone();
            next.clear_range(&lanes, range.clone(), false)?;
            for &t in &lanes {
                let track = &doc.tracks[t];
                let mut lone = Track::blank(&track.name);
                let clips = track.clips.iter().filter(|c| c.overlaps(&range));
                lone.clips = clips.cloned().collect();
                let (file, sha256) =
                    doc.print_range((project, &root), pool, lone, range.clone(), reserved)?;
                files.push(file.clone());
                next.tracks[t].clips.push(Clip {
                    muted: false,
                    sha256: Some(sha256),
                    media: portable_path(&file, &root),
                    right: None,
                    start: range.start,
                    offset: 0,
                    frames: range.end - range.start,
                    gain: 1.,
                    fades: None,
                    props: Default::default(),
                });
            }
            *doc = next;
            Ok(())
        });
        if let Err(e) = done {
            // Only files made just now, which nothing refers to.
            for file in &files {
                let _ = std::fs::remove_file(file);
            }
            return Err(e);
        }
        Ok(files)
    }
    /// Writes what one track plays by itself in this time into a new file.
    pub(super) fn print_range(
        &self,
        (project, root): (&Path, &Path),
        pool: &mut MediaPool,
        lone: Track,
        range: Range<u64>,
        reserved: &Reserved,
    ) -> Result<(PathBuf, String)> {
        let lone = Session {
            version: self.version,
            locations: vec![],
            minimum_frames: Some(range.end),
            sample_rate: self.sample_rate,
            tracks: vec![lone],
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
        };
        // Listen first, since two equal channels go into a mono file.
        let mut stereo = false;
        let player = lone.audition(project, pool)?;
        player.blocks_in(range.clone(), |_, frames| {
            stereo |= frames.iter().any(|x| x[0].to_bits() != x[1].to_bits());
            Ok(())
        })?;
        let file = lone.print(project, pool, root, range, stereo, reserved)?;
        match file_sha256(&file) {
            Ok(sha256) => Ok((file.to_path_buf(), sha256)),
            Err(e) => Err(discard(&[file], e)),
        }
    }
    /// Writes under the first name that is free, after the only track here.
    fn print(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        root: &Path,
        range: Range<u64>,
        stereo: bool,
        reserved: &Reserved,
    ) -> Result<NewFile> {
        let channels = if stereo { 2 } else { 1 };
        if range.end - range.start > (u64::from(u32::MAX) - 128) / (4 * u64::from(channels)) {
            return Err("the range is too long for one WAV file".into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(root)?;
        let mut writer = hound::WavWriter::new(
            BufWriter::new(temp.as_file_mut()),
            hound::WavSpec {
                channels,
                sample_rate: self.sample_rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?;
        let player = self.audition(project, pool)?;
        player.blocks_in(range, |_, frames| {
            for x in frames.iter().flat_map(|x| &x[..usize::from(channels)]) {
                if !x.is_finite() {
                    return Err("the clips are too loud to print".into());
                }
                writer.write_sample(*x)?;
            }
            Ok(())
        })?;
        writer.finalize()?;
        temp.as_file().sync_all()?;
        let safe = |c: char| {
            if c.is_alphanumeric() || " -_".contains(c) {
                c
            } else {
                '_'
            }
        };
        let name = self.tracks[0]
            .name
            .chars()
            .take(80)
            .map(safe)
            .collect::<String>();
        let name = match name.trim() {
            "" => "Audio",
            name => name,
        };
        for n in 1..=MAX_FILES {
            let path = root.join(format!("{name}-{n:02}.wav"));
            if reserved.contains(&path) {
                continue;
            }
            match NewFile::publish(temp, path) {
                Ok(file) => return Ok(file),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
                Err(e) => return Err(e.error.into()),
            }
        }
        Err("no free file name beside the session".into())
    }
}
const MAX_FILES: u32 = 100_000;
