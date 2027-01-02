//! Pending Elastic Audio files made on the take-finishing worker.
use super::*;
use brotools_engine::{Live, MediaPool, Watch, file_sha256, inspect_wav};

struct Change {
    track: usize,
    index: usize,
    before: Clip,
    after: Clip,
}

#[derive(Default)]
pub(in crate::desktop) struct Rendered {
    inside: BTreeSet<usize>,
    changes: Vec<Change>,
    files: Vec<NewFile>,
    issue: Option<String>,
    kept: Cell<bool>,
}

impl Drop for Rendered {
    fn drop(&mut self) {
        if !self.kept.get() && !self.files.is_empty() {
            let _ = brotools_engine::discard(&self.files, "Unplaced Elastic Audio".into());
        }
    }
}

impl Rendered {
    pub(in crate::desktop) fn prepare(
        doc: Session,
        woven: &Woven,
        recording: &BTreeSet<usize>,
        project: &Path,
        reserved: &Reserved,
    ) -> Self {
        let mut pending = Self::default();
        if let Err(e) = pending.render(doc, woven, recording, project, reserved) {
            pending.issue = Some(format!("Kept the existing Elastic Audio files. {e}"));
        }
        pending
    }

    fn render(
        &mut self,
        mut doc: Session,
        woven: &Woven,
        recording: &BTreeSet<usize>,
        project: &Path,
        reserved: &Reserved,
    ) -> Result<()> {
        self.inside = woven
            .iter()
            .filter_map(|(&t, (_, out))| out.is_ok().then_some(t))
            .collect();
        let updates = source_updates(&doc, &self.inside, woven);
        if updates.is_empty() {
            return Ok(());
        }
        let root = project.parent().ok_or("no session folder")?;
        let mut places = Vec::new();
        for (t, track) in doc.tracks.iter_mut().enumerate() {
            if recording.contains(&t)
                || track.frozen.is_some()
                || track.props.aside
                || track.props.real_time
                || track.take.is_some_and(|p| p.side != 0 || p.lane != 0)
            {
                continue;
            }
            for (i, c) in track.clips.iter_mut().enumerate() {
                let Some(warp) = c.props.warp.as_ref() else {
                    continue;
                };
                if warp.live.is_some()
                    || c.media == warp.media
                    || track.props.elastic != Some(warp.how)
                    || c.right.is_some() != warp.right.is_some()
                {
                    continue;
                }
                // The existing render supplies playback length, while all
                // source coordinates and identities come from its warp.
                let mut live = c.clone();
                let Some(map) = live.props.warp.as_mut() else {
                    continue;
                };
                live.media.clone_from(&map.media);
                live.sha256.clone_from(&map.sha256);
                live.right.clone_from(&map.right);
                map.live = Some(Live { frames: c.frames });
                let Some(mut changed) = live_update(&live, &updates) else {
                    continue;
                };
                let mut length = None;
                for (media, hash) in c.files() {
                    let path = root.join(media);
                    let (spec, n) = inspect_wav(&path)?;
                    if spec.sample_rate != doc.sample_rate
                        || length.replace(n).is_some_and(|old| old != n)
                        || hash != Some(file_sha256(&path)?.as_str())
                    {
                        return Err("a rendered recording changed".into());
                    }
                }
                let frames = length.ok_or("missing render")?;
                if c.offset.checked_add(c.frames).is_none_or(|n| n > frames) {
                    return Err("the clip exceeds its render".into());
                }
                changed
                    .props
                    .warp
                    .as_mut()
                    .ok_or("missing source map")?
                    .live = Some(Live { frames });
                self.changes.push(Change {
                    track: t,
                    index: i,
                    before: c.clone(),
                    after: changed.clone(),
                });
                *c = changed;
                places.push((t, i));
            }
        }
        if places.is_empty() {
            return Ok(());
        }
        self.files = doc.process_clips(
            project,
            &mut MediaPool::default(),
            &places,
            reserved,
            &Watch::default(),
        )?;
        for change in &mut self.changes {
            let next = &doc.tracks[change.track].clips[change.index];
            if next.props.warp.as_ref().is_none_or(|w| w.live.is_some())
                || next.media == change.before.media
            {
                return Err("a stretch could not be rendered".into());
            }
            change.after = next.clone();
        }
        Ok(())
    }

    // Validate the entire batch after placing the combined takes. Release
    // ownership of the files only when the session refresh also succeeded.
    pub(in crate::desktop) fn stage(
        &self,
        doc: &mut Session,
        inside: &BTreeSet<usize>,
    ) -> Result<bool> {
        if let Some(issue) = &self.issue {
            return Err(issue.clone().into());
        }
        if self.changes.is_empty() {
            return Ok(false);
        }
        if inside != &self.inside
            || self.files.iter().any(|f| !f.ours(f))
            || self.changes.iter().any(|c| {
                doc.tracks.get(c.track).is_none_or(|track| {
                    track.frozen.is_some()
                        || track.props.real_time
                        || track.props.aside
                        || track.take.is_some_and(|p| p.side != 0 || p.lane != 0)
                        || track.props.elastic != c.before.props.warp.as_ref().map(|w| w.how)
                        || track.clips.get(c.index) != Some(&c.before)
                })
            })
        {
            return Err("The take or a rendered clip changed. Kept the original renders.".into());
        }
        for c in &self.changes {
            doc.tracks[c.track].clips[c.index] = c.after.clone();
        }
        Ok(true)
    }

    pub(in crate::desktop) fn keep(&self) {
        self.kept.set(true);
    }
}
