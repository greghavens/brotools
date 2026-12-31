//! Clips that belong to the session without being on a track.
use super::*;
use std::{borrow::Cow, collections::BTreeSet, ops::Range};

/// What a clip in the Clip List is: the same part of the same recordings under
/// the same name. All that the list does goes by this.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Row {
    pub name: String,
    pub media: PathBuf,
    /// The recording of the right side, if it has its own.
    pub right: Option<PathBuf>,
    /// The channel, if the clip plays only one.
    pub channel: Option<u8>,
    pub offset: u64,
    pub frames: u64,
}
/// One row of the Clip List.
pub struct Listed<'a> {
    /// A clip that it stands for, with both sides of a linked pair.
    pub clip: Cow<'a, Clip>,
    /// Where it is on tracks, each side of a pair for itself.
    pub spots: Vec<(usize, usize)>,
    /// Its places among the clips without a track.
    pub loose: Vec<usize>,
}
/// How clips from the list are put down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Laying {
    /// Other clips make room, also in the automation with `follow`.
    pub shuffle: bool,
    pub follow: bool,
    /// One after the other on a track, not each on a track of its own.
    pub in_a_row: bool,
}
/// Where a clip goes: its part on each track, all at one time.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub at: u64,
    pub frames: u64,
    pub parts: Vec<(usize, Clip)>,
}
/// Where all clips of a drop go. The outline and the edit both come from this.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub seats: Vec<Seat>,
    how: Laying,
}
impl Plan {
    pub fn tracks(&self) -> BTreeSet<usize> {
        let parts = self.seats.iter().flat_map(|s| &s.parts);
        parts.map(|p| p.0).collect()
    }
}
/// No clip is put down that ends later. This is as far as the time of a sample is
/// exact in every place that shows it.
pub const LATEST: u64 = 1 << 53;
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
        Row {
            name: self.listed_name(),
            media: self.media.clone(),
            right: self.right.as_ref().map(|r| r.media.clone()),
            channel: self.props.channel,
            offset: self.offset,
            frames: self.frames,
        }
    }
    /// The clip as the list keeps it, without what it had from its track.
    pub fn off_track(&self) -> Self {
        let mut out = self.clone();
        (out.muted, out.fades) = (false, None);
        out.props.groups.clear();
        out.props.ungrouped.clear();
        (out.props.lock, out.props.layer, out.props.moved) = Default::default();
        out
    }
    /// Plays both sides of a stereo sound, with this many channels in its file.
    pub fn is_wide_of(&self, channels: u16) -> bool {
        self.right.is_some() || self.props.channel.is_none() && channels == 2
    }
    pub fn is_wide(&self, project: &Path) -> Result<bool> {
        let channels = match (&self.right, self.props.channel) {
            (None, None) => wav::inspect(&parent(project).join(&self.media))?.0.channels,
            _ => 1,
        };
        Ok(self.is_wide_of(channels))
    }
    /// The recordings, and where their beginning would be on the timeline. Parts
    /// that were cut or trimmed out of a clip where it is have the same.
    fn source(&self) -> (&Path, Option<&Path>, Option<u8>, i128) {
        (
            &self.media,
            self.right.as_ref().map(|r| r.media.as_path()),
            self.props.channel,
            i128::from(self.start) - i128::from(self.offset),
        )
    }
}

impl Session {
    /// Left and right track of every linked pair whose clips belong together one
    /// by one, as edits of both sides take them.
    fn clip_pairs(&self) -> Vec<(usize, usize)> {
        let mut pairs = BTreeMap::<_, [Option<usize>; 2]>::new();
        for (i, t) in self.tracks.iter().enumerate() {
            if let Some(take) = t.take
                && let Some(side @ (0 | 1)) = usize::from(take.side).checked_sub(1)
            {
                pairs.entry((take.group, take.lane)).or_default()[side] = Some(i);
            }
        }
        let shape = |i: usize| {
            let clips = self.tracks[i].clips.iter();
            clips.map(|c| (c.start, c.frames, c.props.layer))
        };
        let pairs = pairs.into_values().filter_map(|p| p[0].zip(p[1]));
        pairs.filter(|(l, r)| shape(*l).eq(shape(*r))).collect()
    }
    /// Every row of the Clip List.
    pub fn clip_list(&self) -> BTreeMap<Row, Listed<'_>> {
        let mut out = BTreeMap::<Row, Listed>::new();
        let mut joined = HashMap::new();
        for (l, r) in self.clip_pairs() {
            let (left, right) = (&self.tracks[l].clips, &self.tracks[r].clips);
            let mut stacked = HashMap::<_, usize>::new();
            for c in left {
                *stacked.entry((c.start, c.frames)).or_default() += 1;
            }
            for (j, (a, b)) in left.iter().zip(right).enumerate() {
                // Of several in one place, sides that say they are of different
                // recordings are not taken for one sound.
                let alone = stacked[&(a.start, a.frames)] == 1;
                if let Some(whole) = a.with_side(b).filter(|w| alone || !w.is_mixed()) {
                    joined.insert((l, j), Some((r, whole)));
                    joined.insert((r, j), None);
                }
            }
        }
        for (i, t) in self.tracks.iter().enumerate() {
            for (j, clip) in t.clips.iter().enumerate() {
                let (clip, other) = match joined.remove(&(i, j)) {
                    None => (Cow::Borrowed(clip), None),
                    Some(Some((r, whole))) => (Cow::Owned(whole), Some((r, j))),
                    // It was listed with the left side, or will be.
                    Some(None) => continue,
                };
                let at = out.entry(clip.row()).or_insert_with(|| Listed {
                    clip,
                    spots: vec![],
                    loose: vec![],
                });
                at.spots.push((i, j));
                at.spots.extend(other);
            }
        }
        for (n, clip) in self.loose.iter().enumerate() {
            let at = out.entry(clip.row()).or_insert_with(|| Listed {
                clip: Cow::Borrowed(clip),
                spots: vec![],
                loose: vec![],
            });
            at.loose.push(n);
        }
        out
    }
    /// A number for all that the Clip List and a drop on tracks go by. Another
    /// state of the session has another one, but for rare chance.
    pub fn list_state(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        let mut add = |c: &Clip| {
            let p = &c.props;
            let part = (c.start, c.offset, c.frames, c.gain.to_bits(), p.channel);
            let more = (p.lock.edit, p.lock.time, p.layer, p.sync, p.color);
            let line = (p.line.as_ptr() as usize, p.line.len());
            (part, more, line, &p.name).hash(&mut hash);
            for (media, _) in c.files() {
                media.as_os_str().hash(&mut hash);
            }
        };
        self.loose.iter().for_each(&mut add);
        for t in &self.tracks {
            t.clips.iter().for_each(&mut add);
        }
        for t in &self.tracks {
            let p = &t.props;
            let folder = p.folder.map(|f| (f.id, f.closed));
            let take = t.take.map(|t| (t.group, t.lane, t.side));
            let width = t.pan.map(|p| p.right.is_some());
            let kind = (t.routing.auxiliary, t.midi.is_some(), p.vca.is_some());
            let place = (p.mark.id(), p.hidden, folder, p.within, take);
            let frozen = t.frozen.as_ref().map(|f| f.made);
            (t.clips.len(), &t.name, place, kind, width, frozen).hash(&mut hash);
        }
        self.sample_rate.hash(&mut hash);
        hash.finish()
    }
    /// Clips that an edit took off their tracks stay in the list, unless they are
    /// still in it. What is cut, trimmed or renamed where it is was not taken off.
    /// `before` is the session ahead of that edit.
    pub fn keep_listed(&mut self, before: &Self) {
        let (old, new) = (&before.tracks, &self.tracks);
        let same = |(a, b): (&Track, &Track)| a.clips == b.clips;
        if old.len() == new.len() && old.iter().zip(new).all(same) {
            return;
        }
        let now = self.clip_list();
        let gone = before.clip_list().into_iter();
        let gone = gone.filter(|(row, had)| !had.spots.is_empty() && !now.contains_key(row));
        let gone = gone.collect::<Vec<_>>();
        if gone.is_empty() {
            return;
        }
        let places = self.places_since(before).unwrap_or_else(|| {
            let same = |(i, t): (usize, &Track)| {
                let is = |n: &usize| new.get(*n).is_some_and(|n| n.name == t.name);
                Some(i).filter(is).or_else(|| (0..new.len()).find(is))
            };
            old.iter().enumerate().map(same).collect()
        });
        // Clip by clip: which of a track are as they were, and what became of others.
        let mut stays = BTreeSet::new();
        for (i, place) in places.into_iter().enumerate() {
            let Some(track) = place.map(|n| &new[n]) else {
                continue;
            };
            let mut free = HashMap::<_, Vec<usize>>::new();
            for (j, c) in old[i].clips.iter().enumerate().rev() {
                free.entry((c.start, c.row())).or_default().push(j);
            }
            let mut changed = HashMap::<_, Vec<Range<u64>>>::new();
            for c in &track.clips {
                match free.get_mut(&(c.start, c.row())).and_then(Vec::pop) {
                    Some(j) => _ = stays.insert((i, j)),
                    None => {
                        let part = c.offset..c.offset.saturating_add(c.frames);
                        changed.entry(c.source()).or_default().push(part);
                    }
                }
            }
            for j in free.into_values().flatten() {
                let c = &old[i].clips[j];
                let end = c.offset.saturating_add(c.frames);
                let parts = changed.get(&c.source()).into_iter().flatten();
                if parts.into_iter().any(|p| p.start < end && c.offset < p.end) {
                    stays.insert((i, j));
                }
            }
        }
        let gone = gone.into_iter().map(|(_, had)| had);
        let gone = gone.filter(|had| !had.spots.iter().all(|s| stays.contains(s)));
        let gone = gone.map(|had| had.clip.off_track()).collect::<Vec<_>>();
        self.loose.extend(gone);
    }
    /// Gives the clips of these rows other names, wherever they are. All of them
    /// are found before any changes. Returns what the rows are then.
    pub fn rename_listed(&mut self, named: &BTreeMap<Row, String>) -> Result<BTreeSet<Row>> {
        let list = self.clip_list();
        let (mut out, mut edits) = (BTreeSet::new(), Vec::new());
        for (row, name) in named {
            let name = name.trim();
            if name.is_empty() {
                return Err("type a name for the clip".into());
            }
            let listed = list.get(row).ok_or("this clip is no longer in the list")?;
            if name != row.name {
                for &(i, j) in &listed.spots {
                    self.tracks[i].thawed()?;
                    self.tracks[i].clips[j].editable()?;
                }
                edits.push((name.to_owned(), listed.spots.clone(), listed.loose.clone()));
            }
            out.insert(Row {
                name: name.into(),
                ..row.clone()
            });
        }
        let mut others = list.keys().filter(|r| !named.contains_key(*r));
        if out.len() < named.len() || others.any(|r| out.contains(r)) {
            return Err("clips of the same audio need different names".into());
        }
        for (name, spots, loose) in edits {
            for (i, j) in spots {
                self.tracks[i].clips[j].props.name = Some(name.clone());
            }
            for n in loose {
                self.loose[n].props.name = Some(name.clone());
            }
        }
        Ok(out)
    }
    /// Takes these rows off the list. Their recordings stay on the disk, and
    /// clips on tracks where they are. Returns how many rows went.
    pub fn remove_listed(&mut self, rows: &BTreeSet<Row>) -> usize {
        let list = self.clip_list().into_iter();
        let gone = list.filter(|(row, had)| rows.contains(row) && had.spots.is_empty());
        let gone = gone.map(|(_, had)| had.loose).collect::<Vec<_>>();
        let count = gone.len();
        let gone = gone.into_iter().flatten().collect::<BTreeSet<_>>();
        let mut n = 0;
        self.loose.retain(|_| {
            n += 1;
            !gone.contains(&(n - 1))
        });
        count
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
        let how = Laying {
            shuffle,
            follow,
            in_a_row: false,
        };
        let held = [(clip.clone(), clip.is_wide(project)?)];
        let plan = self.plan_drop(&held, track, at, how)?;
        self.lay(&plan)?;
        Ok(plan.seats[0].at)
    }
    /// The parts of a clip on this track: one for each linked side, and on a mono
    /// track one for the next as well if the clip is stereo.
    fn parts(
        &self,
        (clip, wide): &(Clip, bool),
        track: usize,
        next: impl Fn() -> Option<usize>,
    ) -> Result<Vec<(usize, Clip)>> {
        let on = self.tracks.get(track).ok_or("choose an audio track")?;
        let name = &on.name;
        if on.kind() != Kind::Audio {
            return Err(format!("{name} holds no audio clips").into());
        }
        if clip.frames == 0 {
            return Err("this clip is empty".into());
        }
        let clip = clip.off_track();
        let halves = |clip: &Clip| {
            let mut sides = clip.halves();
            if clip.right.is_none() {
                for (n, side) in (0..).zip(&mut sides) {
                    side.props.channel = Some(n);
                }
            }
            sides
        };
        // The sides of a pair hold the same clips, or nothing is edited.
        let lanes = self.lanes(&BTreeSet::from([track]))?.concat();
        let parts = match lanes[..] {
            // Tracks of older sessions do not say how wide they are.
            [one] => match (on.pan.map(|p| p.right.is_some()), wide) {
                (None, _) | (Some(true), true) | (Some(false), false) => vec![(one, clip)],
                (Some(true), false) => {
                    return Err(format!("this clip is mono and {name} is a stereo track").into());
                }
                (Some(false), true) => {
                    let narrow = |i: &usize| {
                        let t = &self.tracks[*i];
                        let mono = t.pan.is_some_and(|p| p.right.is_none());
                        t.kind() == Kind::Audio && mono && self.linked([*i]).len() == 1
                    };
                    let Some(second) = next().filter(narrow) else {
                        let why = format!("this clip is stereo and {name} is a mono track");
                        return Err(why.into());
                    };
                    let [left, right] = halves(&clip);
                    vec![(one, left), (second, right)]
                }
            },
            _ if !wide => {
                return Err(format!("this clip is mono and {name} is a stereo track").into());
            }
            _ => {
                let side = |i: usize| self.tracks[i].take.map_or(0, |t| t.side);
                let [left, right] = halves(&clip);
                let part = |&i: &usize| match side(i) {
                    2 => (i, right.clone()),
                    _ => (i, left.clone()),
                };
                lanes.iter().map(part).collect()
            }
        };
        for (i, _) in &parts {
            let t = &self.tracks[*i];
            t.thawed()?;
            if !self.is_shown(*i) || self.is_folded(*i) {
                return Err(format!("{} is hidden. Show it first.", t.name).into());
            }
        }
        Ok(parts)
    }
    /// Works out where clips go that are let go on this track, without changing
    /// anything. Each says whether it is stereo. They go to the tracks that show
    /// from there on, one after the other. If any of those cannot take its clip,
    /// none is placed.
    pub fn plan_drop(
        &self,
        clips: &[(Clip, bool)],
        track: usize,
        at: u64,
        how: Laying,
    ) -> Result<Plan> {
        let shown = |i: &usize| self.is_shown(*i) && !self.is_folded(*i);
        let mut used = BTreeSet::<usize>::new();
        let (mut seats, mut ends) = (Vec::<Seat>::new(), None);
        for clip in clips {
            // Below the last one that has a clip.
            let first = match used.last() {
                Some(_) if !how.in_a_row => {
                    let free = |i: &usize| shown(i) && !used.contains(i);
                    let below = (track..self.tracks.len()).find(free);
                    below.ok_or("there are not enough tracks for these clips")?
                }
                _ => track,
            };
            let next = || {
                let free = |i: &usize| shown(i) && (how.in_a_row || !used.contains(i));
                (first + 1..self.tracks.len()).find(free)
            };
            let parts = self.parts(clip, first, next)?;
            let at = match ends.filter(|_| how.in_a_row) {
                Some(at) => at,
                None => {
                    let to = self.landing(first, at, how.shuffle);
                    let other = |p: &(usize, Clip)| self.landing(p.0, at, how.shuffle) != to;
                    if parts.iter().any(other) {
                        return Err("the two tracks have no edge in common here".into());
                    }
                    to
                }
            };
            let frames = clip.0.frames;
            let end = at.checked_add(frames).filter(|end| *end <= LATEST);
            ends = Some(end.ok_or("the clip would end beyond the longest timeline")?);
            used.extend(parts.iter().map(|p| p.0));
            seats.push(Seat { at, frames, parts });
        }
        Ok(Plan { seats, how })
    }
    /// Does what was planned for this very session, all of it or nothing.
    pub fn lay(&mut self, plan: &Plan) -> Result<()> {
        self.staged(|doc| {
            for seat in &plan.seats {
                let own = seat.parts.iter().map(|p| p.0).collect::<BTreeSet<_>>();
                if plan.how.shuffle {
                    if plan.how.follow {
                        doc.open_along(&own, seat.at, seat.frames)?;
                    }
                    doc.make_room(&own, seat.at, seat.frames)?;
                } else {
                    doc.clear_range(&own, seat.at..seat.at + seat.frames, false)?;
                }
                for (i, clip) in &seat.parts {
                    let mut new = clip.clone();
                    new.start = seat.at;
                    doc.tracks[*i].clips.push(new);
                }
            }
            let tracks = plan.tracks().into_iter().map(|i| &doc.tracks[i]);
            if tracks.flat_map(|t| &t.clips).any(|c| c.end() > LATEST) {
                return Err("later clips would end beyond the longest timeline".into());
            }
            Ok(())
        })
    }
}
