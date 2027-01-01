//! Edit Smoothing of Beat Detective: gaps between clips filled, and crossfades
//! ahead of where they begin.
use super::*;
use std::{collections::BTreeSet, ops::Range};

/// One clip is heard until or after another one, on every side of its track.
struct Join {
    from: usize,
    to: usize,
    /// Since when the first one is heard, until when, and where the next begins.
    since: u64,
    end: u64,
    at: u64,
}
/// Where a place in the recording of a clip is on the timeline.
fn placed(clip: &Clip, source: u64) -> i128 {
    i128::from(clip.start) - i128::from(clip.offset) + i128::from(source)
}
/// Whether both play the same recordings on, and whether one of their sides does.
fn goes_on(a: &Clip, b: &Clip) -> [bool; 2] {
    let right = |c: &Clip| c.right.as_ref().map(|r| r.media.clone());
    let same = [a.media == b.media, right(a) == right(b)];
    let place = placed(a, 0) == placed(b, 0) && a.stretched() == b.stretched();
    let place = place && a.props.channel == b.props.channel;
    let halves = same[0] || right(a).is_some() && same[1];
    [place && same[0] && same[1], place && halves]
}

impl Session {
    /// Let the clips in a range go on until the next one begins, as far as their
    /// recordings reach. With `fade`, each also fades in from the one before for so
    /// many frames ahead of its start. Returns whether anything changed.
    pub fn smooth_clips(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        fade: Option<u64>,
    ) -> Result<bool> {
        self.staged(|doc| {
            let mut done = false;
            for lane in doc.lanes(tracks)? {
                for join in doc.joins(&lane, &range, fade.is_some())? {
                    done |= doc.smooth(project, pool, &lane, &range, &join, fade)?;
                }
            }
            Ok(done)
        })
    }
    /// What is heard one after the other within a range.
    fn joins(&self, lane: &[usize], range: &Range<u64>, fades: bool) -> Result<Vec<Join>> {
        let mut found: Option<Vec<(Heard, bool)>> = None;
        for &t in lane {
            let track = &self.tracks[t];
            track.thawed()?;
            let heard = track.heard_in(range);
            let mut own = Vec::with_capacity(heard.len());
            for (n, now) in heard.iter().enumerate() {
                let last = n.checked_sub(1).map(|n| &heard[n]);
                let over = last.filter(|l| now.at.start < l.at.end);
                let joined = |l: &Heard| track.clips[l.clip].crossfades(&track.clips[now.clip]);
                let third = n >= 2 && now.at.start < heard[n - 2].at.end;
                if third || over.is_some_and(|l| !joined(l)) {
                    let name = &track.name;
                    let told = "clips sound together. Move or trim them first.";
                    return Err(format!("{name}: {told}").into());
                }
                let mut now = now.clone();
                now.from = 0;
                own.push((now, over.is_some()));
            }
            if found.as_ref().is_some_and(|f| *f != own) {
                let name = &track.name;
                return Err(format!("{name}: its two sides are not heard alike").into());
            }
            found = Some(own);
        }
        let found = found.unwrap_or_default();
        let clips = &self.tracks[lane[0]].clips;
        let layers = clips::Layers::new(clips);
        let mut out = vec![];
        for pair in found.windows(2) {
            let ((a, _), (b, crossed)) = (&pair[0], &pair[1]);
            if *crossed {
                continue;
            }
            // Neither may be heard on the other side of it.
            let ends = layers.audible(a.clip).last().map(|r| r.end) == Some(a.at.end);
            let begins = layers.audible(b.clip).first().map(|r| r.start) == Some(b.at.start);
            if ends && begins {
                out.push(Join {
                    from: a.clip,
                    to: b.clip,
                    since: a.at.start,
                    end: a.at.end,
                    at: b.at.start,
                });
            } else if fades {
                let name = clips[if ends { b.clip } else { a.clip }].title();
                return Err(format!("{name} goes on behind another clip. Trim it first.").into());
            }
        }
        Ok(out)
    }
    fn smooth(
        &mut self,
        project: &Path,
        pool: &mut MediaPool,
        lane: &[usize],
        range: &Range<u64>,
        join: &Join,
        fade: Option<u64>,
    ) -> Result<bool> {
        let at = join.at;
        // As far as the shortest recording reaches.
        let mut end = at;
        for &t in lane.iter().filter(|_| join.end < at) {
            let a = &self.tracks[t].clips[join.from];
            for audio in self.sound_of(project, pool, a)? {
                let length = audio.len() as u64;
                end = end.min(a.start + length.saturating_sub(a.offset));
            }
        }
        let sides = lane.iter().map(|&t| {
            let clips = &self.tracks[t].clips;
            (&clips[join.from], &clips[join.to])
        });
        let mut long = fade.unwrap_or(0).min(at - range.start).min(at - join.since);
        if end < at || sides.clone().all(|(a, b)| goes_on(a, b)[0]) {
            long = 0;
        }
        for (a, b) in sides {
            let into = placed(a, a.fades.map_or(0, |f| f.first + f.fade_in));
            let into = into.max(a.start.into());
            let room = u64::try_from(i128::from(at) - into).unwrap_or(0);
            long = long.min(b.offset + (at - b.start)).min(room);
        }
        let long = if long < 2 { 0 } else { long };
        let was = self.tracks[lane[0]].clips[join.from].end();
        // Nothing is cut behind the selection, heard or not.
        if long == 0 && end == was || was > range.end {
            return Ok(false);
        }
        for &t in lane {
            let clips = &mut self.tracks[t].clips;
            let both = goes_on(&clips[join.from], &clips[join.to])[1];
            // The same sound on both sides of a join keeps its level.
            let shape = match both {
                true => FadeShape::Linear,
                false => FadeShape::EqualPower,
            };
            for (n, starts) in [(join.from, false), (join.to, true)] {
                let clip = &mut clips[n];
                if starts && long == 0 {
                    continue;
                }
                clip.editable()?;
                let name = clip.title().to_owned();
                if !clip.props.groups.is_empty() {
                    return Err(format!("ungroup or unloop {name} first").into());
                }
                let beat = clip.sync_point().and(clip.props.sync);
                let beat = beat.unwrap_or(clip.offset);
                // Its own fade there moves, or gives way to the new one.
                let ramp = clip.fades.map(|f| match starts {
                    true => placed(clip, f.first + f.fade_in),
                    false => placed(clip, f.end.saturating_sub(f.fade_out)),
                });
                let grows = !starts && end > clip.end();
                let kept = ramp.is_none_or(|at| match starts {
                    true => at <= range.end.into(),
                    false => at >= range.start.into() || long == 0 && !grows,
                });
                if !kept {
                    return Err(format!("select all of the fade of {name}").into());
                }
                if starts {
                    let first = at - long;
                    clip.frames = clip.end() - first;
                    clip.offset = clip.offset + at - clip.start - long;
                    clip.start = first;
                } else if grows {
                    clip.widen(false, end - clip.end());
                } else {
                    let old = clip.offset + clip.frames;
                    clip.frames = end - clip.start;
                    // Its fade-out comes along, as far as there is room.
                    if let Some(f) = clip.fades.as_mut().filter(|f| f.end == old && long == 0) {
                        f.end = clip.offset + clip.frames;
                        let first = clip.offset.max(f.first + f.fade_in);
                        let room = f.end.saturating_sub(first).min(end - range.start);
                        f.fade_out = f.fade_out.min(room);
                    }
                }
                clip.props.sync = Some(beat);
                if long > 0 {
                    crossfade::edge(clip, starts, long, shape)?;
                }
                let fits = |f: &Fades| {
                    let room = f.end.checked_sub(f.first).filter(|room| *room > 0);
                    // Ramps that are there already may lie over each other.
                    let need = match long > 0 {
                        true => f.fade_in.saturating_add(f.fade_out),
                        false => f.fade_in.max(f.fade_out),
                    };
                    room.is_some_and(|room| need <= room)
                };
                if !clip.fades.as_ref().is_none_or(fits) {
                    return Err(format!("{name} is too short for its fades").into());
                }
            }
            if long > 0 {
                // Neither may be hidden while they fade.
                let clips = &self.tracks[t].clips;
                let layers = clips::Layers::new(clips);
                for n in [join.from, join.to] {
                    let mut parts = layers.audible(n).into_iter();
                    if !parts.any(|p| p.start <= at - long && at <= p.end) {
                        let name = clips[n].title();
                        return Err(format!("another clip covers the fade of {name}").into());
                    }
                }
            }
        }
        Ok(true)
    }
}
