//! Pending Elastic Audio files made on the take-finishing worker.
use super::*;
use brotools_engine::{
    ClipGroup, Clips, Elastic, Live, MediaPool, Take, Track, Watch, file_sha256, inspect_wav,
};

struct Change {
    lane: Option<Lane>,
    render: usize,
    index: usize,
    before: Clip,
    after: Clip,
}

#[derive(Default)]
pub(in crate::desktop) struct Rendered {
    inside: BTreeSet<usize>,
    changes: Vec<Change>,
    groups: Vec<Clips>,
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

// An inactive playlist inherits the main track's processing mode and
// protection. Preserve both numbers in case a playlist is switched meanwhile.
#[derive(Clone, Copy, PartialEq)]
struct Lane {
    track: usize,
    owner: usize,
    partner: Option<usize>,
    partner_owner: Option<usize>,
    take: Option<Take>,
    playlist: Option<u32>,
    current: Option<u32>,
    algorithm: Elastic,
}
impl Lane {
    fn resolve(doc: &Session, track: usize) -> Option<Self> {
        let lane = doc.tracks.get(track)?;
        if lane.frozen.is_some()
            || !lane.props.groups.is_empty()
            || lane.take.is_some_and(|p| p.side > 2)
        {
            return None;
        }
        let owner = if lane.props.aside {
            lane.props.playlist?;
            let take = lane.take.filter(|p| p.lane != 0)?;
            let main = Some(Take { lane: 0, ..take });
            let mut matching = doc
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.take == main);
            let (at, _) = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            at
        } else {
            if lane.take.is_some_and(|p| p.lane != 0) {
                return None;
            }
            track
        };
        let main = &doc.tracks[owner];
        if main.props.aside
            || main.frozen.is_some()
            || main.props.real_time
            || !main.props.groups.is_empty()
        {
            return None;
        }
        let partner = if let Some(take) = lane.take.filter(|p| p.side != 0) {
            let other = Some(Take {
                side: 3 - take.side,
                ..take
            });
            let mut matches = doc
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.take == other);
            let (index, peer) = matches.next()?;
            if matches.next().is_some()
                || peer.props.aside != lane.props.aside
                || peer.props.playlist != lane.props.playlist
                || peer.frozen.is_some()
                || peer.props.real_time
                || !peer.props.groups.is_empty()
                || peer.props.elastic != lane.props.elastic
                || peer.clips.len() != lane.clips.len()
            {
                return None;
            }
            Some(index)
        } else {
            None
        };
        // The inactive pair must still belong to a complete, editable
        // main pair. Its owners, not the hidden lanes, may be recording.
        let partner_owner = if lane.props.aside && partner.is_some() {
            // The owner is necessarily a main track, so this terminates.
            Some(Self::resolve(doc, owner)?.partner?)
        } else {
            partner
        };
        Some(Self {
            track,
            partner,
            partner_owner,
            owner,
            take: lane.take,
            playlist: lane.props.playlist,
            current: main.props.playlist,
            algorithm: main.props.elastic?,
        })
    }
}

fn eligible(lane: Option<Lane>, clip: &Clip) -> bool {
    clip.props.groups.is_empty() && editable(lane, clip)
}

fn editable(lane: Option<Lane>, clip: &Clip) -> bool {
    !clip.props.lock.edit
        && !clip.props.lock.time
        && clip
            .props
            .warp
            .as_ref()
            .is_some_and(|w| w.live.is_none() && lane.is_none_or(|l| l.algorithm == w.how))
}

// whole_clips intentionally walks current playlists only. A group moved
// aside gets an independent ID in part_playlists. Only follow an ID used
// exclusively by members on one inactive lane. Reject copies
// on other lanes and references retained for regroups or healed cuts.
#[derive(Default)]
struct GroupIndex {
    inactive: BTreeMap<u32, Clips>,
    references: BTreeMap<u32, usize>,
}

impl GroupIndex {
    fn collect(doc: &Session) -> Self {
        let mut index = Self::default();
        let tracks = doc
            .tracks
            .iter()
            .enumerate()
            .map(|(t, track)| (doc.is_aside(t).then_some(t), &track.clips));
        for (lane, clips) in tracks.chain([(None, &doc.loose)]) {
            for (i, clip) in clips.iter().enumerate() {
                let props = &clip.props;
                if let Some(t) = lane
                    && let Some(outer) = props.groups.first()
                {
                    index.inactive.entry(outer.id).or_default().insert((t, i));
                }
                for g in props.groups.iter().chain(&props.ungrouped) {
                    *index.references.entry(g.id).or_default() += 1;
                    if let Some(origin) = g.cut_from {
                        *index.references.entry(origin.id).or_default() += 1;
                    }
                }
            }
        }
        index
    }

    fn members(&self, doc: &Session, at: (usize, usize)) -> Option<Clips> {
        let lane = Lane::resolve(doc, at.0)?;
        if !doc.is_shown(lane.owner) {
            return None;
        }
        let inactive = lane.owner != at.0;
        let members = if inactive {
            let id = doc.tracks[at.0].clips.get(at.1)?.props.groups.first()?.id;
            let members = self.inactive.get(&id)?;
            if members.iter().any(|&(t, _)| t != at.0) {
                return None;
            }
            members.clone()
        } else {
            doc.whole_clips(&[at].into()).ok()?
        };
        // whole_clips follows only the outer key. A nested group can
        // have a second reference on another lane or in regroup history.
        // Require exclusive IDs both on the worker and before publishing.
        // Include the editor's automatic row subgroups in this check.
        let overlap = members.iter().all(|&(t, _)| t == at.0) && {
            let mut ranges = members
                .iter()
                .map(|&(t, i)| {
                    let c = &doc.tracks[t].clips[i];
                    (c.start, end(c))
                })
                .collect::<Vec<_>>();
            ranges.sort_unstable();
            ranges.windows(2).any(|w| w[1].0 < w[0].1)
        };
        if overlap {
            // Adding an unrelated layer while rendering could change which
            // part is audible. Check this both before and after the worker.
            // Clip::span includes the whole outer group on every trim.
            let span = doc.tracks[at.0].clips[at.1].span();
            if inactive
                || doc.tracks[at.0]
                    .clips
                    .iter()
                    .filter(|c| c.start < span.end && end(c) > span.start)
                    .count()
                    != members.len()
            {
                return None;
            }
        }
        if inactive
            || overlap
            || members
                .iter()
                .any(|&(t, i)| doc.tracks[t].clips[i].props.groups.len() > 1)
        {
            let mut used = BTreeMap::<u32, usize>::new();
            for &(t, i) in &members {
                for g in &doc.tracks[t].clips[i].props.groups {
                    *used.entry(g.id).or_default() += 1;
                }
            }
            if used
                .iter()
                .any(|(id, n)| self.references.get(id) != Some(n))
            {
                return None;
            }
        }
        Some(members)
    }
}

// On one row every trim has the same source zero. Check each nested
// span in recording samples, where group.start is measured. The outer
// coverage, offset alignment and identical render are checked below.
fn complete_subgroups(clips: &[&Clip], outer: &ClipGroup, seen: &mut BTreeSet<u32>) -> bool {
    let mut covered = BTreeMap::<u32, (&ClipGroup, u32, u64)>::new();
    for c in clips {
        let mut parent = outer.id;
        for g in c.props.groups.iter().skip(1) {
            if g.id == outer.id || g.cut_from.is_some() || g.pass.is_some() {
                return false;
            }
            let Ok(start) = u64::try_from(g.start) else {
                return false;
            };
            let (first, owner, next) = covered.entry(g.id).or_insert((g, parent, start));
            if *first != g || *owner != parent || *next != c.offset {
                return false;
            }
            let Some(end) = c.offset.checked_add(c.frames) else {
                return false;
            };
            *next = end;
            parent = g.id;
        }
    }
    // Every subgroup belongs to exactly one row. A shared inner
    // ID could describe a cross-track edit we cannot follow separately.
    covered.values().all(|(g, _, end)| {
        seen.insert(g.id)
            && u64::try_from(g.start)
                .ok()
                .and_then(|start| start.checked_add(g.frames))
                == Some(*end)
    })
}

// The editor makes one outer group and one subgroup per lane for a
// multitrack selection. Each row must cover the full render range on
// its own, even if its trims meet at different places.
fn compatible_group(doc: &Session, members: &Clips, recording: &BTreeSet<usize>) -> bool {
    if members.len() < 2 {
        return false;
    }
    let mut rows = BTreeMap::<usize, Vec<&Clip>>::new();
    for &(t, i) in members {
        rows.entry(t).or_default().push(&doc.tracks[t].clips[i]);
    }
    let multi = rows.len() > 1;
    let mut subgroups = BTreeSet::new();
    let mut reference: Option<&Clip> = None;
    for (t, mut clips) in rows {
        let Some(lane) = Lane::resolve(doc, t) else {
            return false;
        };
        if lane.partner.is_some()
            || recording.contains(&lane.owner)
            || !doc.is_shown(lane.owner)
            || (multi && lane.owner != t)
        {
            return false;
        }
        clips.sort_by_key(|c| c.start);
        let first = clips[0];
        let Some(group) = first.props.groups.first() else {
            return false;
        };
        if multi
            && first
                .props
                .groups
                .get(1)
                .is_none_or(|inner| inner.start != group.start || inner.frames != group.frames)
        {
            return false;
        }
        if !complete_subgroups(&clips, group, &mut subgroups) {
            return false;
        }
        let span = first.span();
        if group.pass.is_some()
            || group.cut_from.is_some()
            || group.frames != span.end.saturating_sub(span.start)
        {
            return false;
        }
        if let Some(base) = reference {
            if &base.props.groups[0] != group
                || base.start != first.start
                || base.offset != first.offset
                || base.media != first.media
                || base.sha256 != first.sha256
                || base.right != first.right
                || base.props.warp != first.props.warp
            {
                return false;
            }
        } else {
            reference = Some(first);
        }
        // Every later trim must expose new samples of the same render.
        // Equal layers and crossfades sum, so leave those untouched.
        let mut layers = BTreeSet::new();
        let layered = !multi
            && lane.owner == t
            && clips
                .windows(2)
                .all(|w| w[0].start < w[1].start && end(w[0]) < end(w[1]))
            && clips.iter().all(|c| {
                c.props.groups.len() == 1 && c.fades.is_none() && layers.insert(c.props.layer)
            });
        let mut end = span.start;
        for c in clips {
            let overlapping = layered && c.start < end && c.start > span.start;
            if !editable(Some(lane), c)
                || !c.props.ungrouped.is_empty()
                || c.props.channel.is_some()
                || c.holds_notes()
                || c.props.groups.first() != Some(group)
                || (multi && c.props.groups.get(1) != first.props.groups.get(1))
                || c.media != first.media
                || c.sha256 != first.sha256
                || c.right != first.right
                || c.props.warp != first.props.warp
                || c.frames == 0
                || (c.start != end && !overlapping)
                || c.start < span.start
                || first.offset.checked_add(c.start - span.start) != Some(c.offset)
            {
                return false;
            }
            let Some(next) = c.start.checked_add(c.frames) else {
                return false;
            };
            end = next;
        }
        if end != span.end {
            return false;
        }
    }
    true
}

// Only replace both channels of one split stereo source. The original
// render, its analysis order and the combined take must all agree on sides.
fn linked_source(doc: &Session, lane: Lane, index: usize, updates: &Updates<'_>) -> bool {
    let Some(peer) = lane.partner else {
        return true;
    };
    let Some(other) = Lane::resolve(doc, peer).filter(|p| p.partner == Some(lane.track)) else {
        return false;
    };
    let [left, right] = if lane.take.is_some_and(|p| p.side == 1) {
        [lane, other]
    } else {
        [other, lane]
    };
    let [a, b] = [left, right].map(|l| &doc.tracks[l.track].clips[index]);
    let place = |c: &Clip| (c.start, c.offset, c.frames, c.props.layer);
    if !eligible(Some(left), a)
        || !eligible(Some(right), b)
        || place(a) != place(b)
        || a.media == b.media
        || [a, b]
            .iter()
            .any(|c| c.right.is_some() || c.props.channel.is_some() || c.sha256.is_none())
    {
        return false;
    }
    let (Some(x), Some(y)) = (a.props.warp.as_ref(), b.props.warp.as_ref()) else {
        return false;
    };
    let Some(Some(update)) = updates.get(&x.media) else {
        return false;
    };
    let Some(r) = update.old.right.as_ref() else {
        return false;
    };
    if update.old.props.channel.is_some()
        || update.new.right.is_none()
        || x.right.is_some()
        || y.right.is_some()
        || x.media == y.media
        || x.media != update.old.media
        || x.sha256 != update.old.sha256
        || y.media != r.media
        || y.sha256 != r.sha256
        || x.cuts.len() != 2
        || x.cuts[0].media != x.media
        || x.cuts[0].sha256 != x.sha256
        || x.cuts[1] != *r
        || !matches!(updates.get(&r.media),Some(Some(u)) if std::ptr::eq(update.old,u.old))
    {
        return false;
    }
    // Compare the complete maps, including relocated handles, after
    // accounting for the one difference in recording identity.
    let mut same = x.clone();
    same.media.clone_from(&y.media);
    same.sha256.clone_from(&y.sha256);
    same == *y
}

impl Change {
    fn current(&self, doc: &Session) -> bool {
        let clips = if let Some(lane) = self.lane {
            if Lane::resolve(doc, lane.track) != Some(lane)
                || (!self.before.props.groups.is_empty() && !doc.is_shown(lane.owner))
            {
                return false;
            }
            &doc.tracks[lane.track].clips
        } else {
            &doc.loose
        };
        clips
            .get(self.index)
            .is_some_and(|c| c == &self.before && editable(self.lane, c))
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
        // All work happens on the worker's clone. A temporary audio lane
        // gives Clip List entries a render destination without placing them.
        let mut scratch = Track::auxiliary("Pending stretches".into());
        scratch.routing.auxiliary = false;
        let lanes = doc.tracks.iter().enumerate().filter_map(|(t, track)| {
            let lane = Lane::resolve(&doc, t)?;
            (!recording.contains(&lane.owner)
                && lane
                    .partner_owner
                    .is_none_or(|peer| !recording.contains(&peer)))
            .then_some((Some(lane), &track.clips))
        });
        let mut by_media = BTreeMap::<PathBuf, Vec<usize>>::new();
        let index = GroupIndex::collect(&doc);
        let mut checked = Clips::new();
        let mut allowed = Clips::new();
        for (lane, clips) in lanes.chain([(None, &doc.loose)]) {
            for (i, c) in clips.iter().enumerate() {
                if !c.props.groups.is_empty() {
                    let Some(l) = lane.filter(|l| l.partner.is_none()) else {
                        continue;
                    };
                    let at = (l.track, i);
                    if !checked.contains(&at) {
                        let Some(members) = index.members(&doc, at) else {
                            continue;
                        };
                        checked.extend(&members);
                        if compatible_group(&doc, &members, recording) {
                            allowed.extend(&members);
                            self.groups.push(members);
                        }
                    }
                    if !allowed.contains(&at) {
                        continue;
                    }
                } else if !eligible(lane, c)
                    || lane.is_some_and(|l| !linked_source(&doc, l, i, &updates))
                {
                    continue;
                }
                let Some(warp) = c.props.warp.as_ref() else {
                    continue;
                };
                if c.media == warp.media || c.right.is_some() != warp.right.is_some() {
                    continue;
                }
                // The existing render supplies playback length, while all
                // source coordinates and identities come from its warp.
                let mut live = c.clone();
                // Only the worker copy drops grouping for source remapping.
                // Before and after snapshots keep all original anchors.
                live.props.groups.clear();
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
                        || lane.is_some_and(|l| l.partner.is_some() && spec.channels != 1)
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
                // Different trims and names can refer to the same render.
                // Share the new file only when both its old sides and the
                // complete replacement source map agree.
                let known = by_media.entry(c.media.clone()).or_default();
                let render = known
                    .iter()
                    .find_map(|&j| {
                        let previous = &self.changes[j];
                        (previous.before.sha256 == c.sha256
                            && previous.before.right == c.right
                            && previous.after.props.warp == changed.props.warp)
                            .then_some(previous.render)
                    })
                    .unwrap_or_else(|| {
                        known.push(self.changes.len());
                        scratch.clips.push(changed.clone());
                        scratch.clips.len() - 1
                    });
                changed.props.groups.clone_from(&c.props.groups);
                self.changes.push(Change {
                    lane,
                    index: i,
                    render,
                    before: c.clone(),
                    after: changed,
                });
            }
        }
        if scratch.clips.is_empty() {
            return Ok(());
        }
        let planned = self
            .changes
            .iter()
            .filter_map(|c| c.lane.map(|l| (l.track, c.index)))
            .collect::<Clips>();
        self.groups.retain(|group| !group.is_disjoint(&planned));
        if self.groups.iter().any(|g| !g.is_subset(&planned)) {
            return Err("a complete clip group is required".into());
        }
        // Never publish a lone side if any later identity or length
        // check ruled out its partner. Both renders use the same ordered
        // analysis sources and playback duration.
        let mut pairs = BTreeMap::new();
        for change in &self.changes {
            let Some(lane) = change.lane.filter(|l| l.partner.is_some()) else {
                continue;
            };
            let take = lane.take.ok_or("missing linked take")?;
            let length = change
                .after
                .props
                .warp
                .as_ref()
                .and_then(|w| w.live.as_ref())
                .ok_or("missing warp length")?
                .frames;
            let entry = pairs
                .entry((take.group, take.lane, change.index))
                .or_insert([None, None]);
            entry[usize::from(take.side - 1)] = Some(length);
        }
        if pairs.values().any(|[a, b]| a.is_none() || a != b) {
            return Err("linked render sides disagree".into());
        }
        let temp = doc.tracks.len();
        let places = (0..scratch.clips.len())
            .map(|i| (temp, i))
            .collect::<Vec<_>>();
        doc.tracks.push(scratch);
        self.files = doc.process_clips(
            project,
            &mut MediaPool::default(),
            &places,
            reserved,
            &Watch::default(),
        )?;
        for change in &mut self.changes {
            let next = &doc.tracks[temp].clips[change.render];
            if next.props.warp.as_ref().is_none_or(|w| w.live.is_some())
                || next.media == change.before.media
            {
                return Err("a stretch could not be rendered".into());
            }
            change.after.media.clone_from(&next.media);
            change.after.sha256.clone_from(&next.sha256);
            change.after.right.clone_from(&next.right);
            change.after.props.warp.clone_from(&next.props.warp);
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
        let groups = (!self.groups.is_empty()).then(|| GroupIndex::collect(doc));
        if inside != &self.inside
            || self.files.iter().any(|f| !f.ours(f))
            || self.changes.iter().any(|c| !c.current(doc))
            || groups.is_some_and(|index| {
                self.groups
                    .iter()
                    .any(|g| g.first().and_then(|&at| index.members(doc, at)).as_ref() != Some(g))
            })
        {
            return Err("The take or a rendered clip changed. Kept the original renders.".into());
        }
        for c in &self.changes {
            let clips = if let Some(lane) = c.lane {
                &mut doc.tracks[lane.track].clips
            } else {
                &mut doc.loose
            };
            clips[c.index] = c.after.clone();
        }
        Ok(true)
    }

    pub(in crate::desktop) fn keep(&self) {
        self.kept.set(true);
    }
}

#[cfg(test)]
impl Rendered {
    pub(in crate::desktop) fn check_grouped_peer(
        before: &Session,
        fresh: &Clip,
        project: &Path,
    ) -> Result<()> {
        let old = before.tracks[3].clips[0].clone();
        let made = Made {
            layout: Some(Layout::Stereo),
            files: vec![],
            originals: vec![],
            used: Cell::new(false),
        };
        let woven = Woven::from([(3, (old, Ok((fresh.clone(), made))))]);
        let inside = BTreeSet::from([3]);
        let prepare = |doc| Self::prepare(doc, &woven, &inside, project, &Reserved::default());
        let ready = prepare(before.clone());
        assert_eq!(ready.changes.len(), 2);
        assert_eq!(ready.files.len(), 2);
        let pending = ready
            .files
            .iter()
            .map(|f| f.to_path_buf())
            .collect::<Vec<_>>();
        for peer in [1, 2] {
            // Model a one-sided group membership, even if the editor
            // normally adds the two sides together.
            let mut grouped = before.clone();
            grouped.tracks[peer].props.groups.insert(1);
            assert!(Lane::resolve(&grouped, 3 - peer).is_none());
            let previous = grouped.clone();
            assert!(ready.stage(&mut grouped, &inside).is_err());
            assert_eq!(grouped, previous);
            let skipped = prepare(grouped);
            assert!(
                skipped.issue.is_none() && skipped.changes.is_empty() && skipped.files.is_empty()
            );
        }
        drop(ready);
        assert!(pending.iter().all(|p| !p.exists()));

        let mut lists = before.clone();
        lists.new_playlists(&[1].into(), None, true)?;
        let source = lists
            .tracks
            .iter()
            .position(|t| t.name == before.tracks[3].name)
            .unwrap();
        let inside = BTreeSet::from([source]);
        let woven = Woven::from([(source, woven.into_values().next().unwrap())]);
        let prepare = |d, tracks: &BTreeSet<usize>| {
            Self::prepare(d, &woven, tracks, project, &Reserved::default())
        };
        let main = [1, 2].map(|side| {
            lists
                .tracks
                .iter()
                .position(|t| {
                    t.take
                        == Some(Take {
                            group: 7,
                            lane: 0,
                            side,
                        })
                })
                .unwrap()
        });
        let aside = main.map(|t| {
            lists
                .playlists(t)
                .into_iter()
                .find(|p| p.lane != t)
                .unwrap()
                .lane
        });
        let ready = prepare(lists.clone(), &inside);
        assert_eq!((ready.changes.len(), ready.files.len()), (4, 2));
        let pending = ready
            .files
            .iter()
            .map(|f| f.to_path_buf())
            .collect::<Vec<_>>();
        let mut switched = lists.clone();
        switched.choose_playlist(main[1], aside[1])?;
        let unchanged = switched.clone();
        assert!(ready.stage(&mut switched, &inside).is_err());
        assert_eq!(switched, unchanged);
        for side in [0, 1] {
            let mut grouped = lists.clone();
            grouped.tracks[main[side]].props.groups.insert(1);
            assert!(prepare(grouped, &inside).changes.is_empty());
            assert!(
                prepare(lists.clone(), &[source, main[side]].into())
                    .changes
                    .is_empty()
            );
            let mut blocked = lists.clone();
            blocked.tracks[aside[side]].clips[0].props.lock.edit = true;
            let batch = prepare(blocked, &inside);
            assert_eq!(batch.changes.len(), 2);
            assert!(
                batch
                    .changes
                    .iter()
                    .all(|c| main.contains(&c.lane.unwrap().track))
            );
        }
        let mut next = lists.clone();
        assert!(ready.stage(&mut next, &inside)?);
        for (primary, hidden) in main.into_iter().zip(aside) {
            let a = &next.tracks[primary].clips[0];
            let b = &next.tracks[hidden].clips[0];
            assert_eq!(a.media, b.media);
            assert_eq!(a.props.warp, b.props.warp);
            assert_ne!(b.media, lists.tracks[hidden].clips[0].media);
            assert_eq!(next.tracks[hidden].take, lists.tracks[hidden].take);
            assert_eq!(
                next.tracks[hidden].props.playlist,
                lists.tracks[hidden].props.playlist
            );
        }
        next.choose_playlist(main[0], aside[0])?;
        next.audition(project, &mut MediaPool::default())?;
        drop(ready);
        assert!(pending.iter().all(|p| !p.exists()));
        Ok(())
    }

    pub(in crate::desktop) fn check_refusals(
        before: &Session,
        fresh: &Clip,
        project: &Path,
    ) -> Result<()> {
        let old = before.tracks[1].clips[0].clone();
        let made = Made {
            layout: Some(Layout::Mono),
            files: Vec::new(),
            originals: Vec::new(),
            used: Cell::new(false),
        };
        let woven = Woven::from([(1, (old, Ok((fresh.clone(), made))))]);
        let inside = BTreeSet::from([1]);
        let prepare = |doc| Self::prepare(doc, &woven, &inside, project, &Reserved::default());
        let mut grouped = before.clone();
        grouped.loose.clear();
        for track in &mut grouped.tracks {
            if track.props.aside {
                track.clips.clear();
            }
        }
        grouped.tracks[2].clips.truncate(1);
        let span = grouped.tracks[2].clips[0].span();
        let half = span.start + (span.end - span.start) / 2;
        grouped.separate_range(&[2].into(), span.start..half)?;
        grouped.group_clips(&[2].into(), span.clone(), Some("Matched trims"))?;
        let key = Clips::from([(2, 0)]);
        let members = grouped.whole_clips(&key)?;
        assert_eq!(members.len(), 2);
        let pending_group = prepare(grouped.clone());
        assert_eq!(
            pending_group.groups.as_slice(),
            std::slice::from_ref(&members)
        );
        assert_eq!(pending_group.files.len(), 1);
        let path = pending_group.files[0].to_path_buf();
        let mut placed = grouped.clone();
        assert!(pending_group.stage(&mut placed, &inside)?);
        assert_eq!(placed.whole_clips(&key)?, members);
        for (_, i) in members {
            let old = &grouped.tracks[2].clips[i];
            let c = &placed.tracks[2].clips[i];
            assert_ne!(c.media, old.media);
            assert_eq!(c.media, placed.tracks[2].clips[0].media);
            assert_eq!(c.props.groups, old.props.groups);
            assert_eq!(
                (c.start, c.frames, c.offset),
                (old.start, old.frames, old.offset)
            );
            assert_eq!(c.props.warp.as_ref().unwrap().media, fresh.media);
        }
        placed.audition(project, &mut MediaPool::default())?;
        for kind in 0..4 {
            let mut blocked = grouped.clone();
            let member = &mut blocked.tracks[2].clips[1];
            match kind {
                0 => member.props.lock.time = true,
                1 => member.props.warp.as_mut().unwrap().cents += 1,
                2 => {
                    blocked.group_clips(&[2].into(), span.clone(), Some("Nested"))?;
                    blocked.tracks[2].clips[1].props.groups.pop();
                }
                _ => {
                    let additional = member.clone();
                    blocked.tracks[0].clips.push(additional);
                }
            }
            let previous = blocked.clone();
            assert!(pending_group.stage(&mut blocked, &inside).is_err());
            assert_eq!(previous, blocked);
            let refused = prepare(blocked);
            assert!(
                refused.issue.is_none() && refused.files.is_empty() && refused.changes.is_empty()
            );
        }
        drop(pending_group);
        assert!(!path.exists());

        // All layers cover the same 256 frames. Compare playback with
        // the updated full render for several depths and stacking orders.
        for (layer, count) in [(1, 2), (-1, 2), (1, 3), (-1, 4)] {
            let mut stack = grouped.clone();
            stack.tracks[0].mute = true;
            stack.tracks[2].mute = false;
            stack.tracks[2].clips[0].frames += 256;
            stack.tracks[2].clips[0].props.layer = layer;
            let row = &mut stack.tracks[2].clips;
            for i in 1..count - 1 {
                let mut c = row[0].clone();
                c.start = half - 32 * (count - 1 - i) as u64;
                c.offset += c.start - row[0].start;
                c.frames = half + 256 + 32 * i as u64 - c.start;
                c.props.layer = layer * (1 + i as i32);
                row.insert(i, c);
            }
            assert!(
                row.iter()
                    .all(|c| c.span() == span && c.start <= half && end(c) >= half + 256)
            );
            let batch = prepare(stack.clone());
            assert_eq!(batch.changes.len(), count);
            assert_eq!(batch.files.len(), 1);
            let generated = batch.files[0].to_path_buf();
            let mut result = stack.clone();
            assert!(batch.stage(&mut result, &inside)?);
            assert_eq!(
                stack.tracks[2].audible_parts(),
                result.tracks[2].audible_parts()
            );
            for (c, old) in result.tracks[2].clips.iter().zip(&stack.tracks[2].clips) {
                assert_ne!(c.media, old.media);
                assert_eq!(c.media, result.tracks[2].clips[0].media);
                assert_eq!(c.props.groups, old.props.groups);
                assert_eq!(c.props.layer, old.props.layer);
                assert_eq!(
                    (c.start, c.offset, c.frames),
                    (old.start, old.offset, old.frames)
                );
            }
            let play = |doc: &Session| -> Result<_> {
                let mut player = doc.audition(project, &mut MediaPool::default())?;
                player.play();
                let mut out = vec![[0.; 2]; span.end as usize];
                player.render(&mut out);
                Ok(out)
            };
            let mixed = play(&result)?;
            assert!(mixed.iter().any(|x| x[0] != 0.));
            let whole = &mut result.tracks[2].clips;
            whole.truncate(1);
            whole[0].frames = span.end - span.start;
            whole[0].props.groups.clear();
            assert!(mixed == play(&result)?);
            for kind in 0..9 {
                let mut stale = stack.clone();
                let row = &mut stale.tracks[2].clips;
                match kind {
                    0 => row[1].props.layer = layer,
                    1 => row[1].offset += 1,
                    2 => row[1].props.lock.time = true,
                    3 => row[1].props.warp.as_mut().unwrap().cents += 1,
                    7 => row[count - 1].props.layer = layer,
                    8 => {
                        // A fully covered trim adds no new samples.
                        let mut hidden = row[0].clone();
                        hidden.start += 1;
                        hidden.offset += 1;
                        hidden.frames -= 2;
                        hidden.props.layer = 99;
                        row.push(hidden);
                    }
                    _ => {
                        let mut extra = row[1].clone();
                        extra.props.groups.clear();
                        extra.props.warp = None;
                        if kind == 5 {
                            extra.start = span.start + 1;
                            extra.frames = 8;
                            assert!(end(&extra) < row[1].start);
                        } else if kind == 6 {
                            extra.start = span.end - 9;
                            extra.frames = 8;
                            assert!(extra.start > end(&row[0]));
                        }
                        row.push(extra);
                    }
                }
                let prior = stale.clone();
                assert!(batch.stage(&mut stale, &inside).is_err());
                assert_eq!(stale, prior);
                let skipped = prepare(stale);
                assert!(
                    skipped.changes.is_empty()
                        && skipped.files.is_empty()
                        && skipped.issue.is_none()
                );
            }
            drop(batch);
            assert!(!generated.exists());
        }

        // The nested tail has a nonzero source anchor. Grouping all
        // trims twice also exercises a third level with a different span.
        let mut nested = grouped.clone();
        nested.ungroup_clips(&key, true)?;
        let split = half + (span.end - half) / 2;
        nested.separate_range(&[2].into(), half..split)?;
        nested.group_clips(&[2].into(), half..span.end, Some("Tail"))?;
        nested.group_clips(&[2].into(), span.clone(), Some("Verse"))?;
        nested.group_clips(&[2].into(), span.clone(), Some("Song"))?;
        let full = nested.whole_clips(&key)?;
        assert_eq!(full.len(), 3);
        assert_eq!(nested.tracks[2].clips[2].props.groups.len(), 3);
        let batch = prepare(nested.clone());
        assert_eq!(batch.changes.len(), 3);
        assert_eq!(batch.files.len(), 1);
        let generated = batch.files[0].to_path_buf();
        let mut after = nested.clone();
        assert!(batch.stage(&mut after, &inside)?);
        assert_eq!(after.whole_clips(&key)?, full);
        for (t, i) in full {
            let c = &after.tracks[t].clips[i];
            let prior = &nested.tracks[t].clips[i];
            assert_ne!(c.media, prior.media);
            assert_eq!(c.media, after.tracks[2].clips[0].media);
            assert_eq!(c.props.groups, prior.props.groups);
            assert_eq!(
                (c.start, c.frames, c.offset),
                (prior.start, prior.frames, prior.offset)
            );
            assert_eq!(c.props.warp.as_ref().unwrap().media, fresh.media);
        }
        after.ungroup_clips(&key, false)?;
        after.ungroup_clips(&key, false)?;
        assert_eq!(
            after.whole_clips(&[(2, 1)].into())?,
            [(2, 1), (2, 2)].into()
        );
        after.audition(project, &mut MediaPool::default())?;
        for kind in 0..8 {
            let mut stale = nested.clone();
            let tail = &mut stale.tracks[2].clips[2];
            match kind {
                0 => tail.props.lock.time = true,
                1 => tail.props.groups.truncate(2),
                2 => tail.props.groups[2].start += 1,
                3 => {
                    let mut external = tail.clone();
                    external.props.ungrouped = external.props.groups.split_off(2);
                    external.props.groups.clear();
                    external.props.warp = None;
                    stale.loose.push(external);
                }
                4 => {
                    let mut external = tail.clone();
                    external.props.groups = external.props.groups.split_off(2);
                    stale.tracks[0].clips.push(external);
                }
                5 => {
                    for c in &mut stale.tracks[2].clips[1..] {
                        c.props.groups[2].frames -= 1;
                    }
                }
                6 => {
                    tail.props.groups.remove(1);
                }
                _ => stale.tracks[2].props.hidden = true,
            }
            let prior = stale.clone();
            assert!(batch.stage(&mut stale, &inside).is_err());
            assert_eq!(prior, stale);
            let skipped = prepare(stale);
            assert!(
                skipped.issue.is_none() && skipped.changes.is_empty() && skipped.files.is_empty()
            );
        }
        drop(batch);
        assert!(!generated.exists());

        // The second lane uses the whole render, the first two trims.
        let mut multi = grouped.clone();
        multi.ungroup_clips(&key, true)?;
        let peer = multi.tracks.len();
        let mut track = Track::auxiliary("Second render".into());
        track.routing.auxiliary = false;
        track.props.elastic = multi.tracks[2].props.elastic;
        track.clips.push(before.tracks[2].clips[0].clone());
        let mut layered = nested.clone();
        layered.tracks.push(track.clone());
        layered.group_clips(&[peer].into(), span.clone(), Some("Whole on peer"))?;
        layered.group_clips(&[2, peer].into(), span.clone(), Some("All aligned"))?;
        let members = layered.whole_clips(&key)?;
        assert_eq!(members.len(), 4);
        let plan = prepare(layered.clone());
        assert_eq!(plan.changes.len(), 4);
        assert_eq!(plan.files.len(), 1);
        let path = plan.files[0].to_path_buf();
        let mut updated = layered.clone();
        assert!(plan.stage(&mut updated, &inside)?);
        assert_eq!(updated.whole_clips(&key)?, members);
        for (t, i) in members {
            let c = &updated.tracks[t].clips[i];
            let old = &layered.tracks[t].clips[i];
            assert_ne!(c.media, old.media);
            assert_eq!(c.media, updated.tracks[2].clips[0].media);
            assert_eq!(c.props.warp.as_ref().unwrap().media, fresh.media);
            assert_eq!(c.props.groups, old.props.groups);
            assert_eq!(
                (c.start, c.frames, c.offset),
                (old.start, old.frames, old.offset)
            );
        }
        updated.ungroup_clips(&key, false)?;
        assert_eq!(updated.whole_clips(&key)?.len(), 3);
        assert_eq!(updated.whole_clips(&[(peer, 0)].into())?.len(), 1);
        updated.audition(project, &mut MediaPool::default())?;
        for kind in 0..5 {
            let mut stale = layered.clone();
            let shared = stale.tracks[2].clips[0].props.groups[2].id;
            match kind {
                0 => stale.tracks[peer].clips[0].props.groups[2].id = shared,
                1 => stale.tracks[peer].clips[0].props.groups[2].frames -= 1,
                2 => {
                    stale.tracks[2].clips[2].props.groups.pop();
                }
                3 => {
                    let mut other = stale.tracks[peer].clips[0].clone();
                    other.props.ungrouped = vec![other.props.groups.pop().unwrap()];
                    other.props.groups.clear();
                    other.props.warp = None;
                    stale.loose.push(other);
                }
                _ => stale.tracks[2].clips[2].props.lock.time = true,
            }
            let prior = stale.clone();
            assert!(plan.stage(&mut stale, &inside).is_err());
            assert_eq!(prior, stale);
            let skipped = prepare(stale);
            assert!(
                skipped.issue.is_none() && skipped.files.is_empty() && skipped.changes.is_empty()
            );
        }
        drop(plan);
        assert!(!path.exists());

        multi.tracks.push(track);
        multi.group_clips(&[2, peer].into(), span.clone(), Some("Aligned renders"))?;
        let all = multi.whole_clips(&key)?;
        assert_eq!(all.len(), 3);
        let pending = prepare(multi.clone());
        assert_eq!(pending.changes.len(), 3);
        assert_eq!(pending.files.len(), 1);
        let file = pending.files[0].to_path_buf();
        let mut edited = multi.clone();
        assert!(pending.stage(&mut edited, &inside)?);
        assert_eq!(edited.whole_clips(&key)?, all);
        for (t, i) in all {
            let c = &edited.tracks[t].clips[i];
            let prior = &multi.tracks[t].clips[i];
            assert_ne!(c.media, prior.media);
            assert_eq!(c.media, edited.tracks[2].clips[0].media);
            assert_eq!(c.props.warp.as_ref().unwrap().media, fresh.media);
            assert_eq!(c.props.groups, prior.props.groups);
            assert_eq!(
                (c.start, c.frames, c.offset),
                (prior.start, prior.frames, prior.offset)
            );
        }
        edited.audition(project, &mut MediaPool::default())?;
        for kind in 0..9 {
            let mut stale = multi.clone();
            let inner = stale.tracks[2].clips[0].props.groups[1].id;
            let row = &mut stale.tracks[peer];
            match kind {
                0 => row.props.hidden = true,
                1 => row.clips[0].props.lock.edit = true,
                2 => row.clips[0].props.warp.as_mut().unwrap().cents += 1,
                3 => row.clips[0].props.groups[1].id = inner,
                4 => row.clips[0].frames -= 1,
                5 => row.clips.push(row.clips[0].clone()),
                6 => {
                    row.props.groups.insert(1);
                }
                7 => {
                    let mut external = row.clips[0].clone();
                    external.props.groups.remove(0);
                    stale.tracks[0].clips.push(external);
                }
                _ => {
                    let mut external = row.clips[0].clone();
                    external.props.ungrouped = vec![external.props.groups.pop().unwrap()];
                    external.props.groups.clear();
                    external.props.warp = None;
                    stale.loose.push(external);
                }
            }
            let prior = stale.clone();
            assert!(pending.stage(&mut stale, &inside).is_err());
            assert_eq!(prior, stale);
            let skipped = prepare(stale);
            assert!(
                skipped.issue.is_none() && skipped.files.is_empty() && skipped.changes.is_empty()
            );
        }
        let busy = Self::prepare(
            multi,
            &woven,
            &[1, peer].into(),
            project,
            &Reserved::default(),
        );
        assert!(busy.issue.is_none() && busy.files.is_empty() && busy.changes.is_empty());
        drop(pending);
        assert!(!file.exists());

        for (mut inactive, count) in [(grouped.clone(), 2), (nested, 3)] {
            inactive.new_playlists(&[2].into(), None, false)?;
            let lists = inactive.playlists(2);
            let hidden = lists
                .iter()
                .find(|l| !inactive.tracks[l.lane].clips.is_empty())
                .unwrap()
                .lane;
            let other = lists
                .iter()
                .find(|l| l.lane != 2 && l.lane != hidden)
                .unwrap()
                .lane;
            assert!(inactive.tracks[2].clips.is_empty());
            let waiting = prepare(inactive.clone());
            assert_eq!(waiting.changes.len(), count);
            assert_eq!(waiting.groups.len(), 1);
            assert_eq!(waiting.files.len(), 1);
            let path = waiting.files[0].to_path_buf();
            let mut switched = inactive.clone();
            switched.choose_playlist(2, other)?;
            assert_ne!(
                switched.tracks[2].props.playlist,
                inactive.tracks[2].props.playlist
            );
            assert_eq!(switched.tracks[hidden], inactive.tracks[hidden]);
            let prior = switched.clone();
            assert!(waiting.stage(&mut switched, &inside).is_err());
            assert_eq!(prior, switched);
            for kind in 0..6 {
                let mut stale = inactive.clone();
                match kind {
                    0 => stale.choose_playlist(2, hidden)?,
                    1 => stale.tracks[hidden].clips[1].props.lock.edit = true,
                    2 => {
                        let added = stale.tracks[hidden].clips[1].clone();
                        stale.tracks[0].clips.push(added);
                    }
                    3 => {
                        let mut inner = stale.tracks[hidden].clips[1].clone();
                        let group = inner.props.groups.pop().unwrap();
                        inner.props.groups = vec![group];
                        stale.tracks[other].clips.push(inner);
                    }
                    4 => {
                        let member = &mut stale.tracks[hidden].clips[1];
                        member.props.groups.last_mut().unwrap().frames -= 1;
                    }
                    _ => {
                        let mut old = stale.tracks[hidden].clips[1].clone();
                        old.props.ungrouped = vec![old.props.groups.pop().unwrap()];
                        old.props.groups.clear();
                        old.props.warp = None;
                        stale.loose.push(old);
                    }
                }
                let prior = stale.clone();
                assert!(waiting.stage(&mut stale, &inside).is_err());
                assert_eq!(prior, stale);
                if kind != 0 {
                    let skipped = prepare(stale);
                    assert!(
                        skipped.issue.is_none()
                            && skipped.changes.is_empty()
                            && skipped.files.is_empty()
                    );
                }
            }
            let original = inactive.tracks[hidden].clone();
            assert!(waiting.stage(&mut inactive, &inside)?);
            assert_eq!(original.take, inactive.tracks[hidden].take);
            assert_eq!(
                original.props.playlist,
                inactive.tracks[hidden].props.playlist
            );
            assert!(inactive.tracks[2].clips.is_empty());
            inactive.choose_playlist(2, hidden)?;
            assert_eq!(inactive.whole_clips(&key)?.len(), count);
            for (i, c) in inactive.tracks[2].clips.iter().enumerate() {
                let old = &original.clips[i];
                assert_ne!(c.media, old.media);
                assert_eq!(c.media, inactive.tracks[2].clips[0].media);
                assert_eq!(c.props.groups, old.props.groups);
                assert_eq!(
                    (c.start, c.frames, c.offset),
                    (old.start, old.frames, old.offset)
                );
                assert_eq!(c.props.warp.as_ref().unwrap().media, fresh.media);
            }
            if count == 3 {
                inactive.ungroup_clips(&key, false)?;
                inactive.ungroup_clips(&key, false)?;
                assert_eq!(
                    inactive.whole_clips(&[(2, 1)].into())?,
                    [(2, 1), (2, 2)].into()
                );
            }
            inactive.audition(project, &mut MediaPool::default())?;
            drop(waiting);
            assert!(!path.exists());
        }
        let mut missing = grouped;
        missing.tracks[2].clips[1].props.warp = None;
        missing.loose.clone_from(&before.loose);
        let untouched = missing.tracks[2].clips.clone();
        let independent = prepare(missing.clone());
        assert!(independent.groups.is_empty());
        assert_eq!(independent.changes.len(), 1);
        assert!(independent.stage(&mut missing, &inside)?);
        assert_eq!(missing.tracks[2].clips, untouched);
        assert_ne!(missing.loose[0].media, before.loose[0].media);
        drop(independent);

        let ready = prepare(before.clone());
        assert_eq!(ready.changes.len(), 3);
        assert_eq!(ready.files.len(), 1);
        let pending = ready.files[0].to_path_buf();
        let mut changed = before.clone();
        let aside = changed
            .playlists(2)
            .into_iter()
            .find(|l| l.lane != 2)
            .unwrap()
            .lane;
        changed.choose_playlist(2, aside)?;
        let switched = changed.clone();
        assert!(ready.stage(&mut changed, &inside).is_err());
        assert_eq!(changed, switched);
        let mut changed = before.clone();
        changed.loose[0].props.name = Some("Renamed while recording".into());
        let renamed = changed.clone();
        assert!(ready.stage(&mut changed, &inside).is_err());
        assert_eq!(changed, renamed);
        let restricted = Self::prepare(
            before.clone(),
            &woven,
            &[1, 2].into(),
            project,
            &Reserved::default(),
        );
        assert_eq!(restricted.changes.len(), 1);
        assert!(restricted.changes[0].lane.is_none());
        let loose_file = restricted.files[0].to_path_buf();
        drop(restricted);
        assert!(!loose_file.exists());
        for linked in [true, false] {
            let mut doc = before.clone();
            if linked {
                for (t, side) in [(2, 1), (3, 2)] {
                    doc.tracks[t].take = Some(brotools_engine::Take {
                        group: 7,
                        lane: 0,
                        side,
                    });
                }
            } else {
                let group = brotools_engine::Group {
                    id: 1,
                    name: "Play".into(),
                    edit: true,
                    edit_on: true,
                    ..doc.group(0).unwrap()
                };
                doc.put_group(group, &[0, 2].into(), None, true)?;
            }
            let untouched = doc.clone();
            assert!(ready.stage(&mut doc, &inside).is_err());
            assert_eq!(doc, untouched);
            doc.loose.clear();
            let skipped = prepare(doc);
            assert!(
                skipped.issue.is_none() && skipped.files.is_empty() && skipped.changes.is_empty()
            );
        }
        assert!(ready.stage(&mut before.clone(), &BTreeSet::new()).is_err());
        drop(ready);
        assert!(!pending.exists());
        Ok(())
    }
}
