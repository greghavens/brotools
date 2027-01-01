//! Which tracks are heard while others are soloed. Never saved or undone.
use super::*;
use brotools_engine::{Attribute, Kind, Listen, Mixer, SoloMode, Track};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    Toggle,
    Hold(bool),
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
    pub momentary: bool,
    temporary: BTreeSet<usize>,
    /// What the session has.
    mode: SoloMode,
    /// What plays into the AFL/PFL path while that is on.
    ear: BTreeSet<usize>,
    /// Its level is on show.
    pub fader: bool,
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
        let silent = matches!(track.kind(), Kind::Folder | Kind::Vca | Kind::Master);
        self.any()
            && self.mode == SoloMode::Sip
            && !silent
            && !self.reach.contains(&i)
            && !self.safe(i, track)
    }
    pub fn press(&mut self, doc: &Session, i: usize, how: Press) {
        self.press_with(doc, i, how, false);
    }
    pub fn press_with(&mut self, doc: &Session, i: usize, how: Press, isolated: bool) {
        let Some(track) = doc.tracks.get(i).filter(|t| !t.is_master()) else {
            return;
        };
        // Both sides of a linked pair are one track to the ear, and mix groups
        // can share their solos.
        let mut both = doc.linked([i]);
        both.insert(i);
        let all = if isolated {
            both.clone()
        } else {
            doc.followers(i, Attribute::Solo)
        };
        let on = self.has(i);
        match how {
            // With a path of their own solos hide nobody.
            Press::Safe if self.mode != SoloMode::Sip => self.fader = true,
            Press::Safe => {
                let safe = !self.safe(i, track);
                self.safe.extend(both.into_iter().map(|n| (n, safe)));
            }
            Press::Hold(every) => {
                let targets = if every { doc.rows().collect() } else { all };
                self.temporary.extend(targets.difference(&self.on).copied());
                self.on.extend(targets);
            }
            Press::Every if on => self.clear(),
            Press::Every => self.on = doc.rows().collect(),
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
        let mode = doc.grouping.listen.mode();
        if mode == SoloMode::Pfl && self.mode != mode {
            // Ahead of the faders all of them together could be far too loud.
            self.on.clear();
        }
        self.temporary.retain(|i| self.on.contains(i));
        self.mode = mode;
        // A Master Fader has no solo, and what it plays is all of its path.
        let plays = |i: &usize| doc.tracks.get(*i).is_none_or(|t| !t.is_master());
        self.on.retain(plays);
        self.reach = self.on.iter().flat_map(|&i| doc.solo_reach(i)).collect();
        // Folders and masters stand for their members. A bus has these in it already.
        let own = |&i: &usize| match doc.tracks.get(i).map(Track::kind) {
            Some(Kind::Folder | Kind::Vca) => doc.solo_reach(i),
            _ => BTreeSet::from([i]),
        };
        self.ear = self.on.iter().flat_map(own).filter(plays).collect();
    }
    pub fn is_listened(&self, i: usize) -> bool {
        self.ear.contains(&i)
    }
    /// The same for what plays.
    pub fn listen(&self, doc: &Session, mixer: &Mixer) {
        mixer.listen(&doc.grouping.listen, self.any(), |i| self.is_listened(i));
    }
    pub fn release(&mut self, doc: &Session) -> bool {
        if self.temporary.is_empty() {
            return false;
        }
        self.on.retain(|i| !self.temporary.contains(i));
        self.temporary.clear();
        self.update(doc);
        true
    }
    pub fn clear(&mut self) {
        self.temporary.clear();
        self.on.clear();
        self.reach.clear();
        self.ear.clear();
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
        self.temporary = self.temporary.iter().filter_map(|&i| place(i)).collect();
        self.on = self.on.iter().filter_map(|&i| place(i)).collect();
        let safe = std::mem::take(&mut self.safe).into_iter();
        self.safe = safe.filter_map(|(i, on)| Some((place(i)?, on))).collect();
        self.update(after);
    }
    /// Where each track of one session went in the next. Their marks tell. In
    /// a session from elsewhere one block of tracks added or taken off is
    /// found by its unchanged neighbours, and otherwise names have to do.
    pub fn places(before: &Session, after: &Session) -> Vec<Option<usize>> {
        if let Some(places) = after.places_since(before) {
            return places;
        }
        // Adding an instrument changes the MIDI format, never the events.
        let notes = |t: &Track| t.midi.as_ref().map(|m| m.events.clone());
        let kind = |t: &Track| (t.routing.auxiliary, t.midi.is_some());
        let alike = |(a, b): (&Track, &Track)| {
            let same = (&a.name, &a.clips, notes(a)) == (&b.name, &b.clips, notes(b));
            same && kind(a) == kind(b) && a.origin == b.origin
        };
        let (old, count) = (before.tracks.len(), after.tracks.len());
        let fewest = old.min(count);
        let pairs = before.tracks.iter().zip(&after.tracks);
        let head = pairs.take_while(|&p| alike(p)).count();
        let pairs = before.tracks.iter().rev().zip(after.tracks.iter().rev());
        let tail = pairs.take(fewest - head).take_while(|&p| alike(p)).count();
        let block = head + tail == fewest;
        // Loop takes change a track and add lanes at the end in one step.
        let named = |(a, b): (&Track, &Track)| a.name == b.name && kind(a) == kind(b);
        let ends = before.tracks.iter().zip(&after.tracks).all(named);
        let place = |i: usize| {
            let track = before.tracks.get(i)?;
            let is = |t: &Track| t.name == track.name && kind(t) == kind(track);
            let one = |d: &Session| {
                let mut all = (0..d.tracks.len()).filter(|&n| is(&d.tracks[n]));
                all.next().filter(|_| all.next().is_none())
            };
            let same = after.tracks.get(i).is_some_and(is);
            if same && before.tracks.len() == count {
                return Some(i);
            }
            if block && i < head {
                return Some(i);
            }
            if block {
                return (i >= old - tail).then(|| i + count - old);
            }
            if ends {
                return (i < count).then_some(i);
            }
            one(before).and_then(|_| one(after))
        };
        (0..before.tracks.len()).map(place).collect()
    }
    pub fn choices(&mut self, ui: &mut egui::Ui) {
        let mut choice = (self.alone, self.momentary);
        skin::radio_value(ui, &mut choice, (false, false), "Latch");
        skin::radio_value(
            ui,
            &mut choice,
            (true, false),
            "X-OR (Cancels Previous Solos)",
        );
        skin::radio_value(ui, &mut choice, (false, true), "Momentary");
        (self.alone, self.momentary) = choice;
    }
}

impl Studio {
    pub(super) fn poll_solo(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| !i.focused || !i.pointer.primary_down())
            && let Some(doc) = self.doc.as_ref()
            && self.solo.release(doc)
        {
            self.mix();
        }
    }
    /// The modes of the Solo button. Only the first one works without a path.
    pub(super) fn solo_modes(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.doc else { return };
        let listen = &doc.grouping.listen;
        let (old, there) = (listen.mode(), listen.path.is_some());
        let mut mode = old;
        skin::radio_value(ui, &mut mode, SoloMode::Sip, "SIP (Solo In Place)");
        for (own, name) in [
            (SoloMode::Afl, "AFL (After Fader Listen)"),
            (SoloMode::Pfl, "PFL (Pre Fader Listen)"),
        ] {
            let press = skin::Radio::new(mode == own, name);
            let press = ui.add_enabled(there, press);
            let none = "Choose an AFL/PFL path on the Output page of the I/O Setup";
            if press.on_disabled_hover_text(none).clicked() {
                mode = own;
            }
        }
        if mode != old {
            self.set_listen(|listen| listen.mode = mode);
        }
    }
    fn set_listen(&mut self, change: impl FnOnce(&mut Listen)) {
        let Some(doc) = &mut self.doc else { return };
        change(&mut doc.grouping.listen);
        self.solo.update(doc);
        self.recovery.changed();
        self.mix();
    }
    /// The level of the AFL/PFL path, for the mode that is on.
    pub(super) fn solo_fader(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc.as_ref().filter(|_| self.solo.fader) else {
            self.solo.fader = false;
            return;
        };
        let mut listen = doc.grouping.listen.clone();
        let mode = listen.mode();
        let name = match mode {
            SoloMode::Sip => return self.solo.fader = false,
            SoloMode::Afl => "AFL Path Level",
            SoloMode::Pfl => "PFL Path Level",
        };
        let level = listen.level_mut(mode);
        let old = *level;
        let shown = egui::Modal::new("solo level".into()).show(ctx, |ui| {
            ui.heading(name);
            let slider = egui::Slider::new(level, Listen::LEAST..=Listen::MOST);
            let text = |x: f64, _| match x <= f64::from(Listen::LEAST) {
                true => "-inf dB".to_owned(),
                false => format!("{:+.1} dB", x / 10.),
            };
            let read = |text: &str| {
                let text = text.trim().trim_end_matches("dB");
                Some(text.trim().parse::<f64>().ok()? * 10.)
            };
            ui.add(slider.custom_formatter(text).custom_parser(read));
            if ui.button("0 dB").clicked() {
                *level = 0;
            }
        });
        let new = *level;
        if new != old {
            self.set_listen(|listen| *listen.level_mut(mode) = new);
        }
        if shown.should_close() {
            self.solo.fader = false;
        }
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
        doc.mark_tracks();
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
    fn releasing_a_hold_keeps_other_solos_after_reordering() {
        let doc = doc();
        let mut solo = Solo::default();
        solo.press(&doc, 0, Press::Toggle);
        solo.press(&doc, 1, Press::Hold(false));
        assert_eq!(heard(&solo, &doc), [0, 1, 3]);
        let mut after = doc.clone();
        after.tracks.swap(0, 1);
        solo.follow(&doc, &after);
        assert!(solo.release(&after));
        assert_eq!(heard(&solo, &after), [1, 3]);
        solo.press(&after, 0, Press::Hold(true));
        assert_eq!(heard(&solo, &after), [0, 1, 2, 3]);
        assert!(solo.release(&after));
        assert_eq!(heard(&solo, &after), [1, 3]);
        assert!(!solo.release(&after));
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
