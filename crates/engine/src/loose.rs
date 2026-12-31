//! Clips that belong to the session without being on a track.
use super::*;
use std::collections::BTreeSet;

/// No clip is put down that ends later. This is as far as the time of a sample is
/// exact in every place that shows it.
pub const LATEST: u64 = 1 << 53;
impl Session {
    /// A clip for each finished sound, be it in one file or in one for each side.
    pub fn clips_of(
        &self,
        project: &Path,
        files: &[NewFile],
        at: u64,
        watch: &Watch,
    ) -> Result<Vec<Clip>> {
        let root = parent(project).canonicalize()?;
        let known = |file: &NewFile| -> Result<_> {
            let shown = file.display();
            let full = file.canonicalize()?;
            let (spec, frames) = wav::inspect(&full)?;
            if spec.sample_rate != self.sample_rate || frames == 0 {
                return Err(format!("{shown} does not fit this session").into());
            }
            let sha256 = watch.hash(&full)?;
            // What was read has to be what the bounce made.
            if !file.ours(file) {
                return Err(format!("{shown} was changed meanwhile").into());
            }
            Ok((portable_path(&full, &root), sha256, frames))
        };
        let mut clips = Vec::new();
        let mut files = files.iter();
        while let Some(file) = files.next() {
            let (media, sha256, frames) = known(file)?;
            let right = match file.halved {
                false => None,
                true => {
                    let file = files.next().ok_or("one side of a sound is missing")?;
                    let (media, sha256, other) = known(file)?;
                    if other != frames {
                        return Err("the sides of a sound differ in length".into());
                    }
                    Some(Side {
                        media,
                        sha256: Some(sha256),
                    })
                }
            };
            clips.push(Clip {
                muted: false,
                sha256: Some(sha256),
                media,
                right,
                start: at,
                offset: 0,
                frames,
                fades: None,
                gain: 1.,
                props: Default::default(),
            });
        }
        Ok(clips)
    }
    /// What is wrong with the files of the clips that are on no track. They
    /// are not heard, so nothing else would notice.
    pub fn check_loose(&self, project: &Path) -> Vec<String> {
        let mut told = BTreeSet::new();
        for clip in &self.loose {
            for (media, sha256) in clip.files() {
                let full = parent(project).join(media);
                let sound = || -> Result<()> {
                    let (spec, frames) = wav::inspect(&full)?;
                    if spec.sample_rate != self.sample_rate {
                        return Err("another sample rate".into());
                    }
                    let end = clip.offset.checked_add(clip.frames);
                    if end.is_none_or(|end| end > frames) {
                        return Err("shorter than its clip".into());
                    }
                    if let Some(known) = sha256
                        && file_sha256(&full)? != known
                    {
                        return Err("not the same file any more".into());
                    }
                    Ok(())
                };
                if !full.exists() {
                    told.insert(format!("{} is missing", media.display()));
                } else if let Err(e) = sound() {
                    told.insert(format!("{}: {e}", media.display()));
                }
            }
        }
        told.into_iter().collect()
    }
    /// Where a clip goes that is let go here. With `shuffle` that is the
    /// nearest edge of a clip.
    pub fn landing(&self, track: usize, at: u64, shuffle: bool) -> u64 {
        let Some(on) = self.tracks.get(track).filter(|_| shuffle) else {
            return at;
        };
        let edges = on.clips.iter().flat_map(|c| [c.start, c.end()]);
        let edges = edges.chain([0]);
        edges.min_by_key(|edge| edge.abs_diff(at)).unwrap_or(0)
    }
    /// Put a copy of a clip on an audio track. It takes the place of what is
    /// there or, with `shuffle`, makes room where `landing` says, and with
    /// `follow` also in the automation. Returns where it went.
    pub fn lay_clip(
        &mut self,
        project: &Path,
        clip: &Clip,
        track: usize,
        at: u64,
        (shuffle, follow): (bool, bool),
    ) -> Result<u64> {
        let on = self.tracks.get(track).ok_or("choose an audio track")?;
        if on.kind() != Kind::Audio {
            return Err(format!("{} holds no audio clips", on.name).into());
        }
        if clip.frames == 0 {
            return Err("this clip is empty".into());
        }
        let at = self.landing(track, at, shuffle);
        let end = at.checked_add(clip.frames).ok_or("timeline overflow")?;
        let own = BTreeSet::from([track]);
        let lane = self.linked([track]).into_iter().collect::<Vec<_>>();
        // A mono strip plays the left side alone.
        if lane.len() == 1 && on.pan.is_some_and(|p| p.right.is_none()) {
            let whole = || wav::inspect(&parent(project).join(&clip.media));
            let wide =
                clip.right.is_some() || clip.props.channel.is_none() && whole()?.0.channels == 2;
            if wide {
                let name = &on.name;
                return Err(format!("this clip is stereo and {name} is a mono track").into());
            }
        }
        self.staged(|doc| {
            if shuffle {
                if follow {
                    doc.open_along(&own, at, clip.frames)?;
                }
                doc.make_room(&own, at, clip.frames)?;
            } else {
                doc.clear_range(&own, at..end, false)?;
            }
            for &t in &lane {
                // Each side of a pair plays its own side of the sound.
                let side = doc.tracks[t].take.map_or(0, |take| take.side);
                let mut new = clip.clone();
                new.start = at;
                // A copy of one clip is no part of the group it came from.
                new.props.groups.clear();
                new.props.ungrouped.clear();
                new.props.moved = 0;
                if lane.len() > 1 && new.right.is_some() {
                    let [left, right] = new.halves();
                    new = if side == 2 { right } else { left };
                } else if lane.len() > 1 && new.props.channel.is_none() {
                    new.props.channel = Some(u8::from(side == 2));
                }
                doc.tracks[t].thawed()?;
                doc.tracks[t].clips.push(new);
            }
            Ok(())
        })?;
        Ok(at)
    }
}
