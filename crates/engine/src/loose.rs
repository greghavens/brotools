//! Clips that belong to the session without being on a track.
use super::*;
use std::{borrow::Cow, collections::BTreeSet};

/// What tells the rows of the Clip List apart: the name, the recordings, and the
/// channel if the clip plays only one.
pub type Row = (String, PathBuf, Option<PathBuf>, Option<u8>);
/// One row of the Clip List.
pub struct Listed<'a> {
    /// The clip that gets dragged, with both sides of a linked pair.
    pub clip: Cow<'a, Clip>,
    /// Where it is on tracks, each side of a pair for itself.
    pub spots: Vec<(usize, usize)>,
    /// Its places among the clips without a track.
    pub loose: Vec<usize>,
}
/// How clips from the list are put down.
#[derive(Clone, Copy, Default)]
pub struct Laying {
    /// Other clips make room, also in the automation with `follow`.
    pub shuffle: bool,
    pub follow: bool,
    /// One after the other on a track, not each on a track of its own.
    pub in_a_row: bool,
}
impl Clip {
    /// Its own name, or that of its recording, or of both when each side has
    /// its own.
    pub fn listed_name(&self) -> String {
        if let Some(name) = &self.props.name {
            return name.clone();
        }
        let stem = |p: &Path| {
            let name = p.file_stem().unwrap_or_default();
            name.to_string_lossy().into_owned()
        };
        let left = stem(&self.media);
        let Some(right) = self.right.as_ref().map(|r| stem(&r.media)) else {
            return left;
        };
        match (left.strip_suffix(".L"), right.strip_suffix(".R")) {
            (Some(l), Some(r)) if l == r => format!("{l} (Stereo)"),
            _ if left == right => left,
            _ => format!("{left} + {right}"),
        }
    }
    pub fn row(&self) -> Row {
        let right = self.right.as_ref().map(|r| r.media.clone());
        (
            self.listed_name(),
            self.media.clone(),
            right,
            self.props.channel,
        )
    }
    /// The clip as the list keeps it, without what it had from its track.
    fn off_track(&self) -> Self {
        let mut out = self.clone();
        (out.muted, out.fades) = (false, None);
        out.props.groups.clear();
        out.props.ungrouped.clear();
        (out.props.lock, out.props.layer, out.props.moved) = Default::default();
        out
    }
    /// Plays both sides of a stereo sound.
    pub fn is_wide(&self, project: &Path) -> Result<bool> {
        let whole = || wav::inspect(&parent(project).join(&self.media));
        Ok(self.right.is_some() || self.props.channel.is_none() && whole()?.0.channels == 2)
    }
}

impl Session {
    /// Every row of the Clip List.
    pub fn clip_list(&self) -> BTreeMap<Row, Listed<'_>> {
        let mut pairs = BTreeMap::<_, [Option<usize>; 2]>::new();
        for (i, t) in self.tracks.iter().enumerate() {
            if let Some(take) = t.take
                && let Some(side @ (0 | 1)) = usize::from(take.side).checked_sub(1)
            {
                pairs.entry((take.group, take.lane)).or_default()[side] = Some(i);
            }
        }
        let mut other = BTreeMap::new();
        for pair in pairs.into_values() {
            if let [Some(left), Some(right)] = pair {
                other.insert(left, right);
            }
        }
        let mut out = BTreeMap::<Row, Listed>::new();
        let mut add = |clip: Cow<'_, Clip>, spots: &[(usize, usize)]| {
            let at = out.entry(clip.row()).or_insert_with(|| Listed {
                clip: Cow::Owned(clip.into_owned()),
                spots: vec![],
                loose: vec![],
            });
            at.spots.extend(spots);
        };
        let mut joined = BTreeSet::new();
        for (l, r) in other {
            let mut places = HashMap::<_, Vec<usize>>::new();
            for (k, c) in self.tracks[r].clips.iter().enumerate() {
                let at = places.entry((c.start, c.offset, c.frames));
                at.or_default().push(k);
            }
            for (j, left) in self.tracks[l].clips.iter().enumerate() {
                let at = places.get(&(left.start, left.offset, left.frames));
                let twin = at.into_iter().flatten().find_map(|&k| {
                    let whole = left.with_side(&self.tracks[r].clips[k])?;
                    (!joined.contains(&(r, k))).then_some((k, whole))
                });
                if let Some((k, whole)) = twin {
                    joined.extend([(l, j), (r, k)]);
                    add(Cow::Owned(whole), &[(l, j), (r, k)]);
                }
            }
        }
        for (i, t) in self.tracks.iter().enumerate() {
            for (j, clip) in t.clips.iter().enumerate() {
                if !joined.contains(&(i, j)) {
                    add(Cow::Borrowed(clip), &[(i, j)]);
                }
            }
        }
        for (n, clip) in self.loose.iter().enumerate() {
            let at = out.entry(clip.row()).or_insert_with(|| Listed {
                clip: Cow::Borrowed(clip),
                spots: vec![],
                loose: vec![],
            });
            // The whole recording is what gets dragged, not a trimmed copy.
            if at.loose.is_empty() {
                at.clip = Cow::Borrowed(clip);
            }
            at.loose.push(n);
        }
        for row in out.values_mut() {
            row.spots.sort_unstable();
        }
        out
    }
    /// Clips that an edit took off the last track that had them stay in the
    /// list. `before` is the session ahead of that edit.
    pub fn keep_listed(&mut self, before: &Self) {
        let same = |t: &Track, u: &Track| t.clips == u.clips;
        let (old, new) = (&before.tracks, &self.tracks);
        if old.len() == new.len() && old.iter().zip(new).all(|(a, b)| same(a, b)) {
            return;
        }
        let now = self.clip_list();
        let clips = self.tracks.iter().flat_map(|t| &t.clips);
        let place = |c: &Clip| (c.media.clone(), c.start, c.offset, c.frames);
        // One that only got another name is still there.
        let there = clips.map(place).collect::<BTreeSet<_>>();
        let gone = before.clip_list().into_iter().filter(|(row, had)| {
            let mut spots = had.spots.iter().map(|&(i, j)| &before.tracks[i].clips[j]);
            !now.contains_key(row) && !spots.all(|c| there.contains(&place(c)))
        });
        let gone = gone.map(|(_, had)| had.clip.off_track());
        let gone = gone.collect::<Vec<_>>();
        self.loose.extend(gone);
    }
    /// Gives the clips of these rows another name, wherever they are.
    pub fn rename_listed(&mut self, rows: &BTreeSet<Row>, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err("type a name for the clip".into());
        }
        let list = self.clip_list().into_iter();
        let (mut spots, mut loose) = (Vec::new(), Vec::new());
        for (_, listed) in list.filter(|(row, _)| rows.contains(row)) {
            spots.extend(listed.spots);
            loose.extend(listed.loose);
        }
        for &(i, j) in &spots {
            self.tracks[i].thawed()?;
            self.tracks[i].clips[j].editable()?;
        }
        for (i, j) in spots {
            self.tracks[i].clips[j].props.name = Some(name.into());
        }
        for n in loose {
            self.loose[n].props.name = Some(name.into());
        }
        Ok(())
    }
    /// Takes these rows off the list. Their recordings stay on the disk, and
    /// clips on tracks where they are. Returns how many rows went.
    pub fn remove_listed(&mut self, rows: &BTreeSet<Row>) -> usize {
        let list = self.clip_list().into_iter();
        let gone = list.filter(|(row, had)| rows.contains(row) && had.spots.is_empty());
        let gone = gone.map(|(row, _)| row).collect::<BTreeSet<_>>();
        self.loose.retain(|c| !gone.contains(&c.row()));
        gone.len()
    }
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
        let mut hashes = BTreeMap::new();
        for clip in &self.loose {
            for (media, sha256) in clip.files() {
                let full = parent(project).join(media);
                let mut sound = || -> Result<()> {
                    let (spec, frames) = wav::inspect(&full)?;
                    if spec.sample_rate != self.sample_rate {
                        return Err("another sample rate".into());
                    }
                    let end = clip.offset.checked_add(clip.frames);
                    if end.is_none_or(|end| end > frames) {
                        return Err("shorter than its clip".into());
                    }
                    if let Some(known) = sha256 {
                        // Several clips can be of one recording.
                        let hash = match hashes.get(media) {
                            Some(hash) => hash,
                            None => hashes.entry(media).or_insert(file_sha256(&full)?),
                        };
                        if hash != known {
                            return Err("not the same file any more".into());
                        }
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
        // Both have to be as wide as the other. Older tracks do not say.
        let paired = lane.len() > 1;
        if paired || on.pan.is_some() {
            let wide = clip.is_wide(project)?;
            let mono = !paired && on.pan.is_some_and(|p| p.right.is_none());
            let name = &on.name;
            match (wide, mono) {
                (true, true) => {
                    return Err(format!("this clip is stereo and {name} is a mono track").into());
                }
                (false, false) => {
                    return Err(format!("this clip is mono and {name} is a stereo track").into());
                }
                _ => {}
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
    /// Where a clip goes that is let go on the first of these tracks. The
    /// sides of a stereo clip can take two mono tracks.
    fn seats(&self, project: &Path, clip: &Clip, onto: &[usize]) -> Result<Vec<(usize, Clip)>> {
        let track = |i: usize| self.tracks.get(i).ok_or("choose an audio track");
        let first = *onto.first().ok_or("choose an audio track")?;
        let mono = |i: usize| -> Result<bool> {
            let t = track(i)?;
            let audio = t.kind() == Kind::Audio && t.frozen.is_none();
            let narrow = t.pan.is_some_and(|p| p.right.is_none());
            Ok(audio && narrow && self.linked([i]).len() == 1)
        };
        if mono(first)?
            && clip.is_wide(project)?
            && let Some(&second) = onto.get(1)
            && mono(second)?
        {
            let [mut left, mut right] = clip.halves();
            if clip.right.is_none() {
                (left.props.channel, right.props.channel) = (Some(0), Some(1));
            }
            return Ok(vec![(first, left), (second, right)]);
        }
        Ok(vec![(first, clip.clone())])
    }
    /// Put clips on these tracks, which are the one under the mouse and those
    /// below it. Returns the tracks that got any.
    pub fn lay_clips(
        &mut self,
        project: &Path,
        clips: &[Clip],
        onto: &[usize],
        at: u64,
        how: Laying,
    ) -> Result<BTreeSet<usize>> {
        self.staged(|doc| {
            let (mut used, mut at, mut from) = (BTreeSet::new(), at, 0);
            for clip in clips {
                loop {
                    let laid = doc.staged(|doc| {
                        let mut starts = BTreeSet::new();
                        let seats = doc.seats(project, clip, &onto[from.min(onto.len())..])?;
                        for (track, part) in &seats {
                            let how = (how.shuffle, how.follow);
                            starts.insert(doc.lay_clip(project, part, *track, at, how)?);
                        }
                        if starts.len() > 1 {
                            return Err("the two tracks have no edge in common here".into());
                        }
                        let ends = starts.first().map_or(at, |s| s + clip.frames);
                        let tracks = seats.into_iter().map(|s| s.0);
                        Ok((doc.linked(tracks), ends))
                    });
                    let laid = match laid {
                        // Those below only have to have room for all.
                        Err(_) if from > 0 && !how.in_a_row => {
                            from += 1;
                            if from >= onto.len() {
                                return Err("there are not enough tracks for these clips".into());
                            }
                            continue;
                        }
                        laid => laid?,
                    };
                    if how.in_a_row {
                        at = laid.1;
                    } else {
                        let last = onto.iter().rposition(|t| laid.0.contains(t));
                        from = last.map_or(onto.len(), |n| n + 1);
                    }
                    used.extend(laid.0);
                    break;
                }
            }
            Ok(used)
        })
    }
}
