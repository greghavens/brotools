//! Keyboards that record with a take, on the simulated interface.
use super::*;
use brotools_engine::{midi::Score, midi_take::Merge};
use brotools_surface::keys::Message;

/// The track of notes behind those of the desk.
const KEYS: usize = 4;
/// Frames of one tick, which is as close as a note can be written.
const TICK: u64 = 50;

struct Room(Desk);
impl Drop for Room {
    fn drop(&mut self) {
        keylive::NOW.set(None);
    }
}
impl Room {
    fn new() -> Result<Self> {
        let mut desk = Desk::new()?;
        desk.studio.add_midi(None)?;
        assert!(desk.doc().tracks[KEYS].midi.is_some());
        desk.studio.history = History::default();
        desk.arm(&[KEYS]);
        Ok(Self(desk))
    }
    /// The moment at which this frame of the output is heard.
    fn at(&self, frame: u64) -> Instant {
        let rig = &self.0.rig;
        let frames = frame + rig.late[1] as u64;
        rig.epoch + Duration::from_secs_f64(frames as f64 / f64::from(RATE))
    }
    fn play(&mut self, frame: u64, bytes: [u8; 3]) {
        let one = Message::new("Keys", self.at(frame), &bytes).unwrap();
        self.0.studio.inputs.take.hear(&[one]);
    }
    /// A key goes down and up at these frames of the output.
    fn note(&mut self, key: u8, held: Range<u64>) {
        self.play(held.start, [0x90, key, 90]);
        self.play(held.end, [0x80, key, 0]);
    }
    fn step(&mut self, blocks: usize) {
        for _ in 0..blocks {
            let now = (self.0.rig.now + 256) as f64 / f64::from(RATE);
            keylive::NOW.set(Some(self.0.rig.epoch + Duration::from_secs_f64(now)));
            self.0.step(1);
        }
    }
    fn land(&mut self) {
        let since = Instant::now();
        while self.0.studio.tape.live.is_some() {
            assert!(since.elapsed() < Duration::from_secs(20));
            self.step(1);
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn stop(&mut self) -> Result<()> {
        self.0.studio.run(Action::Play)?;
        self.land();
        Ok(())
    }
    /// Key, start and length of each note, in frames.
    fn notes(&self) -> Vec<(u8, u64, u64)> {
        let doc = self.0.doc();
        let score = Score::compile(doc).unwrap();
        let all = score.notes[KEYS].iter();
        let all = all.map(|n| (n.key, n.start, n.stop - n.start));
        let mut all = all.collect::<Vec<_>>();
        all.sort_by_key(|n| n.1);
        all
    }
    fn wrote(&self, wanted: &[(u8, Range<u64>)]) {
        let got = self.notes();
        let near = |a: u64, b: u64| a.abs_diff(b) <= TICK;
        let same = |(n, w): (&(u8, u64, u64), &(u8, Range<u64>))| {
            n.0 == w.0 && near(n.1, w.1.start) && near(n.1 + n.2, w.1.end)
        };
        assert_eq!(got.len(), wanted.len(), "{got:?} {wanted:?}");
        assert!(got.iter().zip(wanted).all(same), "{got:?} {wanted:?}");
    }
    fn files(&self) -> usize {
        let folder = self.0.dir.path().join("Audio Files");
        std::fs::read_dir(folder).map_or(0, |all| all.count())
    }
}
impl Desk {
    fn doc(&self) -> &Session {
        self.studio.doc.as_ref().unwrap()
    }
}

#[test]
fn a_take_with_keyboards_only_needs_no_input() -> Result<()> {
    let mut room = Room::new()?;
    let before = room.0.studio.doc.clone();
    room.0.studio.cursor = 5000;
    room.0.record()?;
    room.step(20);
    assert!(room.0.ends.borrow().1.is_none(), "an input was opened");
    let live = room.0.studio.tape.live.as_ref().unwrap();
    assert!(live.records_now() && live.at > 5000);
    room.note(60, 6000..12_000);
    // This one is still down at the end.
    room.play(13_000, [0x90, 64, 90]);
    room.step(40);
    room.stop()?;
    assert_eq!(room.0.studio.status, "Recorded 1 track");
    let notes = room.notes();
    assert_eq!(notes.len(), 2);
    assert!(notes[0].1.abs_diff(11_000) <= TICK && notes[0].2.abs_diff(6000) <= TICK);
    assert!(notes[1].1.abs_diff(18_000) <= TICK && notes[1].2 > 0);
    assert_eq!((room.files(), room.0.studio.history.done()), (0, 1));
    room.0.studio.run(Action::Undo(false))?;
    assert!(room.0.studio.doc == before);
    Ok(())
}
#[test]
fn audio_and_keyboards_go_back_in_one_step() -> Result<()> {
    let mut room = Room::new()?;
    room.0.arm(&[1]);
    let before = room.0.studio.doc.clone();
    room.0.studio.cursor = 5000;
    room.0.record()?;
    room.step(10);
    room.note(60, 4000..9000);
    room.step(50);
    room.stop()?;
    assert_eq!(room.0.studio.status, "Recorded 2 tracks");
    room.wrote(&[(60, 9000..14_000)]);
    let clip = room.0.clips(1)[0].clone();
    assert_eq!(clip.start, 5000);
    // The audio lies as exactly as it does without a keyboard.
    let taken = room.0.audio(&clip);
    let music = room.0.music[5000..].iter().map(|m| m[0]);
    let mut both = taken.iter().zip(music).skip(500).take(9000);
    assert!(both.all(|(a, b)| *a == b));
    assert_eq!(room.0.studio.history.done(), 1);
    room.0.studio.run(Action::Undo(false))?;
    assert!(room.0.studio.doc == before);
    Ok(())
}
#[test]
fn the_last_pass_that_was_played_stays() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        let second = u64::from(RATE);
        room.0.studio.tape.mode = Mode::Loop;
        room.0.studio.span = Some(tools::Span::over(1..=1, &(0..second)));
        room.0.record()?;
        room.step(4);
        room.note(60, 10_000..15_000);
        room.note(62, second + 20_000..second + 24_000);
        // Nothing is played in the third pass.
        room.step((2 * second as usize + 30_000) / 256);
        room.stop()?;
        room.wrote(&[(62, 20_000..24_000)]);
        assert_eq!(room.0.studio.history.done(), 1);
    }
    Ok(())
}
#[test]
fn a_punch_takes_only_what_was_played_inside_it() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        room.0.studio.tape.mode = Mode::Quick;
        room.0.rig = Rig::new(4, RATE, 256);
        room.0.studio.run(Action::Play)?;
        room.step(4);
        room.note(60, 2000..4000);
        room.step(36);
        room.0.studio.press_record()?;
        let from = room.0.studio.tape.live.as_ref().unwrap().at;
        room.note(62, from + 3000..from + 5000);
        room.step(40);
        room.0.studio.press_record()?;
        let to = room.0.studio.tape.live.as_ref().unwrap().at;
        room.note(64, to + 2000..to + 4000);
        room.step(40);
        room.stop()?;
        let status = &room.0.studio.status;
        assert!(status.starts_with("Recorded"), "{audio} {status}");
        room.wrote(&[(62, from + 3000..from + 5000)]);
    }
    Ok(())
}
#[test]
fn a_count_off_is_no_part_of_the_take() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        count(&mut room.0);
        room.0.studio.cursor = 9000;
        room.0.record()?;
        room.step(4);
        room.note(60, 20_000..30_000);
        // Down before the take and held into it.
        room.note(62, BAR - 5000..BAR + 6000);
        room.note(64, BAR + 8000..BAR + 9000);
        assert!(room.0.studio.tape.live.as_ref().unwrap().counting);
        room.step((BAR as usize + 15_000) / 256);
        assert!(!room.0.studio.tape.live.as_ref().unwrap().counting);
        room.stop()?;
        room.wrote(&[(62, 9000..15_000), (64, 17_000..18_000)]);
    }
    Ok(())
}
#[test]
fn a_stop_ahead_of_the_take_writes_no_note() -> Result<()> {
    for counted in [false, true] {
        let mut room = Room::new()?;
        if counted {
            count(&mut room.0);
        }
        let before = room.0.studio.doc.clone();
        rolled(&mut room.0, 20_000..30_000, [15_000, 0])?;
        room.step(4);
        room.note(60, 2000..4000);
        room.step(20);
        room.stop()?;
        let status = &room.0.studio.status;
        assert!(status.starts_with("Stopped before"), "{status}");
        assert!(room.0.studio.doc == before);
        assert_eq!((room.0.studio.history.done(), room.files()), (0, 0));
        // Nothing of it turns up in the next one.
        room.0.studio.rolls.on = [false; 2];
        room.0.studio.count.on = false;
        room.0.record()?;
        room.step(30);
        room.stop()?;
        assert!(room.notes().is_empty());
    }
    Ok(())
}
#[test]
fn a_lost_output_keeps_what_was_played() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        room.0.studio.span = Some(tools::Span::over(1..=1, &(0..40_000)));
        room.0.record()?;
        room.step(4);
        room.note(60, 3000..6000);
        // Down when the output goes. What comes later was played to nothing.
        room.note(62, 8000..14_000);
        room.note(64, 12_000..13_000);
        room.step(60);
        let lost = room.at(10_000);
        let clock = room.0.studio.playback.as_ref().unwrap().clock().unwrap();
        clock.lose(lost);
        room.0.studio.ears.unplug_output();
        room.land();
        let status = room.0.studio.status.clone();
        let count = 1 + usize::from(audio);
        assert!(
            status.contains(&format!("Recorded {count} track")),
            "{status}"
        );
        for told in [
            "Instrument 5 cut short",
            ".208 of",
            "the playback device failed",
        ] {
            assert!(status.contains(told), "{told}: {status}");
        }
        room.wrote(&[(60, 3000..6000), (62, 8000..10_000)]);
        assert_eq!(room.0.studio.history.done(), 1);
    }
    Ok(())
}
#[test]
fn loop_playback_adds_each_round_to_the_ones_before() -> Result<()> {
    let mut room = Room::new()?;
    room.0.studio.inputs.take.merge = true;
    let second = u64::from(RATE);
    room.0.studio.span = Some(tools::Span::over(1..=1, &(0..second)));
    room.0.studio.cycle.recall(Some(0..second));
    room.0.record()?;
    room.step(4);
    room.note(60, 10_000..15_000);
    room.note(62, second + 20_000..second + 24_000);
    room.step((2 * second as usize + 5_000) / 256);
    assert!(room.0.studio.tape.live.is_some(), "it does not go round");
    room.stop()?;
    room.wrote(&[(60, 10_000..15_000), (62, 20_000..24_000)]);
    Ok(())
}
#[test]
fn a_selection_ends_the_take_by_itself() -> Result<()> {
    let mut room = Room::new()?;
    rolled(&mut room.0, 9000..17_000, [4000, 6000])?;
    room.step(4);
    room.note(60, 1000..2000);
    room.note(62, 5000..7000);
    room.note(64, 11_000..13_000);
    room.note(66, 14_000..15_000);
    room.land();
    assert_eq!(room.0.studio.status, "Recorded 1 track");
    room.wrote(&[(62, 10_000..12_000), (64, 16_000..17_000)]);
    Ok(())
}
#[test]
fn a_track_armed_during_a_take_records_from_there() -> Result<()> {
    let mut room = Room::new()?;
    room.0.studio.add_midi(None)?;
    room.0.record()?;
    room.step(20);
    room.0.arm(&[KEYS]);
    let to = room.0.studio.tape.live.as_ref().unwrap().at;
    room.note(60, 1000..2000);
    room.note(62, to + 2000..to + 3000);
    room.step(20);
    room.0.arm(&[KEYS]);
    let from = room.0.studio.tape.live.as_ref().unwrap().at;
    room.note(64, from + 2000..from + 3000);
    room.step(30);
    room.stop()?;
    room.wrote(&[(60, 1000..2000), (64, from + 2000..from + 3000)]);
    Ok(())
}
#[test]
fn a_punch_in_the_count_off_begins_with_the_take() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        count(&mut room.0);
        room.0.studio.tape.mode = Mode::Quick;
        room.0.rig = Rig::new(4, RATE, 256);
        room.0.studio.run(Action::Play)?;
        room.step(4);
        room.0.studio.press_record()?;
        room.note(60, 20_000..30_000);
        room.note(62, BAR + 4000..BAR + 7000);
        room.step((BAR as usize + 12_000) / 256);
        room.stop()?;
        room.wrote(&[(62, 4000..7000)]);
    }
    Ok(())
}
#[test]
fn what_a_take_replaces_is_not_heard_under_it() -> Result<()> {
    let mut room = Room::new()?;
    room.0.record()?;
    room.step(4);
    room.note(60, 2000..4000);
    room.note(62, 10_000..12_000);
    room.note(64, 18_000..20_000);
    room.step(100);
    room.stop()?;
    let doc = room.0.studio.doc.as_mut().unwrap();
    keylive::silence(doc, &BTreeSet::from([KEYS]), 8000..15_000)?;
    room.wrote(&[(60, 2000..4000), (64, 18_000..20_000)]);
    Ok(())
}
#[test]
fn merge_counts_from_where_it_was_pressed() -> Result<()> {
    for on in [true, false] {
        let mut room = Room::new()?;
        room.0.record()?;
        room.step(4);
        room.note(60, 2000..4000);
        room.note(62, 20_000..22_000);
        room.step(100);
        room.stop()?;
        room.0.studio.cursor = 0;
        room.0.studio.inputs.take.merge = on;
        room.0.record()?;
        room.step(40);
        // One is held across the change.
        room.note(70, 6000..15_000);
        room.0.studio.inputs.take.merge = !on;
        room.0.studio.follow_merge();
        room.step(70);
        room.stop()?;
        room.wrote(&match on {
            true => [(60, 2000..4000), (70, 6000..15_000)],
            false => [(70, 6000..15_000), (62, 20_000..22_000)],
        });
        // It is one step all the same.
        assert_eq!(room.0.studio.history.done(), 2);
    }
    Ok(())
}
#[test]
fn a_key_held_into_loop_record_counts_as_played() -> Result<()> {
    let mut room = Room::new()?;
    count(&mut room.0);
    let second = u64::from(RATE);
    room.0.studio.tape.mode = Mode::Loop;
    room.0.studio.span = Some(tools::Span::over(1..=1, &(0..second)));
    room.0.record()?;
    room.step(4);
    room.note(60, BAR - 5000..BAR + 24_000);
    room.step((BAR + second * 2 + 9000) as usize / 256);
    room.stop()?;
    room.wrote(&[(60, 0..24_000)]);
    Ok(())
}
#[test]
fn an_output_lost_before_anything_was_heard_is_told() -> Result<()> {
    let mut room = Room::new()?;
    let before = room.0.studio.doc.clone();
    room.0.record()?;
    let clock = room.0.studio.playback.as_ref().unwrap().clock().unwrap();
    clock.lose(Instant::now());
    room.0.studio.ears.unplug_output();
    room.0.wait();
    let status = &room.0.studio.status;
    assert_eq!(status, "Error · the playback device failed");
    assert!(room.0.studio.doc == before);
    assert_eq!(room.0.studio.history.done(), 0);
    Ok(())
}
#[test]
fn a_take_that_cannot_start_keeps_nothing_that_is_played() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        let ports = room.0.studio.ears.ports.as_mut().unwrap();
        ports.output = Box::new(|_| Err("no output there".into()));
        room.0.studio.record().unwrap_err();
        assert!(room.0.studio.tape.live.is_none());
        room.note(60, 1000..2000);
        assert_eq!(room.0.studio.inputs.take.kept(), 0);
    }
    Ok(())
}
#[test]
fn a_very_short_loop_is_refused_before_it_starts() -> Result<()> {
    let mut room = Room::new()?;
    for (long, fits) in [(1, false), (4799, false), (4800, true)] {
        room.0.studio.span = Some(tools::Span::over(1..=1, &(0..long)));
        room.0.studio.cycle.recall(Some(0..long));
        let told = room.0.record();
        assert_eq!(told.is_ok(), fits, "{long}");
        assert_eq!(room.0.studio.tape.live.is_some(), fits);
    }
    room.step(100);
    room.stop()?;
    Ok(())
}
#[test]
fn the_release_chosen_last_counts_even_with_merge_off() -> Result<()> {
    for last in [Merge::Latch, Merge::UntilNext] {
        let mut room = Room::new()?;
        // The track lifts its pedal at tick 400.
        let track = &mut room.0.studio.doc.as_mut().unwrap().tracks[KEYS];
        let events = std::sync::Arc::make_mut(&mut track.midi.as_mut().unwrap().events);
        for (tick, value) in [(20, 127), (400, 0)] {
            let data = vec![64, value];
            let event = brotools_engine::midi::Event {
                tick,
                status: 0xb0,
                meta: None,
                data,
                was: None,
            };
            events.insert(events.len() - 1, event);
        }
        events.last_mut().unwrap().tick = 400;
        room.0.studio.inputs.take.merge = true;
        room.0.studio.inputs.take.release = match last {
            Merge::Latch => Merge::UntilNext,
            Merge::UntilNext => Merge::Latch,
        };
        room.0.record()?;
        room.step(4);
        room.play(9000, [0xb0, 64, 100]);
        room.step(110);
        room.0.studio.inputs.take.merge = false;
        room.0.studio.follow_merge();
        room.0.studio.inputs.take.release = last;
        room.0.studio.follow_merge();
        room.step(10);
        room.stop()?;
        let track = &room.0.doc().tracks[KEYS];
        let events = &track.midi.as_ref().unwrap().events;
        let there = events.iter().any(|e| e.tick == 400 && e.data == [64, 0]);
        assert_eq!(there, last == Merge::UntilNext);
    }
    Ok(())
}
/// The window hears this, and what it does with it at the end of the frame.
fn heard(room: &mut Room, all: Vec<Message>) -> bool {
    room.0.studio.inputs.fake = all;
    let all = room.0.studio.inputs.hear();
    let [first, _] = room.0.studio.part_played(all);
    room.0.studio.follow_wait(&room.0.ctx, &first)
}
#[test]
fn a_take_keeps_what_ended_the_wait_and_all_after_it() -> Result<()> {
    let mut virtual_room = Room::new()?;
    virtual_room.0.studio.inputs.unplug();
    virtual_room.0.studio.inputs.keyboard.open = true;
    virtual_room.0.studio.run(Action::Wait)?;
    virtual_room.0.studio.press_record()?;
    virtual_room.0.studio.run(Action::Play)?;
    assert!(virtual_room.0.studio.waiting());
    let ctx = egui::Context::default();
    let key = |r: &mut Room, pressed| {
        let event = egui::Event::Key {
            key: egui::Key::A,
            physical_key: Some(egui::Key::A),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = ctx.run(
            egui::RawInput {
                events: vec![event],
                ..Default::default()
            },
            |ctx| r.0.studio.inputs.perform(ctx, true),
        );
    };
    key(&mut virtual_room, true);
    virtual_room.0.rig = Rig::new(4, RATE, 256);
    assert!(heard(&mut virtual_room, vec![]));
    virtual_room.step(5);
    key(&mut virtual_room, false);
    virtual_room.0.studio.inputs.hear();
    virtual_room.step(20);
    virtual_room.stop()?;
    assert_eq!(
        virtual_room.notes().iter().map(|n| n.0).collect::<Vec<_>>(),
        [60]
    );
    drop(virtual_room);
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        room.0.studio.cursor = 9000;
        waits(&mut room.0, Mode::Normal)?;
        room.0.studio.setup_open = true;
        let behind = vec![played(&[0x90, 50, 90]), played(&[0x80, 50, 0])];
        assert!(!heard(&mut room, behind));
        room.0.studio.setup_open = false;
        assert!(room.0.studio.waiting());
        // One is over before the take has begun, the other is held into it.
        let all = [[0x90, 64, 90], [0x90, 60, 90], [0x80, 64, 0]];
        let all = all.iter().map(|b| played(b)).collect();
        thread::sleep(Duration::from_millis(20));
        room.0.rig = Rig::new(4, RATE, 256);
        assert!(heard(&mut room, all), "{audio}");
        room.step(4);
        room.play(5000, [0x80, 60, 0]);
        room.note(62, 7000..9000);
        room.step(60);
        room.stop()?;
        let mut notes = room.notes();
        notes.sort();
        let keys = notes.iter().map(|n| n.0).collect::<Vec<_>>();
        assert_eq!(keys, [60, 62, 64], "{audio}");
        assert_eq!((notes[0].1, notes[2].1), (9000, 9000));
        assert!(notes[0].2.abs_diff(5000) <= TICK && notes[2].2 <= TICK);
        assert!(notes[1].1.abs_diff(16_000) <= TICK);
        assert_eq!(room.0.clips(1).len(), usize::from(audio));
        assert_eq!(room.0.studio.history.done(), 1);
        // The next take without a wait has nothing of it.
        room.0.studio.run(Action::Wait)?;
        room.0.studio.cursor = 60_000;
        room.0.record()?;
        room.step(4);
        room.note(65, 2000..4000);
        room.step(40);
        room.stop()?;
        assert_eq!(room.notes().len(), 4);
    }
    Ok(())
}
#[test]
fn a_wait_that_leads_to_no_take_keeps_nothing() -> Result<()> {
    let note = || vec![played(&[0x90, 60, 90]), played(&[0x80, 60, 0])];
    let mut room = Room::new()?;
    for ends in [Action::Stop, Action::Record, Action::Wait] {
        waits(&mut room.0, Mode::Normal)?;
        room.0.studio.inputs.fake = note();
        room.0.studio.inputs.hear();
        room.0.studio.run(ends)?;
        assert!(!room.0.studio.waiting());
        assert_eq!(room.0.studio.inputs.take.kept(), 0);
        room.0.studio.tape.ready = false;
    }
    // It cannot begin without a selection to go round in.
    waits(&mut room.0, Mode::Loop)?;
    assert!(!heard(&mut room, note()));
    assert!(room.0.studio.status.contains("at least one second"));
    assert_eq!(room.0.studio.inputs.take.kept(), 0);
    Ok(())
}
#[test]
fn a_wait_cannot_begin_during_a_take() -> Result<()> {
    let mut room = Room::new()?;
    room.0.studio.inputs.pretend("Keys");
    room.0.record()?;
    room.step(4);
    room.note(60, 2000..4000);
    room.step(20);
    assert!(room.0.studio.begin_wait(true).is_err());
    assert!(!room.0.studio.waiting() && room.0.studio.tape.live.is_some());
    room.step(20);
    room.stop()?;
    room.wrote(&[(60, 2000..4000)]);
    Ok(())
}
#[test]
fn a_wait_goes_round_with_loop_playback_only_for_keyboards() -> Result<()> {
    for (audio, turned) in [(false, false), (true, false), (false, true)] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        room.0.studio.cursor = 3000;
        room.0.studio.cycle.recall(Some(10_000..20_000));
        waits(&mut room.0, Mode::Normal)?;
        if turned {
            room.0.studio.cycle.enabled = false;
        }
        let begun = heard(&mut room, vec![played(&[0x90, 60, 90])]);
        // Another place ends the wait.
        assert_eq!(begun, !turned, "{audio}");
        assert!(!room.0.studio.waiting());
        if begun {
            let start = room.0.studio.tape.live.as_ref().unwrap().start;
            assert_eq!(start, if audio { 3000 } else { 10_000 });
            room.0.studio.run(Action::Cancel)?;
            room.land();
        }
    }
    Ok(())
}
#[test]
fn a_track_of_notes_can_join_during_the_wait() -> Result<()> {
    for mode in [Mode::Normal, Mode::Track] {
        let mut room = Room::new()?;
        room.0.studio.add_midi(None)?;
        waits(&mut room.0, mode)?;
        room.0.arm(&[KEYS + 1]);
        assert!(room.0.studio.waiting() && room.0.studio.arm.ready(KEYS + 1));
        assert!(heard(&mut room, vec![played(&[0x90, 60, 90])]));
        let live = room.0.studio.tape.live.as_ref().unwrap();
        assert!(live.keys.open(KEYS) && live.keys.open(KEYS + 1));
        room.0.studio.run(Action::Cancel)?;
        room.land();
    }
    Ok(())
}
#[test]
fn a_slower_keyboard_keeps_what_it_played_first() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        // Letting go of this during the wait begins nothing.
        room.0.studio.inputs.fake = vec![played(&[0x90, 50, 90])];
        room.0.studio.inputs.hear();
        waits(&mut room.0, Mode::Normal)?;
        let old = played(&[0x80, 50, 0]);
        let from = |bytes: &[u8]| Message::new("Slow", Instant::now(), bytes).unwrap();
        let slow = vec![from(&[0x90, 60, 90]), from(&[0x80, 60, 0])];
        let fast = played(&[0x90, 64, 90]);
        thread::sleep(Duration::from_millis(20));
        room.0.rig = Rig::new(4, RATE, 256);
        assert!(heard(&mut room, vec![old, fast]));
        room.0.studio.inputs.fake = slow;
        room.0.studio.inputs.hear();
        room.step(4);
        room.play(5000, [0x80, 64, 0]);
        room.step(40);
        room.stop()?;
        let mut keys = room.notes().iter().map(|n| n.0).collect::<Vec<_>>();
        keys.sort();
        assert_eq!(keys, [60, 64], "{audio}");
        assert!(room.notes().iter().all(|n| n.1 == 0));
    }
    Ok(())
}
#[test]
fn a_punch_after_the_wait_leaves_out_what_was_over() -> Result<()> {
    // Record is pressed before Play, only once the pass runs, or also let go
    // and pressed again.
    for presses in [0, 1, 2] {
        let mut room = Room::new()?;
        waits(&mut room.0, Mode::Quick)?;
        if presses == 1 {
            room.0.studio.run(Action::Stop)?;
            room.0.studio.tape.ready = false;
            room.0.studio.run(Action::Play)?;
        }
        let all = [[0x90, 60, 90], [0x90, 64, 90], [0x80, 60, 0]];
        let all = all.iter().map(|b| played(b)).collect();
        thread::sleep(Duration::from_millis(20));
        room.0.rig = Rig::new(4, RATE, 256);
        assert!(heard(&mut room, all));
        for _ in 0..presses {
            room.0.studio.press_record()?;
        }
        room.step(4);
        room.play(5000, [0x80, 64, 0]);
        room.step(40);
        room.stop()?;
        let mut keys = room.notes().iter().map(|n| n.0).collect::<Vec<_>>();
        keys.sort();
        let wanted: &[u8] = if presses == 0 { &[60, 64] } else { &[64] };
        assert_eq!(keys, wanted, "{presses}");
    }
    Ok(())
}
#[test]
fn a_wait_ends_when_a_selection_would_be_gone_over_in_another_way() -> Result<()> {
    type Change = fn(&mut Desk);
    let changes: [(bool, bool, Change); 4] = [
        (true, true, |_| ()),
        (true, false, |d| d.studio.cycle.enabled = false),
        (true, false, |d| d.arm(&[1])),
        (false, false, |d| d.studio.cycle.enabled = true),
    ];
    for (n, (on, stays, change)) in changes.into_iter().enumerate() {
        let mut room = Room::new()?;
        room.0.studio.cycle.recall(Some(0..40_000));
        room.0.studio.cycle.enabled = on;
        room.0.studio.span = Some(tools::Span::over(1..=1, &(10_000..20_000)));
        waits(&mut room.0, Mode::Normal)?;
        change(&mut room.0);
        let begun = heard(&mut room, vec![played(&[0x90, 60, 90])]);
        assert_eq!(begun, stays, "{n}");
        assert!(!room.0.studio.waiting());
        if begun {
            room.0.studio.run(Action::Cancel)?;
            room.land();
        }
    }
    Ok(())
}
#[test]
fn a_take_of_keyboards_waits_for_a_dialog_to_close() -> Result<()> {
    let mut room = Room::new()?;
    let before = room.0.studio.doc.clone();
    room.0.studio.setup.pretend(true);
    room.0.studio.setup.open = true;
    assert!(room.0.studio.dialog_open());
    let told = room.0.record().unwrap_err().to_string();
    assert!(told.contains("close the dialog"), "{told}");
    assert!(room.0.studio.tape.live.is_none() && room.0.studio.playback.is_none());
    assert!(room.0.studio.doc == before);
    room.0.studio.setup.pretend(false);
    room.0.studio.setup.open = false;
    room.0.record()?;
    assert!(room.0.studio.tape.live.is_some());
    room.step(100);
    room.stop()
}
impl Room {
    /// The key goes down or up right now, for the ears and for the take.
    fn touch(&mut self, bytes: [u8; 3]) {
        let frame = self.0.rig.now as u64;
        self.play(frame, bytes);
        let port = "Keys".into();
        self.0.studio.inputs.thru.play(&port, Some(bytes));
    }
    /// The loudest this track gets in so many blocks.
    fn loud(&mut self, blocks: usize) -> f32 {
        let mut most = 0f32;
        for _ in 0..blocks {
            self.0.studio.meters = Default::default();
            self.step(1);
            let strip = self.0.studio.meters.strips.get(KEYS);
            let level = strip.map_or(0., |s| s.level[0][0].max(s.level[0][1]));
            most = most.max(level);
        }
        most
    }
}
#[test]
fn what_is_played_is_heard_once_while_the_loop_goes_round() -> Result<()> {
    for merge in [false, true] {
        let mut room = Room::new()?;
        room.0.studio.inputs.take.merge = merge;
        let second = u64::from(RATE);
        room.0.studio.tape.mode = Mode::Loop;
        room.0.studio.span = Some(tools::Span::over(1..=1, &(0..second)));
        room.0.record()?;
        room.step(30);
        assert_eq!(room.loud(4), 0.);
        room.touch([0x90, 60, 90]);
        let live = room.loud(20);
        assert!(live > 0.);
        room.touch([0x80, 60, 0]);
        // From here on nobody plays, and the loop comes round twice.
        room.step(60);
        assert_eq!(room.loud(2 * second as usize / 256), 0., "{merge}");
        room.stop()?;
        assert_eq!(room.notes().len(), 1);
        // Now the timeline has it, and plays it once and as loud.
        room.0.studio.tape.mode = Mode::Normal;
        room.0.studio.span = None;
        room.0.studio.selection = None;
        room.0.studio.cursor = 0;
        room.0.rig = Rig::new(4, RATE, 256);
        room.0.studio.run(Action::Play)?;
        let again = room.loud(80);
        assert!((again - live).abs() < 0.02 * live, "{merge} {live} {again}");
    }
    Ok(())
}
#[test]
fn a_note_is_heard_as_played_and_written_on_the_grid() -> Result<()> {
    let mut room = Room::new()?;
    room.0.studio.editing.midi_ops.quantize_input();
    room.0.record()?;
    room.step(30);
    assert_eq!(room.loud(2), 0.);
    let played = room.0.rig.now as u64;
    room.touch([0x90, 60, 90]);
    assert!(room.loud(1) > 0.);
    room.step(30);
    room.touch([0x80, 60, 0]);
    room.step(20);
    room.stop()?;
    let start = room.notes()[0].1;
    // A sixteenth is 6000 frames long.
    assert_eq!(start % 6000, 0);
    assert!(start.abs_diff(played) > 2 * TICK, "{played}");
    Ok(())
}
#[test]
fn a_take_that_stops_lets_go_of_the_keys_before_its_files_are_written() -> Result<()> {
    type End = fn(&mut Room) -> Result<()>;
    let ends: [(&str, End); 5] = [
        ("stop", |r| r.0.studio.run(Action::Stop)),
        ("space", |r| r.0.studio.run(Action::Play)),
        ("cancel", |r| r.0.studio.run(Action::Cancel)),
        ("record", |r| r.0.studio.press_live()),
        ("by itself", |r| {
            // Its files may be finished, and the take placed, in the same frame.
            let runs = |r: &Room| {
                let live = r.0.studio.tape.live.as_ref();
                live.is_some_and(|l| l.stopping.is_none())
            };
            let since = Instant::now();
            while runs(r) {
                assert!(since.elapsed() < Duration::from_secs(20));
                r.step(1);
            }
            Ok(())
        }),
    ];
    for (name, end) in ends {
        for audio in [false, true] {
            let mut room = Room::new()?;
            if audio {
                room.0.arm(&[1]);
            }
            if name == "by itself" {
                room.0.studio.span = Some(tools::Span::over(1..=1, &(0..20_000)));
            }
            room.0.record()?;
            room.step(30);
            room.touch([0xb0, 64, 127]);
            room.touch([0x90, 60, 90]);
            room.touch([0x80, 60, 0]);
            room.step(8);
            assert!(room.0.turn() > 0., "{name} {audio}");
            end(&mut room).map_err(|e| format!("{name}: {e}"))?;
            // The window does nothing more, as if a disk had stalled.
            (0..200).for_each(|_| _ = room.0.turn());
            assert_eq!(room.0.turn(), 0., "{name} {audio}");
            let placed = room.0.studio.tape.live.is_none();
            assert!(!placed || name == "by itself", "{name} {audio}");
            // A key struck by now has nothing to do with the take.
            room.touch([0x90, 62, 90]);
            room.land();
            room.step(8);
            assert!(room.0.turn() > 0., "{name} {audio}");
            room.touch([0x80, 62, 0]);
            room.step(200);
            assert_eq!(room.0.turn(), 0., "{name} {audio}");
        }
    }
    Ok(())
}
#[test]
fn the_first_note_is_heard_at_once_and_recorded_once() -> Result<()> {
    for audio in [false, true] {
        let mut room = Room::new()?;
        if audio {
            room.0.arm(&[1]);
        }
        room.0.studio.cursor = 9000;
        waits(&mut room.0, Mode::Normal)?;
        room.step(20);
        assert_eq!(room.loud(4), 0.);
        let port = "Keys".into();
        let down = [0x90, 60, 90];
        room.0.studio.inputs.thru.play(&port, Some(down));
        // The wait has not even noticed it.
        let live = room.loud(8);
        assert!(live > 0. && room.0.studio.waiting(), "{audio}");
        room.0.rig = Rig::new(4, RATE, 256);
        assert!(heard(&mut room, vec![played(&down)]), "{audio}");
        for _ in 0..30 {
            assert!(room.loud(1) > 0., "{audio}: it stopped");
        }
        room.touch([0x80, 60, 0]);
        room.step(100);
        assert_eq!(room.loud(4), 0., "{audio}");
        room.stop()?;
        let notes = room.notes();
        assert_eq!(notes.len(), 1, "{audio}");
        assert_eq!((notes[0].0, notes[0].1), (60, 9000), "{audio}");
        room.0.studio.run(Action::Wait)?;
        room.0.studio.cursor = 0;
        room.0.rig = Rig::new(4, RATE, 256);
        room.0.studio.run(Action::Play)?;
        let again = room.loud(80);
        assert!((again - live).abs() < 0.02 * live, "{audio} {live} {again}");
    }
    Ok(())
}
#[test]
fn a_track_monitored_during_a_take_is_not_recorded() -> Result<()> {
    let mut room = Room::new()?;
    room.0.studio.add_midi(None)?;
    let second = KEYS + 1;
    room.0.record()?;
    room.step(20);
    room.0
        .studio
        .arm(second, arm::Press::Input(arm::Reach::One));
    let heard = room.0.studio.thru_tracks();
    let heard = heard.iter().map(|t| t.0).collect::<Vec<_>>();
    assert_eq!(heard, [KEYS, second], "{}", room.0.studio.status);
    room.note(64, 8000..12_000);
    room.step(40);
    room.stop()?;
    room.wrote(&[(64, 8000..12_000)]);
    assert!(Score::compile(room.0.doc())?.notes[second].is_empty());
    // It is still monitored, and still not armed.
    assert_eq!(room.0.studio.arm.keys(), &[KEYS].into());
    assert!(room.0.studio.arm.played().contains(&second));
    Ok(())
}
#[test]
fn a_take_over_all_points_of_a_lane_lasts_as_long_as_the_session() -> Result<()> {
    // Keyboards alone, and with an input.
    for inputs in [&[][..], &[1]] {
        let mut room = Room::new()?;
        let studio = &mut room.0.studio;
        let mut next = studio.doc.clone().unwrap();
        let point = |frame| brotools_engine::GainPoint {
            frame,
            gain: 1.,
            step: false,
        };
        next.tracks[0].gain_points = [point(0), point(brotools_engine::LATEST - 1)].into();
        studio.put_curves(next)?;
        studio.do_lanes(0, auto_lanes::Do::Only(riding::What::Volume));
        let lane = studio.auto_lanes.id(0, riding::What::Volume);
        studio.mark(tools::Span::over(0..=0, &(0..9)).in_lane(lane))?;
        studio.select_all();
        assert!(studio.span.as_ref().unwrap().range().end >= brotools_engine::LATEST - 1);
        studio.rolls.on = [true, true];
        studio.rolls.amounts = [4_800, 4_800];
        let end = studio.end;
        room.0.arm(inputs);
        room.0.record()?;
        room.step(20);
        assert!(room.0.studio.tape.live.is_some());
        // It ends by itself, and no later than it should.
        room.step(((end + 4_800) / 256) as usize + 60);
        room.land();
        assert_eq!(room.0.studio.end, end);
        assert!(!room.0.studio.status.contains("Error"));
    }
    Ok(())
}
#[test]
fn a_take_without_a_near_end_goes_on_until_stop() -> Result<()> {
    let mut room = Room::new()?;
    room.0.studio.rolls.on = [true, true];
    room.0.studio.rolls.amounts = [4_800, 4_800];
    let range = 100..brotools_engine::LATEST;
    room.0.studio.mark(tools::Span::over(KEYS..=KEYS, &range))?;
    room.0.record()?;
    room.step(80);
    let live = room.0.studio.tape.live.as_ref();
    let at = live.expect("the take goes on").at;
    assert!((9_600..24_000).contains(&at), "{at}");
    room.stop()
}
