//! Which tracks are heard while others are soloed. Never saved or undone.
use super::*;
use brotools_engine::{Attribute, Kind, Track};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    Toggle,
    /// Keep the track audible, or stop doing so.
    Safe,
    Every,
}
#[derive(Clone, Default)]
pub(super) struct Solo {
    on: BTreeSet<usize>,
    /// Those, and what is in soloed folders or follows a soloed VCA master.
    reach: BTreeSet<usize>,
    /// Tracks set apart from the way their kind starts out.
    safe: BTreeMap<usize, bool>,
    /// A new solo cancels the ones before it.
    pub alone: bool,
}
impl Solo {
    pub fn any(&self) -> bool {
        !self.on.is_empty()
    }
    pub fn has(&self, i: usize) -> bool {
        self.on.contains(&i)
    }
    /// Submixes and effect returns stay audible unless told otherwise.
    pub fn safe(&self, i: usize, track: &Track) -> bool {
        let own = self.safe.get(&i).copied();
        own.unwrap_or(track.routing.auxiliary)
    }
    /// Another track's solo keeps this one quiet.
    pub fn hides(&self, i: usize, track: &Track) -> bool {
        // Folders and masters have no sound that could be kept quiet.
        let silent = matches!(track.kind(), Kind::Folder | Kind::Vca);
        self.any() && !silent && !self.reach.contains(&i) && !self.safe(i, track)
    }
    pub fn press(&mut self, doc: &Session, i: usize, how: Press) {
        let Some(track) = doc.tracks.get(i) else {
            return;
        };
        // Both sides of a linked pair are one track to the ear, and mix groups
        // can share their solos.
        let mut both = doc.linked([i]);
        both.insert(i);
        let all = doc.followers(i, Attribute::Solo);
        let on = self.has(i);
        match how {
            Press::Safe => {
                let safe = !self.safe(i, track);
                self.safe.extend(both.into_iter().map(|n| (n, safe)));
            }
            Press::Every if on => self.on.clear(),
            Press::Every => self.on = (0..doc.tracks.len()).collect(),
            Press::Toggle if on => self.on.retain(|n| !all.contains(n)),
            Press::Toggle => {
                if self.alone {
                    self.on.clear();
                }
                self.on.extend(all);
            }
        }
        self.update(doc);
    }
    /// Folders or groups have changed.
    pub fn update(&mut self, doc: &Session) {
        self.reach = self.on.iter().flat_map(|&i| doc.solo_reach(i)).collect();
    }
    pub fn clear(&mut self) {
        self.on.clear();
        self.reach.clear();
    }
    /// Another session starts afresh, with solos adding up the same way.
    pub fn reset(&mut self) {
        self.clear();
        self.safe.clear();
    }
    /// Follow the tracks of one session to their new places.
    pub fn follow(&mut self, before: &Session, after: &Session) {
        let places = Self::places(before, after);
        let place = |i: usize| places.get(i).copied().flatten();
        self.on = self.on.iter().filter_map(|&i| place(i)).collect();
        let safe = std::mem::take(&mut self.safe).into_iter();
        self.safe = safe.filter_map(|(i, on)| Some((place(i)?, on))).collect();
        self.update(after);
    }
    /// Where each track of one session went in the next. One block of tracks
    /// added or taken off anywhere is found by its unchanged neighbours.
    /// Otherwise names have to tell.
    pub fn places(before: &Session, after: &Session) -> Vec<Option<usize>> {
        // Adding an instrument changes the MIDI format, never the events.
        let notes = |t: &Track| t.midi.as_ref().map(|m| m.events.clone());
        let alike = |(a, b): (&Track, &Track)| {
            (&a.name, &a.clips, notes(a)) == (&b.name, &b.clips, notes(b))
        };
        let (old, count) = (before.tracks.len(), after.tracks.len());
        let fewest = old.min(count);
        let pairs = before.tracks.iter().zip(&after.tracks);
        let head = pairs.take_while(|&p| alike(p)).count();
        let pairs = before.tracks.iter().rev().zip(after.tracks.iter().rev());
        let tail = pairs.take(fewest - head).take_while(|&p| alike(p)).count();
        let block = head + tail == fewest;
        let twins = Self::twins(before, after);
        let place = |i: usize| {
            let name = &before.tracks.get(i)?.name;
            if let Some(place) = twins.get(&i) {
                return *place;
            }
            // Renamed where it is.
            let known = |d: &Session, n: &String| d.tracks.iter().any(|t| t.name == *n);
            let new = after.tracks.get(i).filter(|_| old == count);
            if new.is_some_and(|t| !known(after, name) && !known(before, &t.name)) {
                return Some(i);
            }
            let one = |d: &Session| {
                let mut all = (0..d.tracks.len()).filter(|&n| d.tracks[n].name == *name);
                all.next().filter(|_| all.next().is_none())
            };
            let same = after.tracks.get(i).is_some_and(|t| t.name == *name);
            if same && before.tracks.len() == count {
                return Some(i);
            }
            if block && i < head {
                return Some(i);
            }
            if block {
                return (i >= old - tail).then(|| i + count - old);
            }
            one(before).and_then(|_| one(after))
        };
        (0..before.tracks.len()).map(place).collect()
    }
    /// Where tracks of one name went that changed places among themselves.
    /// Their content tells them apart. Those it cannot tell apart stay where
    /// they are, or are given up if others took that place.
    fn twins(before: &Session, after: &Session) -> BTreeMap<usize, Option<usize>> {
        let mut out = BTreeMap::new();
        if before.tracks.len() != after.tracks.len() {
            return out;
        }
        let named = |d: &Session| {
            let mut all = BTreeMap::<String, Vec<usize>>::new();
            for (i, t) in d.tracks.iter().enumerate() {
                all.entry(t.name.clone()).or_default().push(i);
            }
            all
        };
        let new = named(after);
        for (name, old) in named(before) {
            let Some(new) = new
                .get(&name)
                .filter(|new| old.len() > 1 && new.len() == old.len())
            else {
                continue;
            };
            // Moving a track changes nothing but the folder it is in.
            let same = |i: usize, n: usize| {
                let (a, b) = (&before.tracks[i], &after.tracks[n]);
                a == b || {
                    let mut a = a.clone();
                    a.props.within = b.props.within;
                    a == *b
                }
            };
            let mut free = new.iter().copied().collect::<BTreeSet<_>>();
            let mut rest = Vec::new();
            for &i in &old {
                if free.contains(&i) && same(i, i) {
                    free.remove(&i);
                    out.insert(i, Some(i));
                }
            }
            for &i in old
                .iter()
                .filter(|i| !out.contains_key(i))
                .collect::<Vec<_>>()
            {
                match free.iter().copied().find(|&n| same(i, n)) {
                    Some(n) => {
                        free.remove(&n);
                        out.insert(i, Some(n));
                    }
                    None => rest.push(i),
                }
            }
            let one = rest.len() == 1;
            for i in rest {
                let place = if one { free.first().copied() } else { Some(i) };
                out.insert(i, place.filter(|n| free.contains(n)));
            }
        }
        out
    }
    pub fn choices(&mut self, ui: &mut egui::Ui) {
        ui.radio_value(&mut self.alone, false, "Latch");
        ui.radio_value(&mut self.alone, true, "X-OR (Cancels Previous Solos)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Session {
        let mut studio = Studio::default();
        studio.add_midi(None).unwrap();
        let mut doc = studio.doc.take().unwrap();
        let one = doc.tracks.pop().unwrap();
        for name in ["Kick", "Snare", "Bass"] {
            doc.tracks.push(Track {
                name: name.into(),
                ..one.clone()
            });
        }
        doc.tracks.push(Track::auxiliary("Verb".into()));
        doc
    }
    fn heard(solo: &Solo, doc: &Session) -> Vec<usize> {
        let tracks = doc.tracks.iter().enumerate();
        tracks
            .filter(|(i, t)| !solo.hides(*i, t))
            .map(|t| t.0)
            .collect()
    }
    #[test]
    fn solos_add_up_or_replace_each_other() {
        let doc = doc();
        let mut solo = Solo::default();
        assert_eq!(heard(&solo, &doc), [0, 1, 2, 3]);
        solo.press(&doc, 0, Press::Toggle);
        assert_eq!(heard(&solo, &doc), [0, 3]);
        solo.press(&doc, 2, Press::Toggle);
        assert_eq!(heard(&solo, &doc), [0, 2, 3]);
        solo.press(&doc, 0, Press::Toggle);
        assert_eq!(heard(&solo, &doc), [2, 3]);
        solo.alone = true;
        solo.press(&doc, 1, Press::Toggle);
        assert_eq!(heard(&solo, &doc), [1, 3]);
        solo.press(&doc, 1, Press::Toggle);
        assert!(!solo.any());
    }
    #[test]
    fn safe_tracks_stay_audible_and_returns_start_safe() {
        let doc = doc();
        let mut solo = Solo::default();
        solo.press(&doc, 0, Press::Toggle);
        solo.press(&doc, 1, Press::Safe);
        solo.press(&doc, 3, Press::Safe);
        assert_eq!(heard(&solo, &doc), [0, 1]);
        solo.press(&doc, 3, Press::Toggle);
        assert_eq!(heard(&solo, &doc), [0, 1, 3]);
        solo.press(&doc, 2, Press::Every);
        assert_eq!(heard(&solo, &doc).len(), 4);
        solo.press(&doc, 2, Press::Every);
        assert!(!solo.any());
    }
    #[test]
    fn tracks_of_one_name_keep_their_solos_when_others_come_and_go() {
        let mut before = doc();
        before.tracks[1].name = "Kick".into();
        let mut after = before.clone();
        after.tracks.push(Track::auxiliary("New".into()));
        let mut solo = Solo::default();
        solo.press(&before, 0, Press::Toggle);
        solo.press(&before, 1, Press::Safe);
        solo.follow(&before, &after);
        assert_eq!(heard(&solo, &after), [0, 1, 3, 4]);
        solo.press(&after, 4, Press::Toggle);
        solo.follow(&after, &before);
        assert_eq!(heard(&solo, &before), [0, 1, 3]);
        assert!(!solo.has(4));
    }
    #[test]
    fn tracks_put_between_two_of_one_name_keep_their_solos() {
        let mut before = doc();
        before.tracks[1].name = "Kick".into();
        let mut after = before.clone();
        for name in ["New", "Newer"] {
            after.tracks.insert(1, Track::auxiliary(name.into()));
        }
        let mut solo = Solo::default();
        solo.press(&before, 0, Press::Toggle);
        solo.press(&before, 1, Press::Safe);
        for _ in 0..2 {
            solo.follow(&before, &after);
            assert!(solo.has(0) && solo.safe(3, &after.tracks[3]));
            assert!(!solo.has(1) && !solo.has(3));
            solo.follow(&after, &before);
            assert!(solo.has(0) && solo.safe(1, &before.tracks[1]));
        }
    }
    #[test]
    fn adding_an_instrument_to_single_track_midi_keeps_solos() -> Result<()> {
        let mut before = doc();
        before.tracks[0].midi.as_mut().unwrap().format = 0;
        for (i, name) in ["Notes", "Vox", "Vox"].into_iter().enumerate() {
            before.tracks[i].name = name.into();
            if i > 0 {
                before.tracks[i].midi = None;
            }
        }
        let mut studio = Studio {
            doc: Some(before.clone()),
            path: std::env::temp_dir().join("solo.brotools"),
            ..Default::default()
        };
        studio.solo.press(&before, 1, Press::Toggle);
        studio.solo.press(&before, 2, Press::Safe);
        studio.add_midi(None)?;
        let after = studio.doc.clone().unwrap();
        assert_eq!(after.tracks[0].midi.as_ref().unwrap().format, 1);
        assert_eq!(heard(&studio.solo, &after), [1, 2, 3]);
        studio.run(Action::Undo(false))?;
        assert_eq!(heard(&studio.solo, &before), [1, 2, 3]);
        studio.run(Action::Undo(true))?;
        assert_eq!(heard(&studio.solo, &after), [1, 2, 3]);
        Ok(())
    }
    #[test]
    fn solos_follow_their_tracks() {
        let before = doc();
        let mut after = before.clone();
        after.tracks.remove(0);
        let mut solo = Solo::default();
        solo.press(&before, 0, Press::Toggle);
        solo.press(&before, 2, Press::Toggle);
        solo.press(&before, 1, Press::Safe);
        solo.follow(&before, &after);
        assert_eq!(heard(&solo, &after), [0, 1, 2]);
        assert!(solo.has(1) && !solo.has(0));
    }
}
