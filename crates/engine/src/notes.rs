//! Edits of many notes or controller events at once. Everything else in the
//! track keeps its bytes and its order, and a refused edit changes nothing.
use crate::{
    Result, Session,
    midi::{Event, MidiTrack, NoteEdit, Played, Score, first},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

/// The note to replace, if any, and what takes its place, if anything.
pub type NoteChange = (Option<usize>, Option<NoteEdit>);

/// How a note ends: a note-off, or a note-on without velocity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release {
    pub off: bool,
    pub velocity: u8,
}

/// How a written note was first played.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Past {
    /// As the note it replaces, if it does.
    #[default]
    Own,
    /// As the note it is a copy or a part of.
    Of(Option<Box<Played>>),
}
/// A change, how the new note ends unless that stays, and how it was played.
pub type NoteWrite = (NoteChange, Option<Release>, Past);

/// A stream of values in a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Controller {
    Number(u8),
    PitchBend,
    Pressure,
}
impl Controller {
    pub fn most(self) -> u16 {
        match self {
            Self::PitchBend => 16_383,
            _ => 127,
        }
    }
    /// Where the value rests when nothing was sent.
    pub fn rest(self) -> u16 {
        match self {
            Self::PitchBend => 8_192,
            Self::Number(8 | 10) => 64,
            Self::Number(7) => 100,
            Self::Number(11) => 127,
            _ => 0,
        }
    }
    fn read(event: &Event) -> Option<(Self, u8, u16)> {
        let channel = event.status & 15;
        let value = |i: usize| event.data.get(i).copied().map(u16::from);
        Some(match event.status >> 4 {
            11 => (Self::Number(*event.data.first()?), channel, value(1)?),
            13 => (Self::Pressure, channel, value(0)?),
            14 => (Self::PitchBend, channel, value(1)? << 7 | value(0)?),
            _ => return None,
        })
    }
    fn write(self, channel: u8, tick: u64, value: u16) -> Event {
        let (status, data) = match self {
            Self::Number(n) => (0xb0, vec![n, value as u8]),
            Self::Pressure => (0xd0, vec![value as u8]),
            Self::PitchBend => (0xe0, vec![(value & 127) as u8, (value >> 7) as u8]),
        };
        Event {
            tick,
            status: status | channel,
            meta: None,
            data,
            was: None,
        }
    }
}

impl MidiTrack {
    /// Every controller the track holds, with its channel.
    pub fn controllers(&self) -> Vec<(Controller, u8)> {
        let all = self.events.iter().filter_map(Controller::read);
        let mut all: Vec<_> = all.map(|(kind, channel, _)| (kind, channel)).collect();
        all.sort_unstable();
        all.dedup();
        all
    }
    /// Ticks and values of one controller, in order.
    pub fn values(&self, kind: Controller, channel: u8) -> Vec<(u64, u16)> {
        let all = self.events.iter().filter_map(|e| {
            let (k, c, value) = Controller::read(e)?;
            (k == kind && c == channel).then_some((e.tick, value))
        });
        all.collect()
    }
    /// As `values`, with the event that holds each one.
    pub fn points(&self, kind: Controller, channel: u8) -> Vec<(usize, u64, u16)> {
        let all = self.events.iter().enumerate().filter_map(|(at, e)| {
            let (k, c, value) = Controller::read(e)?;
            (k == kind && c == channel).then_some((at, e.tick, value))
        });
        all.collect()
    }
    /// How a note ends, given its last event.
    pub fn release(&self, off: usize) -> Option<Release> {
        let event = self.events.get(off).filter(|e| {
            let note = matches!(e.status >> 4, 8 | 9) && e.data.len() == 2;
            note && releases(e)
        })?;
        Some(Release {
            off: event.status >> 4 == 8,
            velocity: event.data[1],
        })
    }
}

fn releases(event: &Event) -> bool {
    event.status >> 4 == 8 || event.status >> 4 == 9 && event.data[1] == 0
}
/// Channel and key of a note event.
fn pitch(event: &Event) -> Option<(u8, u8)> {
    matches!(event.status >> 4, 8 | 9).then(|| (event.status & 15, event.data[0]))
}

impl Session {
    /// Replace, add and remove notes of one track together. Returns where each
    /// written note now begins, in the order it was given.
    pub fn edit_notes(&mut self, track: usize, changes: &[NoteChange]) -> Result<Vec<usize>> {
        let changes = changes.iter().map(|c| (*c, None));
        self.edit_released(track, &changes.collect::<Vec<_>>())
    }
    /// As `edit_notes`, for notes that bring their own way to end.
    pub fn edit_released(
        &mut self,
        track: usize,
        changes: &[(NoteChange, Option<Release>)],
    ) -> Result<Vec<usize>> {
        let changes = changes.iter().map(|(c, ends)| (*c, *ends, Past::Own));
        self.write_notes(track, &changes.collect::<Vec<_>>())
    }
    /// As `edit_released`, for notes that bring how they were played too.
    pub fn write_notes(&mut self, track: usize, changes: &[NoteWrite]) -> Result<Vec<usize>> {
        let score = Score::compile(self)?;
        let notes = score.notes.get(track).ok_or("unknown track")?;
        let midi = self.tracks[track].midi.as_ref().ok_or("not a MIDI track")?;
        let events = &midi.events;
        let last = events.len() - 1;
        let mut end = events[last].clone();
        let mut expected: BTreeMap<_, _> = notes.iter().map(|n| (n.on, n.off)).collect();
        // Every event has a number, so that notes can be told apart afterwards.
        let mut touched = BTreeSet::new();
        let mut used = BTreeSet::new();
        let mut fresh = Vec::new();
        let mut written = Vec::new();
        for (n, &((old, new), ends, ref past)) in changes.iter().enumerate() {
            let (on, off) = match old {
                Some(on) => {
                    if !used.insert(on) {
                        return Err("one note cannot change twice at once".into());
                    }
                    let off = expected.remove(&on).flatten();
                    (on, off.ok_or("choose a matched MIDI note")?)
                }
                None if new.is_none() => return Err("choose a note to delete".into()),
                None => (events.len() + 2 * n, events.len() + 2 * n + 1),
            };
            touched.extend([on, off]);
            let Some(edit) = new else { continue };
            if edit.channel > 15
                || edit.key > 127
                || !(1..=127).contains(&edit.velocity)
                || edit.length == 0
            {
                return Err("invalid channel, key, velocity or note duration".into());
            }
            let stop = edit.tick.checked_add(edit.length).ok_or("tick overflow")?;
            // The release keeps its own velocity.
            let (status, release) = match ends {
                Some(r) if r.velocity > 127 || !r.off && r.velocity != 0 => {
                    return Err("invalid release velocity".into());
                }
                Some(r) => (if r.off { 0x80 } else { 0x90 }, r.velocity),
                None => events
                    .get(off)
                    .map_or((0x80, 0), |e| (e.status & 0xf0, e.data[1])),
            };
            let make = |tick, status: u8, velocity| Event {
                tick,
                status: status | edit.channel,
                meta: None,
                data: vec![edit.key, velocity],
                was: None,
            };
            // How the note was played stays with it.
            let own = |on: usize| {
                let (old, long) = (&events[on], events[off].tick - events[on].tick);
                let mut was = old.was.as_deref().cloned().unwrap_or_default();
                was.velocity = first(was.velocity, old.data[1], &edit.velocity);
                was.release = first(was.release, events[off].data[1], &release);
                if edit.length != long {
                    // Another start is another performance.
                    let same = edit.tick == old.tick;
                    was.length = first(was.length, long, &edit.length).filter(|_| same && long > 0);
                }
                was.boxed()
            };
            let was = match past {
                Past::Own => old.and_then(own),
                Past::Of(was) => was.clone(),
            };
            let attack = make(edit.tick, 0x90, edit.velocity);
            fresh.push((on, Event { was, ..attack }));
            fresh.push((off, make(stop, status, release)));
            expected.insert(on, Some(off));
            written.push(on);
            end.tick = end.tick.max(stop);
        }
        let kept = events[..last].iter().cloned().enumerate();
        let mut all: Vec<_> = kept.filter(|(id, _)| !touched.contains(id)).collect();
        all.extend(fresh);
        all.sort_unstable_by_key(|(id, e)| (e.tick, *id));
        for group in all.chunk_by_mut(|a, b| a.1.tick == b.1.tick) {
            retrigger(group, &touched);
        }
        let (ids, mut ordered): (Vec<_>, Vec<_>) = all.into_iter().unzip();
        ordered.push(end);
        let mut next = self.clone();
        let midi = next.tracks[track].midi.as_mut();
        midi.ok_or("missing MIDI track")?.events = Arc::new(ordered);
        let result = Score::compile(&next)?;
        for n in &result.notes[track] {
            if expected.get(&ids[n.on]) != Some(&n.off.map(|i| ids[i])) {
                return Err(
                    "two notes of one pitch would overlap so that their ends change places".into(),
                );
            }
        }
        let places: BTreeMap<_, _> = ids.iter().enumerate().map(|(at, id)| (*id, at)).collect();
        self.check_frozen(&next)?;
        *self = next;
        Ok(written.iter().map(|id| places[id]).collect())
    }

    /// Insert, replace or delete one note.
    pub fn edit_note(
        &mut self,
        track: usize,
        on: Option<usize>,
        replacement: Option<NoteEdit>,
    ) -> Result<()> {
        self.edit_notes(track, &[(on, replacement)]).map(|_| ())
    }

    /// Put these values in place of whatever one controller did in a range.
    pub fn set_controller(
        &mut self,
        track: usize,
        kind: Controller,
        channel: u8,
        range: Range<u64>,
        points: &[(u64, u16)],
    ) -> Result<()> {
        let number = matches!(kind, Controller::Number(n) if n > 127);
        let most = kind.most();
        let outside = |p: &(u64, u16)| !range.contains(&p.0) || p.1 > most;
        if number || channel > 15 || points.iter().any(outside) {
            return Err("controller value out of range".into());
        }
        if !points.is_sorted_by_key(|p| p.0) {
            return Err("controller values out of order".into());
        }
        let own = |e: &Event| {
            let read = Controller::read(e);
            range.contains(&e.tick) && read.is_some_and(|r| (r.0, r.1) == (kind, channel))
        };
        let made = points.iter().map(|&(t, v)| kind.write(channel, t, v));
        let made = made.collect();
        self.replace_events(track, own, |events| merge(events, made))
    }

    /// Move one controller event, or remove it. Others at the same moment stay.
    /// Returns its new place among the events, if it is still there.
    pub fn change_point(
        &mut self,
        track: usize,
        at: usize,
        to: Option<(u64, u16)>,
    ) -> Result<Option<usize>> {
        let midi = self.tracks.get(track).and_then(|t| t.midi.as_ref());
        let event = midi.and_then(|m| m.events.get(at));
        let event = event.ok_or("unknown controller event")?.clone();
        let (kind, channel, _) = Controller::read(&event).ok_or("not a controller event")?;
        if to.is_some_and(|t| t.1 > kind.most()) {
            return Err("controller value out of range".into());
        }
        let made = to.map(|(tick, value)| kind.write(channel, tick, value));
        let mut next = self.clone();
        let midi = next.tracks[track].midi.as_mut().ok_or("not a MIDI track")?;
        let events = Arc::make_mut(&mut midi.events);
        let place = match made {
            Some(new) if new.tick == event.tick => {
                events[at] = new;
                Some(at)
            }
            made => {
                events.remove(at);
                let mut end = events.pop().ok_or("missing end of track")?;
                let place = made.map(|new| {
                    let at = place_for(events, new.tick);
                    events.insert(at, new);
                    at
                });
                end.tick = end.tick.max(events.last().map_or(0, |e| e.tick));
                events.push(end);
                place
            }
        };
        Score::compile(&next)?;
        self.check_frozen(&next)?;
        *self = next;
        Ok(place)
    }

    /// Remove pressure, controllers, programs and bends in a range.
    /// Notes, tempo and everything that is not for a channel stay.
    pub fn clear_events(&mut self, track: usize, range: Range<u64>) -> Result<()> {
        let own = |e: &Event| range.contains(&e.tick) && (0xa0..0xf0).contains(&e.status);
        self.replace_events(track, own, |_| ())
    }

    /// Remove these pressures, controllers, programs and bends together. They
    /// are given by their places among the events of the track.
    pub fn remove_events(&mut self, track: usize, which: &BTreeSet<usize>) -> Result<()> {
        let midi = self.tracks.get(track).and_then(|t| t.midi.as_ref());
        let events = &midi.ok_or("not a MIDI track")?.events;
        let own = |at: &usize| {
            let event = events.get(*at);
            event.is_some_and(|e| (0xa0..0xf0).contains(&e.status))
        };
        if !which.iter().all(own) {
            return Err("choose controller events to remove".into());
        }
        // They are gone through once and in order.
        let next = std::cell::Cell::new(0);
        let leaves = |_: &Event| which.contains(&next.replace(next.get() + 1));
        self.replace_events(track, leaves, |_| ())
    }

    /// Pressure, controllers, programs and bends in a range, for `add_events`.
    pub fn copy_events(&self, track: usize, range: Range<u64>) -> Vec<Event> {
        let midi = self.tracks.get(track).and_then(|t| t.midi.as_ref());
        let events = midi.map_or(&[][..], |m| &m.events[..]).iter();
        let own = |e: &&Event| range.contains(&e.tick) && (0xa0..0xf0).contains(&e.status);
        events.filter(own).cloned().collect()
    }

    /// Replace only the bytes. Continuations and opaque escape packets stay intact.
    pub fn replace_exclusive(&mut self, track: usize, index: usize, data: Vec<u8>) -> Result<()> {
        let event = self
            .tracks
            .get(track)
            .and_then(|t| t.midi.as_ref())
            .and_then(|m| m.events.get(index))
            .ok_or("missing MIDI event")?;
        let complete = |bytes: &[u8]| {
            bytes.strip_suffix(&[0xf7]).is_some_and(|payload| {
                !payload.is_empty()
                    && payload.len() <= 4096
                    && payload.iter().all(|&b| b <= 127)
                    && (payload[0] != 0 || payload.len() >= 3)
            })
        };
        if event.status != 0xf0 || !complete(&event.data) || !complete(&data) {
            return Err("expected a complete system exclusive message".into());
        }
        if event.data == data {
            return Ok(());
        }
        self.replace_events(track, |_| false, |events| events[index].data = data)
    }
    /// Insert a single non-note message from the MIDI Event List.
    pub fn insert_message(&mut self, track: usize, event: Event) -> Result<usize> {
        let exclusive = event.status == 0xf0
            && event.data.len() >= 2
            && event.data.last() == Some(&0xf7)
            && event.data[..event.data.len() - 1].iter().all(|v| *v < 128);
        if !event.valid() || !(exclusive || (0xa0..0xf0).contains(&event.status)) {
            return Err("expected a complete MIDI controller or system exclusive event".into());
        }
        let mut index = 0;
        self.replace_events(
            track,
            |_| false,
            |events| {
                index = place_for(events, event.tick);
                events.insert(index, event);
            },
        )?;
        Ok(index)
    }

    /// Add events copied from a range, sorted by tick. Each goes ahead of the
    /// notes at the same moment.
    pub fn add_events(&mut self, track: usize, added: Vec<Event>) -> Result<()> {
        if !added.is_sorted_by_key(|e| e.tick)
            || added.iter().any(|e| !(0xa0..0xf0).contains(&e.status))
        {
            return Err("expected controller events in order".into());
        }
        self.replace_events(track, |_| false, |events| merge(events, added))
    }

    fn replace_events(
        &mut self,
        track: usize,
        leaves: impl Fn(&Event) -> bool,
        add: impl FnOnce(&mut Vec<Event>),
    ) -> Result<()> {
        let mut next = self.clone();
        let track = next.tracks.get_mut(track).ok_or("unknown track")?;
        let midi = track.midi.as_mut().ok_or("not a MIDI track")?;
        let events = Arc::make_mut(&mut midi.events);
        let mut end = events.pop().ok_or("missing end of track")?;
        events.retain(|e| !leaves(e));
        add(events);
        end.tick = end.tick.max(events.last().map_or(0, |e| e.tick));
        events.push(end);
        Score::compile(&next)?;
        self.check_frozen(&next)?;
        *self = next;
        Ok(())
    }
}

/// Where one more controller goes, by the rule of `merge`.
fn place_for(events: &[Event], tick: u64) -> usize {
    let from = events.partition_point(|e| e.tick < tick);
    let behind = |e: &Event| e.tick > tick || pitch(e).is_some();
    let past = events[from..].iter().position(behind);
    past.map_or(events.len(), |n| from + n)
}

/// Put sorted events into others, ahead of notes at the same moment, so that
/// those already sound with them, and behind the controllers there.
fn merge(events: &mut Vec<Event>, made: Vec<Event>) {
    let mut merged = Vec::with_capacity(events.len() + made.len());
    let mut made = made.into_iter().peekable();
    for event in events.drain(..) {
        let own = pitch(&event).is_none();
        while let Some(early) =
            made.next_if(|m| m.tick < event.tick || m.tick == event.tick && !own)
        {
            merged.push(early);
        }
        merged.push(event);
    }
    merged.extend(made);
    *events = merged;
}

/// Where notes of one pitch meet, release the first before the next begins.
/// Only events that were edited move.
fn retrigger(group: &mut [(usize, Event)], touched: &BTreeSet<usize>) {
    if group.len() < 2 {
        return;
    }
    let edited = |group: &[(usize, Event)], release| {
        let own = group
            .iter()
            .filter(|(id, e)| touched.contains(id) && pitch(e).is_some() && releases(e) == release);
        own.map(|(id, e)| (*id, pitch(e))).collect::<Vec<_>>()
    };
    for (id, key) in edited(group, true) {
        let Some(at) = group.iter().position(|x| x.0 == id) else {
            continue;
        };
        let begins = |x: &(usize, Event)| pitch(&x.1) == key && !releases(&x.1);
        if let Some(first) = group[..at].iter().position(begins) {
            group[first..=at].rotate_right(1);
        }
    }
    for (id, key) in edited(group, false) {
        let Some(at) = group.iter().position(|x| x.0 == id) else {
            continue;
        };
        let ends = |x: &(usize, Event)| pitch(&x.1) == key && releases(&x.1);
        if let Some(last) = group.iter().rposition(ends).filter(|last| *last > at) {
            group[at..=last].rotate_left(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Track;

    fn session() -> Session {
        let mut track = Track::auxiliary("Keys".into());
        track.routing.auxiliary = false;
        track.midi = Some(MidiTrack::empty(480, "Keys"));
        Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            bar_offset: 0,
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: 48_000,
            tracks: vec![track],
        }
    }
    fn note(key: u8, tick: u64, length: u64) -> NoteEdit {
        NoteEdit {
            channel: 0,
            key,
            velocity: 90,
            tick,
            length,
        }
    }
    fn read(doc: &Session) -> Vec<(u8, u64, u64)> {
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        let score = Score::compile(doc).unwrap();
        let span = |n: &crate::midi::Note| {
            let tick = events[n.on].tick;
            (n.key, tick, events[n.off.unwrap()].tick - tick)
        };
        score.notes[0].iter().map(span).collect()
    }
    #[test]
    fn many_notes_change_together_and_are_found_again() {
        let mut doc = session();
        let new = [note(60, 0, 480), note(64, 0, 480), note(60, 480, 480)];
        let on = doc
            .edit_notes(0, &new.map(|n| (None, Some(n))))
            .expect("three notes");
        // A run of one pitch moves as a whole, each note behind the last.
        let moved = [(60, 240), (60, 720)].map(|(k, t)| note(k, t, 480));
        let on = doc
            .edit_notes(
                0,
                &[(Some(on[0]), Some(moved[0])), (Some(on[2]), Some(moved[1]))],
            )
            .expect("moved");
        assert_eq!(read(&doc), [(64, 0, 480), (60, 240, 480), (60, 720, 480)]);
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        assert_eq!((events[on[0]].tick, events[on[1]].tick), (240, 720));
        assert_eq!(Score::compile(&doc).unwrap().unmatched, 0);
        doc.edit_notes(0, &[(Some(on[0]), None), (Some(on[1]), None)])
            .expect("removed");
        assert_eq!(read(&doc), [(64, 0, 480)]);
    }
    #[test]
    fn a_refused_edit_changes_nothing() {
        let mut doc = session();
        let on = doc
            .edit_notes(0, &[(None, Some(note(60, 0, 480)))])
            .unwrap();
        let before = doc.clone();
        // One pitch cannot hold a note inside another.
        let inside = [
            (None, Some(note(62, 0, 1))),
            (None, Some(note(60, 100, 10))),
        ];
        assert!(doc.edit_notes(0, &inside).is_err());
        let twice = [(Some(on[0]), None), (Some(on[0]), None)];
        assert!(doc.edit_notes(0, &twice).is_err());
        let both = [60, 64].map(|k| (Some(on[0]), Some(note(k, 0, 480))));
        assert!(doc.edit_notes(0, &both).is_err());
        assert!(doc.edit_notes(0, &[(None, None)]).is_err());
        assert!(doc.edit_notes(1, &[]).is_err());
        assert!(
            doc.set_controller(0, Controller::Number(1), 0, 0..10, &[(10, 1)])
                .is_err()
        );
        assert!(
            doc.set_controller(0, Controller::Number(1), 0, 0..10, &[(1, 128)])
                .is_err()
        );
        assert_eq!(doc, before);
    }
    #[test]
    fn a_note_can_bring_its_own_release() {
        let mut doc = session();
        for (tick, off, velocity) in [(0, true, 75), (480, false, 0)] {
            let ends = Some(Release { off, velocity });
            let new = (None, Some(note(60, tick, 240)));
            let on = doc.edit_released(0, &[(new, ends)]).unwrap();
            let score = Score::compile(&doc).unwrap();
            let midi = doc.tracks[0].midi.as_ref().unwrap();
            let n = score.notes[0].iter().find(|n| n.on == on[0]).unwrap();
            assert_eq!(midi.release(n.off.unwrap()), ends);
            assert_eq!(midi.release(n.on), None);
        }
        let wrong = Some(Release {
            off: false,
            velocity: 9,
        });
        let new = (None, Some(note(60, 960, 240)));
        assert!(doc.edit_released(0, &[(new, wrong)]).is_err());
    }
    #[test]
    fn one_point_changes_beside_others_at_its_moment() {
        let mut doc = session();
        let wheel = Controller::Number(1);
        let all = [(100, 10), (100, 20), (300, 30)];
        doc.set_controller(0, wheel, 0, 0..1_000, &all).unwrap();
        let points = |d: &Session| d.tracks[0].midi.as_ref().unwrap().points(wheel, 0);
        let values = |d: &Session| {
            let all = points(d).into_iter().map(|p| (p.1, p.2));
            all.collect::<Vec<_>>()
        };
        let first = points(&doc)[0].0;
        let place = doc.change_point(0, first, Some((100, 99))).unwrap();
        assert_eq!(place, Some(first));
        assert_eq!(values(&doc), [(100, 99), (100, 20), (300, 30)]);
        doc.change_point(0, first + 1, Some((200, 21))).unwrap();
        assert_eq!(values(&doc), [(100, 99), (200, 21), (300, 30)]);
        doc.change_point(0, first, None).unwrap();
        assert_eq!(values(&doc), [(200, 21), (300, 30)]);
        let before = doc.clone();
        assert!(doc.change_point(0, first, Some((0, 128))).is_err());
        assert!(doc.change_point(0, 999, None).is_err());
        assert_eq!(doc, before);
    }
    #[test]
    fn a_moved_point_is_told_from_one_like_it() {
        // The same value of the same controller behind a note, at one moment.
        for kind in [
            Controller::Number(7),
            Controller::PitchBend,
            Controller::Pressure,
        ] {
            let mut doc = session();
            doc.edit_notes(0, &[(None, Some(note(60, 100, 100)))])
                .unwrap();
            let events = |d: &Session| d.tracks[0].midi.as_ref().unwrap().events.clone();
            let mut all = events(&doc).to_vec();
            let on = all.iter().position(|e| e.on()).unwrap();
            all.insert(on + 1, kind.write(0, 100, 100));
            let last = all.iter().rposition(|e| e.tick == 200).unwrap();
            all.insert(last, kind.write(0, 200, 100));
            doc.tracks[0].midi.as_mut().unwrap().events = Arc::new(all);
            let from = doc.tracks[0].midi.as_ref().unwrap().points(kind, 0)[1].0;
            let to = doc.change_point(0, from, Some((100, 100))).unwrap();
            let now = events(&doc);
            let to = to.unwrap();
            assert!(now[to + 1].on() && now[to] == now[to + 2], "{kind:?}");
            // What `merge` would have done.
            let mut merged = now.to_vec();
            let new = merged.remove(to);
            merge(&mut merged, vec![new]);
            assert_eq!(*now, merged);
        }
    }
    #[test]
    fn events_are_removed_by_their_places() {
        let mut doc = session();
        let wheel = Controller::Number(1);
        doc.set_controller(0, wheel, 0, 0..500, &[(100, 1), (100, 2), (300, 3)])
            .unwrap();
        doc.edit_notes(0, &[(None, Some(note(60, 100, 100)))])
            .unwrap();
        let points = |d: &Session| d.tracks[0].midi.as_ref().unwrap().points(wheel, 0);
        let all = points(&doc);
        doc.remove_events(0, &BTreeSet::from([all[0].0, all[2].0]))
            .unwrap();
        assert_eq!(
            doc.tracks[0].midi.as_ref().unwrap().values(wheel, 0),
            [(100, 2)]
        );
        assert_eq!(read(&doc), [(60, 100, 100)]);
        // Notes, the end of the track and what is not there are refused.
        let before = doc.clone();
        let count = doc.tracks[0].midi.as_ref().unwrap().events.len();
        for at in 0..count + 1 {
            let own = points(&doc).iter().any(|p| p.0 == at);
            assert!(own || doc.remove_events(0, &BTreeSet::from([at])).is_err());
        }
        assert!(doc.remove_events(9, &BTreeSet::new()).is_err());
        assert_eq!(doc, before);
    }
    #[test]
    fn controllers_are_replaced_in_a_range_only() {
        let mut doc = session();
        doc.edit_notes(0, &[(None, Some(note(60, 100, 100)))])
            .unwrap();
        let wheel = Controller::Number(1);
        let bend = Controller::PitchBend;
        doc.set_controller(0, wheel, 0, 0..1_000, &[(0, 5), (100, 60), (900, 7)])
            .unwrap();
        doc.set_controller(0, bend, 0, 0..1_000, &[(100, 16_383)])
            .unwrap();
        doc.set_controller(0, wheel, 0, 50..200, &[(150, 99)])
            .unwrap();
        let midi = |d: &Session| d.tracks[0].midi.clone().unwrap();
        assert_eq!(midi(&doc).values(wheel, 0), [(0, 5), (150, 99), (900, 7)]);
        assert_eq!(midi(&doc).values(bend, 0), [(100, 16_383)]);
        assert_eq!(midi(&doc).controllers(), [(wheel, 0), (bend, 0)]);
        // The bend is there before the note begins.
        let events = midi(&doc).events;
        let at = |status: u8| events.iter().position(|e| e.status == status);
        assert!(at(0xe0) < at(0x90));
        doc.clear_events(0, 100..901).unwrap();
        assert_eq!(midi(&doc).controllers(), [(wheel, 0)]);
        assert_eq!(read(&doc), [(60, 100, 100)]);
    }
}
