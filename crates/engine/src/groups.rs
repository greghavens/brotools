//! Clip groups and loops. Every member notes the group it is in, so clips keep
//! playing and editing on their own. A loop is a group of repeated passes.
use super::*;
use clips::{hands_over, joined};
use crossfade::edge;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ClipGroup {
    /// Pasted copies can share it. The place in time tells them apart.
    pub id: u32,
    /// The group this is a part of since a cut, for Heal Separation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_from: Option<Origin>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Start of the group on the clock of this member's recording. It can lie
    /// before the recording does.
    pub start: i64,
    pub frames: u64,
    /// Present on the passes of a loop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<Pass>,
}
/// A group before it was cut. Its place moves along with the part, so parts that
/// moved apart no longer agree on it.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub id: u32,
    /// On the clock of this member's recording, as in `ClipGroup`.
    pub start: i64,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pass {
    pub number: u32,
    /// Length of a full pass.
    pub frames: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopTo {
    /// Passes, the first one included.
    Count(u32),
    /// Frames from the start of the first pass. The last one can be cut short.
    Length(u64),
    /// Timecode frames from there, wherever each loop starts.
    Timecode(u64),
    /// Whole film frames at the session projector rate.
    Film(u64),
    /// Up to the next clip on the track or the end of the session.
    Next,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unloop {
    /// Keep the first full pass only.
    Remove,
    /// Keep every pass as a clip of its own.
    Flatten,
}

/// One group at one place.
pub(super) type Key = (u32, i128);
/// Passes and copies one command may make.
pub(super) const MAX_COPIES: u64 = 100_000;

/// Timeline position of the first frame of the recording.
fn zero(clip: &Clip) -> i128 {
    i128::from(clip.start) - i128::from(clip.offset)
}
impl ClipGroup {
    fn new(id: u32, name: String, clip: &Clip, span: &Range<u64>) -> Result<Self> {
        let mut out = Self {
            id,
            cut_from: None,
            name,
            start: 0,
            frames: 0,
            pass: None,
        };
        out.place(clip, span.start.into(), span.end.into())?;
        Ok(out)
    }
    /// The group this was before any cut.
    fn root(&self, clip: &Clip) -> Key {
        let from = |o: Origin| (o.id, zero(clip) + i128::from(o.start));
        self.cut_from.map_or_else(|| self.key(clip), from)
    }
    fn set_root(&mut self, clip: &Clip, (id, begin): Key) -> Result<()> {
        let start = i64::try_from(begin - zero(clip));
        let start = start.map_err(|_| "clip group exceeds the timeline")?;
        self.cut_from = Some(Origin { id, start });
        Ok(())
    }
    fn begin(&self, clip: &Clip) -> i128 {
        zero(clip) + i128::from(self.start)
    }
    fn stop(&self, clip: &Clip) -> i128 {
        self.begin(clip) + i128::from(self.frames)
    }
    fn key(&self, clip: &Clip) -> Key {
        (self.id, self.begin(clip))
    }
    fn place(&mut self, clip: &Clip, start: i128, end: i128) -> Result<()> {
        let far = "clip group exceeds the timeline";
        self.start = i64::try_from(start - zero(clip)).map_err(|_| far)?;
        self.frames = u64::try_from(end - start).map_err(|_| far)?;
        Ok(())
    }
}
impl Clip {
    pub(super) fn group_keys(&self) -> impl Iterator<Item = Key> {
        self.props.groups.iter().map(|g| g.key(self))
    }
    /// Groups that go on across this position.
    fn groups_across(&self, at: u64) -> impl Iterator<Item = Key> {
        let at = i128::from(at);
        let groups = self.props.groups.iter();
        let across = groups.filter(move |g| g.begin(self) < at && at < g.stop(self));
        across.map(|g| g.key(self))
    }
    pub(super) fn outer(&self) -> Option<Key> {
        self.props.groups.first().map(|g| g.key(self))
    }
    /// Where the outermost group plays, or the clip on its own.
    pub fn span(&self) -> Range<u64> {
        self.level(0)
    }
    /// The same, `depth` groups further in.
    pub(super) fn level(&self, depth: usize) -> Range<u64> {
        let Some(group) = self.props.groups.get(depth) else {
            return self.start..self.end();
        };
        let fit = |at: i128| u64::try_from(at.max(0)).unwrap_or(u64::MAX);
        let (start, end) = (fit(group.begin(self)), fit(group.stop(self)));
        start.min(self.start)..end.max(self.end())
    }
    /// Where each group begins and ends, where a full pass of a loop does, and where the
    /// group began that it was cut from.
    pub(super) fn corners(&self) -> Vec<[i128; 4]> {
        let groups = self.props.groups.iter().map(|g| {
            let start = g.begin(self);
            let pass = g.pass.map_or(0, |p| p.frames.into());
            [start, g.stop(self), start + pass, g.root(self).1]
        });
        groups.collect()
    }
    /// Puts the same groups there, wherever the clip is by now.
    pub(super) fn put_corners(&mut self, to: &[[i128; 4]]) -> Result<()> {
        let mut groups = std::mem::take(&mut self.props.groups);
        for (group, &[start, end, pass, root]) in groups.iter_mut().zip(to) {
            group.place(self, start, end.max(start))?;
            if let Some(own) = &mut group.pass {
                own.frames = u64::try_from((pass - start).max(1))?;
            }
            if let Some(from) = group.cut_from {
                group.set_root(self, (from.id, root))?;
            }
        }
        self.props.groups = groups;
        Ok(())
    }
    /// Cut the groups around this clip down to a stretch of time.
    pub(super) fn crop_groups(&mut self, to: &Range<u64>) -> Result<()> {
        let mut groups = std::mem::take(&mut self.props.groups);
        for group in &mut groups {
            let start = group.begin(self).max(to.start.into());
            let end = group.stop(self).min(to.end.into());
            group.place(self, start, end.max(start))?;
        }
        self.props.groups = groups;
        Ok(())
    }
}

/// Numbers for the groups that one command makes. The same group gets the same
/// number on every track.
pub(super) struct Numbers {
    /// None once they have run out.
    next: Option<u32>,
    made: BTreeMap<(Key, Option<(u64, bool)>), u32>,
}
impl Numbers {
    pub fn new(doc: &Session) -> Self {
        let clips = doc.tracks.iter().flat_map(|t| &t.clips);
        let groups = clips.flat_map(|c| c.props.groups.iter().chain(&c.props.ungrouped));
        let last = groups
            .map(|g| g.id.max(g.cut_from.map_or(0, |o| o.id)))
            .max()
            .unwrap_or(0);
        Self {
            next: last.checked_add(1),
            made: BTreeMap::new(),
        }
    }
    pub fn take(&mut self) -> Result<u32> {
        let id = self.next.ok_or("clip group limit")?;
        self.next = id.checked_add(1);
        Ok(id)
    }
    /// One number per group, or per side of a cut through it.
    fn of(&mut self, key: Key, cut: Option<(u64, bool)>) -> Result<u32> {
        if let Some(&id) = self.made.get(&(key, cut)) {
            return Ok(id);
        }
        let id = self.take()?;
        self.made.insert((key, cut), id);
        Ok(id)
    }
    /// The same numbers for the same clips in another place.
    pub fn repeat(from: &[Clip], to: &mut [Clip]) {
        for (from, to) in from.iter().zip(to) {
            to.props.ungrouped.clear();
            for (a, b) in from.props.groups.iter().zip(&mut to.props.groups) {
                b.id = a.id;
                if let (Some(a), Some(b)) = (&a.cut_from, &mut b.cut_from) {
                    b.id = a.id;
                }
            }
        }
    }
    /// Give one set of copies groups of their own.
    pub fn renew<'a>(&mut self, clips: impl IntoIterator<Item = &'a mut Clip>) -> Result<()> {
        self.made.clear();
        for clip in clips {
            clip.props.ungrouped.clear();
            let mut groups = std::mem::take(&mut clip.props.groups);
            for group in &mut groups {
                let root = group.root(clip);
                group.id = self.of(group.key(clip), None)?;
                if let Some(from) = &mut group.cut_from {
                    from.id = self.of(root, None)?;
                }
            }
            clip.props.groups = groups;
        }
        Ok(())
    }
}

/// Part clip groups at a place where every clip has been cut. Loops turn into
/// single clips there if asked to, and go on behind it otherwise. `only` limits
/// this to some groups.
pub(super) fn part_groups(
    clips: &mut [Clip],
    at: u64,
    loops: bool,
    numbers: &mut Numbers,
    only: Option<&BTreeSet<Key>>,
) -> Result<()> {
    let edge = i128::from(at);
    let across = |g: &ClipGroup, c: &Clip| {
        g.begin(c) < edge && edge < g.stop(c) && only.is_none_or(|keys| keys.contains(&g.key(c)))
    };
    let mut open = BTreeSet::new();
    for clip in clips.iter().filter(|_| loops) {
        let groups = clip.props.groups.iter();
        let cut = groups.filter(|g| g.pass.is_some() && across(g, clip));
        open.extend(cut.map(|g| g.key(clip)));
    }
    for clip in clips {
        let opens = |g: &ClipGroup| open.contains(&g.key(clip));
        let parts = |g: &ClipGroup| g.pass.is_none() && across(g, clip);
        if !clip.props.groups.iter().any(|g| opens(g) || parts(g)) {
            continue;
        }
        clip.editable()?;
        let mut groups = std::mem::take(&mut clip.props.groups);
        groups.retain(|g| !open.contains(&g.key(clip)));
        for group in &mut groups {
            if group.pass.is_none() && across(group, clip) {
                part(group, clip, at, numbers)?;
            }
        }
        clip.props.groups = groups;
    }
    Ok(())
}
/// Give the part of a group that this clip is in, to one side of a cut, a
/// number of its own.
fn part(group: &mut ClipGroup, clip: &Clip, at: u64, numbers: &mut Numbers) -> Result<()> {
    let (start, end) = (group.begin(clip), group.stop(clip));
    let root = group.root(clip);
    // Both sides, as other tracks may keep the group uncut.
    let right = clip.start >= at;
    group.id = numbers.of(group.key(clip), Some((at, right)))?;
    match right {
        true => group.place(clip, i128::from(at), end)?,
        false => group.place(clip, start, i128::from(at))?,
    }
    group.set_root(clip, root)
}
/// The same as `part_groups` for many cuts in a row, which the clips themselves
/// have had already. What is behind each cut gets its number from all of those
/// before it, so that tracks with other cuts do not share one. That is worked
/// out once for each group, so the work does not grow with clips and cuts.
pub(super) fn part_groups_at(
    clips: &mut [Clip],
    all: &BTreeSet<u64>,
    numbers: &mut Numbers,
) -> Result<()> {
    let across = |g: &ClipGroup, c: &Clip| {
        // Positions on the timeline that lie inside the group.
        let from = u64::try_from(g.begin(c)).map_or(0, |b| b.saturating_add(1));
        let to = u64::try_from(g.stop(c)).unwrap_or(0);
        from < to && all.range(from..to).next().is_some()
    };
    let mut open = BTreeSet::new();
    for clip in clips.iter() {
        let groups = clip.props.groups.iter();
        let cut = groups.filter(|g| g.pass.is_some() && across(g, clip));
        open.extend(cut.map(|g| g.key(clip)));
    }
    // Each cut inside a group, and what the rest behind it is then called.
    let mut behind = BTreeMap::<Key, Vec<(u64, Key)>>::new();
    for clip in clips {
        let opens = |g: &ClipGroup| open.contains(&g.key(clip));
        let parts = |g: &ClipGroup| g.pass.is_none() && across(g, clip);
        if !clip.props.groups.iter().any(|g| opens(g) || parts(g)) {
            continue;
        }
        clip.editable()?;
        let mut groups = std::mem::take(&mut clip.props.groups);
        groups.retain(|g| !open.contains(&g.key(clip)));
        let after = all.range(clip.end()..).next();
        for group in groups.iter_mut().filter(|g| g.pass.is_none()) {
            let old = group.key(clip);
            let from = u64::try_from(old.1).map_or(0, |b| b.saturating_add(1));
            if from <= clip.start {
                let steps = behind.entry(old).or_default();
                // The clips are in no order.
                let next = steps.last().map_or(from, |(at, _)| at + 1);
                if next <= clip.start {
                    for &at in all.range(next..=clip.start) {
                        let last = steps.last().map_or(old, |s: &(u64, Key)| s.1);
                        let id = numbers.of(last, Some((at, true)))?;
                        steps.push((at, (id, i128::from(at))));
                    }
                }
                let count = steps.partition_point(|(at, _)| *at <= clip.start);
                if let Some((_, (id, start))) = steps[..count].last() {
                    let (root, end) = (group.root(clip), group.stop(clip));
                    group.id = *id;
                    group.place(clip, *start, end)?;
                    group.set_root(clip, root)?;
                }
            }
            if let Some(&at) = after.filter(|at| i128::from(**at) < group.stop(clip)) {
                part(group, clip, at, numbers)?;
            }
        }
        clip.props.groups = groups;
    }
    Ok(())
}
/// Take over group numbers from the other side of a pair that was cut first.
pub(super) fn match_groups(clips: &mut [Clip], other: &[Clip]) {
    let shape = |c: &Clip| (c.start, c.frames, c.props.groups.len());
    if !clips.iter().map(shape).eq(other.iter().map(shape)) {
        return;
    }
    for (clip, other) in clips.iter_mut().zip(other) {
        let mut groups = std::mem::take(&mut clip.props.groups);
        for (g, o) in groups.iter_mut().zip(&other.props.groups) {
            let place = |g: &ClipGroup, c: &Clip| (g.root(c), g.begin(c), g.stop(c));
            if place(g, clip) == place(o, other) {
                g.id = o.id;
            }
        }
        clip.props.groups = groups;
    }
}
/// Shorten the groups around a stretch of time that is taken out. Call this
/// ahead of moving the clips from `out.end` on, which are given by `moves`.
pub(super) fn close_groups(
    clips: &mut [Clip],
    out: &Range<u64>,
    moves: impl Fn(&Clip) -> bool,
) -> Result<()> {
    let (first, last) = (i128::from(out.start), i128::from(out.end));
    let around = |g: &ClipGroup, c: &Clip| g.begin(c) <= first && last <= g.stop(c);
    for clip in clips {
        if !clip.props.groups.iter().any(|g| around(g, clip)) {
            continue;
        }
        clip.editable()?;
        let by = if moves(clip) { last - first } else { 0 };
        let mut groups = std::mem::take(&mut clip.props.groups);
        for group in &mut groups {
            if around(group, clip) {
                let (start, end) = (group.begin(clip), group.stop(clip));
                // The clip still has to move, and its group stays behind.
                group.place(clip, start + by, end + by - (last - first))?;
            }
        }
        clip.props.groups = groups;
    }
    Ok(())
}

/// Both clips are in the same groups, or in parts of groups cut between them.
pub(super) fn rejoins(a: &Clip, b: &Clip) -> bool {
    let (left, right) = (&a.props.groups, &b.props.groups);
    left.len() == right.len()
        && left.iter().zip(right).all(|(x, y)| {
            let same = (x.key(a), x.stop(a)) == (y.key(b), y.stop(b));
            let cut = x.root(a) == y.root(b) && x.stop(a) == y.begin(b);
            x.pass == y.pass && (same || cut)
        })
}
/// A stretch of one group that has healed.
struct Healed {
    root: Key,
    start: i128,
    end: i128,
    /// Every place in it where a healed clip was cut, and its ends.
    edges: BTreeSet<i128>,
}
/// Close the cuts between these neighbours for all members of their groups. A
/// track outside of `chosen` must not have been cut anywhere else in there.
pub(super) fn rejoin(
    tracks: &mut [Track],
    chosen: &BTreeSet<usize>,
    seams: &[(Clip, Clip)],
) -> Result<()> {
    let mut healed = Vec::<Healed>::new();
    for (a, b) in seams {
        for (x, y) in a.props.groups.iter().zip(&b.props.groups) {
            let cut = y.begin(b);
            if x.begin(a) == cut {
                continue;
            }
            let mut whole = Healed {
                root: x.root(a),
                start: x.begin(a),
                end: y.stop(b),
                edges: BTreeSet::from([x.begin(a), cut, y.stop(b)]),
            };
            // All others lie apart from each other already.
            healed.retain_mut(|h| {
                let meets = h.root == whole.root && h.start < whole.end && whole.start < h.end;
                if meets {
                    whole.start = whole.start.min(h.start);
                    whole.end = whole.end.max(h.end);
                    whole.edges.append(&mut h.edges);
                }
                !meets
            });
            healed.push(whole);
        }
    }
    let mut changed = BTreeSet::new();
    for h in healed {
        // The joined part that gives its number. Larger ones keep theirs.
        let mut lead = None;
        let mut rest = false;
        for (t, clip) in clips_of(tracks) {
            for g in clip.props.groups.iter().filter(|g| g.root(clip) == h.root) {
                let (begin, stop) = (g.begin(clip), g.stop(clip));
                rest |= begin < h.start || stop > h.end;
                if stop <= h.start || h.end <= begin {
                    continue;
                }
                let whole = begin <= h.start && h.end <= stop;
                let inside = h.start <= begin && stop <= h.end;
                let known = h.edges.contains(&begin) && h.edges.contains(&stop);
                if !whole && !(inside && (known || chosen.contains(&t))) {
                    let name = &tracks[t].name;
                    return Err(format!(
                        "the clip group is cut elsewhere on {name}. Heal that track along with it."
                    )
                    .into());
                }
                if inside {
                    let rank = (begin, g.id);
                    lead = Some(lead.map_or(rank, |l: (i128, u32)| l.min(rank)));
                }
            }
        }
        let Some((_, part)) = lead else {
            continue;
        };
        let complete = !rest && h.start == h.root.1;
        let id = if complete { h.root.0 } else { part };
        let clips = tracks.iter_mut().enumerate();
        let clips = clips.flat_map(|(t, track)| {
            let row = track.clips.iter_mut().enumerate();
            row.map(move |(c, clip)| ((t, c), clip))
        });
        for (at, clip) in clips {
            let mut groups = clip.props.groups.clone();
            for g in groups.iter_mut().filter(|g| g.root(clip) == h.root) {
                if g.begin(clip) < h.start || h.end < g.stop(clip) {
                    continue;
                }
                g.id = id;
                g.place(clip, h.start, h.end)?;
                match complete {
                    true => g.cut_from = None,
                    false => g.set_root(clip, h.root)?,
                }
            }
            if groups != clip.props.groups {
                clip.editable()?;
                clip.props.groups = groups;
                changed.insert(at);
            }
        }
    }
    for (t, c) in changed {
        let clip = &tracks[t].clips[c];
        let nested =
            clip.props.groups.windows(2).all(|g| {
                g[0].begin(clip) <= g[1].begin(clip) && g[1].stop(clip) <= g[0].stop(clip)
            });
        if !nested {
            let name = &tracks[t].name;
            return Err(format!(
                "another clip group on {name} holds only part of this one. Ungroup that first."
            )
            .into());
        }
    }
    Ok(())
}
fn clips_of(tracks: &[Track]) -> impl Iterator<Item = (usize, &Clip)> {
    let rows = tracks.iter().enumerate();
    rows.flat_map(|(t, track)| track.clips.iter().map(move |c| (t, c)))
}

/// What one command treats as a unit: a clip with its other side, or a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Object {
    Group(Key),
    Clip(usize, usize),
}

impl Session {
    pub(super) fn object(&self, (track, clip): (usize, usize)) -> Result<Object> {
        let found = self.clip((track, clip))?;
        let first = self.linked([track]).first().copied().unwrap_or(track);
        Ok(found
            .outer()
            .map_or(Object::Clip(first, clip), Object::Group))
    }
    /// Everything that is cut along with these clips at one position, and the
    /// groups that part there. A group inside others can reach more tracks.
    pub(super) fn cut_along(&self, clips: &Clips, at: u64) -> Result<(Clips, BTreeSet<Key>)> {
        let mut out = self.whole_clips(clips)?;
        let mut keys = BTreeSet::new();
        loop {
            let before = (out.len(), keys.len());
            for &c in &out {
                keys.extend(self.clip(c)?.groups_across(at));
            }
            for t in self.rows() {
                for (c, clip) in self.tracks[t].clips.iter().enumerate() {
                    if clip.groups_across(at).any(|k| keys.contains(&k)) {
                        out.insert((t, c));
                    }
                }
            }
            out = self.whole_clips(&out)?;
            if before == (out.len(), keys.len()) {
                return Ok((out, keys));
            }
        }
    }
    /// Units of a selection, each with all of its clips.
    pub(super) fn objects(&self, clips: &Clips) -> Result<BTreeMap<Object, Clips>> {
        let mut first = BTreeMap::new();
        let mut out = BTreeMap::<_, Clips>::new();
        for at in self.whole_clips(clips)? {
            let lead = *first
                .entry(at.0)
                .or_insert_with(|| self.linked([at.0]).first().copied().unwrap_or(at.0));
            let outer = self.clip(at)?.outer();
            let object = outer.map_or(Object::Clip(lead, at.1), Object::Group);
            out.entry(object).or_default().insert(at);
        }
        Ok(out)
    }
    /// Give copied clips groups of their own. Do this before pasting them, or
    /// a copy at the same time on another track joins the original group.
    pub fn renew_groups<'a>(&self, clips: impl IntoIterator<Item = &'a mut Clip>) -> Result<()> {
        Numbers::new(self).renew(clips)
    }

    /// The same for several copies, each of which gets its own. Refuses more clips than
    /// one command may make, ahead of everything.
    pub fn copies(&self, clips: &[Vec<Clip>], times: usize) -> Result<Vec<Vec<Vec<Clip>>>> {
        let count = clips.iter().map(Vec::len).sum::<usize>().checked_mul(times);
        if count.is_none_or(|n| n as u64 > MAX_COPIES) {
            return Err("too many repeats".into());
        }
        let mut numbers = Numbers::new(self);
        let passes = (0..times).map(|_| {
            let mut pass = clips.to_vec();
            numbers.renew(pass.iter_mut().flatten())?;
            Ok(pass)
        });
        passes.collect()
    }
    /// Group everything in this range, cutting clips at its ends. Several
    /// tracks also get a group each inside the common one.
    pub fn group_clips(
        &mut self,
        tracks: &BTreeSet<usize>,
        range: Range<u64>,
        name: Option<&str>,
    ) -> Result<()> {
        self.staged(|doc| {
            doc.separate_range(tracks, range.clone())?;
            let mut numbers = Numbers::new(doc);
            let lanes = doc.lanes(tracks)?;
            let inside = |c: &Clip| range.start <= c.start && c.end() <= range.end;
            let label = |id: u32| match name.map(str::trim).filter(|n| !n.is_empty()) {
                Some(name) => name.into(),
                None => format!("Group {id:02}"),
            };
            let filled = |lane: &&Vec<usize>| doc.tracks[lane[0]].clips.iter().any(inside);
            let count = lanes.iter().filter(filled).count();
            if count == 0 {
                return Err("select clips to group".into());
            }
            let outer = numbers.take()?;
            for lane in lanes {
                let id = if count > 1 { numbers.take()? } else { outer };
                for t in lane {
                    for clip in doc.tracks[t].clips.iter_mut().filter(|c| inside(c)) {
                        clip.editable()?;
                        let mut made = vec![ClipGroup::new(outer, label(outer), clip, &range)?];
                        if count > 1 {
                            made.push(ClipGroup::new(id, label(id), clip, &range)?);
                        }
                        clip.props.groups.splice(0..0, made);
                        clip.props.ungrouped.clear();
                    }
                }
            }
            Ok(())
        })
    }
    /// Open the outermost group of each clip, or all of them. A loop becomes
    /// single clips.
    pub fn ungroup_clips(&mut self, clips: &Clips, all: bool) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        self.staged(|doc| {
            let mut numbers = Numbers::new(doc);
            let mut found = false;
            for (t, c) in whole {
                let clip = &mut doc.tracks[t].clips[c];
                if clip.props.groups.is_empty() {
                    continue;
                }
                clip.editable()?;
                found = true;
                let count = if all { clip.props.groups.len() } else { 1 };
                let mut taken = clip.props.groups.drain(..count).collect::<Vec<_>>();
                taken.retain(|g| g.pass.is_none());
                for group in &mut taken {
                    // Regroup finds the members by number once they moved.
                    group.id = numbers.of(group.key(clip), None)?;
                }
                if !taken.is_empty() {
                    clip.props.ungrouped = taken;
                }
            }
            if !found {
                return Err("select a clip group".into());
            }
            Ok(())
        })
    }
    /// Take back the last Ungroup, around the clips as they are now.
    pub fn regroup_clips(&mut self, clips: &Clips) -> Result<()> {
        let mut ids = BTreeSet::new();
        for &at in clips {
            ids.extend(self.clip(at)?.props.ungrouped.first().map(|g| g.id));
        }
        if ids.is_empty() {
            return Err("select a clip that was ungrouped".into());
        }
        self.staged(|doc| {
            let mut restored = BTreeSet::new();
            for clip in doc.tracks.iter_mut().flat_map(|t| &mut t.clips) {
                let first = clip.props.ungrouped.first();
                if first.is_some_and(|g| ids.contains(&g.id)) {
                    clip.editable()?;
                    let back = std::mem::take(&mut clip.props.ungrouped);
                    restored.extend(back.iter().map(|g| g.id));
                    clip.props.groups.splice(0..0, back);
                }
            }
            let mut spans = BTreeMap::<u32, (i128, i128, i128, i128, bool)>::new();
            for clip in doc.tracks.iter().flat_map(|t| &t.clips) {
                for g in &clip.props.groups {
                    if !restored.contains(&g.id) {
                        continue;
                    }
                    let (start, end) = (i128::from(clip.start), i128::from(clip.end()));
                    let (begin, stop) = (g.begin(clip), g.stop(clip));
                    let row = spans.entry(g.id).or_insert((start, end, begin, stop, true));
                    row.0 = row.0.min(start);
                    row.1 = row.1.max(end);
                    row.4 &= row.2 == begin;
                    row.3 = row.3.max(stop);
                }
            }
            for clip in doc.tracks.iter_mut().flat_map(|t| &mut t.clips) {
                let mut groups = std::mem::take(&mut clip.props.groups);
                for g in &mut groups {
                    if let Some(&(start, end, begin, stop, still)) = spans.get(&g.id) {
                        // Silence at the ends lasts while nothing has moved.
                        match still {
                            true => g.place(clip, start.min(begin), end.max(stop))?,
                            false => g.place(clip, start, end)?,
                        }
                    }
                }
                clip.props.groups = groups;
            }
            Ok(())
        })
    }

    /// Repeat clips and clip groups in place. `fade` crosses the passes over
    /// ahead of each loop point, with audio from before the clip.
    pub fn loop_clips(
        &mut self,
        clips: &Clips,
        to: LoopTo,
        fade: Option<(u64, FadeShape)>,
    ) -> Result<()> {
        let objects = self.objects(clips)?;
        self.staged(|doc| {
            for (object, members) in objects {
                doc.loop_object(object, &members, to, fade)?;
            }
            Ok(())
        })
    }
    fn loop_object(
        &mut self,
        object: Object,
        members: &Clips,
        to: LoopTo,
        fade: Option<(u64, FadeShape)>,
    ) -> Result<()> {
        let span = self.clip_range(members)?;
        let length = span.end - span.start;
        for &at in members {
            let clip = self.clip(at)?;
            clip.editable()?;
            if clip.props.groups.first().is_some_and(|g| g.pass.is_some()) {
                return Err("unloop the clip before looping it again".into());
            }
        }
        let far = "loop exceeds the timeline";
        let total = match to {
            LoopTo::Count(n) => length.checked_mul(n.into()).ok_or(far)?,
            LoopTo::Length(frames) => frames,
            LoopTo::Film(n) => {
                let by = i64::try_from(n).map_err(|_| far)?;
                let end = self.grouping.film.step(span.start, by, self.sample_rate);
                end.ok_or(far)? - span.start
            }
            LoopTo::Timecode(n) => {
                let by = i64::try_from(n).map_err(|_| far)?;
                let end = self.timecode.step(span.start, by, self.sample_rate);
                end.ok_or(far)? - span.start
            }
            LoopTo::Next => {
                let tracks = members.iter().map(|c| c.0).collect::<BTreeSet<_>>();
                let rest = tracks.iter().flat_map(|&t| {
                    let clips = self.tracks[t].clips.iter().enumerate();
                    clips.filter(move |(c, _)| !members.contains(&(t, *c)))
                });
                let starts = rest.map(|(_, c)| c.start).filter(|s| *s >= span.end);
                match starts.min() {
                    Some(next) => next - span.start,
                    None => self.end()?.saturating_sub(span.start),
                }
            }
        };
        if total <= length {
            return Err("there is no room for a second pass".into());
        }
        span.start.checked_add(total).ok_or(far)?;
        let passes = total.div_ceil(length);
        if passes > MAX_COPIES / members.len() as u64 {
            return Err("the loop has too many passes".into());
        }
        if let Some((cross, _)) = fade {
            let last = total - (passes - 1) * length;
            let early = |&at: &(usize, usize)| self.clip(at).is_ok_and(|c| c.offset >= cross);
            if matches!(object, Object::Group(_)) {
                return Err("clip groups loop without crossfades".into());
            }
            if cross < 2 || cross > length / 2 || last <= cross {
                return Err("the crossfade does not fit between the passes".into());
            }
            // Unlooping could not bring it back.
            let ends = |&at: &(usize, usize)| self.clip(at).is_ok_and(|c| c.fades_out());
            if members.iter().any(ends) {
                return Err("remove the fade-out of the clip before crossfading its loop".into());
            }
            if !members.iter().all(early) {
                return Err("the recording is too short ahead of the clip to crossfade".into());
            }
        }
        let mut numbers = Numbers::new(self);
        let id = numbers.take()?;
        let whole = span.start..span.start + total;
        let mut added = BTreeMap::<usize, BTreeSet<usize>>::new();
        // The first pass takes the place of its source.
        let sources = members.iter().map(|&at| Ok((at, self.clip(at)?.clone())));
        let sources = sources.collect::<Result<Vec<_>>>()?;
        for number in 0..passes as u32 {
            let mut pass = Vec::with_capacity(members.len());
            for ((t, c), source) in &sources {
                let (t, c, mut copy) = (*t, *c, source.clone());
                // The last pass can end ahead of a clip or within it.
                let into = copy.start - span.start;
                let into = into.saturating_add(u64::from(number) * length);
                let Some(room) = total.checked_sub(into).filter(|r| *r > 0) else {
                    continue;
                };
                copy.start = span.start + into;
                copy.frames = copy.frames.min(room);
                let mut lead = 0;
                if let Some((cross, _)) = fade.filter(|_| number > 0) {
                    lead = cross;
                    copy.start -= cross;
                    copy.offset -= cross;
                    copy.frames += cross;
                }
                copy.crop_groups(&whole)?;
                if let Some((cross, shape)) = fade {
                    if number > 0 {
                        edge(&mut copy, true, cross, shape)?;
                    }
                    if u64::from(number) + 1 < passes {
                        edge(&mut copy, false, cross, shape)?;
                    }
                    let ramps = copy.fades.map_or(0, |f| f.fade_in + f.fade_out);
                    if copy.frames < lead + 2 || copy.fades.is_some() && ramps > copy.frames {
                        return Err("the crossfade meets another fade of the clip".into());
                    }
                }
                pass.push((t, c, copy));
            }
            if number > 0 {
                numbers.renew(pass.iter_mut().map(|p| &mut p.2))?;
            }
            for (t, c, mut copy) in pass {
                let mut group = ClipGroup::new(id, String::new(), &copy, &whole)?;
                group.pass = Some(Pass {
                    number,
                    frames: length,
                });
                copy.props.groups.insert(0, group);
                let row = &mut self.tracks[t].clips;
                if number == 0 {
                    row[c] = copy;
                } else {
                    added.entry(t).or_default().insert(row.len());
                    row.push(copy);
                }
            }
        }
        let tracks = added.keys().copied().collect();
        for lane in self.lanes(&tracks)? {
            let own = members.iter().filter(|m| m.0 == lane[0]).map(|m| m.1);
            self.cover(&lane, &added[&lane[0]], &own.collect())?;
        }
        Ok(())
    }
    /// Undo a loop, keeping the source clip or every pass.
    pub fn unloop_clips(&mut self, clips: &Clips, how: Unloop) -> Result<()> {
        let objects = self.objects(clips)?;
        self.staged(|doc| {
            let mut gone = BTreeMap::<usize, BTreeSet<usize>>::new();
            let mut found = false;
            for members in objects.into_values() {
                let mut passes = BTreeMap::<u32, (u64, u64)>::new();
                let mut full = 0;
                // Crossfades only join passes next to each other. Clips with an
                // audible ramp, by track and pass.
                let mut ramps = BTreeMap::<(usize, u32), Vec<Clip>>::new();
                for &at in &members {
                    let clip = doc.clip(at)?;
                    let pass = clip.props.groups.first().and_then(|g| g.pass);
                    if let Some(pass) = pass.filter(|_| clip.lead() > 0 || clip.fades_out()) {
                        let row = ramps.entry((at.0, pass.number)).or_default();
                        row.push(clip.clone());
                    }
                }
                let ramps_of = |t: usize, n: Option<u32>| {
                    let row = n.and_then(|n| ramps.get(&(t, n)));
                    row.into_iter().flatten()
                };
                for &at in &members {
                    let clip = doc.clip(at)?;
                    let Some(pass) = clip.props.groups.first().and_then(|g| g.pass) else {
                        continue;
                    };
                    clip.editable()?;
                    full = pass.frames;
                    // A group inside knows its length even where it is silent.
                    let mut part = clip.level(1);
                    // The lead-in of a crossfade goes when the loop does.
                    let lead = clip.lead();
                    let mut before = ramps_of(at.0, pass.number.checked_sub(1));
                    if lead > 0 && before.any(|o| hands_over(o, clip)) {
                        part.start = (part.start + lead).min(part.end);
                    }
                    let row = passes.entry(pass.number).or_insert((part.start, part.end));
                    *row = (row.0.min(part.start), row.1.max(part.end));
                }
                if passes.is_empty() {
                    continue;
                }
                found = true;
                let long = |r: &(u64, u64)| r.1 - r.0;
                let longest = passes.values().map(long).max().unwrap_or(0).min(full);
                let kept = passes.iter().find(|(_, r)| long(r) >= longest);
                let kept = kept.map_or(0, |(n, _)| *n);
                for &(t, c) in &members {
                    let clip = &mut doc.tracks[t].clips[c];
                    let pass = clip.props.groups.remove(0).pass;
                    if how == Unloop::Flatten {
                        continue;
                    }
                    if pass.is_none_or(|p| p.number != kept) {
                        gone.entry(t).or_default().insert(c);
                        continue;
                    }
                    // Crossfades with the passes that go have nothing to join.
                    let whole = clip.clone();
                    if whole.lead() == 0 && !whole.fades_out() {
                        continue;
                    }
                    let row = ramps_of(t, kept.checked_sub(1));
                    let row = row.chain(ramps_of(t, kept.checked_add(1)));
                    for other in row.filter(|o| joined(o, &whole)) {
                        release(clip, other)?;
                    }
                }
            }
            if !found {
                return Err("select a looped clip".into());
            }
            for (t, gone) in gone {
                let mut c = 0;
                doc.tracks[t].clips.retain(|_| {
                    c += 1;
                    !gone.contains(&(c - 1))
                });
            }
            Ok(())
        })
    }
}
impl Clip {
    /// Frames until its fade-in is over.
    fn lead(&self) -> u64 {
        let ramp = self.fades.filter(|f| f.fade_in > 0);
        ramp.map_or(0, |f| (f.first + f.fade_in).saturating_sub(self.offset))
    }
    /// Some of its fade-out is heard.
    fn fades_out(&self) -> bool {
        let end = self.offset.saturating_add(self.frames);
        let ramp = self.fades.filter(|f| f.fade_out > 0);
        ramp.is_some_and(|f| f.end.saturating_sub(f.fade_out) < end)
    }
}
/// Drop the ramp a clip shares with another, and the lead-in added for it.
fn release(clip: &mut Clip, other: &Clip) -> Result<()> {
    let Some(mut fades) = clip.fades else {
        return Ok(());
    };
    if hands_over(clip, other) {
        fades.fade_out = 0;
        fades.out_shape = FadeShape::Linear;
        clip.fades = Some(fades);
    } else {
        // A cut may have taken the head of the ramp already.
        let lead = clip.lead();
        fades.fade_in = 0;
        fades.in_shape = FadeShape::Linear;
        let mut rest = takes::portion(clip, clip.start + lead..u64::MAX)?
            .ok_or("the first pass is all crossfade")?;
        fades.first = rest.offset;
        rest.fades = Some(fades);
        *clip = rest;
    }
    if clip
        .fades
        .is_some_and(|f| f.fade_in == 0 && f.fade_out == 0)
    {
        clip.fades = None;
    }
    Ok(())
}
