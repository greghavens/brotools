//! Cutting clips back to a cursor or selection, and joining cuts again.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trim {
    /// Drop what a clip plays ahead of this position.
    StartTo(u64),
    /// Drop what it plays from this position on.
    EndTo(u64),
    /// Keep only what plays in this range, of every clip that reaches into it.
    To(Range<u64>),
}

/// Which ends of a clip grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
    Both,
}

/// The part of a clip in this window. Fades at an edge follow it.
fn trimmed(clip: &Clip, window: &Range<u64>) -> Result<Option<Clip>> {
    let Some(mut out) = takes::portion(clip, window.clone())? else {
        return Ok(None);
    };
    let (was, now) = (clip.offset + clip.frames, out.offset + out.frames);
    if let Some(f) = &mut out.fades {
        let starts = f.first == clip.offset && out.offset != clip.offset;
        let ends = f.end == was && now != was;
        if starts {
            f.first = out.offset;
        }
        if ends {
            f.end = now;
        }
        let room = f.end.saturating_sub(f.first);
        if (starts || ends) && f.fade_in.max(f.fade_out) > room
            || starts && f.fade_in > out.frames
            || ends && f.fade_out > out.frames
        {
            let name = clip.title();
            return Err(
                format!("{name} is too short for its fade. Shorten the fade first.").into(),
            );
        }
    }
    out.crop_groups(window)?;
    Ok(Some(out))
}

impl Session {
    /// Trim the clip at the cursor on each track, or those in a selection.
    /// Clip groups and loops are trimmed as a whole.
    pub fn trim_clips(&mut self, tracks: &BTreeSet<usize>, to: Trim) -> Result<()> {
        let mut chosen = Clips::new();
        let window = match &to {
            Trim::StartTo(at) => *at..u64::MAX,
            Trim::EndTo(at) => 0..*at,
            Trim::To(range) => range.clone(),
        };
        if window.is_empty() {
            return Err("select a range first".into());
        }
        for lane in self.lanes(tracks)? {
            let t = lane[0];
            match to {
                Trim::StartTo(at) | Trim::EndTo(at) => {
                    chosen.extend(self.top_clip(t, at).map(|c| (t, c)));
                }
                Trim::To(_) => {
                    let clips = self.tracks[t].clips.iter().enumerate();
                    let inside = clips.filter(|(_, c)| c.overlaps(&window));
                    chosen.extend(inside.map(|(c, _)| (t, c)));
                }
            }
        }
        if chosen.is_empty() {
            return Err(match to {
                Trim::To(_) => "select part of a clip".into(),
                _ => "place the cursor inside a clip".into(),
            });
        }
        let whole = self.whole_clips(&chosen)?;
        self.staged(|doc| {
            for t in whole.iter().map(|c| c.0).collect::<BTreeSet<_>>() {
                let old = std::mem::take(&mut doc.tracks[t].clips);
                for (c, clip) in old.into_iter().enumerate() {
                    if !whole.contains(&(t, c)) {
                        doc.tracks[t].clips.push(clip);
                        continue;
                    }
                    let next = trimmed(&clip, &window)?;
                    if next.as_ref() != Some(&clip) {
                        clip.editable()?;
                    }
                    doc.tracks[t].clips.extend(next);
                }
            }
            Ok(())
        })
    }

    /// Grow the clips of a selection into its gaps, as far as their recordings
    /// reach. Returns whether anything grew.
    pub fn fill_selection(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        edge: Edge,
    ) -> Result<bool> {
        let mut clips = Clips::new();
        for lane in self.lanes(tracks)? {
            let row = self.tracks[lane[0]].clips.iter().enumerate();
            let inside = row.filter(|(_, c)| c.overlaps(&range));
            clips.extend(inside.map(|(c, _)| (lane[0], c)));
        }
        self.grow(project, pool, &clips, &range, edge)
    }
    /// Grow clips to the ends of their recordings, or to the clips next to
    /// them. Returns whether anything grew.
    pub fn fill_file(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        clips: &Clips,
        edge: Edge,
    ) -> Result<bool> {
        for &at in clips {
            self.clip(at)?;
        }
        self.grow(project, pool, clips, &(0..u64::MAX), edge)
    }
    fn grow(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        clips: &Clips,
        window: &Range<u64>,
        edge: Edge,
    ) -> Result<bool> {
        if clips.is_empty() {
            return Err("select a clip first".into());
        }
        self.staged(|doc| {
            let mut grew = false;
            for starts in [true, false] {
                let idle = if starts { Edge::End } else { Edge::Start };
                if edge == idle {
                    continue;
                }
                for lane in doc.lanes(&clips.iter().map(|c| c.0).collect())? {
                    let own = clips.iter().filter(|c| lane.contains(&c.0));
                    let own = own.map(|c| c.1).collect::<BTreeSet<_>>();
                    for c in own {
                        // Both sides grow by what the shorter recording allows.
                        let mut room = u64::MAX;
                        for &t in &lane {
                            let clip = &doc.tracks[t].clips[c];
                            let space = doc.space(t, c, starts, window);
                            let rest = if starts {
                                clip.offset
                            } else if space > 0 {
                                doc.after(project, pool, clip)?
                            } else {
                                0
                            };
                            room = room.min(space).min(rest);
                        }
                        if room == 0 {
                            continue;
                        }
                        grew = true;
                        for &t in &lane {
                            let clip = &mut doc.tracks[t].clips[c];
                            clip.editable()?;
                            if !clip.props.groups.is_empty() {
                                let name = clip.title();
                                return Err(format!("ungroup or unloop {name} first").into());
                            }
                            clip.widen(starts, room);
                        }
                    }
                }
            }
            Ok(grew)
        })
    }
    /// Free time next to a clip, inside the window.
    fn space(&self, track: usize, clip: usize, starts: bool, window: &Range<u64>) -> u64 {
        let row = &self.tracks[track].clips;
        let (start, end) = (row[clip].start, row[clip].end());
        let others = row.iter().enumerate();
        let others = others.filter(|(i, _)| *i != clip).map(|(_, o)| o);
        if starts {
            let near = others.filter(|o| o.start <= start);
            let near = near.map(|o| o.end()).max().unwrap_or(0);
            start.saturating_sub(near.max(window.start))
        } else {
            let near = others.filter(|o| o.end() >= end);
            let near = near.map(|o| o.start).min().unwrap_or(u64::MAX);
            near.min(window.end).saturating_sub(end)
        }
    }
    /// Frames of the recording behind the end of a clip.
    fn after(&self, project: &Path, pool: &mut MediaPool, clip: &Clip) -> Result<u64> {
        // Notes can follow behind the last one for as long as there is room.
        let mut length = Clip::OPEN;
        for audio in self.sound_of(project, pool, clip)? {
            length = length.min(audio.len() as u64);
        }
        Ok(length.saturating_sub(clip.offset.saturating_add(clip.frames)))
    }

    /// Join neighbours in a selection that were one clip. A gap between them
    /// fills up again, as after Strip Silence. Returns how many cuts closed.
    pub fn heal_separation(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
    ) -> Result<usize> {
        self.staged(|doc| {
            let mut count = 0;
            let mut seams = Vec::new();
            for lane in doc.lanes(tracks)? {
                let row = &doc.tracks[lane[0]].clips;
                let near = row.iter().enumerate();
                let near = near.filter(|(_, c)| c.overlaps(&range));
                let mut order = near.map(|(i, _)| i).collect::<Vec<_>>();
                order.sort_by_key(|&i| (row[i].start, i));
                // Clips that swallow later ones, and the ones swallowed.
                let mut merges = BTreeMap::<usize, Vec<usize>>::new();
                let mut gone = BTreeSet::new();
                for (n, &a) in order.iter().enumerate() {
                    if gone.contains(&a) {
                        continue;
                    }
                    let mut last = a;
                    for &b in &order[n + 1..] {
                        let gap = row[last].end()..row[b].start;
                        let fits = lane.iter().all(|&t| {
                            let clips = &doc.tracks[t].clips;
                            mends(&clips[last], &clips[b])
                        });
                        let others = row.iter().enumerate();
                        let mut others = others.filter(|(i, _)| *i != last && *i != b);
                        if gone.contains(&b)
                            || !fits
                            || !gap.is_empty() && others.any(|(_, c)| c.overlaps(&gap))
                        {
                            continue;
                        }
                        gone.insert(b);
                        merges.entry(a).or_default().push(b);
                        last = b;
                    }
                }
                count += gone.len();
                for &t in &lane {
                    for (&a, rest) in &merges {
                        // Locks agree, or the clips would not mend.
                        doc.tracks[t].clips[a].editable()?;
                        let clips = &mut doc.tracks[t].clips;
                        let mut last = a;
                        for &b in rest {
                            let next = clips[b].clone();
                            note_clips::join(&mut clips[a], &next);
                            if !clips[b].props.groups.is_empty() {
                                seams.push((clips[last].clone(), clips[b].clone()));
                            }
                            last = b;
                        }
                        clips[a].frames = clips[last].end() - clips[a].start;
                    }
                    let clips = &mut doc.tracks[t].clips;
                    let mut c = 0;
                    clips.retain(|_| {
                        c += 1;
                        !gone.contains(&(c - 1))
                    });
                }
            }
            if count == 0 {
                return Err("nothing here was one clip. Select across an untouched cut.".into());
            }
            let chosen = doc.linked(tracks.iter().copied());
            groups::rejoin(&mut doc.tracks, &chosen, &seams)?;
            Ok(count)
        })
    }
}

impl Clip {
    /// Fades at the edge that moves go with it.
    pub(super) fn widen(&mut self, starts: bool, by: u64) {
        let (first, end) = (self.offset, self.offset + self.frames);
        self.frames += by;
        if starts {
            self.start -= by;
            self.offset -= by;
        }
        if let Some(fades) = &mut self.fades {
            if starts && fades.first == first {
                fades.first -= by;
            }
            if !starts && fades.end == end {
                fades.end += by;
            }
        }
    }
}

/// Whether these play one stretch of one recording in the same way.
fn mends(a: &Clip, b: &Clip) -> bool {
    let place = |c: &Clip| i128::from(c.start) - i128::from(c.offset);
    let kept = |c: &Clip| (c.props.sync, c.props.layer, c.props.lock, c.props.channel);
    a.end() <= b.start
        // Notes go by their own clock.
        && (place(a) == place(b) || a.holds_notes())
        && a.files().eq(b.files())
        && a.stretched() == b.stretched()
        && note_clips::mends(a, b)
        && (a.gain, a.muted, a.fades) == (b.gain, b.muted, b.fades)
        && a.props.line == b.props.line
        && a.props.bypassed == b.props.bypassed
        && a.props.effects == b.props.effects
        && kept(a) == kept(b)
        && groups::rejoins(a, b)
}
