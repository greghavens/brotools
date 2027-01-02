//! Clips that belong to the session without being on a track.
use super::*;
use std::{borrow::Cow, collections::BTreeSet};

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
    /// Tells clips of other notes apart, as those have no recording.
    pub notes: Option<u64>,
    /// Tells those apart that are stretched while they play.
    pub stretched: Option<Stretched>,
}
/// One row of the Clip List.
pub struct Listed<'a> {
    /// A clip that it stands for, with both sides of a linked pair.
    pub clip: Cow<'a, Clip>,
    /// Where it is on tracks, each side of a pair for itself.
    pub spots: Vec<(usize, usize)>,
    /// The same on playlists that do not show. They use it, but nobody can go
    /// there.
    pub aside: Vec<(usize, usize)>,
    /// Its places among the clips without a track.
    pub loose: Vec<usize>,
}
impl Listed<'_> {
    /// Everywhere on tracks, also where it does not show.
    fn places(&self) -> impl Iterator<Item = &(usize, usize)> {
        self.spots.iter().chain(&self.aside)
    }
    pub fn is_used(&self) -> bool {
        self.places().next().is_some()
    }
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
            notes: self.props.notes.as_ref().map(|n| n.identity()),
            stretched: self.stretched(),
        }
    }
    /// The clip as the list keeps it, without what it had from its track.
    pub fn off_track(&self) -> Self {
        let mut out = self.clone();
        (out.muted, out.fades) = (false, None);
        out.props.groups.clear();
        out.props.ungrouped.clear();
        (out.props.lock, out.props.layer, out.props.moved) = Default::default();
        out.props.mark = Default::default();
        out
    }
    /// User time of day at the trimmed start, in samples.
    pub fn user_stamp(&self, rate: u32) -> Option<u64> {
        let day = 86400 * u64::from(rate);
        if day == 0 {
            return None;
        }
        Some((self.props.user_stamp? % day + self.offset % day) % day)
    }
    /// Plays both sides of a stereo sound, with this many channels in its file.
    pub fn is_wide_of(&self, channels: u16) -> bool {
        self.right.is_some() || self.props.channel.is_none() && channels == 2
    }
    pub fn is_wide(&self, project: &Path) -> Result<bool> {
        let channels = match (&self.right, self.props.channel) {
            _ if self.holds_notes() => 1,
            (None, None) => wav::inspect(&parent(project).join(&self.media))?.0.channels,
            _ => 1,
        };
        Ok(self.is_wide_of(channels))
    }
}

impl Session {
    /// Left and right track of every linked pair whose clips belong together one
    /// by one, as edits of both sides take them.
    pub(super) fn clip_pairs(&self) -> Vec<(usize, usize)> {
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
                // Sides that say they are of different sounds are not one, and of
                // several in one place they have to say that they are.
                let alone = stacked[&(a.start, a.frames)] == 1;
                let one = |w: &Clip| w.right.is_none() || w.sides_agree().unwrap_or(alone);
                if let Some(whole) = a.with_side(b).filter(one) {
                    joined.insert((l, j), Some((r, whole)));
                    joined.insert((r, j), None);
                }
            }
        }
        // One that shows somewhere is found there.
        let aside = (0..self.tracks.len()).filter(|&i| self.is_aside(i));
        for i in self.rows().chain(aside) {
            for (j, clip) in self.tracks[i].clips.iter().enumerate() {
                let (clip, other) = match joined.remove(&(i, j)) {
                    None => (Cow::Borrowed(clip), None),
                    Some(Some((r, whole))) => (Cow::Owned(whole), Some((r, j))),
                    // It was listed with the left side, or will be.
                    Some(None) => continue,
                };
                let at = out.entry(clip.row()).or_insert_with(|| Listed {
                    clip,
                    spots: vec![],
                    aside: vec![],
                    loose: vec![],
                });
                let places = match self.is_aside(i) {
                    true => &mut at.aside,
                    false => &mut at.spots,
                };
                places.push((i, j));
                places.extend(other);
            }
        }
        for (n, clip) in self.loose.iter().enumerate() {
            let at = out.entry(clip.row()).or_insert_with(|| Listed {
                clip: Cow::Borrowed(clip),
                spots: vec![],
                aside: vec![],
                loose: vec![],
            });
            at.loose.push(n);
        }
        out
    }
    /// Gives every clip on a track that has no name of its own the one that its row of
    /// the Clip List shows, both sides of a pair the same.
    pub(super) fn name_as_listed(&mut self) {
        let list = self.clip_list().into_iter();
        let named = list.flat_map(|(row, at)| {
            let places = at.places().copied().collect::<Vec<_>>();
            places.into_iter().map(move |at| (at, row.name.clone()))
        });
        for ((i, j), name) in named.collect::<Vec<_>>() {
            let clip = &mut self.tracks[i].clips[j];
            if !clip.media.as_os_str().is_empty() {
                clip.props.name.get_or_insert(name);
            }
        }
    }
    /// Clips that an edit took off their tracks stay in the list, unless they are
    /// still in it. Their marks tell what was cut, trimmed, moved or renamed and is
    /// still there as that. Where they do not, the clip is kept. `before` is the
    /// session ahead of that edit.
    pub fn keep_listed(&mut self, before: &Self) {
        let (old, new) = (&before.tracks, &self.tracks);
        let same = |(a, b): (&Track, &Track)| a.clips == b.clips;
        if old.len() == new.len() && old.iter().zip(new).all(same) {
            return;
        }
        let now = self.clip_list();
        let gone = before.clip_list().into_iter();
        let gone = gone.filter(|(row, had)| had.is_used() && !now.contains_key(row));
        let gone = gone.collect::<Vec<_>>();
        if gone.is_empty() {
            return;
        }
        let mut became = HashMap::<_, Vec<&Clip>>::new();
        for clip in new.iter().flat_map(|t| &t.clips) {
            became.entry(clip.props.mark.id()).or_default().push(clip);
        }
        let there = |&(i, j): &(usize, usize)| {
            let clip = &old[i].clips[j];
            let id = clip.props.mark.id();
            let all = id.and_then(|_| became.get(&id)).into_iter().flatten();
            // Another recording in its place is another clip.
            let source = |c: &Clip| {
                let notes = c.props.notes.as_ref().map(|n| n.identity());
                let right = c.right.clone();
                (
                    c.media.clone(),
                    right,
                    c.props.channel,
                    notes,
                    c.stretched(),
                )
            };
            all.into_iter().any(|c| {
                let end = |c: &Clip| c.offset.saturating_add(c.frames);
                source(c) == source(clip) && c.offset < end(clip) && clip.offset < end(c)
            })
        };
        let gone = gone.into_iter().map(|(_, had)| had);
        // What only stood in until its file was there, or the next tempo, was never in the
        // list. One that is removed is.
        let waits = before.to_render().into_iter().collect::<BTreeSet<_>>();
        let tempo = !before.says_tempo(self);
        let stood = |at: &(usize, usize)| {
            let clip = &old[at.0].clips[at.1];
            let plan = |c: &Clip| {
                let warp = c.props.warp.as_ref();
                warp.map(|w| (w.how, w.cents, w.formants, w.marks.clone()))
            };
            let id = clip.props.mark.id();
            let now = id.and_then(|_| became.get(&id)).into_iter().flatten();
            let filed = |c: &&Clip| c.stretched().is_none() && plan(c) == plan(clip);
            // What goes along with the tempo is one clip, wherever it has its sound from.
            let source = |c: &Clip| match &c.props.warp {
                Some(warp) => warp.media.clone(),
                None => c.media.clone(),
            };
            let bends = tempo && before.elastic(at.0).0.is_some() && before.by_ticks(at.0);
            now.into_iter().any(|c| {
                bends && source(c) == source(clip) || waits.contains(at) && (tempo || filed(c))
            })
        };
        let gone = gone.filter(|had| !had.places().all(|at| there(at) || stood(at)));
        let gone = gone.map(|had| had.clip.off_track()).collect::<Vec<_>>();
        self.loose.extend(gone);
    }
    /// Gives the clips of these rows other names, wherever they are. All of them
    /// are found before any changes. Returns what the rows are then.
    pub fn rename_listed(&mut self, named: &BTreeMap<Row, String>) -> Result<BTreeSet<Row>> {
        /// The clips of a row, wherever they are.
        type Place = (Vec<(usize, usize)>, Vec<usize>);
        let place = |l: &Listed| -> Place { (l.places().copied().collect(), l.loose.clone()) };
        let list = self.clip_list();
        let mut next = self.clone();
        let mut wanted = Vec::new();
        for (row, name) in named {
            let name = name.trim();
            if name.is_empty() {
                return Err("type a name for the clip".into());
            }
            let listed = list.get(row).ok_or("this clip is no longer in the list")?;
            wanted.push(place(listed));
            if name == row.name {
                continue;
            }
            for &(i, j) in listed.places() {
                self.tracks[i].thawed()?;
                self.tracks[i].clips[j].editable()?;
                next.tracks[i].clips[j].props.name = Some(name.into());
            }
            for &n in &listed.loose {
                next.loose[n].props.name = Some(name.into());
            }
        }
        // No row may have become one with another, or two.
        let made = next.clip_list();
        let made = made.iter().map(|(row, l)| (place(l), row.clone()));
        let made = made.collect::<BTreeMap<_, _>>();
        if made.len() != list.len() || !list.values().all(|l| made.contains_key(&place(l))) {
            return Err("with these names, clips could not be told apart".into());
        }
        let out = wanted.iter().map(|p| made[p].clone()).collect();
        *self = next;
        Ok(out)
    }
    pub fn rate_listed(&mut self, rows: &BTreeSet<Row>, rating: Option<u8>) -> Result<()> {
        if rows.is_empty() {
            return Err("select clips to rate".into());
        }
        if rating.is_some_and(|v| !(1..=5).contains(&v)) {
            return Err("choose one to five stars".into());
        }
        self.edit_listed(rows, |clip| clip.props.rating = rating)
    }
    fn amp_slot(&self, track: usize) -> Result<usize> {
        let t = self.tracks.get(track).ok_or("select an audio track")?;
        t.thawed()?;
        let mut amps = t
            .inserts
            .iter()
            .enumerate()
            .filter(|(_, i)| i.plugin == "amp");
        let Some((slot, amp)) = amps.next() else {
            return Err("insert Bro Amp on the selected track".into());
        };
        if amps.next().is_some()
            || amp.bypass
            || amp.safe
            || !amp.moves.is_empty()
            || amp.outside.is_some()
            || amp.original_state.is_some()
            || amp.compatibility.is_some()
        {
            return Err(
                "use one active native Bro Amp without automation or automation safe".into(),
            );
        }
        clips::check_amp(&amp.params)?;
        Ok(slot)
    }
    fn track_pedals(&self, track: usize, amp: usize) -> Result<Arc<[Pedal]>> {
        let mut pedals = Vec::new();
        for (slot, i) in self.tracks[track].inserts.iter().enumerate() {
            if slot == amp {
                continue;
            }
            if i.safe
                || !i.moves.is_empty()
                || i.key.is_some()
                || i.outside.is_some()
                || i.original_state.is_some()
                || i.compatibility.is_some()
                || i.foreign.is_some()
                || i.hardware.is_some()
            {
                return Err(
                    "use native pedals without automation, automation safe or sidechains".into(),
                );
            }
            pedals.push(Pedal {
                slot,
                plugin: i.plugin.clone(),
                bypass: i.bypass,
                params: i.params.clone(),
            });
        }
        clips::check_pedals(&pedals)?;
        if pedals.is_empty() {
            return Err("add a pedal or tuner alongside Bro Amp".into());
        }
        Ok(pedals.into())
    }
    /// Only the two native guitar fields are populated.
    pub fn recording_guitar(&self, track: usize) -> Result<ClipProps> {
        let slot = self.amp_slot(track)?;
        let inserts = &self.tracks[track].inserts;
        Ok(ClipProps {
            amp: Some(Arc::new(inserts[slot].params.clone())),
            pedals: if inserts.len() == 1 {
                Arc::default()
            } else {
                self.track_pedals(track, slot)?
            },
            ..Default::default()
        })
    }
    /// None clears only the native snapshot.
    pub fn store_listed_amp(&mut self, rows: &BTreeSet<Row>, track: Option<usize>) -> Result<()> {
        self.store_guitar(rows, track, false)
    }
    pub fn store_listed_rig(&mut self, rows: &BTreeSet<Row>, track: usize) -> Result<()> {
        self.store_guitar(rows, Some(track), true)
    }
    fn store_guitar(
        &mut self,
        rows: &BTreeSet<Row>,
        track: Option<usize>,
        rig: bool,
    ) -> Result<()> {
        let mut pedals = Arc::default();
        if rows.is_empty() || rows.iter().any(|r| r.notes.is_some()) {
            return Err("select audio clips for Bro Amp".into());
        }
        let snapshot = if let Some(i) = track {
            let slot = self.amp_slot(i)?;
            if rig {
                pedals = self.track_pedals(i, slot)?;
            }
            Some(std::sync::Arc::new(
                self.tracks[i].inserts[slot].params.clone(),
            ))
        } else {
            None
        };
        self.edit_listed(rows, |clip| {
            clip.props.amp = snapshot.clone();
            clip.props.pedals = pedals.clone();
        })
    }
    pub fn recall_listed_amp(&mut self, row: &Row, track: usize) -> Result<()> {
        self.recall_guitar(row, track, false)
    }
    pub fn recall_listed_rig(&mut self, row: &Row, track: usize) -> Result<()> {
        self.recall_guitar(row, track, true)
    }
    fn recall_guitar(&mut self, row: &Row, track: usize, rig: bool) -> Result<()> {
        let slot = self.amp_slot(track)?;
        let list = self.clip_list();
        let entry = list.get(row).ok_or("the clip is no longer listed")?;
        let snapshot = entry
            .clip
            .props
            .amp
            .as_deref()
            .ok_or("the clip has no Bro Amp settings")?;
        clips::check_amp(snapshot)?;
        let pedals = &entry.clip.props.pedals;
        if rig {
            clips::check_pedals(pedals)?;
            let current = self.track_pedals(track, slot)?;
            let layout = |p: &Pedal| (p.slot, p.plugin.clone());
            if !current.iter().map(layout).eq(pedals.iter().map(layout)) {
                return Err("match the stored amp and pedal order before recalling".into());
            }
        }
        if row.notes.is_some()
            || entry
                .places()
                .map(|&(i, j)| &self.tracks[i].clips[j])
                .chain(entry.loose.iter().map(|&j| &self.loose[j]))
                .any(|c| {
                    c.props.amp.as_deref() != Some(snapshot) || (rig && c.props.pedals != *pedals)
                })
        {
            return Err("choose an audio clip with matching settings at every placement".into());
        }
        let (snapshot, pedals) = (snapshot.clone(), pedals.clone());
        let inserts = &mut self.tracks[track].inserts;
        inserts[slot].params = snapshot;
        if rig {
            for p in pedals.iter() {
                inserts[p.slot].params = p.params.clone();
                inserts[p.slot].bypass = p.bypass;
            }
        }
        Ok(())
    }
    fn edit_listed(&mut self, rows: &BTreeSet<Row>, change: impl Fn(&mut Clip)) -> Result<()> {
        let all = self.clip_list();
        let mut next = self.clone();
        for row in rows {
            let own = all.get(row).ok_or("the clip is no longer listed")?;
            for &(i, j) in own.places() {
                self.tracks[i].thawed()?;
                self.tracks[i].clips[j].editable()?;
                change(&mut next.tracks[i].clips[j]);
            }
            for &j in &own.loose {
                self.loose[j].editable()?;
                change(&mut next.loose[j]);
            }
        }
        if !next.clip_list().keys().eq(all.keys()) {
            return Err("this edit would change a stereo pair".into());
        }
        *self = next;
        Ok(())
    }
    /// Set a time of day in samples for one Clip List entry without writing to its media.
    pub fn stamp_listed(&mut self, row: &Row, stamp: Option<u64>) -> Result<()> {
        let day = 86400 * u64::from(self.sample_rate);
        if day == 0 || stamp.is_some_and(|n| n >= day) {
            return Err("time stamp must lie within a day".into());
        }
        let all = self.clip_list();
        let own = all.get(row).ok_or("the clip is no longer listed")?;
        if own.clip.holds_notes() {
            return Err("choose an audio clip".into());
        }
        let stamp = stamp.map(|n| (n + day - row.offset % day) % day);
        let mut next = self.clone();
        for &(i, j) in own.places() {
            self.tracks[i].thawed()?;
            self.tracks[i].clips[j].editable()?;
            next.tracks[i].clips[j].props.user_stamp = stamp;
        }
        for &j in &own.loose {
            next.loose[j].props.user_stamp = stamp;
        }
        let after = next.clip_list();
        if !after.keys().eq(all.keys()) {
            return Err("the new time stamp would change a stereo pair".into());
        }
        *self = next;
        Ok(())
    }
    /// New clips come to the list, all of them or none. One that is there already stays
    /// the only one.
    pub fn list_new(&mut self, clips: Vec<Clip>) -> Result<()> {
        let mut known = self.clip_list().into_keys().collect::<BTreeSet<_>>();
        let mut next = self.clone();
        next.loose.extend(clips.iter().cloned());
        // Also of those that are there already the files must be the same.
        assets::listed(&next)?;
        next.check_tracks()?;
        let new = clips.into_iter().filter(|c| known.insert(c.row()));
        self.loose.extend(new);
        Ok(())
    }
    /// Takes these rows off the list. Their recordings stay on the disk, and
    /// clips on tracks where they are. Returns how many rows went.
    pub fn remove_listed(&mut self, rows: &BTreeSet<Row>) -> usize {
        let list = self.clip_list().into_iter();
        let gone = list.filter(|(row, had)| rows.contains(row) && !had.is_used());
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
            for (media, sha256) in clip.needs() {
                let full = parent(project).join(media);
                let mut sound = || -> Result<()> {
                    let (spec, frames) = wav::inspect(&full)?;
                    if spec.sample_rate != self.sample_rate {
                        return Err("another sample rate".into());
                    }
                    let frames = clip.file_length(frames)?;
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
        if clip.holds_notes() && on.shows_note_clips() {
            on.thawed()?;
            return Ok(vec![(track, clip.off_track())]);
        }
        if on.kind() != Kind::Audio || clip.holds_notes() {
            return Err(format!("{name} does not show clips of this kind").into());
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
    /// The session with these tracks alone, and nothing on the side.
    fn only(&self, tracks: &BTreeSet<usize>) -> Result<Self> {
        let track = |&i: &usize| {
            Ok(self
                .tracks
                .get(i)
                .ok_or("a track of the drop is gone")?
                .clone())
        };
        Ok(Self {
            tracks: tracks.iter().map(track).collect::<Result<_>>()?,
            locations: vec![],
            loose: vec![],
            video: None,
            minimum_frames: self.minimum_frames,
            version: self.version,
            sample_rate: self.sample_rate,
            grouping: self.grouping.clone(),
            timecode: self.timecode,
            pan_depth: self.pan_depth,
            bit_depth: self.bit_depth,
            song: self.song.clone(),
            bar_offset: self.bar_offset,
            split_stereo: self.split_stereo,
            container: self.container,
            outputs: self.outputs.clone(),
        })
    }
    /// Whether a plan can be done, tried on a copy of the tracks that it touches.
    pub fn try_plan(&self, plan: &Plan) -> Result<()> {
        let tracks = plan.tracks();
        let mut own = plan.clone();
        for (track, _) in own.seats.iter_mut().flat_map(|s| &mut s.parts) {
            *track = tracks.range(..*track).count();
        }
        self.only(&tracks)?.lay(&own)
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
