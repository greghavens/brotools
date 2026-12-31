//! Edit Smoothing of Beat Detective: gaps between clips filled, and crossfades
//! ahead of where they begin.
use super::*;
use std::{collections::BTreeSet, ops::Range};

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
            let old = doc.tracks.clone();
            let own = doc.linked(tracks.iter().copied());
            let mut done = false;
            for lane in doc.lanes(tracks)? {
                done |= doc.cut_ends(&lane, &range)?;
            }
            done |= doc.fill_selection(project, pool, tracks, range.clone(), Edge::End)?;
            // The beat of a clip that was changed stays known.
            for &t in &own {
                for (now, was) in doc.tracks[t].clips.iter_mut().zip(&old[t].clips) {
                    if now.frames != was.frames && now.props.sync.is_none() {
                        now.props.sync = Some(was.offset);
                    }
                }
            }
            for lane in doc.lanes(tracks)?.into_iter().filter(|_| fade.is_some()) {
                done |= doc.fade_over(&lane, &range, fade.unwrap_or(0))?;
            }
            Ok(done)
        })
    }
    /// Ends each clip where the next one begins that covers its end.
    fn cut_ends(&mut self, lane: &[usize], range: &Range<u64>) -> Result<bool> {
        let clips = &self.tracks[lane[0]].clips;
        let inside = clips.iter().enumerate().filter(|(_, c)| c.overlaps(range));
        let mut order = inside.map(|(n, c)| (c.start, n)).collect::<Vec<_>>();
        order.sort_unstable();
        let covered = |pair: &[(u64, usize)]| {
            let (a, b) = (&clips[pair[0].1], &clips[pair[1].1]);
            let over = a.start < b.start && b.start < a.end() && a.end() <= b.end();
            let on_top = (a.props.layer, pair[0].1) < (b.props.layer, pair[1].1);
            (over && on_top && !a.crossfades(b)).then_some((pair[0].1, b.start))
        };
        let ends = order.windows(2).filter_map(covered).collect::<Vec<_>>();
        for &(n, end) in &ends {
            for &t in lane {
                let clip = &mut self.tracks[t].clips[n];
                clip.editable()?;
                if !clip.props.groups.is_empty() {
                    return Err(format!("ungroup or unloop {} first", clip.title()).into());
                }
                *clip = trim::trimmed(clip, &(clip.start..end))?.ok_or("a clip is empty")?;
            }
        }
        Ok(!ends.is_empty())
    }
    /// Crossfades ahead of each clip that begins right where another one ends.
    fn fade_over(&mut self, lane: &[usize], range: &Range<u64>, frames: u64) -> Result<bool> {
        let clips = self.tracks[lane[0]].clips.iter().enumerate();
        let inside = clips.filter(|(_, c)| c.overlaps(range));
        let mut order = inside.map(|(n, c)| (c.start, n)).collect::<Vec<_>>();
        order.sort_unstable();
        let mut done = false;
        for pair in order.windows(2) {
            let (a, b) = (pair[0].1, pair[1].1);
            let mut long = frames;
            for &t in lane {
                let (a, b) = (&self.tracks[t].clips[a], &self.tracks[t].clips[b]);
                let goes_on = a.media == b.media && a.offset + a.frames == b.offset;
                if a.end() != b.start || goes_on {
                    long = 0;
                }
                let taken = a.fades.map_or(0, |f| f.fade_in);
                long = long.min(b.offset).min(a.frames.saturating_sub(taken));
            }
            if long < 2 {
                continue;
            }
            for &t in lane {
                let track = &mut self.tracks[t];
                for (n, starts) in [(a, false), (b, true)] {
                    let clip = &mut track.clips[n];
                    clip.editable()?;
                    if !clip.props.groups.is_empty() {
                        return Err(format!("ungroup or unloop {} first", clip.title()).into());
                    }
                    if starts {
                        clip.props.sync = clip.props.sync.or(Some(clip.offset));
                        clip.widen(true, long);
                    }
                    crossfade::edge(clip, starts, long, FadeShape::EqualPower)?;
                }
            }
            done = true;
        }
        Ok(done)
    }
}
