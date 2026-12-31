//! Prints what the clips of a range play into one new file per track.
use super::*;
use std::{collections::BTreeSet, ops::Range};

impl Session {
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
                let mut lone = Track::auxiliary(track.name.clone());
                lone.routing.auxiliary = false;
                let clips = track.clips.iter().filter(|c| c.overlaps(&range));
                lone.clips = clips.cloned().collect();
                let lone = Session {
                    version: doc.version,
                    locations: vec![],
                    minimum_frames: Some(range.end),
                    sample_rate: doc.sample_rate,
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
                };
                // Listen first, since two equal channels go into a mono file.
                let mut stereo = false;
                let player = lone.audition(project, pool)?;
                player.blocks_in(range.clone(), |_, frames| {
                    stereo |= frames.iter().any(|x| x[0].to_bits() != x[1].to_bits());
                    Ok(())
                })?;
                let file = lone.print(project, pool, &root, range.clone(), stereo, reserved)?;
                let sha256 = file_sha256(&file);
                files.push(file.clone());
                next.tracks[t].clips.push(Clip {
                    muted: false,
                    sha256: Some(sha256?),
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
    /// Writes under the first name that is free, after the only track here.
    fn print(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        root: &Path,
        range: Range<u64>,
        stereo: bool,
        reserved: &Reserved,
    ) -> Result<PathBuf> {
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
            match temp.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
                Err(e) => return Err(e.error.into()),
            }
        }
        Err("no free file name beside the session".into())
    }
}
const MAX_FILES: u32 = 100_000;
