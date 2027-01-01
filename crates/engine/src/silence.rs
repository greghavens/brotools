//! Strip Silence. Both sides of a stereo pair are heard together, so their
//! clips are cut at the same frames.
use super::*;
use groups::MAX_COPIES;
use std::{collections::BTreeSet, ops::Range};

/// What counts as silence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quiet {
    /// Samples of the recording below this level are silent.
    pub below: f32,
    /// Shorter silences stay.
    pub least: u64,
    /// Frames kept ahead of each sound and behind it.
    pub before: u64,
    pub after: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strip {
    /// Remove the silence.
    Strip,
    /// Keep the silence instead.
    Extract,
    /// Only cut between the two.
    Separate,
}
/// Names new clips in order of time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Naming {
    pub name: String,
    pub first: u32,
    /// Zeros ahead of the first number. Later numbers keep that width.
    pub zeros: usize,
    pub suffix: String,
}
impl Naming {
    fn title(&self, n: u64) -> String {
        let width = self.first.to_string().len() + self.zeros;
        let number = u64::from(self.first) + n;
        format!("{}{number:0width$}{}", self.name, self.suffix)
    }
}

/// Silent stretches of one clip on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Silence {
    tracks: Vec<usize>,
    clip: usize,
    spans: Vec<Range<u64>>,
    /// The stretch that was searched, and the clips as they were then.
    area: Range<u64>,
    seen: Vec<Clip>,
}

impl Silence {
    /// Both sides of a stereo pair, or the one track.
    pub fn tracks(&self) -> &[usize] {
        &self.tracks
    }
    /// Place of the clip on each of them.
    pub fn clip(&self) -> usize {
        self.clip
    }
    pub fn spans(&self) -> &[Range<u64>] {
        &self.spans
    }
}

/// So many frames are listened to at once.
const BLOCK: usize = 1 << 16;
impl Session {
    /// Listen to every clip in the range. Changes nothing. The watch of the pool ends it.
    pub fn find_silence(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        tracks: &BTreeSet<usize>,
        range: &Range<u64>,
        quiet: &Quiet,
    ) -> Result<Vec<Silence>> {
        if range.is_empty() {
            return Err("select a range first".into());
        }
        if !(0.0..=1.0).contains(&quiet.below) {
            return Err("the threshold ends at 0 dB".into());
        }
        self.check_tracks()?;
        let mut out = Vec::new();
        let mut count = 0;
        for lane in self.lanes(tracks)? {
            for (c, clip) in self.tracks[lane[0]].clips.iter().enumerate() {
                if !clip.overlaps(range) {
                    continue;
                }
                let start = clip.start.max(range.start);
                let end = clip.end().min(range.end);
                let mut sides = Vec::new();
                for &t in &lane {
                    let clip = &self.tracks[t].clips[c];
                    let from = clip.offset.checked_add(start - clip.start);
                    let to = from.and_then(|f| f.checked_add(end - start));
                    let (from, to) = from.zip(to).ok_or("source range overflow")?;
                    let mut files = Vec::new();
                    for audio in self.sound_of(project, pool, clip)? {
                        if to > audio.len() as u64 {
                            return Err(format!("{} exceeds its recording", clip.title()).into());
                        }
                        files.push(audio);
                    }
                    let left = files.remove(0);
                    let right = files.pop().unwrap_or_else(|| left.clone());
                    sides.push((left, right, from as usize, clip.props.channel));
                }
                // Which frames of the block that was read last are heard.
                let mut block = Vec::new();
                let mut spans = Vec::new();
                let mut since = Some(0);
                let length = (end - start) as usize;
                for n in 0..=length {
                    if n < length && n.is_multiple_of(BLOCK) {
                        if let Some(watch) = &pool.watch {
                            watch.go_on()?;
                        }
                        let part = n..(n + BLOCK).min(length);
                        block = vec![false; part.len()];
                        for (left, right, from, channel) in &sides {
                            let part = from + part.start..from + part.end;
                            let [l, r] = channel.map_or([0, 1], |ch| [usize::from(ch); 2]);
                            let (left, right) = (left.part(part.clone())?, right.part(part)?);
                            for (own, (a, b)) in block.iter_mut().zip(left.iter().zip(&*right)) {
                                *own |= a[l].abs().max(b[r].abs()) >= quiet.below;
                            }
                        }
                    }
                    if n < length && !block[n % BLOCK] {
                        since = since.or(Some(n));
                        continue;
                    }
                    let Some(from) = since.take() else { continue };
                    if n == from || ((n - from) as u64) < quiet.least {
                        continue;
                    }
                    // The pads belong to sounds inside the clip only.
                    let head = if from == 0 { 0 } else { quiet.after };
                    let tail = if n == length { 0 } else { quiet.before };
                    let first = (start + from as u64).saturating_add(head);
                    let last = (start + n as u64).saturating_sub(tail);
                    if first < last {
                        count += 1;
                        if count > MAX_COPIES {
                            return Err("too many silences. Raise the minimum duration.".into());
                        }
                        spans.push(first..last);
                    }
                }
                let seen = lane.iter().map(|&t| self.tracks[t].clips[c].clone());
                out.push(Silence {
                    tracks: lane.clone(),
                    clip: c,
                    spans,
                    area: start..end,
                    seen: seen.collect(),
                });
            }
        }
        if out.is_empty() {
            return Err("select clips to search for silence".into());
        }
        Ok(out)
    }
    /// Cut clips at the silences found and drop one or the other. Returns
    /// whether anything changed.
    pub fn strip_silence(
        &mut self,
        found: &[Silence],
        how: Strip,
        naming: Option<&Naming>,
    ) -> Result<bool> {
        // What stays of each clip.
        let mut parts = Vec::new();
        for Silence {
            tracks,
            clip,
            spans,
            area,
            seen,
        } in found
        {
            let same = |(&t, seen)| self.clip((t, *clip)).is_ok_and(|c| c == seen);
            let paired = self.linked([tracks[0]]).iter().eq(tracks);
            if !paired || !tracks.iter().zip(seen).all(same) {
                return Err("the clips have changed. Search for silence again.".into());
            }
            let whole = &seen[0];
            let mut keep = Vec::new();
            let mut at = whole.start;
            for silence in spans {
                match how {
                    Strip::Strip => keep.push(at..silence.start),
                    Strip::Extract => {
                        // Sound outside the range is none of our business.
                        if at == whole.start {
                            keep.push(at..area.start);
                        }
                        keep.push(silence.clone());
                    }
                    Strip::Separate => keep.extend([at..silence.start, silence.clone()]),
                }
                at = silence.end;
            }
            match how {
                Strip::Extract if spans.is_empty() => {
                    keep.extend([whole.start..area.start, area.end..whole.end()]);
                }
                Strip::Extract => keep.push(area.end..whole.end()),
                _ => keep.push(at..whole.end()),
            }
            keep.retain(|r| !r.is_empty());
            if keep.first() != Some(&(whole.start..whole.end())) {
                parts.push((tracks, clip, keep));
            }
        }
        if parts.is_empty() {
            return Ok(false);
        }
        let mut order = Vec::new();
        for (n, (tracks, _, keep)) in parts.iter().enumerate() {
            let rows = keep.iter().enumerate();
            order.extend(rows.map(|(k, r)| (tracks[0], r.start, n, k)));
        }
        order.sort_unstable();
        let names = order.iter().enumerate();
        let names = names.map(|(at, &(_, _, n, k))| ((n, k), at as u64));
        let names = names.collect::<BTreeMap<_, _>>();
        self.staged(|doc| {
            let mut edits = BTreeMap::<usize, BTreeMap<usize, Vec<Clip>>>::new();
            for (n, (tracks, c, keep)) in parts.iter().enumerate() {
                for &t in tracks.iter() {
                    let clip = &doc.tracks[t].clips[**c];
                    clip.editable()?;
                    let mut made = Vec::new();
                    for (k, part) in keep.iter().enumerate() {
                        let piece = takes::portion(clip, part.clone())?;
                        let mut piece = piece.ok_or("a piece lies outside its clip")?;
                        if let Some(naming) = naming {
                            piece.props.name = Some(naming.title(names[&(n, k)]));
                        }
                        made.push(piece);
                    }
                    edits.entry(t).or_default().insert(**c, made);
                }
            }
            for (t, mut edits) in edits {
                let old = std::mem::take(&mut doc.tracks[t].clips);
                let new = old.into_iter().enumerate();
                doc.tracks[t].clips = new
                    .flat_map(|(c, clip)| edits.remove(&c).unwrap_or_else(|| vec![clip]))
                    .collect();
            }
            Ok(true)
        })
    }
    /// The file has two channels.
    pub(super) fn is_wide(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        media: &Path,
        sha256: Option<&str>,
    ) -> Result<bool> {
        self.recording(project, pool, media, sha256)?;
        let full = parent(project).join(media).canonicalize()?;
        pool.is_wide(full, self.sample_rate)
    }
    /// What a clip plays, for each of its files.
    pub(super) fn sound_of(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        clip: &Clip,
    ) -> Result<Vec<disk::Media>> {
        let rate = self.sample_rate;
        pool.sound_of(clip, rate, &mut |pool, media, sha256| {
            let path = parent(project).join(media);
            let full = path.canonicalize();
            let full = full.map_err(|e| format!("{}: {e}", path.display()))?;
            pool.open(full, rate, sha256, true)
        })
    }
    /// The decoded file behind a clip.
    pub(super) fn recording(
        &self,
        project: &Path,
        pool: &mut MediaPool,
        media: &Path,
        sha256: Option<&str>,
    ) -> Result<Arc<Vec<Frame>>> {
        let path = parent(project).join(media);
        let full = path.canonicalize();
        let full = full.map_err(|e| format!("{}: {e}", path.display()))?;
        pool.resolve(full, self.sample_rate, sha256, true)
    }
}
