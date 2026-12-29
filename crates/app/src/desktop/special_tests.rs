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
            made: 1,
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
            made: 1,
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
