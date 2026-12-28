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

/// Whether these play one stretch of one recording in the same way.
fn mends(a: &Clip, b: &Clip) -> bool {
    let place = |c: &Clip| i128::from(c.start) - i128::from(c.offset);
    let kept = |c: &Clip| (c.props.sync, c.props.layer, c.props.lock);
    a.end() <= b.start
        && place(a) == place(b)
        && (&a.media, &a.sha256) == (&b.media, &b.sha256)
        && (a.gain, a.muted, a.fades) == (b.gain, b.muted, b.fades)
        && a.props.line == b.props.line
        && kept(a) == kept(b)
        && groups::rejoins(a, b)
}
