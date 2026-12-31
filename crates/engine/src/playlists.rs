//! The playlists of audio tracks. One that is not showing is a lane of the take
//! group of its track that is kept aside: a name with clips, without controls of its
//! own. To show it, its clips and name change places with those of the main lane,
//! where faders, plug-ins and automation stay. Take lanes that show are playlists too.
use super::*;
use std::{borrow::Cow, collections::BTreeSet};

/// A playlist of a track, as its selector lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    /// The lane that has its clips. For the one that shows this is the track.
    pub lane: usize,
    pub name: String,
    /// It has no row in the windows.
    pub aside: bool,
}

const SIDES: [&str; 2] = [" · L", " · R"];
/// "Kick.02 · L" is "Kick", 2 and " · L".
fn parts(name: &str) -> (&str, Option<u32>, &str) {
    let side = SIDES.into_iter().find(|s| name.ends_with(s));
    let side = side.unwrap_or_default();
    let stem = name.strip_suffix(side).unwrap_or(name);
    let numbered = stem.rsplit_once('.').and_then(|(base, digits)| {
        let plain = digits.len() > 1 && digits.bytes().all(|b| b.is_ascii_digit());
        let number = digits.parse().ok().filter(|_| plain && !base.is_empty())?;
        Some((base, number))
    });
    match numbered {
        Some((base, number)) => (base, Some(number), side),
        None => (stem, None, side),
    }
}
fn title(name: &str) -> &str {
    let side = SIDES.into_iter().find_map(|s| name.strip_suffix(s));
    side.unwrap_or(name)
}
/// The first playlist has the name alone.
fn numbered(base: &str, number: u32) -> String {
    match number {
        0 => base.to_owned(),
        n => format!("{base}.{n:02}"),
    }
}

/// Lanes that an edit adds, and the tracks they go behind. They stay at the end
/// until it is over, so that all places hold meanwhile.
#[derive(Default)]
struct Added {
    anchors: Vec<usize>,
    /// Lanes that have just gone aside.
    left: BTreeSet<usize>,
}

impl Session {
    /// The clips of a playlist that is not showing, and no track to the user.
    pub fn is_aside(&self, i: usize) -> bool {
        self.tracks.get(i).is_some_and(|t| t.props.aside)
    }
    /// The playlists of a track in the order they were made. Just the track itself
    /// if there is one, and none for tracks and lanes that cannot have others.
    pub fn playlists(&self, i: usize) -> Vec<Playlist> {
        let Some(track) = self.tracks.get(i) else {
            return vec![];
        };
        if track.kind() != Kind::Audio || track.take.is_some_and(|t| t.lane != 0) {
            return vec![];
        }
        let Some(own) = track.take else {
            return vec![Playlist {
                lane: i,
                name: title(&track.name).into(),
                aside: false,
            }];
        };
        let all = self.tracks.iter().enumerate();
        let lanes = all.filter_map(|(n, t)| {
            let take = t.take?;
            let same = (take.group, take.side) == (own.group, own.side);
            // Takes get their number with the first edit.
            let fresh = take.lane != 0 && !t.props.aside && t.props.playlist == 0;
            let order = (fresh, t.props.playlist, take.lane);
            same.then(|| {
                let name = title(&t.name).into();
                let aside = t.props.aside;
                (
                    order,
                    Playlist {
                        lane: n,
                        name,
                        aside,
                    },
                )
            })
        });
        let mut lanes = lanes.collect::<Vec<_>>();
        lanes.sort_by_key(|l| l.0);
        lanes.into_iter().map(|l| l.1).collect()
    }
    /// The main lanes of the tracks whose playlists change with that of this one:
    /// the shown members of its edit groups that are on. Of a pair, the first side.
    fn playlist_peers(&self, i: usize) -> Vec<usize> {
        let mut out = vec![self.head(i)];
        for n in self.edit_tracks(&BTreeSet::from([i])) {
            let n = self.head(n);
            if !out.contains(&n) && !self.playlists(n).is_empty() {
                out.push(n);
            }
        }
        out
    }
    fn head(&self, i: usize) -> usize {
        self.sides(i).first().copied().unwrap_or(i)
    }
    /// The lane of a take group with this number, as its sides in order.
    fn lane_sides(&self, group: u32, lane: u32) -> Vec<usize> {
        let all = self.tracks.iter().enumerate();
        let own = all.filter_map(|(n, t)| {
            let take = t.take.filter(|t| (t.group, t.lane) == (group, lane))?;
            Some((take.side, n))
        });
        let mut own = own.collect::<Vec<_>>();
        own.sort_unstable();
        own.into_iter().map(|s| s.1).collect()
    }
    /// The highest number of the playlists of a track.
    fn last_playlist(&self, i: usize) -> u32 {
        let lanes = self.playlists(i).into_iter();
        let numbers = lanes.map(|l| self.tracks[l.lane].props.playlist);
        numbers.max().unwrap_or_default()
    }
    /// Makes a track the main lane of a group, if it is none yet, and gives every
    /// lane its number.
    fn enroll(&mut self, i: usize) -> Result<Take> {
        let track = self.tracks.get(i).ok_or("unknown track")?;
        if track.kind() != Kind::Audio || track.props.aside {
            return Err(format!("{} is not an audio track", track.name).into());
        }
        if track.take.is_some_and(|t| t.lane != 0) {
            return Err(format!(
                "{} is a take. Its playlists are on the main track.",
                title(&track.name)
            )
            .into());
        }
        let take = match track.take {
            Some(take) => take,
            None => {
                let groups = self.tracks.iter().filter_map(|t| t.take);
                let last = groups.map(|t| t.group).max().unwrap_or(0);
                Take {
                    group: last.checked_add(1).ok_or("take group limit")?,
                    lane: 0,
                    side: 0,
                }
            }
        };
        self.tracks[i].take = Some(take);
        let lanes = self.playlists(i);
        let mut last = self.last_playlist(i);
        if last == 0 {
            // A track can be called "Kick.02" already.
            last = parts(&self.tracks[i].name).1.unwrap_or(0);
            for n in self.lane_sides(take.group, 0) {
                self.tracks[n].props.playlist = last;
            }
        }
        for lane in lanes.iter().map(|l| l.lane).filter(|&n| n != i) {
            let track = &self.tracks[lane];
            if track.props.aside || track.props.playlist != 0 {
                continue;
            }
            last = last.checked_add(1).ok_or("playlist number limit")?;
            let number = track.take.map_or(0, |t| t.lane);
            for n in self.lane_sides(take.group, number) {
                self.tracks[n].props.playlist = last;
            }
        }
        Ok(take)
    }
    /// What a name without its side is on each of these sides of a lane.
    fn sided(&self, sides: &[usize], name: &str) -> Vec<String> {
        let all = sides.iter().enumerate().map(|(n, &i)| {
            let own = match (parts(&self.tracks[i].name).2, sides.len()) {
                ("", 2) => SIDES[n],
                (own, _) => own,
            };
            format!("{name}{own}")
        });
        all.collect()
    }
    /// Gives audio tracks other names, which may trade places. What listens to a
    /// track goes on doing so.
    fn give_names(&mut self, names: BTreeMap<usize, String>) -> Result<()> {
        let old = |i: &usize| self.tracks[*i].name.clone();
        let mut taken = self.names();
        names.keys().for_each(|i| _ = taken.remove(&old(i)));
        if let Some(name) = names.values().find(|n| !taken.insert(n.to_string())) {
            return Err(format!("the name {} is taken", title(name)).into());
        }
        let keys = names.iter().map(|(i, name)| (old(i), name.clone()));
        let keys = keys.collect::<BTreeMap<_, _>>();
        let inserts = self.tracks.iter_mut().flat_map(|t| &mut t.inserts);
        for key in inserts.filter_map(|i| i.key.as_mut()) {
            if let Some(name) = keys.get(key) {
                key.clone_from(name);
            }
        }
        for (i, name) in names {
            self.tracks[i].name = name;
        }
        Ok(())
    }
    /// An empty lane that is kept aside, with a side for each of the main lane.
    fn add_aside(
        &mut self,
        take: Take,
        names: &[String],
        number: u32,
        to: &mut Added,
    ) -> Result<u32> {
        let own = self.tracks.iter().filter_map(|t| t.take);
        let own = own.filter(|t| t.group == take.group).map(|t| t.lane);
        let lane = own.max().unwrap_or(0).checked_add(1);
        let lane = lane.ok_or("take number limit")?;
        let main = self.lane_sides(take.group, 0);
        // All of them go behind the main lane, also its other side.
        let anchor = *main.iter().max().ok_or("missing main lane")?;
        for (i, name) in main.into_iter().zip(names) {
            let old = &self.tracks[i];
            let mut track = Track::blank(name);
            track.take = old.take.map(|t| Take { lane, ..t });
            track.props.within = old.props.within;
            (track.props.aside, track.props.playlist) = (true, number);
            to.anchors.push(anchor);
            self.tracks.push(track);
        }
        Ok(lane)
    }
    /// Puts new lanes in their places and gives up what holds clips together
    /// that do not play together any more.
    fn settle_playlists(&mut self, count: usize, added: Added) -> Result<()> {
        // A clip group goes on without the clips that went aside.
        let aside = &added.left;
        let clips = |doc: &Self, left: bool| {
            let all = doc.tracks.iter().enumerate();
            let all = all.filter(move |(i, _)| aside.contains(i) == left);
            let groups = all.flat_map(|(_, t)| &t.clips);
            let groups = groups.flat_map(|c| c.props.groups.iter().chain(&c.props.ungrouped));
            groups.map(|g| g.id).collect::<BTreeSet<_>>()
        };
        if !clips(self, true).is_disjoint(&clips(self, false)) {
            let mut numbers = groups::Numbers::new(self);
            let all = self.tracks.iter_mut().enumerate();
            let left = all.filter(|(i, _)| aside.contains(i));
            numbers.renew(left.flat_map(|(_, t)| &mut t.clips))?;
        }
        if !added.anchors.is_empty() {
            self.weave(count, &added.anchors);
        }
        takes::validate(&self.tracks)?;
        self.check_tracks()
    }
    /// The name that a new playlist of this track is offered.
    pub fn playlist_name(&self, i: usize) -> Result<String> {
        let mut doc = self.clone();
        let peers = doc.playlist_peers(i);
        let (_, names) = doc.next_playlists(&peers)?;
        Ok(names.into_iter().next().unwrap_or_default())
    }
    /// The next number that is free on all of these tracks, with the name it makes
    /// on each. That is the same number for all, so that they can switch together.
    fn next_playlists(&mut self, tracks: &[usize]) -> Result<(u32, Vec<String>)> {
        for &i in tracks {
            self.enroll(i)?;
        }
        let last = tracks.iter().map(|&i| self.last_playlist(i)).max();
        let taken = self.names();
        let taken = taken.iter().map(|n| title(n)).collect::<BTreeSet<_>>();
        let mut number = last.unwrap_or_default();
        loop {
            number = number.checked_add(1).ok_or("playlist number limit")?;
            let names = tracks.iter().map(|&i| {
                let (base, _, _) = parts(&self.tracks[i].name);
                numbered(base, number)
            });
            let names = names.collect::<Vec<_>>();
            if !names.iter().any(|n| taken.contains(n.as_str())) {
                return Ok((number, names));
            }
        }
    }
    /// Show a new playlist on each of these tracks and on what is in an edit group
    /// with one of them, empty or as a copy of what shows now. `name` is for the
    /// first of the tracks. Old clips go aside under the old name.
    pub fn new_playlists(
        &mut self,
        tracks: &BTreeSet<usize>,
        name: Option<&str>,
        copy: bool,
    ) -> Result<()> {
        self.staged(|doc| {
            let (count, mut added) = (doc.tracks.len(), Added::default());
            let mut done = BTreeSet::new();
            let first = *tracks.first().ok_or("select an audio track first")?;
            let first = doc.sides(first);
            for &i in tracks {
                if i >= count {
                    return Err("unknown track".into());
                }
                let mut peers = doc.playlist_peers(i);
                peers.retain(|i| done.insert(*i));
                if peers.is_empty() {
                    continue;
                }
                let (number, mut names) = doc.next_playlists(&peers)?;
                if let Some(name) = name
                    && let Some(at) = peers.iter().position(|i| first.contains(i))
                {
                    names[at] = title(name.trim()).trim_end().to_owned();
                    if names[at].is_empty() {
                        return Err("type a name for the playlist".into());
                    }
                }
                for (&i, name) in peers.iter().zip(names) {
                    doc.fork(i, &name, number, copy, &mut added)?;
                }
            }
            doc.settle_playlists(count, added)
        })
    }
    fn fork(
        &mut self,
        i: usize,
        name: &str,
        number: u32,
        copy: bool,
        added: &mut Added,
    ) -> Result<()> {
        let take = self.enroll(i)?;
        let main = self.lane_sides(take.group, 0);
        let old = main.iter().map(|&n| self.tracks[n].name.clone());
        let old = old.collect::<Vec<_>>();
        let was = self.tracks[i].props.playlist;
        let names = self.sided(&main, name);
        self.give_names(main.iter().copied().zip(names).collect())?;
        let lane = self.add_aside(take, &old, was, added)?;
        for (&to, &from) in self.lane_sides(take.group, lane).iter().zip(&main) {
            self.tracks[to].clips = match copy {
                true => self.tracks[from].clips.clone(),
                false => std::mem::take(&mut self.tracks[from].clips),
            };
            self.tracks[from].props.playlist = number;
            added.left.insert(to);
        }
        Ok(())
    }
    /// Show the playlist in this lane on its track. Tracks in an edit group with
    /// that show theirs of the same number, or get an empty one.
    pub fn choose_playlist(&mut self, track: usize, lane: usize) -> Result<()> {
        self.staged(|doc| {
            let before = doc.clone();
            let (count, mut added) = (doc.tracks.len(), Added::default());
            doc.switch(track, lane, &mut BTreeSet::new(), &mut added)?;
            if added.left.is_empty() {
                // All of them show it already.
                *doc = before;
                return Ok(());
            }
            doc.settle_playlists(count, added)
        })
    }
    /// Show the playlist after or before the one that shows, and from either end
    /// the one at the other. A group goes by the first of its tracks.
    pub fn step_playlists(&mut self, tracks: &BTreeSet<usize>, later: bool) -> Result<()> {
        self.staged(|doc| {
            let (count, mut added) = (doc.tracks.len(), Added::default());
            let mut done = BTreeSet::new();
            for &i in tracks.iter().filter(|&&i| i < count) {
                let i = doc.head(i);
                let lanes = doc.playlists(i);
                let Some(at) = lanes.iter().position(|l| l.lane == i) else {
                    continue;
                };
                let by = if later { 1 } else { lanes.len() - 1 };
                let to = lanes[(at + by) % lanes.len()].lane;
                if to != i && !done.contains(&i) {
                    doc.switch(i, to, &mut done, &mut added)?;
                }
            }
            doc.settle_playlists(count, added)
        })
    }
    fn switch(
        &mut self,
        track: usize,
        lane: usize,
        done: &mut BTreeSet<usize>,
        added: &mut Added,
    ) -> Result<()> {
        if track >= self.tracks.len() {
            return Err("unknown track".into());
        }
        if !self.playlists(track).iter().any(|l| l.lane == lane) {
            return Err("this playlist is not on the track".into());
        }
        let mut peers = self.playlist_peers(track);
        peers.retain(|i| done.insert(*i));
        for &i in &peers {
            self.enroll(i)?;
        }
        let number = self.tracks[lane].props.playlist;
        let own = self.tracks[lane].take.ok_or("choose a playlist")?;
        for i in peers {
            let take = self.enroll(i)?;
            let to = if take.group == own.group {
                own.lane
            } else if self.tracks[i].props.playlist == number {
                continue;
            } else {
                let lanes = self.playlists(i).into_iter().map(|l| l.lane);
                let mut same = lanes.filter(|&n| self.tracks[n].props.playlist == number);
                match same.next().and_then(|n| self.tracks[n].take) {
                    Some(take) => take.lane,
                    None => {
                        let base = parts(&self.tracks[i].name).0;
                        let taken = self.names();
                        let mut taken = taken.iter().map(|n| title(n).to_owned()).collect();
                        let name = tracks::free_name(&numbered(base, number), &mut taken);
                        let names = self.sided(&self.lane_sides(take.group, 0), &name);
                        self.add_aside(take, &names, number, added)?
                    }
                }
            };
            self.trade(take.group, to, added)?;
        }
        Ok(())
    }
    /// The main lane and another one trade what a playlist is.
    fn trade(&mut self, group: u32, lane: u32, added: &mut Added) -> Result<()> {
        if lane == 0 {
            return Ok(());
        }
        let pairs = self.lane_sides(group, 0).into_iter();
        let pairs = pairs.zip(self.lane_sides(group, lane)).collect::<Vec<_>>();
        let mut names = BTreeMap::new();
        for &(a, b) in &pairs {
            // A frozen track would play on what is in its file.
            for i in [a, b] {
                self.tracks[i].thawed()?;
            }
            names.insert(a, self.tracks[b].name.clone());
            names.insert(b, self.tracks[a].name.clone());
        }
        self.give_names(names)?;
        for (a, b) in pairs {
            let [a, b] = self.tracks.get_disjoint_mut([a, b])?;
            std::mem::swap(&mut a.clips, &mut b.clips);
            std::mem::swap(&mut a.props.playlist, &mut b.props.playlist);
        }
        added.left.extend(self.lane_sides(group, lane));
        Ok(())
    }
    /// Remove playlists that are not showing. No file is touched.
    pub fn delete_playlists(&mut self, lanes: &BTreeSet<usize>) -> Result<()> {
        self.staged(|doc| {
            let before = doc.clone();
            let mut gone = BTreeSet::new();
            for &i in lanes {
                if !doc.is_aside(i) {
                    return Err("this playlist is showing on a track".into());
                }
                gone.extend(doc.sides(i));
            }
            doc.drop_lanes(&gone)?;
            doc.check_less(&before)
        })
    }
    fn drop_lanes(&mut self, gone: &BTreeSet<usize>) -> Result<()> {
        // One of them may hold the only identity of a file that stays.
        let known = assets::listed(self)?;
        let mut n = 0;
        self.tracks.retain(|_| {
            n += 1;
            !gone.contains(&(n - 1))
        });
        for (media, sha256) in assets::references(self) {
            sha256.clone_from(&known[media]);
        }
        // A track that has only one playlist left is one like all others.
        let mut lanes = BTreeMap::<u32, usize>::new();
        for take in self.tracks.iter().filter_map(|t| t.take) {
            *lanes.entry(take.group).or_default() += 1;
        }
        for track in &mut self.tracks {
            if track.take.is_some_and(|t| lanes[&t.group] == 1) {
                (track.take, track.props.chosen) = (None, false);
            }
        }
        Ok(())
    }
    /// The session with only the playlists that show, and what is missing then: the
    /// name of each track with that of the playlist.
    pub fn without_playlists(&self) -> Result<(Cow<'_, Self>, Vec<[String; 2]>)> {
        let mut gone = BTreeSet::new();
        let mut names = Vec::new();
        for i in (0..self.tracks.len()).filter(|&i| self.is_aside(i)) {
            gone.insert(i);
            let take = self.tracks[i].take.ok_or("invalid audio take")?;
            if take.side == 2 {
                continue;
            }
            let main = self.lane_sides(take.group, 0);
            let main = *main.first().ok_or("missing main lane")?;
            names.push([main, i].map(|n| title(&self.tracks[n].name).to_owned()));
        }
        if gone.is_empty() {
            return Ok((Cow::Borrowed(self), names));
        }
        let mut out = self.clone();
        out.drop_lanes(&gone)?;
        Ok((Cow::Owned(out), names))
    }
}
