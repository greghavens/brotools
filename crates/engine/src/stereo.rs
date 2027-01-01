//! Stereo clips whose sides are separate recordings.
use super::{Clip, Session, Take, Track};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// The recording behind the right side of a clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Side {
    pub media: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl Clip {
    /// Every recording this clip plays, with its identity.
    pub fn files(&self) -> impl Iterator<Item = (&Path, Option<&str>)> {
        let right = self.right.iter();
        let own = std::iter::once((self.media.as_path(), self.sha256.as_deref()));
        own.filter(|_| !self.holds_notes())
            .chain(right.map(|r| (r.media.as_path(), r.sha256.as_deref())))
    }
    /// Those, and the ones that one which is stretched while it plays is cut by.
    pub(super) fn needs(&self) -> impl Iterator<Item = (&Path, Option<&str>)> {
        self.files().chain(
            self.live()
                .into_iter()
                .flat_map(|(warp, _)| warp.cut_files()),
        )
    }
    /// Those, and what a stretched clip was made from.
    pub(super) fn sources(&self) -> impl Iterator<Item = (&Path, Option<&str>)> {
        self.needs().chain(
            self.props
                .warp
                .iter()
                .flat_map(|w| w.files().chain(w.cut_files())),
        )
    }
    pub(super) fn sources_mut(
        &mut self,
    ) -> impl Iterator<Item = (&mut PathBuf, &mut Option<String>)> {
        let warp = self.props.warp.iter_mut().flat_map(|w| w.files_mut());
        let right = self.right.iter_mut();
        std::iter::once((&mut self.media, &mut self.sha256))
            .chain(right.map(|r| (&mut r.media, &mut r.sha256)))
            .chain(warp)
    }
    pub fn files_mut(&mut self) -> impl Iterator<Item = (&mut PathBuf, &mut Option<String>)> {
        let right = self.right.iter_mut();
        let notes = self.props.notes.is_some();
        let own = std::iter::once((&mut self.media, &mut self.sha256));
        own.filter(move |_| !notes)
            .chain(right.map(|r| (&mut r.media, &mut r.sha256)))
    }
    /// One clip for both sides, if they differ in nothing but the recording.
    fn joined(&self, right: &Self) -> Option<Self> {
        let mut out = self.clone();
        out.media.clone_from(&right.media);
        out.sha256.clone_from(&right.sha256);
        if let (Some(own), Some(other)) = (&mut out.props.warp, &right.props.warp) {
            if own.right.is_some() || own.media == other.media && own.sha256 != other.sha256 {
                return None;
            }
            own.media.clone_from(&other.media);
            own.sha256.clone_from(&other.sha256);
        }
        if self.right.is_some() || self.props.channel.is_some() || out != *right {
            return None;
        }
        // One file has one identity. Joining would lose the other.
        if self.media == right.media && self.sha256 != right.sha256 {
            return None;
        }
        out = self.clone();
        if self.media != right.media {
            out.right = Some(Side {
                media: right.media.clone(),
                sha256: right.sha256.clone(),
            });
        }
        // What a stretched one was made from has two sides then as well.
        if let (Some(own), Some(other)) = (&mut out.props.warp, &right.props.warp)
            && own.media != other.media
        {
            own.right = Some(Side {
                media: other.media.clone(),
                sha256: other.sha256.clone(),
            });
        }
        Some(out)
    }
    /// The sound of both sides of a linked pair, from what each has at one place.
    pub(super) fn with_side(&self, right: &Self) -> Option<Self> {
        if (self.props.channel, right.props.channel) != (Some(0), Some(1)) {
            return self.joined(right);
        }
        let bare = |c: &Self| {
            let mut c = c.clone();
            c.props.channel = None;
            c
        };
        bare(self)
            .joined(&bare(right))
            .filter(|c| c.right.is_none())
    }
    /// What the names of the files say about the sides: that they are left and right
    /// of one sound, that they are not, or nothing.
    pub fn sides_agree(&self) -> Option<bool> {
        let stem = |p: &Path| p.with_extension("").to_string_lossy().into_owned();
        let left = stem(&self.media);
        let right = stem(&self.right.as_ref()?.media);
        let part = |name: &str| {
            let left = name.strip_suffix(".L").map(|n| (n.to_owned(), 0));
            left.or_else(|| Some((name.strip_suffix(".R")?.to_owned(), 1)))
        };
        match (part(&left), part(&right)) {
            (None, None) => None,
            (Some((l, 0)), Some((r, 1))) => Some(l == r),
            _ => Some(false),
        }
    }
    pub(super) fn halves(&self) -> [Self; 2] {
        let mut left = self.clone();
        let mut right = self.clone();
        if let Some(side) = left.right.take() {
            right.right = None;
            right.media = side.media;
            right.sha256 = side.sha256;
        }
        if let Some(side) = left.props.warp.as_mut().and_then(|w| w.right.take())
            && let Some(warp) = &mut right.props.warp
        {
            (warp.media, warp.sha256, warp.right) = (side.media, side.sha256, None);
        }
        [left, right]
    }
}

/// Two tracks that are the sides of one, and the auxiliary they alone feed.
struct Pair {
    bus: Option<usize>,
    left: usize,
    right: usize,
}
impl Pair {
    /// The place of the whole track among the others.
    fn home(&self) -> usize {
        self.bus.unwrap_or(self.left)
    }
}
fn plain(t: &Track) -> bool {
    let still = t.gain_points.is_empty() && t.pan_points.is_empty() && t.mute_points.is_empty();
    t.gain == 1. && !t.mute && still && t.routing.sends.is_empty()
}
fn title(left: &Track) -> &str {
    left.name.strip_suffix(" · L").unwrap_or(&left.name)
}

impl Track {
    /// Where a track that is no single side came from.
    fn whole_origin(&self) -> Option<u64> {
        let whole = !self.routing.auxiliary && self.take.is_none_or(|t| t.side == 0);
        self.origin.filter(|_| whole)
    }
}

impl Session {
    /// The pairs by the origin of the track they make together.
    fn known_pairs(&self) -> BTreeMap<u64, Pair> {
        let pairs = self.pairs().into_iter();
        pairs
            .filter_map(|p| Some((self.tracks[p.home()].origin?, p)))
            .collect()
    }
    /// The tracks that [`Self::part_sides`] takes apart, each with the origins
    /// of its sides.
    pub fn whole_tracks(&self, before: &Self) -> Vec<(&Track, [Option<u64>; 2])> {
        let known = before.known_pairs();
        let tracks = self.tracks.iter();
        tracks
            .filter_map(|t| {
                let pair = known.get(&t.whole_origin()?)?;
                Some((t, [pair.left, pair.right].map(|n| before.tracks[n].origin)))
            })
            .collect()
    }
    fn pairs(&self) -> Vec<Pair> {
        let mut sides = BTreeMap::<(u32, u32), [Option<usize>; 2]>::new();
        for (i, t) in self.tracks.iter().enumerate() {
            if let Some(Take { group, lane, side }) = t.take
                && let Some(n) = usize::from(side).checked_sub(1).filter(|n| *n < 2)
            {
                sides.entry((group, lane)).or_default()[n] = Some(i);
            }
        }
        let mut uses = BTreeMap::<&str, usize>::new();
        for t in &self.tracks {
            let sends = t.routing.sends.iter().map(|s| &s.bus);
            let keys = t.inserts.iter().filter_map(|i| i.key.as_ref());
            for name in t.routing.output.iter().chain(sends).chain(keys) {
                *uses.entry(name).or_default() += 1;
            }
        }
        let find = |name: &String| self.tracks.iter().position(|t| t.name == *name);
        let pair = |[left, right]: [Option<usize>; 2]| {
            let (left, right) = (left?, right?);
            let (l, r) = (&self.tracks[left], &self.tracks[right]);
            let alike = l.clips.len() == r.clips.len()
                && l.clips
                    .iter()
                    .zip(&r.clips)
                    .all(|(l, r)| l.joined(r).is_some());
            let mixed = (l.gain, l.mute, &l.gain_points, &l.mute_points)
                == (r.gain, r.mute, &r.gain_points, &r.mute_points);
            let wide = (l.balance, r.balance) == (-1., 1.)
                && [l, r].iter().all(|t| {
                    t.pan.is_none()
                        && t.pan_points.is_empty()
                        && t.inserts.is_empty()
                        && !t.routing.auxiliary
                        && t.midi.is_none()
                });
            // These sends leave before the balance puts the sides apart.
            let early = l.routing.sends.iter();
            let early =
                early.filter(|s| s.pre_fader || s.pan.is_some() || !s.pan_points.is_empty());
            if !alike
                || !mixed
                || !wide
                || l.routing != r.routing
                || l.props != r.props
                || l.frozen.is_some()
                || r.frozen.is_some()
                || early.count() > 0
            {
                return None;
            }
            // Someone listening to one side would lose it.
            if [l, r].iter().any(|t| uses.contains_key(t.name.as_str())) {
                return None;
            }
            let bus = l.routing.output.as_ref().and_then(find).filter(|&b| {
                let bus = &self.tracks[b];
                bus.routing.auxiliary
                    && bus.clips.is_empty()
                    && bus.frozen.is_none()
                    && uses[bus.name.as_str()] == 2
                    && plain(l)
            });
            // The whole track must not take the name of another one.
            if bus.is_none() && find(&title(l).to_owned()).is_some_and(|n| n != left) {
                return None;
            }
            Some(Pair { bus, left, right })
        };
        // The lanes of a take group have to keep the same layout.
        let mut groups = BTreeMap::<u32, Option<Vec<Pair>>>::new();
        for ((group, _), found) in sides {
            let all = groups.entry(group).or_insert_with(|| Some(vec![]));
            match (pair(found), &mut *all) {
                (Some(one), Some(list)) => list.push(one),
                _ => *all = None,
            }
        }
        groups.into_values().flatten().flatten().collect()
    }

    /// Turn every linked left and right that agree into one stereo track.
    pub fn join_sides(&mut self) {
        let pairs = self.pairs();
        let mut lanes = BTreeMap::<u32, BTreeSet<u32>>::new();
        for take in self.tracks.iter().filter_map(|t| t.take) {
            lanes.entry(take.group).or_default().insert(take.lane);
        }
        let mut gone = BTreeSet::new();
        for pair in &pairs {
            let (l, r) = (&self.tracks[pair.left], &self.tracks[pair.right]);
            let sides = l.clips.iter().zip(&r.clips);
            let clips = sides.filter_map(|(l, r)| l.joined(r)).collect();
            let take = l.take.filter(|t| lanes[&t.group].len() > 1);
            let name = match pair.bus {
                Some(bus) => self.tracks[bus].name.clone(),
                None => title(l).to_owned(),
            };
            gone.insert(pair.right);
            if pair.bus.is_some() {
                gone.insert(pair.left);
            }
            let whole = &mut self.tracks[pair.home()];
            whole.name = name;
            whole.balance = if pair.bus.is_some() {
                whole.balance
            } else {
                0.
            };
            whole.routing.auxiliary = false;
            whole.take = take.map(|t| Take { side: 0, ..t });
            whole.clips = clips;
        }
        let mut n = 0;
        self.tracks.retain(|_| {
            n += 1;
            !gone.contains(&(n - 1))
        });
    }

    /// Undo `join_sides`, for a format that keeps the sides apart. `before` is
    /// the session as it was before joining. Tracks are matched by origin.
    pub fn part_sides(&self, before: &Self) -> Self {
        let known = before.known_pairs();
        let mut out = self.clone();
        out.tracks.clear();
        for track in &self.tracks {
            let pair = track.whole_origin().and_then(|o| known.get(&o));
            let Some(pair) = pair else {
                out.tracks.push(track.clone());
                continue;
            };
            let halves = track.clips.iter().map(Clip::halves);
            let (left, right): (Vec<_>, Vec<_>) = halves.map(|[l, r]| (l, r)).unzip();
            // What the balance leaves of each side.
            let turn = track.balance;
            let level = [1. - turn.max(0.), 1. + turn.min(0.)];
            let sides = [(pair.left, left, level[0]), (pair.right, right, level[1])];
            let sides = sides.map(|(n, clips, level)| {
                let old = &before.tracks[n];
                let mut side = match pair.bus {
                    Some(_) => old.clone(),
                    None => Track {
                        name: old.name.clone(),
                        origin: old.origin,
                        balance: old.balance,
                        gain: track.gain * level,
                        ..track.clone()
                    },
                };
                side.take = match (track.take, old.take) {
                    (Some(new), Some(old)) if new.lane != 0 => Some(Take {
                        side: old.side,
                        ..new
                    }),
                    _ => old.take,
                };
                side.clips = clips;
                side
            });
            if let Some(old) = pair.bus {
                let mut sides = sides;
                if track.name != before.tracks[old].name {
                    // The sides are named after the track and play into it.
                    for (side, label) in sides.iter_mut().zip(["L", "R"]) {
                        side.name = format!("{} · {label}", track.name);
                        side.routing.output = Some(track.name.clone());
                    }
                }
                let mut bus = track.clone();
                bus.clips.clear();
                bus.take = None;
                bus.routing.auxiliary = true;
                out.tracks.push(bus);
                out.tracks.extend(sides);
                continue;
            } else if track.name != title(&before.tracks[pair.left]) {
                let mut sides = sides;
                sides[0].name = format!("{} · L", track.name);
                sides[1].name = format!("{} · R", track.name);
                out.tracks.extend(sides);
                continue;
            }
            out.tracks.extend(sides);
        }
        out
    }
}
