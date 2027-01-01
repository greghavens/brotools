//! Automation edits through the window.
use super::super::tools::tests::Window;
use super::*;
use brotools_engine::{
    Frozen, GainPoint, Group, Track,
    midi::{Event, MidiTrack},
};
use egui::{Key, Modifiers};

fn gains(points: &[(u64, f32)]) -> Arc<[GainPoint]> {
    let point = |&(frame, gain): &(u64, f32)| GainPoint {
        frame,
        gain,
        step: false,
    };
    points.iter().map(point).collect()
}
fn event(tick: u64, status: u8, data: &[u8]) -> Event {
    Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
        was: None,
    }
}
/// Two audio tracks, the first with a volume curve, a bus and an instrument.
fn window() -> Result<Window> {
    let mut w = Window::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    doc.tracks[0].gain_points = gains(&[(0, 1.), (10_000, 0.2), (20_000, 0.8)]);
    let mut bus = Track::auxiliary("Bus".into());
    bus.gain_points = gains(&[(0, 0.5), (10_000, 0.1), (20_000, 0.5)]);
    doc.tracks.push(bus);
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    // At 120 beats a minute a tick is 50 frames.
    let events = vec![
        event(0, 0x90, &[60, 100]),
        event(200, 0xb0, &[1, 90]),
        event(300, 0x80, &[60, 0]),
        event(300, 0xff, &[]),
    ];
    keys.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: events.into(),
    });
    doc.tracks.push(keys);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    Ok(w)
}
impl Window {
    fn mark(&mut self, range: Range<u64>, tracks: (usize, usize)) {
        let mut span = tools::Span::new(tracks.0, range.start);
        span.extend(tracks.1, range.end);
        self.studio.selection = None;
        self.studio.span = Some(span);
        self.frame(vec![]);
    }
    fn now(&self) -> Session {
        self.studio.doc.clone().unwrap()
    }
    fn fine(&self) {
        let status = &self.studio.status;
        assert!(!status.starts_with("Error"), "{status}");
    }
}
fn level(doc: &Session, track: usize, at: u64) -> f32 {
    let points = &doc.tracks[track].gain_points;
    points.iter().find(|p| p.frame == at).unwrap().gain
}
fn do_(how: Special) -> Action {
    Action::Command(edits::Command::Special(how))
}

#[test]
fn merge_markers_only_adds_copied_points_and_undo_restores_all() -> Result<()> {
    use brotools_engine::Location;
    let mut w = window()?;
    let before = set(&mut w, |d| {
        let marker = |number, start, end| Location {
            number,
            start,
            end,
            name: format!("M{number}"),
            comments: "cue".into(),
            ..Default::default()
        };
        d.locations = vec![
            marker(1, 1000, None),
            marker(3, 1100, Some(1200)),
            marker(4, 1200, None),
            marker(5, 2000, None),
            marker(6, 4000, None),
        ];
    })?;
    w.mark(1000..2000, (0, 0));
    w.studio.run(Action::Copy(false))?;
    w.mark(4000..5000, (0, 0));
    w.studio.run(do_(Special::Markers))?;
    let after = w.now();
    let found = after
        .locations
        .iter()
        .map(|m| (m.start, m.number))
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        [
            (1000, 1),
            (1100, 3),
            (1200, 4),
            (2000, 5),
            (4000, 2),
            (4000, 6),
            (4200, 7)
        ]
    );
    assert_eq!(after.locations[6].name, "M4");
    assert_eq!(after.locations[6].comments, "cue");
    assert_eq!(after.tracks, before.tracks);
    w.studio.run(Action::Undo(false))?;
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn automation_is_cut_and_pasted_without_its_clips() -> Result<()> {
    let mut w = window()?;
    let before = w.now();
    w.mark(5_000..15_000, (0, 0));
    let held = |pressed| egui::Event::Key {
        key: Key::X,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::ALT | Modifiers::SHIFT,
    };
    w.frame(vec![held(true)]);
    w.frame(vec![held(false)]);
    w.fine();
    let cut = w.now();
    assert_eq!(w.studio.status, "Cut automation");
    assert_eq!(w.studio.history.done(), 1);
    let gone = |p: &GainPoint| p.frame != 10_000;
    assert!(cut.tracks[0].gain_points.iter().all(gone));
    // Paste puts back the curve alone, here on another track.
    w.mark(20_000..20_000, (1, 1));
    w.studio.action(Action::Paste);
    w.fine();
    let made = w.now();
    assert_eq!(level(&made, 1, 25_000), 0.2);
    for (new, old) in made.tracks.iter().zip(&before.tracks) {
        assert_eq!((&new.clips, &new.midi), (&old.clips, &old.midi));
    }
    assert_eq!(w.studio.history.done(), 2);
    w.studio.action(Action::Undo(false));
    w.studio.action(Action::Undo(false));
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn copies_fill_the_selection() -> Result<()> {
    let mut w = window()?;
    w.mark(8_000..12_000, (0, 0));
    w.studio.copy_special(Moves::All, false)?;
    assert_eq!(w.studio.history.done(), 0);
    w.mark(0..10_000, (1, 1));
    w.studio.action(do_(Special::Paste { fill: true }));
    w.fine();
    let doc = w.now();
    assert_eq!([level(&doc, 1, 2_000), level(&doc, 1, 6_000)], [0.2; 2]);
    let last = doc.tracks[1].gain_points.last().unwrap().frame;
    assert_eq!(last, 10_000);
    assert!(w.studio.span.is_some());
    Ok(())
}
#[test]
fn buses_and_instruments_take_part() -> Result<()> {
    let mut w = window()?;
    let before = w.now();
    w.mark(8_000..12_000, (0, 3));
    w.studio.copy_special(Moves::All, true)?;
    let doc = w.now();
    let notes = |d: &Session| d.tracks[3].midi.as_ref().unwrap().events.to_vec();
    assert_ne!(doc.tracks[2].gain_points, before.tracks[2].gain_points);
    let mut left = notes(&before);
    left.remove(1);
    assert_eq!(notes(&doc), left);
    // The same tracks take it at another time, the notes stay.
    w.mark(4_000..4_000, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    let doc = w.now();
    assert_eq!((level(&doc, 0, 6_000), level(&doc, 2, 6_000)), (0.2, 0.1));
    left.insert(1, event(120, 0xb0, &[1, 90]));
    assert_eq!(notes(&doc), left);
    // An instrument cannot take what an audio track had, and nothing is done.
    w.mark(4_000..4_000, (1, 3));
    w.studio.action(Action::Paste);
    assert!(w.studio.status.contains("do not match"));
    assert_eq!(w.now(), doc);
    Ok(())
}
#[test]
fn what_finds_no_automation_keeps_the_clipboard() -> Result<()> {
    let mut w = window()?;
    w.mark(8_000..12_000, (0, 0));
    w.studio.copy_special(Moves::Volume, false)?;
    let before = w.now();
    w.mark(0..9_000, (1, 1));
    assert!(w.studio.copy_special(Moves::All, true).is_err());
    assert!(w.studio.holds_curves());
    // There is no pan automation here.
    w.mark(0..9_000, (0, 0));
    assert!(w.studio.copy_special(Moves::Pan, false).is_err());
    w.studio.action(do_(Special::Clear(Moves::Pan)));
    assert!(w.studio.status.starts_with("No automation"));
    assert_eq!((w.now(), w.studio.history.done()), (before, 0));
    Ok(())
}
#[test]
fn thinning_is_one_step() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.now();
    let dense = (0..1_000).map(|n| (n * 10, 0.5 + n as f32 / 4_000.));
    doc.tracks[1].gain_points = gains(&dense.collect::<Vec<_>>());
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc.clone(), path, pool)?;
    w.mark(0..20_000, (1, 1));
    w.studio.action(do_(Special::Thin));
    w.fine();
    assert!(w.now().tracks[1].gain_points.len() < 20);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.now(), doc);
    Ok(())
}
#[test]
fn hidden_tracks_are_left_alone() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.now();
    doc.tracks[2].props.hidden = true;
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc.clone(), path, pool)?;
    w.mark(5_000..15_000, (0, 3));
    w.studio.action(do_(Special::Clear(Moves::All)));
    w.fine();
    let now = w.now();
    assert_ne!(now.tracks[0], doc.tracks[0]);
    assert_eq!(now.tracks[2], doc.tracks[2]);
    Ok(())
}
fn set(w: &mut Window, change: impl FnOnce(&mut Session)) -> Result<Session> {
    let mut doc = w.now();
    change(&mut doc);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc.clone(), path, pool)?;
    Ok(doc)
}
#[test]
fn a_picked_clip_never_reaches_hidden_tracks() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.now();
    doc.group_clips(&BTreeSet::from([0, 1]), 0..48_000, None)?;
    doc.tracks[1].gain_points = gains(&[(0, 1.), (9_000, 0.3), (18_000, 1.)]);
    doc.tracks[1].props.hidden = true;
    let doc = set(&mut w, |d| *d = doc)?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    assert!(w.studio.copy_special(Moves::All, true).is_err());
    w.studio.action(do_(Special::Clear(Moves::All)));
    assert!(w.studio.status.contains("hidden"), "{}", w.studio.status);
    assert_eq!(w.now(), doc);
    Ok(())
}
#[test]
fn a_picked_clip_takes_its_edit_group_along() -> Result<()> {
    let mut w = window()?;
    let mut doc = w.now();
    let both = BTreeSet::from([0, 3]);
    doc.put_group(Group::new(1, "Band"), &both, None, false)?;
    let doc = set(&mut w, |d| *d = doc)?;
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    w.studio.copy_special(Moves::All, true)?;
    let events = |d: &Session| d.tracks[3].midi.as_ref().unwrap().events.len();
    assert_eq!(events(&w.now()), events(&doc) - 1);
    Ok(())
}
#[test]
fn a_cut_that_changes_nothing_keeps_the_clipboard() -> Result<()> {
    let mut w = window()?;
    w.mark(8_000..12_000, (0, 0));
    w.studio.copy_special(Moves::All, false)?;
    // Two points with nothing in between.
    w.mark(10_000..20_000, (0, 0));
    let before = w.now();
    w.studio.copy_special(Moves::All, true)?;
    assert!(w.studio.status.starts_with("No automation"));
    assert_eq!((w.now(), w.studio.history.done()), (before, 0));
    w.mark(30_000..30_000, (1, 1));
    w.studio.action(Action::Paste);
    assert_eq!(level(&w.now(), 1, 32_000), 0.2);
    Ok(())
}
#[test]
fn a_frozen_track_without_controllers_is_no_obstacle() -> Result<()> {
    let mut w = window()?;
    let freeze = |d: &mut Session| {
        d.tracks[3].frozen = Some(Box::new(Frozen {
            more: vec![],
            made: 1,
            lead: 0,
            shift: 0,
            inserts: 0,
            clips: vec![],
        }));
    };
    let doc = set(&mut w, freeze)?;
    // The one controller is at 10,000.
    w.mark(9_000..15_000, (0, 3));
    w.studio.action(do_(Special::Clear(Moves::All)));
    assert!(w.studio.status.contains("frozen"), "{}", w.studio.status);
    assert_eq!(w.now(), doc);
    w.mark(10_001..20_001, (0, 3));
    w.studio.action(do_(Special::Clear(Moves::All)));
    w.fine();
    assert_ne!(w.now().tracks[0], doc.tracks[0]);
    assert_eq!(w.now().tracks[3], doc.tracks[3]);
    Ok(())
}
#[test]
fn the_system_learns_that_something_was_copied() -> Result<()> {
    let mut w = window()?;
    w.mark(8_000..12_000, (0, 0));
    assert!(!w.labels());
    w.studio.copy_special(Moves::All, false)?;
    assert!(w.labels() && !w.labels());
    // The ordinary command of the menu does so too.
    w.studio.action(Action::Copy(false));
    assert!(w.labels() && !w.labels());
    Ok(())
}

/// The key and start of each note on a track.
fn notes(doc: &Session, track: usize) -> Vec<(u8, u64)> {
    let events = &doc.tracks[track].midi.as_ref().unwrap().events;
    let on = events.iter().filter(|e| e.status == 0x90);
    on.map(|e| (e.data[0], e.tick)).collect()
}
/// The same window with a second instrument below the first, which plays
/// another note at the same time.
fn two_keys() -> Result<Window> {
    let mut w = window()?;
    let mut doc = w.now();
    let mut pad = Track::auxiliary("Pad".into());
    pad.routing.auxiliary = false;
    let events = vec![
        event(0, 0x90, &[72, 80]),
        event(100, 0x80, &[72, 0]),
        event(100, 0xff, &[]),
    ];
    pad.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: events.into(),
    });
    doc.tracks.push(pad);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    Ok(w)
}

#[test]
fn notes_are_cut_and_pasted() -> Result<()> {
    let mut w = two_keys()?;
    let before = w.now();
    w.mark(0..20_000, (3, 3));
    w.studio.action(Action::Copy(true));
    w.fine();
    let cut = w.now();
    assert_eq!((notes(&cut, 3), notes(&cut, 4)), (vec![], vec![(72, 0)]));
    // At the cursor of the track it was cut from, and then on another.
    w.studio.cursor = 40_000;
    w.studio.action(Action::Paste);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 800)]);
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 40_000..60_000);
    // What is there gives way.
    w.mark(0..0, (4, 4));
    w.studio.action(Action::Paste);
    w.fine();
    let made = w.now();
    assert_eq!(notes(&made, 4), [(60, 0)]);
    let wheel = |t: usize| {
        let events = &made.tracks[t].midi.as_ref().unwrap().events;
        events.iter().filter(|e| e.status == 0xb0).count()
    };
    assert_eq!((wheel(3), wheel(4)), (1, 1));
    for (new, old) in made.tracks.iter().zip(&before.tracks) {
        assert_eq!(new.clips, old.clips);
    }
    assert_eq!(w.studio.history.done(), 3);
    for _ in 0..3 {
        w.studio.action(Action::Undo(false));
    }
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn audio_and_notes_go_to_tracks_of_their_kind() -> Result<()> {
    let mut w = two_keys()?;
    let before = w.now();
    // Audio, a bus and an instrument.
    w.mark(0..20_000, (1, 3));
    w.studio.action(Action::Copy(false));
    w.fine();
    w.mark(40_000..40_000, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    let doc = w.now();
    let own = before.copy_range(1, 0..20_000)?;
    assert!(!own.is_empty());
    assert_eq!(doc.copy_range(0, 40_000..60_000)?, own);
    assert_eq!(doc.tracks[1], before.tracks[1]);
    assert_eq!(doc.tracks[2], before.tracks[2]);
    assert_eq!(notes(&doc, 3), [(60, 0), (60, 800)]);
    assert_eq!(doc.tracks[4], before.tracks[4]);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.now(), before);
    // No audio track is left from here on, so nothing is pasted at all.
    w.mark(40_000..40_000, (4, 4));
    w.studio.action(Action::Paste);
    assert!(
        w.studio.status.contains("do not match"),
        "{}",
        w.studio.status
    );
    assert_eq!(w.now(), before);
    // Audio alone still needs an audio track.
    w.mark(0..20_000, (0, 0));
    w.studio.action(Action::Copy(false));
    w.mark(0..0, (3, 3));
    w.studio.action(Action::Paste);
    assert!(
        w.studio.status.contains("audio lane"),
        "{}",
        w.studio.status
    );
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn merging_keeps_the_notes_that_are_there() -> Result<()> {
    let mut w = two_keys()?;
    let before = w.now();
    w.mark(0..20_000, (0, 3));
    w.studio.action(Action::Copy(false));
    w.mark(0..0, (4, 4));
    w.studio.action(do_(Special::Merge));
    w.fine();
    assert_eq!(w.studio.status, "Merged MIDI");
    let doc = w.now();
    let mut all = notes(&doc, 4);
    all.sort();
    assert_eq!(all, [(60, 0), (72, 0)]);
    assert_eq!(doc.tracks[..4], before.tracks[..4]);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.now(), before);
    // Controllers alone merge as well.
    w.mark(0..20_000, (3, 3));
    w.studio.copy_special(Moves::All, false)?;
    w.mark(0..0, (4, 4));
    w.studio.action(do_(Special::Merge));
    w.fine();
    let events = w.now().tracks[4].midi.clone().unwrap().events;
    assert!(events.contains(&event(200, 0xb0, &[1, 90])));
    assert_eq!(notes(&w.now(), 4), [(72, 0)]);
    // Audio has nothing to merge.
    let before = w.now();
    w.mark(0..20_000, (0, 0));
    w.studio.action(Action::Copy(false));
    w.studio.action(do_(Special::Merge));
    assert!(w.studio.status.starts_with("Error"));
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn notes_fill_the_selection() -> Result<()> {
    let mut w = two_keys()?;
    w.mark(0..20_000, (3, 3));
    w.studio.action(Action::Copy(false));
    w.mark(40_000..90_000, (4, 4));
    w.studio.action(do_(Special::Paste { fill: true }));
    w.fine();
    let made = [(72, 0), (60, 800), (60, 1200), (60, 1600)];
    assert_eq!(notes(&w.now(), 4), made);
    assert_eq!(w.studio.history.done(), 1);
    Ok(())
}
#[test]
fn clearing_takes_notes_along_and_shuffle_closes_the_gap() -> Result<()> {
    let mut w = two_keys()?;
    w.mark(0..20_000, (3, 3));
    w.studio.action(Action::Copy(false));
    w.mark(40_000..40_000, (3, 3));
    w.studio.action(Action::Paste);
    let before = w.now();
    // Shorter than a tick, only the audio changes.
    w.mark(10_001..10_020, (0, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    let doc = w.now();
    assert_ne!(doc.tracks[0].clips, before.tracks[0].clips);
    assert_eq!(doc.tracks[3], before.tracks[3]);
    w.studio.action(Action::Undo(false));
    w.studio.mode = tools::Mode::Shuffle;
    w.mark(0..20_000, (0, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    let doc = w.now();
    assert_eq!(notes(&doc, 3), [(60, 400)]);
    let rest = before.copy_range(0, 20_000..30_000)?;
    assert_eq!(doc.copy_range(0, 0..10_000)?.len(), rest.len());
    w.studio.action(Action::Undo(false));
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn separating_cuts_notes_unless_audio_is_selected() -> Result<()> {
    let mut w = two_keys()?;
    let before = w.now();
    w.mark(5_000..10_000, (3, 3));
    w.studio.action(Action::SeparateRange);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 0), (60, 100), (60, 200)]);
    w.studio.action(Action::Undo(false));
    w.mark(5_000..10_000, (0, 3));
    w.studio.action(Action::SeparateRange);
    w.fine();
    let doc = w.now();
    assert_ne!(doc.tracks[0].clips, before.tracks[0].clips);
    assert_eq!(doc.tracks[3], before.tracks[3]);
    Ok(())
}
#[test]
fn a_frozen_instrument_keeps_its_notes() -> Result<()> {
    let mut w = two_keys()?;
    let freeze = |d: &mut Session| {
        d.tracks[3].frozen = Some(Box::new(Frozen {
            more: vec![],
            made: 1,
            lead: 0,
            shift: 0,
            inserts: 0,
            clips: vec![],
        }));
    };
    let before = set(&mut w, freeze)?;
    w.mark(0..20_000, (0, 3));
    w.studio.action(Action::ClearRange);
    assert!(w.studio.status.starts_with("Error"), "{}", w.studio.status);
    assert_eq!(w.now(), before);
    // Where it has nothing to clear it is no obstacle.
    w.mark(20_000..25_000, (0, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    assert_ne!(w.now().tracks[0].clips, before.tracks[0].clips);
    assert_eq!(w.now().tracks[3], before.tracks[3]);
    Ok(())
}
/// Another tempo from a tick on, in beats a minute.
fn tempo(doc: &mut Session, track: usize, tick: u64, bpm: u32) {
    let midi = doc.tracks[track].midi.as_mut().unwrap();
    let mut events = midi.events.to_vec();
    let place = events.iter().position(|e| e.tick >= tick);
    let new = Event {
        meta: Some(0x51),
        ..event(tick, 0xff, &(60_000_000 / bpm).to_be_bytes()[1..])
    };
    events.insert(place.unwrap_or(events.len() - 1), new);
    // The end of the track stays last.
    let last = events.len() - 1;
    events[last].tick = events[last].tick.max(tick);
    midi.events = events.into();
}
fn play(doc: &mut Session, track: usize, all: &[(u8, u64, u64)]) {
    let mut events = vec![];
    for &(key, start, stop) in all {
        events.push(event(start, 0x90, &[key, 100]));
        events.push(event(stop, 0x80, &[key, 0]));
    }
    events.sort_by_key(|e| (e.tick, e.status));
    let end = events.last().map_or(0, |e| e.tick);
    events.push(event(end, 0xff, &[]));
    doc.tracks[track].midi.as_mut().unwrap().events = events.into();
}

#[test]
fn a_closed_folder_never_passes_a_paste_on_to_the_tracks_below() -> Result<()> {
    for both in [true, false] {
        let mut w = two_keys()?;
        // One track of each kind in the folder, and one of each below it.
        set(&mut w, |d| {
            let own = BTreeSet::from([0, 3]);
            let own = if both { own } else { BTreeSet::from([0]) };
            let f = d.move_to_new_folder(&own, "F", false, false).unwrap();
            d.open_folders(&BTreeSet::from([f]), false).unwrap();
        })?;
        let before = w.now();
        let find = |name: &str| before.tracks.iter().position(|t| t.name == name).unwrap();
        let (folder, keys, pad) = (find("F"), find("Keys"), find("Pad"));
        let audio = (0..before.tracks.len())
            .find(|&i| before.tracks[i].kind() == Kind::Audio && !before.is_folded(i));
        let audio = audio.unwrap();
        w.mark(0..20_000, (audio, pad));
        let held = w.studio.span.clone().unwrap();
        // One audio track and one instrument.
        w.studio.clipboard = Some(clipboard::Audio::range(&before, &held, true)?);
        if !both {
            // Of two instruments only one is wanted.
            let mut one = tools::Span::new(audio, 0);
            one.extend(keys.min(pad), 20_000);
            w.studio.clipboard = Some(clipboard::Audio::range(&before, &one, true)?);
        }
        w.mark(30_000..30_000, (folder, folder));
        w.studio.action(Action::Paste);
        let doc = w.now();
        assert_eq!(doc.tracks[audio], before.tracks[audio]);
        assert_eq!(doc.tracks[pad], before.tracks[pad]);
        if both {
            w.fine();
            assert_ne!(doc.tracks[keys], before.tracks[keys]);
        } else {
            assert!(w.studio.status.contains("do not match"));
            assert_eq!(doc, before);
        }
    }
    Ok(())
}
#[test]
fn notes_pasted_with_audio_only_replace_what_is_in_its_range() -> Result<()> {
    // A second at 120 beats a minute, put where the tempo is another.
    for bpm in [60, 240] {
        let mut w = two_keys()?;
        let score = |d: &Session| brotools_engine::midi::Score::compile(d);
        let doc = set(&mut w, |d| {
            // One note just inside the range that is replaced, and one behind it.
            let own = [
                (60, 0, 100),
                (61, 700, 800),
                (71, 4990, 4995),
                (72, 5000, 5100),
            ];
            play(d, 3, &own);
            tempo(d, 3, 960, bpm);
        })?;
        let at = score(&doc)?.frame_at_tick(5000)? - 48_100;
        w.mark(0..48_000, (0, 3));
        w.studio.action(Action::Copy(false));
        w.mark(at..at, (0, 3));
        w.studio.action(Action::Paste);
        w.fine();
        let made = w.now();
        assert_eq!(w.studio.span.as_ref().unwrap().range(), at..at + 48_000);
        let score = score(&made)?;
        let new = notes(&made, 3).split_off(2);
        let find = |key| {
            let own = new.iter().filter(|n| n.0 == key).map(|n| n.1);
            own.collect::<Vec<_>>()
        };
        assert_eq!(find(72), [5000]);
        // It starts 900 frames ahead of the end at 60, and 150 at 240.
        assert!(find(71).is_empty());
        let (first, last) = (find(60)[0], find(61)[0]);
        assert_eq!((new.len(), last - first), (3, 700));
        // At half the tempo the second one starts past the end.
        let inside = score.frame_at_tick(last)? < at + 48_000;
        assert_eq!(inside, bpm == 240);
    }
    Ok(())
}
#[test]
fn a_range_shorter_than_a_tick_never_takes_a_note() -> Result<()> {
    let mut w = two_keys()?;
    let before = w.now();
    // Ticks are 50 frames apart. These start on one or lie across one.
    for range in [0..1, 0..49] {
        w.mark(range.clone(), (0, 3));
        w.studio.action(Action::ClearRange);
        w.fine();
        assert_eq!(w.now().tracks[3], before.tracks[3]);
        w.studio.action(Action::Undo(false));
        w.mark(range, (3, 3));
        for a in [
            Action::ClearRange,
            Action::Copy(true),
            Action::SeparateRange,
        ] {
            w.studio.action(a);
            assert!(w.studio.status.contains("shorter"), "{}", w.studio.status);
        }
        assert_eq!(w.now(), before);
    }
    w.mark(5_001..5_020, (3, 3));
    w.studio.action(Action::SeparateRange);
    assert!(w.studio.status.contains("shorter"), "{}", w.studio.status);
    assert_eq!(w.now(), before);
    // A whole tick is enough, and cuts lie inside the range.
    w.mark(5_001..10_000, (3, 3));
    w.studio.action(Action::SeparateRange);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 0), (60, 101), (60, 200)]);
    w.mark(0..50, (3, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 101), (60, 200)]);
    Ok(())
}
#[test]
fn shuffle_never_parts_notes_from_audio() -> Result<()> {
    let mut w = two_keys()?;
    set(&mut w, |d| {
        play(d, 3, &[(60, 0, 100), (61, 960, 1000)]);
        play(d, 4, &[]);
        tempo(d, 3, 480, 60);
    })?;
    let before = w.now();
    w.studio.mode = tools::Mode::Shuffle;
    w.mark(0..24_000, (0, 3));
    w.studio.action(Action::ClearRange);
    assert!(
        w.studio.status.contains("tempo changes"),
        "{}",
        w.studio.status
    );
    assert_eq!(w.now(), before);
    // Alone the notes close up by ticks.
    w.mark(0..24_000, (3, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(61, 480)]);
    w.studio.action(Action::Undo(false));
    // Behind the change everything keeps together.
    w.mark(24_000..48_000, (0, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 0), (61, 720)]);
    Ok(())
}
#[test]
fn a_paste_that_changes_nothing_keeps_what_can_be_redone() -> Result<()> {
    let mut w = two_keys()?;
    w.mark(0..20_000, (3, 3));
    w.studio.action(Action::Copy(false));
    w.mark(0..20_000, (4, 4));
    w.studio.action(Action::ClearRange);
    let cleared = w.now();
    w.studio.action(Action::Undo(false));
    w.mark(0..20_000, (3, 3));
    w.studio.action(Action::Paste);
    w.fine();
    assert_eq!(w.studio.history.done(), 0);
    w.studio.action(Action::Undo(true));
    assert_eq!(w.now(), cleared);
    Ok(())
}
#[test]
fn a_place_between_ticks_costs_no_note() -> Result<()> {
    let mut w = two_keys()?;
    set(&mut w, |d| play(d, 3, &[(60, 0, 10), (61, 200, 210)]))?;
    // The last note starts 20 frames before the end.
    w.mark(0..10_020, (0, 3));
    w.studio.action(Action::Copy(false));
    w.mark(20_010..20_010, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    let all = [(60, 0), (61, 200), (60, 401), (61, 600)];
    assert_eq!(notes(&w.now(), 3), all);
    let events = w.now().tracks[3].midi.clone().unwrap().events;
    let ends = events.iter().filter(|e| e.status == 0x80).map(|e| e.tick);
    assert_eq!(ends.collect::<Vec<_>>(), [10, 210, 411, 610]);
    Ok(())
}
#[test]
fn a_slower_tempo_costs_no_note() -> Result<()> {
    let mut w = two_keys()?;
    // Two ticks of 50 frames go where one tick lasts 100.
    set(&mut w, |d| {
        play(d, 3, &[(60, 0, 1), (61, 1, 2), (62, 481, 490)]);
        tempo(d, 3, 480, 60);
    })?;
    w.mark(0..100, (0, 3));
    w.studio.action(Action::Copy(false));
    w.mark(24_000..24_000, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    let all = [(60, 0), (61, 1), (60, 480), (62, 481), (61, 481)];
    assert_eq!(notes(&w.now(), 3), all);
    Ok(())
}
#[test]
fn ranges_across_a_change_of_tempo_are_measured_on_both_sides() -> Result<()> {
    // Ticks of 50 frames, and from frame 24,000 on of 25 or 100.
    let cases = [
        (240, 23_976..24_001, false),
        (240, 23_975..24_013, true),
        (240, 23_975..24_012, false),
        (60, 23_975..24_049, false),
        (60, 23_975..24_050, true),
        (60, 24_000..24_099, false),
    ];
    for (bpm, range, long) in cases {
        let mut w = two_keys()?;
        let doc = set(&mut w, |d| tempo(d, 3, 480, bpm))?;
        assert_eq!(doc.holds_ticks(&range)?, long, "{bpm} {range:?}");
    }
    Ok(())
}
#[test]
fn held_notes_do_not_keep_a_gap_from_closing() -> Result<()> {
    let mut w = two_keys()?;
    set(&mut w, |d| {
        play(d, 3, &[(60, 0, 960)]);
        play(d, 4, &[]);
        tempo(d, 3, 480, 60);
    })?;
    let before = w.now();
    w.studio.mode = tools::Mode::Shuffle;
    w.mark(6_000..18_000, (0, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 0)]);
    assert_ne!(w.now().tracks[0].clips, before.tracks[0].clips);
    // Two ticks behind the change last twice as long as the gap.
    let before = set(&mut w, |d| {
        play(d, 3, &[(60, 10, 20)]);
        tempo(d, 3, 2, 60);
    })?;
    w.mark(0..100, (0, 3));
    w.studio.action(Action::ClearRange);
    assert!(
        w.studio.status.contains("tempo changes"),
        "{}",
        w.studio.status
    );
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn closing_an_uneven_gap_moves_notes_as_far_as_audio() -> Result<()> {
    let mut w = two_keys()?;
    set(&mut w, |d| play(d, 3, &[(60, 3, 4), (61, 100, 110)]))?;
    w.studio.mode = tools::Mode::Shuffle;
    // Not quite two ticks, of which only one begins inside.
    w.mark(1..100, (0, 3));
    w.studio.action(Action::ClearRange);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 1), (61, 98)]);
    Ok(())
}
#[test]
fn notes_move_onto_the_only_tick_inside() -> Result<()> {
    let mut w = two_keys()?;
    // Ticks of 50 frames, of 100 from tick 480 on and of 25 from 482 on.
    set(&mut w, |d| {
        play(d, 3, &[(60, 1, 2), (61, 3, 4)]);
        tempo(d, 3, 480, 60);
        tempo(d, 3, 482, 240);
    })?;
    w.mark(0..151, (0, 3));
    w.studio.action(Action::Copy(false));
    w.mark(24_020..24_020, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    assert_eq!(notes(&w.now(), 3), [(60, 1), (61, 3), (60, 481), (61, 481)]);
    Ok(())
}

/// What plays in a range of an audio track: the file, where it is read, and
/// where it is heard from the start of the range.
fn sound(doc: &Session, track: usize, range: Range<u64>) -> Vec<(PathBuf, u64, u64, u64)> {
    let mut all = doc.copy_range(track, range).unwrap();
    all.sort_by_key(|c| (c.start, c.offset));
    let own = all.into_iter().filter(|c| c.frames > 0);
    own.map(|c| (c.media.clone(), c.offset, c.start, c.frames))
        .collect()
}
/// Shuffle, with notes at every beat of the first instrument.
fn shuffled() -> Result<Window> {
    let mut w = two_keys()?;
    set(&mut w, |d| {
        let all = [
            (60, 0, 100),
            (61, 480, 500),
            (62, 960, 1000),
            (63, 1440, 1500),
        ];
        play(d, 3, &all);
    })?;
    w.studio.mode = tools::Mode::Shuffle;
    Ok(w)
}

#[test]
fn shuffle_makes_room_for_a_paste() -> Result<()> {
    let mut w = shuffled()?;
    let before = w.now();
    let end = 200_000;
    w.mark(0..24_000, (0, 3));
    w.studio.action(Action::Copy(false));
    // At the cursor, in the middle of a clip.
    w.mark(10_000..10_000, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    let doc = w.now();
    for t in 0..2 {
        assert_eq!(sound(&doc, t, 0..10_000), sound(&before, t, 0..10_000));
        assert_eq!(sound(&doc, t, 10_000..34_000), sound(&before, t, 0..24_000));
        assert_eq!(
            sound(&doc, t, 34_000..end + 24_000),
            sound(&before, t, 10_000..end)
        );
    }
    let all = [(60, 0), (60, 200), (61, 960), (62, 1440), (63, 1920)];
    assert_eq!(notes(&doc, 3), all);
    assert_eq!(doc.tracks[4], before.tracks[4]);
    assert_eq!(w.studio.history.done(), 1);
    // The copy is selected, so another paste takes its place.
    w.studio.action(Action::Paste);
    assert_eq!(w.now(), doc);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn shuffle_fits_what_follows_to_a_replaced_selection() -> Result<()> {
    // Longer than the copy, and shorter.
    for old in [24_000..72_000, 24_000..36_000] {
        let mut w = shuffled()?;
        let before = w.now();
        w.mark(0..24_000, (0, 3));
        w.studio.action(Action::Copy(false));
        w.mark(old.clone(), (0, 3));
        w.studio.action(Action::Paste);
        w.fine();
        let doc = w.now();
        assert_eq!(sound(&doc, 0, 0..24_000), sound(&before, 0, 0..24_000));
        assert_eq!(sound(&doc, 0, 24_000..48_000), sound(&before, 0, 0..24_000));
        let rest = sound(&before, 0, old.end..200_000);
        assert_eq!(sound(&doc, 0, 48_000..200_000 - old.end + 48_000), rest);
        let all = match old.end {
            72_000 => vec![(60, 0), (60, 480), (63, 960)],
            _ => vec![(60, 0), (60, 480), (62, 1200), (63, 1680)],
        };
        assert_eq!(notes(&doc, 3), all);
        w.studio.action(Action::Undo(false));
        assert_eq!(w.now(), before);
    }
    Ok(())
}
#[test]
fn shuffle_makes_room_for_a_clip_and_for_notes_alone() -> Result<()> {
    let mut w = shuffled()?;
    let before = w.now();
    w.studio.span = None;
    w.studio.selection = Some((0, 0));
    w.studio.action(Action::Copy(false));
    let clip = before.tracks[0].clips[0].clone();
    w.studio.selection = None;
    w.studio.paste_target = Some(0);
    w.studio.cursor = clip.start + 5_000;
    let at = w.studio.cursor;
    w.studio.action(Action::Paste);
    w.fine();
    let doc = w.now();
    let new = at..at + clip.frames;
    assert_eq!(sound(&doc, 0, new.clone()).len(), 1);
    let rest = sound(&before, 0, at..200_000);
    assert_eq!(sound(&doc, 0, new.end..200_000 + clip.frames), rest);
    // Notes stay, as only this track was edited.
    assert_eq!(doc.tracks[3], before.tracks[3]);
    w.studio.action(Action::Undo(false));
    w.mark(0..24_000, (3, 3));
    w.studio.action(Action::Copy(false));
    w.mark(24_000..24_000, (3, 3));
    w.studio.action(Action::Paste);
    w.fine();
    let all = [(60, 0), (60, 480), (61, 960), (62, 1440), (63, 1920)];
    assert_eq!(notes(&w.now(), 3), all);
    assert_eq!(w.now().tracks[0], before.tracks[0]);
    Ok(())
}
#[test]
fn repeats_take_notes_along() -> Result<()> {
    for shuffle in [true, false] {
        let mut w = shuffled()?;
        if !shuffle {
            w.studio.mode = tools::Mode::Slip;
        }
        let before = w.now();
        w.mark(0..24_000, (0, 3));
        w.studio.action(Action::Command(edits::Command::Repeat(2)));
        w.fine();
        let doc = w.now();
        for at in [0, 24_000, 48_000] {
            assert_eq!(
                sound(&doc, 0, at..at + 24_000),
                sound(&before, 0, 0..24_000)
            );
        }
        let (from, rest) = match shuffle {
            true => (24_000, vec![(61, 1440), (62, 1920), (63, 2400)]),
            false => (72_000, vec![(63, 1440)]),
        };
        let later = sound(&before, 0, from..200_000);
        assert_eq!(sound(&doc, 0, 72_000..200_000 - from + 72_000), later);
        let all = [vec![(60, 0), (60, 480), (60, 960)], rest].concat();
        assert_eq!(notes(&doc, 3), all);
        assert_eq!(w.studio.span.as_ref().unwrap().range(), 24_000..72_000);
        w.studio.action(Action::Undo(false));
        assert_eq!(w.now(), before);
        // Notes alone.
        w.mark(0..24_000, (3, 3));
        w.studio.action(Action::Duplicate);
        w.fine();
        let doc = w.now();
        let rest = match shuffle {
            true => vec![(61, 960), (62, 1440), (63, 1920)],
            false => vec![(62, 960), (63, 1440)],
        };
        assert_eq!(notes(&doc, 3), [vec![(60, 0), (60, 480)], rest].concat());
        assert_eq!(doc.tracks[0], before.tracks[0]);
        assert_eq!(w.studio.span.as_ref().unwrap().range(), 24_000..48_000);
        w.studio.action(Action::Undo(false));
        w.mark(0..24_000, (3, 3));
        w.studio.action(Action::Extend);
        w.fine();
        assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..48_000);
    }
    Ok(())
}
#[test]
fn shuffle_keeps_notes_and_audio_together_off_the_grid() -> Result<()> {
    let mut w = shuffled()?;
    w.mark(3..1_010, (0, 3));
    w.studio.action(Action::Copy(false));
    let before = w.now();
    w.mark(12_345..13_333, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    // Audio moves by 19 frames, so notes stay where they are.
    let later = |d: &Session| notes(d, 3)[1..].to_vec();
    assert_eq!(later(&w.now()), later(&before));
    // A lock leaves no room, and then nothing changes at all.
    w.studio.action(Action::Undo(false));
    set(&mut w, |d| d.tracks[0].clips[0].props.lock.edit = true)?;
    let before = w.now();
    w.mark(20_000..20_000, (0, 3));
    w.studio.action(Action::Paste);
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn notes_alone_repeat_from_the_dialog() -> Result<()> {
    let mut w = shuffled()?;
    let press = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    w.mark(0..24_000, (3, 3));
    w.frame(vec![press(Key::R, Modifiers::ALT)]);
    let open = matches!(
        w.studio.editing.dialog,
        Some(edit_dialogs::Dialog::Repeat(1))
    );
    assert!(open, "{}", w.studio.status);
    w.studio.editing.dialog = Some(edit_dialogs::Dialog::Repeat(2));
    w.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    w.fine();
    assert_eq!(notes(&w.now(), 3)[..3], [(60, 0), (60, 480), (60, 960)]);
    // Without notes or clips there is nothing to ask.
    w.mark(0..24_000, (2, 2));
    w.studio.ask_repeat();
    assert!(w.studio.editing.dialog.is_none());
    Ok(())
}
#[test]
fn a_duplicate_of_the_same_bar_is_selected() -> Result<()> {
    let mut w = shuffled()?;
    w.studio.mode = tools::Mode::Slip;
    let all = [(60, 0, 100), (60, 480, 580), (62, 960, 1000)];
    let before = set(&mut w, |d| play(d, 3, &all))?;
    w.mark(0..24_000, (3, 3));
    w.studio.action(Action::Duplicate);
    w.fine();
    assert_eq!((w.now(), w.studio.history.done()), (before.clone(), 0));
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 24_000..48_000);
    w.mark(0..24_000, (3, 3));
    w.studio.action(Action::Extend);
    w.fine();
    assert_eq!(w.studio.span.as_ref().unwrap().range(), 0..48_000);
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn a_copy_shorter_than_a_tick_here_keeps_its_notes() -> Result<()> {
    let mut w = two_keys()?;
    set(&mut w, |d| {
        play(d, 3, &[(60, 0, 1), (62, 481, 490)]);
        tempo(d, 3, 480, 60);
    })?;
    // One tick of 50 frames goes inside one of 100.
    w.mark(0..50, (0, 3));
    w.studio.action(Action::Copy(false));
    w.mark(24_010..24_010, (0, 3));
    w.studio.action(Action::Paste);
    w.fine();
    let all = [(60, 0), (62, 481), (60, 481)];
    assert_eq!(notes(&w.now(), 3), all);
    Ok(())
}
#[test]
fn a_note_that_finds_no_place_refuses_the_whole_paste() -> Result<()> {
    let mut w = two_keys()?;
    // The second note would start inside a held one of its key past the end.
    set(&mut w, |d| {
        play(d, 3, &[(60, 0, 10), (61, 400, 450), (61, 750, 1000)]);
        tempo(d, 3, 480, 60);
    })?;
    let before = w.now();
    w.mark(0..24_000, (0, 3));
    w.studio.action(Action::Copy(false));
    w.mark(24_000..24_000, (0, 3));
    w.studio.action(Action::Paste);
    assert!(
        w.studio.status.contains("a note on Keys"),
        "{}",
        w.studio.status
    );
    assert_eq!(w.now(), before);
    Ok(())
}
#[test]
fn copied_automation_takes_the_place_of_copied_notes() -> Result<()> {
    for cut in [false, true] {
        let mut w = window()?;
        w.studio.editors.held = Some(Default::default());
        w.mark(8_000..12_000, (0, 0));
        w.studio.copy_special(Moves::All, cut)?;
        assert!(w.studio.editors.held.is_none() && w.studio.holds_curves());
    }
    Ok(())
}
#[test]
fn a_paste_of_all_automation_tells_what_it_leaves_out() -> Result<()> {
    use brotools_engine::plugins::Insert;
    let trim = |moves: bool| {
        let mut trim = Insert::new("trim");
        if moves {
            let points = gains(&[(0, 0.4), (10_000, 0.7)]);
            trim.moves.insert("gain".into(), points);
        }
        trim
    };
    for fill in [false, true] {
        for has in [false, true] {
            let mut w = window()?;
            set(&mut w, |doc| {
                doc.tracks[0].inserts = vec![trim(true)];
                if has {
                    doc.tracks[1].inserts = vec![trim(false)];
                }
            })?;
            w.mark(0..12_000, (0, 0));
            w.studio.copy_special(Moves::All, true)?;
            w.mark(0..12_000, (1, 1));
            w.studio.run(do_(Special::Paste { fill }))?;
            let track = &w.studio.doc.as_ref().unwrap().tracks[1];
            assert!(!track.gain_points.is_empty());
            assert_eq!(track.inserts.iter().any(|i| i.is_ridden()), has);
            let told = w.studio.status.contains("left out for plug-ins");
            assert_eq!(told, !has, "{}", w.studio.status);
        }
    }
    Ok(())
}
/// Also where all of it is left out, so that nothing changes.
#[test]
fn a_paste_of_nothing_tells_why() -> Result<()> {
    use brotools_engine::plugins::Insert;
    for fill in [false, true] {
        let mut w = window()?;
        set(&mut w, |doc| {
            for track in &mut doc.tracks[..2] {
                track.gain_points = Default::default();
                track.pan_points = Default::default();
            }
            let mut trim = Insert::new("trim");
            let points = gains(&[(0, 0.4), (10_000, 0.7)]);
            trim.moves.insert("gain".into(), points);
            doc.tracks[0].inserts = vec![trim];
        })?;
        w.mark(0..12_000, (0, 0));
        w.studio.copy_special(Moves::All, true)?;
        w.mark(0..12_000, (1, 1));
        let steps = w.studio.history.done();
        w.studio.run(do_(Special::Paste { fill }))?;
        assert_eq!(w.studio.history.done(), steps);
        let told = &w.studio.status;
        assert!(told.starts_with("Nothing pasted"), "{told}");
        assert!(told.contains("left out for plug-ins"), "{told}");
    }
    Ok(())
}
