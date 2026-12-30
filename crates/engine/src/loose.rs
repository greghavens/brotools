//! Clips that belong to the session without being on a track.
use super::*;
use std::collections::BTreeSet;

impl Session {
    /// A clip for each finished file, or for each two of them with `pairs`,
    /// where the sides of a stereo sound follow one another.
    pub fn clips_of(
        &self,
        project: &Path,
        files: &[NewFile],
        at: u64,
        pairs: bool,
    ) -> Result<Vec<Clip>> {
        let root = parent(project).canonicalize()?;
        let known = |file: &NewFile| -> Result<_> {
            let full = file.canonicalize()?;
            let (spec, frames) = wav::inspect(&full)?;
            if spec.sample_rate != self.sample_rate || frames == 0 {
                return Err(format!("{} does not fit this session", full.display()).into());
            }
            Ok((portable_path(&full, &root), file_sha256(&full)?, frames))
        };
        let sides = if pairs { 2 } else { 1 };
        let clip = |files: &[NewFile]| -> Result<Clip> {
            let (media, sha256, frames) = known(&files[0])?;
            let right = match files.get(1) {
                None => None,
                Some(file) => {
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
            Ok(Clip {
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
            })
        };
        files.chunks(sides).map(clip).collect()
    }
    /// Put a copy of a clip on an audio track. It takes the place of what is
    /// there or, with `shuffle`, makes room at the nearest edge of a clip.
    /// Returns where it went.
    pub fn lay_clip(&mut self, clip: &Clip, track: usize, at: u64, shuffle: bool) -> Result<u64> {
        let on = self.tracks.get(track).ok_or("choose an audio track")?;
        if on.kind() != Kind::Audio {
            return Err(format!("{} holds no audio clips", on.name).into());
        }
        if clip.frames == 0 {
            return Err("this clip is empty".into());
        }
        let edges = on.clips.iter().flat_map(|c| [c.start, c.end()]);
        let at = match shuffle {
            true => edges
                .chain([0])
                .min_by_key(|edge| edge.abs_diff(at))
                .unwrap_or(0),
            false => at,
        };
        let end = at.checked_add(clip.frames).ok_or("timeline overflow")?;
        let own = BTreeSet::from([track]);
        let lane = self.linked([track]).into_iter().collect::<Vec<_>>();
        self.staged(|doc| {
            if shuffle {
                doc.make_room(&own, at, clip.frames)?;
            } else {
                doc.clear_range(&own, at..end, false)?;
            }
            for &t in &lane {
                // Each side of a pair plays its own side of the sound.
                let side = doc.tracks[t].take.map_or(0, |take| take.side);
                let mut new = clip.clone();
                new.start = at;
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
