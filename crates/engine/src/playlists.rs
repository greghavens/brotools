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
    /// No two playlists of a track are listed alike.
    pub name: String,
    /// It has no row in the windows.
    pub aside: bool,
}

const SIDES: [&str; 2] = [" · L", " · R"];
/// "Kick.02" is "Kick" and 2.
fn parts(title: &str) -> (&str, Option<u32>) {
    let numbered = title.rsplit_once('.').and_then(|(base, digits)| {
        let plain = digits.len() > 1 && digits.bytes().all(|b| b.is_ascii_digit());
        let number = digits.parse().ok().filter(|_| plain && !base.is_empty())?;
        Some((base, Some(number)))
    });
    numbered.unwrap_or((title, None))
}
/// The original has the name alone.
fn numbered(base: &str, number: u32) -> String {
    match number {
        0 => base.to_owned(),
        n => format!("{base}.{n:02}"),
    }
}
/// The names that a lane with this title and so many sides takes: the title and
/// that of each side.
fn claims(sides: usize, title: &str) -> Vec<String> {
    let mut out = sided(sides, title);
    out.push(title.to_owned());
    out.dedup();
    out
}
/// The names of the sides of a lane with this title.
pub(super) fn sided(sides: usize, title: &str) -> Vec<String> {
    match sides {
        2 => SIDES.iter().map(|s| format!("{title}{s}")).collect(),
        _ => vec![title.to_owned()],
    }
}
/// The first of these titles that is free with all its sides. It is taken then.
/// Every title that is made up goes through here.
pub(super) fn free_title(
    sides: usize,
    mut titles: impl Iterator<Item = String>,
    taken: &mut BTreeSet<String>,
) -> String {
    let free = titles.find(|t| !claims(sides, t).iter().any(|n| taken.contains(n)));
    let free = free.unwrap_or_default();
    taken.extend(claims(sides, &free));
    free
}
/// What the names of two sides share, if nothing but the side differs.
pub(super) fn shared<'a>(left: &'a str, right: &str) -> Option<&'a str> {
    let stem = left.strip_suffix(SIDES[0])?;
    (right.strip_suffix(SIDES[1]) == Some(stem)).then_some(stem)
}

impl Track {
    /// Whether a key input with this name listens to the track. Outputs and sends
    /// find only auxiliaries, which are never playlists. A playlist that is not
    /// showing can be called like a track, and is heard nowhere.
    pub(super) fn answers_to(&self, name: &str) -> bool {
        !self.props.aside && self.name == name
    }
    /// Whether this has nothing but what a playlist aside may have: its name and
    /// clips, its place, and how the rows of its track look. Whatever else it had
    /// would neither be heard nor come along when it is shown.
    pub(super) fn is_clips_only(&self) -> bool {
        let Self {
            // The row that a Pro Tools file has for the lane, whatever is in it.
            origin: _,
            take: _,
            routing,
            gain_points,
            mute_points,
            inserts,
            midi,
            name,
            gain,
            balance,
            pan,
            pan_points,
            input,
            mute,
            clips: _,
            props,
            frozen,
        } = self;
        let plain = Self::blank(name);
        let own = TrackProps {
            aside: true,
            playlist: props.playlist,
            within: props.within,
            color: props.color,
            file_color: props.file_color,
            hidden: props.hidden,
            inactive: props.inactive,
            clips_home: props.clips_home.clone(),
            ..Default::default()
        };
        **props == own
            && *routing == plain.routing
            && (*gain, *balance, *mute) == (1., 0., false)
            && gain_points.is_empty()
            && mute_points.is_empty()
            && pan_points.is_empty()
            && inserts.is_empty()
            && (midi.is_none() && pan.is_none())
            && (input.is_none() && frozen.is_none())
    }
}
/// The rules for take groups that hold playlists. Sessions from before there were
/// any have none of this, so there is nothing to refuse in them.
pub(super) fn validate(tracks: &[Track]) -> Result<()> {
    type Lane<'a> = Vec<&'a Track>;
    let mut groups = BTreeMap::<u32, BTreeMap<u32, Lane>>::new();
    for track in tracks {
        let Some(take) = track.take else {
            if track.props.aside || track.props.playlist.is_some() {
                return Err(format!("{} is no valid playlist", track.name).into());
            }
            continue;
        };
        let lanes = groups.entry(take.group).or_default();
        lanes.entry(take.lane).or_default().push(track);
    }
    for lanes in groups.values() {
        let numbered = |t: &&&Track| t.props.aside || t.props.playlist.is_some();
        let Some(one) = lanes.values().flatten().find(numbered) else {
            continue;
        };
        let refuse = |why: &str| Err(format!("the playlists of {} {why}", one.name).into());
        let sides = |lane: &Lane| {
            let sides = lane.iter().filter_map(|t| t.take.map(|t| t.side));
            sides.collect::<BTreeSet<_>>()
        };
        let legal = |lane: &Lane| {
            let mask = lane.iter().filter_map(|t| t.take.map(|t| t.side));
            let mut mask = mask.collect::<Vec<_>>();
            mask.sort_unstable();
            matches!(mask[..], [0] | [1, 2]) && lane.iter().all(|t| t.kind() == Kind::Audio)
        };
        if !lanes.values().all(legal) {
            return refuse("are not whole audio tracks");
        }
        let Some(main) = lanes.get(&0) else {
            return refuse("have no track");
        };
        let mut numbers = BTreeSet::new();
        for (n, lane) in lanes {
            let props = &lane[0].props;
            let own = |t: &&Track| (t.props.aside, t.props.playlist);
            if lane.iter().any(|t| own(t) != (props.aside, props.playlist)) {
                return refuse("disagree between left and right");
            }
            if props.playlist.is_some_and(|n| !numbers.insert(n)) {
                return refuse("share a number");
            }
            if *n == 0 && (props.aside || props.playlist.is_none()) {
                return refuse("have none that shows");
            }
            // Takes without a number yet cannot be shown on the track.
            if props.playlist.is_some() && sides(lane) != sides(main) {
                return refuse("do not fit the track");
            }
            if !props.aside {
                continue;
            }
            if props.playlist.is_none() {
                return refuse("have one without a number");
            }
            let place = main[0].props.within;
            if lane
                .iter()
                .any(|t| !t.is_clips_only() || t.props.within != place)
            {
                return refuse("hold more than clips");
            }
        }
    }
    Ok(())
}

/// Lanes that an edit adds, and the tracks they go behind. They stay at the end
/// until it is over, so that all places hold meanwhile.
#[derive(Default)]
struct Added {
    anchors: Vec<usize>,
    /// Lanes that have just gone aside.
    left: BTreeSet<usize>,
}

/// The place of a track, and its name with that of a playlist that is not showing.
pub type Aside = (usize, [String; 2]);

impl Session {
    /// The clips of a playlist that is not showing, and no track to the user.
    pub fn is_aside(&self, i: usize) -> bool {
        self.tracks.get(i).is_some_and(|t| t.props.aside)
    }
    /// The tracks the user has, be they hidden or not: all but the playlists that
    /// are not showing. Whatever lists, counts or picks tracks goes by these.
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        (0..self.tracks.len()).filter(|&i| !self.is_aside(i))
    }
    /// What a track is called, without the side if it is one of a pair.
    pub fn title(&self, i: usize) -> &str {
        let Some(track) = self.tracks.get(i) else {
            return "";
        };
        let other = track.take.filter(|t| t.side != 0).and_then(|take| {
            let side = 3 - take.side;
            let other = Some(Take { side, ..take });
            self.tracks.iter().find(|t| t.take == other)
        });
        let stem = other.and_then(|other| match track.take.map(|t| t.side) {
            Some(1) => shared(&track.name, &other.name),
            _ => shared(&other.name, &track.name),
        });
        stem.unwrap_or(&track.name)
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
        let mut lanes = Vec::new();
        for (n, t) in self.tracks.iter().enumerate() {
            let own = |t: &Track| t.take.map(|t| (t.group, t.side));
            if n == i || track.take.is_some() && own(t) == own(track) {
                let lane = t.take.map_or(0, |t| t.lane);
                // Takes get their number with the first edit.
                let number = t.props.playlist.or((lane == 0).then_some(0));
                lanes.push(((number.is_none(), number, lane), n));
            }
        }
        lanes.sort_unstable();
        let lanes = lanes.into_iter().map(|l| l.1).collect::<Vec<_>>();
        let titles = lanes.iter().map(|&n| self.title(n));
        let titles = titles.collect::<Vec<_>>();
        // No made-up label may be the real name of another one.
        let mut used = titles.iter().map(|t| t.to_string()).collect();
        let list = lanes.iter().zip(&titles).map(|(&lane, title)| {
            let name = match titles.iter().filter(|t| *t == title).count() {
                1 => title.to_string(),
                _ => free_title(1, (1..).map(|n| format!("{title} ({n})")), &mut used),
            };
            let aside = self.is_aside(lane);
            Playlist { lane, name, aside }
        });
        list.collect()
    }
    /// Whether these tracks, with all that goes along when they are deleted, have
    /// playlists that are not showing. `members` are those of folders.
    pub fn have_aside(&self, tracks: &BTreeSet<usize>, members: bool) -> bool {
        let gone = self.deleted(tracks, members);
        gone.is_ok_and(|all| all.iter().any(|&i| self.is_aside(i)))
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
    pub(super) fn lane_sides(&self, group: u32, lane: u32) -> Vec<usize> {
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
    pub(super) fn last_playlist(&self, i: usize) -> Option<u32> {
        let lanes = self.playlists(i).into_iter();
        let numbers = lanes.map(|l| self.tracks[l.lane].props.playlist);
        numbers.max().flatten()
    }
    fn number_lane(&mut self, take: Take, number: u32) {
        for n in self.lane_sides(take.group, take.lane) {
            self.tracks[n].props.playlist = Some(number);
        }
    }
    /// Makes a track the main lane of a group, if it is none yet.
    pub(super) fn lead_takes(&mut self, i: usize) -> Result<Take> {
        let track = self.tracks.get(i).ok_or("unknown track")?;
        if track.kind() != Kind::Audio || track.props.aside {
            return Err(format!("{} is not an audio track", track.name).into());
        }
        if track.take.is_some_and(|t| t.lane != 0) {
            let name = self.title(i);
            return Err(format!("{name} is a take. Its playlists are on the main track.").into());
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
        Ok(take)
    }
    /// The same, and the lane gets its number.
    pub(super) fn enroll_main(&mut self, i: usize) -> Result<Take> {
        let take = self.lead_takes(i)?;
        if self.tracks[i].props.playlist.is_none() {
            // A track can be called "Kick.02" already.
            let first = parts(self.title(i)).1.unwrap_or(0);
            self.number_lane(take, first);
        }
        Ok(take)
    }
    /// The same, and every other lane that has none gets its number too.
    fn enroll(&mut self, i: usize) -> Result<Take> {
        let take = self.enroll_main(i)?;
        let mut last = self.last_playlist(i).unwrap_or(0);
        for lane in self.playlists(i).into_iter().map(|l| l.lane) {
            let track = &self.tracks[lane];
            if let (None, Some(take)) = (track.props.playlist, track.take) {
                last = last.checked_add(1).ok_or("playlist number limit")?;
                self.number_lane(take, last);
            }
        }
        Ok(take)
    }
    /// Every title that a new playlist cannot have.
    pub(super) fn titles(&self) -> BTreeSet<String> {
        let mut out = self.names();
        out.extend((0..self.tracks.len()).map(|i| self.title(i).to_owned()));
        out
    }
    /// Gives audio tracks other names, which are new or trade places. What listens
    /// to a track goes on doing so.
    fn give_names(&mut self, names: BTreeMap<usize, String>) {
        let old = |i: &usize| self.tracks[*i].name.clone();
        // Nothing listens to a playlist aside.
        let rows = names.iter().filter(|(i, _)| !self.is_aside(**i));
        let keys = rows.map(|(i, name)| (old(i), name.clone()));
        let keys = keys.collect::<BTreeMap<_, _>>();
        let inserts = self.tracks.iter_mut().flat_map(|t| &mut t.inserts);
        for key in inserts.filter_map(|i| i.key.as_mut()) {
            if let Some(name) = keys.get(key) {
                key.clone_from(name);
            }
        }
        self.carry_names(&keys);
        for (i, name) in names {
            self.tracks[i].name = name;
        }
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
            (track.props.aside, track.props.playlist) = (true, Some(number));
            to.anchors.push(anchor);
            self.tracks.push(track);
        }
        Ok(lane)
    }
    /// Puts new lanes in their places and gives up what holds clips together
    /// that do not play together any more.
    fn settle_playlists(&mut self, count: usize, added: Added) -> Result<()> {
        self.part_playlists(&added.left)?;
        if !added.anchors.is_empty() {
            self.weave(count, &added.anchors);
        }
        takes::validate(&self.tracks)?;
        self.check_tracks()
    }
    /// Clip groups go on without the clips that went aside, and those without them.
    /// All other groups stay what they are, also those that can be restored.
    fn part_playlists(&mut self, left: &BTreeSet<usize>) -> Result<()> {
        let ids = |doc: &Self, side: bool| {
            let all = doc.tracks.iter().enumerate();
            let all = all.filter(|(i, _)| left.contains(i) == side);
            let clips = all.flat_map(|(_, t)| &t.clips);
            let groups = clips.flat_map(|c| c.props.groups.iter().chain(&c.props.ungrouped));
            let ids = groups.flat_map(|g| [Some(g.id), g.cut_from.map(|o| o.id)]);
            ids.flatten().collect::<BTreeSet<_>>()
        };
        let mut numbers = groups::Numbers::new(self);
        let mut new = BTreeMap::new();
        for id in ids(self, true).intersection(&ids(self, false)) {
            new.insert(*id, numbers.take()?);
        }
        for &i in left {
            for clip in &mut self.tracks[i].clips {
                let props = &mut clip.props;
                for group in props.groups.iter_mut().chain(&mut props.ungrouped) {
                    let from = group.cut_from.iter_mut().map(|o| &mut o.id);
                    for id in from.chain([&mut group.id]) {
                        *id = *new.get(id).unwrap_or(id);
                    }
                }
            }
        }
        Ok(())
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
        let taken = self.titles();
        let mut number = last.flatten().unwrap_or_default();
        loop {
            number = number.checked_add(1).ok_or("playlist number limit")?;
            let made = |i: usize| (self.sides(i).len(), self.made_title(i, number));
            let free = |&i: &usize| {
                let (sides, name) = made(i);
                !claims(sides, &name).iter().any(|n| taken.contains(n))
            };
            if !tracks.iter().all(free) {
                continue;
            }
            // Two tracks can still make up the same name.
            let mut taken = taken;
            let names = tracks
                .iter()
                .map(|&i| self.free_title(i, number, &mut taken));
            return Ok((number, names.collect()));
        }
    }
    /// What a playlist of this track with this number is called.
    fn made_title(&self, i: usize, number: u32) -> String {
        numbered(parts(self.title(i)).0, number)
    }
    /// The same, or one close to it that is free.
    fn free_title(&self, i: usize, number: u32, taken: &mut BTreeSet<String>) -> String {
        let name = self.made_title(i, number);
        let whole = numbered(self.title(i), number.max(1));
        let more = (2..).map(|n| format!("{name} {n}"));
        let all = [name.clone(), whole].into_iter().chain(more);
        free_title(self.sides(i).len(), all, taken)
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
        takes::validate(&self.tracks)?;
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
                    names[at] = name.trim().to_owned();
                }
                // All names are looked at before any track gets one. The old ones
                // stay in use, by what goes aside.
                let mut taken = doc.titles();
                for (&i, name) in peers.iter().zip(&names) {
                    let own = claims(doc.sides(i).len(), name);
                    if name.is_empty() {
                        return Err("type a name for the playlist".into());
                    }
                    if own.iter().any(|n| taken.contains(n)) {
                        return Err(format!("the name {name} is taken").into());
                    }
                    taken.extend(own);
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
        let was = self.tracks[i].props.playlist.unwrap_or(0);
        let names = sided(main.len(), name);
        self.give_names(main.iter().copied().zip(names).collect());
        let lane = self.add_aside(take, &old, was, added)?;
        for (&to, &from) in self.lane_sides(take.group, lane).iter().zip(&main) {
            self.tracks[to].clips = match copy {
                true => self.tracks[from].clips.clone(),
                false => std::mem::take(&mut self.tracks[from].clips),
            };
            self.tracks[to].props.clips_home = match copy {
                true => self.tracks[from].props.clips_home.clone(),
                false => self.tracks[from].props.clips_home.take(),
            };
            self.tracks[from].props.playlist = Some(number);
            added.left.insert(to);
        }
        Ok(())
    }
    /// Show the playlist in this lane on its track. Tracks in an edit group with
    /// that show theirs of the same number, or get an empty one.
    pub fn choose_playlist(&mut self, track: usize, lane: usize) -> Result<()> {
        takes::validate(&self.tracks)?;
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
        takes::validate(&self.tracks)?;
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
        let number = number.ok_or("choose a playlist")?;
        let own = self.tracks[lane].take.ok_or("choose a playlist")?;
        for i in peers {
            let take = self.enroll(i)?;
            let to = if take.group == own.group {
                own.lane
            } else if self.tracks[i].props.playlist == Some(number) {
                continue;
            } else {
                let lanes = self.playlists(i).into_iter().map(|l| l.lane);
                let mut same = lanes.filter(|&n| self.tracks[n].props.playlist == Some(number));
                match same.next().and_then(|n| self.tracks[n].take) {
                    Some(take) => take.lane,
                    None => {
                        let name = self.free_title(i, number, &mut self.titles());
                        let names = sided(self.sides(i).len(), &name);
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
        let (main, other) = (self.lane_sides(group, 0), self.lane_sides(group, lane));
        if main.len() != other.len() {
            return Err("this playlist does not fit the track".into());
        }
        let pairs = main.into_iter().zip(other).collect::<Vec<_>>();
        let mut names = BTreeMap::new();
        for &(a, b) in &pairs {
            // A frozen track would play on what is in its file.
            for i in [a, b] {
                self.tracks[i].thawed()?;
            }
            names.insert(a, self.tracks[b].name.clone());
            names.insert(b, self.tracks[a].name.clone());
        }
        self.give_names(names);
        for (a, b) in pairs {
            let [a, b] = self.tracks.get_disjoint_mut([a, b])?;
            std::mem::swap(&mut a.clips, &mut b.clips);
            std::mem::swap(&mut a.props.clips_home, &mut b.props.clips_home);
            std::mem::swap(&mut a.props.playlist, &mut b.props.playlist);
        }
        added.left.extend(self.lane_sides(group, lane));
        Ok(())
    }
    /// Remove playlists that are not showing from the track that has them. No file is
    /// touched.
    pub fn delete_playlists(&mut self, track: usize, lanes: &BTreeSet<usize>) -> Result<()> {
        takes::validate(&self.tracks)?;
        let own = self.playlists(track).into_iter();
        let own = own.map(|l| l.lane).collect::<BTreeSet<_>>();
        self.staged(|doc| {
            let before = doc.clone();
            let mut gone = BTreeSet::new();
            for &i in lanes {
                if !own.contains(&i) {
                    return Err("this playlist is not on the track".into());
                }
                gone.extend(doc.sides(i));
            }
            if !gone.iter().all(|&i| doc.is_aside(i)) {
                return Err("this playlist is showing on a track".into());
            }
            doc.drop_lanes(&gone)?;
            doc.check_less(&before)
        })
    }
    fn drop_lanes(&mut self, gone: &BTreeSet<usize>) -> Result<()> {
        // One of them may hold the only identity of a file that stays.
        let known = assets::listed(self)?;
        let left = gone
            .iter()
            .filter_map(|&i| Some(self.tracks[i].take?.group));
        let left = left.collect::<BTreeSet<_>>();
        let mut n = 0;
        self.tracks.retain(|_| {
            n += 1;
            !gone.contains(&(n - 1))
        });
        for (media, sha256) in assets::references(self) {
            sha256.clone_from(&known[media]);
        }
        self.settle_takes(&left);
        Ok(())
    }
    /// Lanes of these take groups are gone. A track with only one playlist left is
    /// one like all others, whose name alone says how others are numbered.
    pub(super) fn settle_takes(&mut self, groups: &BTreeSet<u32>) {
        for &group in groups {
            let own = |t: &&mut Track| t.take.is_some_and(|t| t.group == group);
            let mut lanes = self.tracks.iter_mut().filter(own).collect::<Vec<_>>();
            if lanes.iter().any(|t| t.take.is_some_and(|t| t.lane != 0)) {
                continue;
            }
            for track in &mut lanes {
                (track.props.chosen, track.props.playlist) = (false, None);
                track.take = track.take.filter(|t| t.side != 0);
            }
        }
    }
    /// The session with only the playlists that show, and what is missing then: the
    /// place of each track, and its name with that of the playlist.
    pub fn without_playlists(&self) -> Result<(Cow<'_, Self>, Vec<Aside>)> {
        // An export names half a pair among what it cannot take. Only playlists have
        // to be whole here.
        validate(&self.tracks)?;
        let gone = (0..self.tracks.len()).filter(|&i| self.is_aside(i));
        let gone = gone.collect::<BTreeSet<_>>();
        if gone.is_empty() {
            return Ok((Cow::Borrowed(self), vec![]));
        }
        let mut names = Vec::new();
        for i in self.rows() {
            // Both sides of a pair have the same.
            if self.head(i) == i {
                let own = self.playlists(i).into_iter().filter(|l| l.aside);
                names.extend(own.map(|l| (i, [self.title(i).to_owned(), l.name])));
            }
        }
        let sides = gone.iter().filter(|&&i| self.head(i) == i).count();
        if names.len() != sides {
            return Err("some playlists belong to no track".into());
        }
        let mut out = self.clone();
        out.drop_lanes(&gone)?;
        Ok((Cow::Owned(out), names))
    }
    /// Edit the time of the whole session, which playlists aside follow as well. The
    /// edit moves no tracks.
    pub(super) fn on_all_lanes(
        &mut self,
        edit: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let aside = self
            .tracks
            .iter()
            .map(|t| t.props.aside)
            .collect::<Vec<_>>();
        self.tracks.iter_mut().for_each(|t| t.props.aside = false);
        let done = edit(self);
        for (track, aside) in self.tracks.iter_mut().zip(aside) {
            track.props.aside = aside;
        }
        done
    }
    /// Commands that go through all tracks can have written something into a
    /// playlist aside that belongs to the track alone.
    pub(super) fn tidy_playlists(&mut self) {
        for track in self.tracks.iter_mut().filter(|t| t.props.aside) {
            (track.gain, track.balance, track.mute) = (1., 0., false);
            (track.pan, track.props.chosen) = (None, false);
            track.props.automation = Default::default();
        }
    }
}
