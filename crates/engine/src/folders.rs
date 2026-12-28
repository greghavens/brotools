//! Folder tracks, and the order of tracks. Members name their folder, so the
//! tree survives any reordering, and `arrange` puts them below it.
use super::*;
use std::collections::BTreeSet;

impl Session {
    pub(super) fn parent(&self, i: usize) -> Option<usize> {
        let id = self.tracks[i].props.within?;
        let mut all = self.tracks.iter();
        all.position(|t| t.props.folder.is_some_and(|f| f.id == id))
    }
    /// Folders around a track, the closest first. None if they form a ring.
    pub(super) fn folder_chain(&self, i: usize) -> Option<Vec<usize>> {
        let mut out = Vec::new();
        let mut at = i;
        while let Some(up) = self.parent(at) {
            if up == i || out.contains(&up) {
                return None;
            }
            out.push(up);
            at = up;
        }
        Some(out)
    }
    /// The track and every folder around it.
    pub(super) fn with_folders(&self, i: usize) -> impl Iterator<Item = &Track> {
        let chain = self.folder_chain(i).unwrap_or_default();
        std::iter::once(i).chain(chain).map(|i| &self.tracks[i])
    }
    /// Everything inside a folder, at any depth.
    pub fn members(&self, folder: usize) -> BTreeSet<usize> {
        let is_folder = |i: usize| self.tracks.get(i).is_some_and(|t| t.props.folder.is_some());
        if !is_folder(folder) {
            return BTreeSet::new();
        }
        let inside = |i: &usize| {
            let chain = self.folder_chain(*i);
            chain.is_some_and(|c| c.contains(&folder))
        };
        (0..self.tracks.len()).filter(inside).collect()
    }
    /// How many folders a track is in, for indentation.
    pub fn depth(&self, i: usize) -> usize {
        self.folder_chain(i).map_or(0, |c| c.len())
    }
    /// A folder around this track is closed.
    pub fn is_folded(&self, i: usize) -> bool {
        let closed = |t: &Track| t.props.folder.is_some_and(|f| f.closed);
        self.with_folders(i).skip(1).any(closed)
    }
    pub(super) fn free_folder(&self) -> Result<u32> {
        let ids = self.tracks.iter().filter_map(|t| t.props.folder);
        let top = ids.map(|f| f.id).max().unwrap_or_default();
        Ok(top.checked_add(1).ok_or("folder limit")?)
    }
    /// Put members directly below their folders and change no other order.
    /// Returns the new place of every track.
    pub(super) fn arrange(&mut self) -> Vec<usize> {
        let count = self.tracks.len();
        let mut below = BTreeMap::<Option<usize>, Vec<usize>>::new();
        for i in 0..count {
            below.entry(self.parent(i)).or_default().push(i);
        }
        let mut order = Vec::with_capacity(count);
        let mut open = below.remove(&None).unwrap_or_default();
        open.reverse();
        while let Some(i) = open.pop() {
            order.push(i);
            let inside = below.remove(&Some(i)).unwrap_or_default();
            open.extend(inside.into_iter().rev());
        }
        // Rings are refused by the check that follows. Lose nothing here.
        order.extend(below.into_values().flatten());
        let mut places = vec![0; count];
        for (new, &old) in order.iter().enumerate() {
            places[old] = new;
        }
        self.reorder(&order);
        places
    }

    fn reorder(&mut self, order: &[usize]) {
        let old = std::mem::take(&mut self.tracks).into_iter();
        let mut old = old.map(Some).collect::<Vec<_>>();
        self.tracks = order.iter().filter_map(|&i| old[i].take()).collect();
    }
    /// Move the tracks from `count` on behind the ones they belong next to.
    /// Returns where they are.
    pub(super) fn weave(&mut self, count: usize, anchors: &[usize]) -> BTreeSet<usize> {
        let mut order = Vec::with_capacity(self.tracks.len());
        let mut new = Vec::new();
        for i in 0..count {
            order.push(i);
            for (n, _) in anchors.iter().enumerate().filter(|(_, a)| **a == i) {
                new.push(order.len());
                order.push(count + n);
            }
        }
        self.reorder(&order);
        let places = self.arrange();
        new.into_iter().map(|i| places[i]).collect()
    }

    /// Add an empty folder ahead of this place. Returns where it is.
    pub fn add_folder(&mut self, name: &str, at: usize, routing: bool) -> Result<usize> {
        self.staged(|doc| {
            let mut track = Track::blank(name);
            track.routing.auxiliary = routing;
            track.props.folder = Some(Folder {
                id: doc.free_folder()?,
                closed: false,
            });
            doc.add_track(track, at)
        })
    }
    /// Add a master that controls nothing yet. Returns where it is.
    pub fn add_vca(&mut self, name: &str, at: usize) -> Result<usize> {
        self.staged(|doc| {
            let mut track = Track::blank(name);
            track.props.vca = Some(Vca::default());
            doc.add_track(track, at)
        })
    }
    fn add_track(&mut self, track: Track, at: usize) -> Result<usize> {
        self.check_name(&track)?;
        let at = at.min(self.tracks.len());
        self.tracks.insert(at, track);
        let places = self.arrange();
        self.check_tracks()?;
        Ok(places[at])
    }
    /// Buses and keys are found by name.
    fn check_name(&self, track: &Track) -> Result<()> {
        let name = track.name.trim();
        if name.is_empty() || name != track.name {
            return Err("type a track name".into());
        }
        let used = |t: &Track| {
            let sends = t.routing.sends.iter().map(|s| &s.bus);
            let keys = t.inserts.iter().filter_map(|i| i.key.as_ref());
            let mut uses = t.routing.output.iter().chain(sends).chain(keys);
            uses.any(|n| n == name)
        };
        let taken = self.tracks.iter().any(|t| t.name == name)
            && (track.routing.auxiliary || self.tracks.iter().any(used));
        if taken || track.routing.auxiliary && name.eq_ignore_ascii_case("master") {
            return Err(format!("the name {name} is taken").into());
        }
        Ok(())
    }
    /// Move tracks ahead of this place in the current order, into a folder or
    /// to the top level. Folders bring their members. Returns their new places.
    pub fn move_tracks(
        &mut self,
        tracks: &BTreeSet<usize>,
        to: usize,
        into: Option<usize>,
    ) -> Result<BTreeSet<usize>> {
        self.staged(|doc| {
            // Takes share the place of their main lane.
            let mut chosen = doc.strips(tracks)?;
            for i in chosen.clone() {
                if let Some(take) = doc.tracks[i].take {
                    let all = doc.tracks.iter().enumerate();
                    let lanes = all.filter(|(_, t)| t.take.is_some_and(|t| t.group == take.group));
                    chosen.extend(lanes.map(|l| l.0));
                }
            }
            let folder = match into {
                Some(i) => {
                    let track = doc.tracks.get(i).ok_or("unknown folder")?;
                    let folder = track.props.folder.ok_or("choose a folder")?;
                    let chain = doc.folder_chain(i).unwrap_or_default();
                    if chosen.contains(&i) || chain.iter().any(|f| chosen.contains(f)) {
                        return Err(format!("{} cannot go into itself", track.name).into());
                    }
                    Some(folder.id)
                }
                None => None,
            };
            let mut moved = chosen.clone();
            for &i in &chosen {
                let chain = doc.folder_chain(i).unwrap_or_default();
                if !chain.iter().any(|f| chosen.contains(f)) {
                    doc.tracks[i].props.within = folder;
                }
            }
            for &i in &chosen {
                moved.extend(doc.members(i));
            }
            let (mut order, mut rest) = (Vec::new(), Vec::new());
            for i in 0..doc.tracks.len() {
                if !moved.contains(&i) {
                    let row = if i < to { &mut order } else { &mut rest };
                    row.push(i);
                }
            }
            let head = order.len();
            order.extend(&moved);
            order.extend(rest);
            let tempo = midi::Score::compile(doc)?.tempos();
            doc.reorder(&order);
            let places = doc.arrange();
            doc.check_tracks()?;
            if midi::Score::compile(doc)?.tempos() != tempo {
                return Err(
                    "these MIDI tracks disagree on the tempo, so they keep their order".into(),
                );
            }
            let new = (head..head + moved.len()).zip(&moved);
            let new = new.filter(|(_, old)| chosen.contains(old));
            Ok(new.map(|(i, _)| places[i]).collect())
        })
    }
    /// Move tracks into a folder made for them, where the first of them was.
    /// With `route` they play through it. Returns where the folder is.
    pub fn move_to_new_folder(
        &mut self,
        tracks: &BTreeSet<usize>,
        name: &str,
        routing: bool,
        route: bool,
    ) -> Result<usize> {
        self.staged(|doc| {
            let first = *doc.strips(tracks)?.first().ok_or("select a track first")?;
            let mut track = Track::blank(name);
            track.routing.auxiliary = routing;
            let known = Some(Folder {
                id: doc.free_folder()?,
                closed: false,
            });
            track.props.folder = known;
            track.props.within = doc.tracks[first].props.within;
            doc.check_name(&track)?;
            doc.tracks.insert(first, track);
            let shifted = tracks.iter().map(|&i| if i >= first { i + 1 } else { i });
            let shifted = shifted.collect::<BTreeSet<_>>();
            let new = doc.move_tracks(&shifted, first + 1, Some(first))?;
            let mut all = doc.tracks.iter();
            let at = all.position(|t| t.props.folder.is_some() && t.props.folder == known);
            let at = at.ok_or("folder missing")?;
            if routing && route {
                for i in new {
                    let sound = !doc.tracks[i].is_control();
                    if sound && doc.parent(i) == Some(at) {
                        doc.tracks[i].routing.output = Some(name.into());
                    }
                }
                routing::Graph::compile(&doc.heard()?.tracks, false, doc.sample_rate)?;
            }
            Ok(at)
        })
    }
    pub fn convert_to_folder(&mut self, track: usize) -> Result<()> {
        let id = self.free_folder()?;
        let track = self.tracks.get_mut(track).ok_or("unknown track")?;
        if track.kind() != Kind::Auxiliary {
            return Err("choose an auxiliary track".into());
        }
        track.props.folder = Some(Folder { id, closed: false });
        Ok(())
    }
    pub fn open_folders(&mut self, tracks: &BTreeSet<usize>, open: bool) -> Result<()> {
        if tracks.iter().any(|&i| i >= self.tracks.len()) {
            return Err("unknown track".into());
        }
        for &i in tracks {
            if let Some(folder) = &mut self.tracks[i].props.folder {
                folder.closed = !open;
            }
        }
        Ok(())
    }
}
