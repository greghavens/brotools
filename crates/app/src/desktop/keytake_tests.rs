//! Takes on a clock that is made up.
use super::*;
use brotools_engine::{Track, midi::MidiTrack, midi_heard::Listen};

/// Two tracks of notes at 48 kHz and 120 BPM, a tick to 50 frames.
fn doc() -> Session {
    let mut doc = blank();
    for name in ["Left", "Right"] {
        let mut track = Track::auxiliary(name.into());
        track.routing.auxiliary = false;
        track.midi = Some(MidiTrack::empty(480, name));
        track.props.listen = Listen {
            port: Some(name.into()),
            channel: None,
        };
        doc.tracks.push(track);
    }
    doc
}
struct Room {
    keys: KeyTake,
    quantize: Option<Quantize>,
    /// Where the take is heard to begin.
    zero: Instant,
}
impl Room {
    fn new() -> Self {
        let zero = Instant::now() + Duration::from_secs(10);
        let (keys, quantize) = (KeyTake::default(), None);
        Self {
            keys,
            quantize,
            zero,
        }
    }
    fn at(&self, ms: i64) -> Instant {
        let far = Duration::from_millis(ms.unsigned_abs());
        match ms < 0 {
            true => self.zero - far,
            false => self.zero + far,
        }
    }
    fn play(&mut self, port: &str, ms: i64, bytes: &[u8]) {
        let one = Message::new(port, self.at(ms), bytes).unwrap();
        self.keys.hear(&[one]);
    }
    /// One pass of two seconds from the start, on each of these tracks.
    fn write(&mut self, doc: &mut Session, tracks: &[usize], first: Option<i64>) -> Told {
        let pass = Pass {
            from: 0,
            range: 0..96_000,
        };
        let lanes = tracks
            .iter()
            .map(|&i| (i, vec![pass.clone()].into_iter()))
            .collect();
        let zero = self.zero;
        let clock = move |at: Instant| match at.checked_duration_since(zero) {
            Some(past) => past.as_millis() as i64 * 48,
            None => -((zero - at).as_millis() as i64) * 48,
        };
        let way = Way {
            over: vec![(0, self.keys.how(false))],
            release: self.keys.release,
            heard_only: false,
            first: first.map(|ms| (self.at(ms), tracks.iter().copied().collect())),
            quantize: self.quantize.map(|to| Ok((to, 1))),
        };
        self.keys.write(doc, lanes, &way, clock).unwrap()
    }
}
/// Start and length in frames, and the key.
fn notes(doc: &Session, i: usize) -> Vec<(u64, u64, u8)> {
    let score = Score::compile(doc).unwrap();
    let on = |tick| score.tick_at_frame(tick).unwrap() * 50;
    let all = score.notes[i].iter();
    all.map(|n| (on(n.start), on(n.stop) - on(n.start), n.key))
        .collect()
}

#[test]
fn each_track_gets_what_its_keyboard_played() {
    let (mut room, mut doc) = (Room::new(), doc());
    room.keys.begin();
    room.play("Left", 100, &[0x90, 60, 9]);
    room.play("Right", 150, &[0x90, 72, 9]);
    room.play("Left", 200, &[0x80, 60, 0]);
    // Shorter messages come whole as well.
    room.play("Left", 300, &[0xd0, 5]);
    let told = room.write(&mut doc, &[0, 1], None);
    assert_eq!(
        (told.written.notes, &told.lost, told.full),
        (2, &vec![], false)
    );
    assert_eq!(notes(&doc, 0), [(4800, 4800, 60)]);
    // It is held to the end.
    assert_eq!(notes(&doc, 1), [(7200, 88_800, 72)]);
    let events = &doc.tracks[0].midi.as_ref().unwrap().events;
    assert!(events.iter().any(|e| e.status == 0xd0 && e.data == [5]));
}
#[test]
fn filtered_input_skips_capture_and_preserves_wait_timing() {
    let (mut room, mut doc) = (Room::new(), doc());
    let value = serde_json::json!(["Only", [true, false, false, false, false, false], null]);
    room.keys.filter = input_filter::Filter::read(&value).unwrap();
    room.keys.begin();
    for i in 0..1024 {
        room.play("Left", i, &[0xb0, 1, 1]);
    }
    assert_eq!(room.keys.kept(), 0);
    room.keys.begin();
    room.keys.wait_from(room.at(-500));
    room.play("Left", -300, &[0xc0, 3]);
    room.keys.wait_from(room.at(-100));
    room.play("Left", -50, &[0xc0, 4]);
    room.play("Left", -80, &[0xb0, 1, 7]);
    assert_eq!(room.keys.excluded_trigger, Some(room.at(-80)));
    room.play("Left", -75, &[0x90, 60, 80]);
    room.play("Left", -20, &[0x80, 60, 0]);
    assert_eq!(room.write(&mut doc, &[0], Some(-100)).written.notes, 1);
    // The controller from the timing case remains held on that keyboard.
    let mut room = Room::new();
    let value = serde_json::json!([
        "All Except",
        [true, false, false, false, false, false],
        null
    ]);
    room.keys.filter = input_filter::Filter::read(&value).unwrap();
    room.keys.begin();
    room.play("Left", 10, &[0x90, 66, 90]);
    assert_eq!(room.keys.kept(), 0);
    room.keys.filter = Default::default();
    room.keys.begin();
    assert_eq!(room.keys.kept(), 1);
}
#[test]
fn input_filter_is_fixed_for_the_take_and_filters_held_keys() {
    let (mut room, mut doc) = (Room::new(), doc());
    let filter = serde_json::json!(["Only", [false, false, true, false, false, false], 64]);
    room.keys.filter = input_filter::Filter::read(&filter).unwrap();
    room.play("Left", -80, &[0x90, 60, 12]);
    room.keys.begin();
    room.keys.filter = Default::default();
    room.play("Left", 50, &[0x80, 60, 0]);
    room.play("Left", 100, &[0xb0, 1, 23]);
    room.play("Left", 120, &[0xb0, 64, 127]);
    room.play("Left", 140, &[0xc0, 9]);
    room.play("Left", 180, &[0xb0, 64, 0]);
    room.write(&mut doc, &[0], None);
    assert!(notes(&doc, 0).is_empty());
    let all = &doc.tracks[0].midi.as_ref().unwrap().events;
    assert!(all.iter().any(|e| e.status == 0xb0 && e.data == [64, 127]));
    assert!(
        !all.iter()
            .any(|e| e.status == 0xc0 || (e.status == 0xb0 && e.data == [1, 23]))
    );
}
#[test]
fn a_key_that_was_down_before_begins_with_the_take() {
    let (mut room, mut doc) = (Room::new(), doc());
    room.play("Left", -900, &[0x90, 60, 9]);
    room.play("Left", -800, &[0x90, 62, 9]);
    room.play("Left", -700, &[0x80, 62, 0]);
    room.keys.begin();
    room.play("Left", 500, &[0x80, 60, 0]);
    room.write(&mut doc, &[0], None);
    assert_eq!(notes(&doc, 0), [(0, 24_000, 60)]);
}
#[test]
fn what_ended_a_wait_begins_with_the_take() {
    let (mut room, mut doc) = (Room::new(), doc());
    room.keys.begin();
    // A key from before the wait, let go within it.
    room.play("Left", -400, &[0x90, 50, 9]);
    room.play("Left", -300, &[0x80, 50, 0]);
    // The first note, and a tap that is over before anything is heard.
    room.play("Left", -60, &[0x90, 60, 9]);
    room.play("Left", -50, &[0x90, 64, 9]);
    room.play("Left", -20, &[0x80, 64, 0]);
    room.play("Left", 100, &[0x90, 67, 9]);
    room.play("Left", 200, &[0x80, 67, 0]);
    room.play("Left", 400, &[0x80, 60, 0]);
    let told = room.write(&mut doc, &[0], Some(-60));
    assert_eq!(told.written.notes, 3);
    let mut all = notes(&doc, 0);
    all.sort_by_key(|n| n.2);
    assert_eq!((all[0], all[2]), ((0, 19_200, 60), (4800, 4800, 67)));
    // Heard, however short.
    assert!(all[1].0 == 0 && all[1].1 > 0 && all[1].2 == 64);
    // Without a wait it was never part of the take.
    room.keys.begin();
    room.play("Right", -50, &[0x90, 64, 9]);
    room.play("Right", -20, &[0x80, 64, 0]);
    assert_eq!(room.write(&mut doc, &[1], None).written.notes, 0);
}
#[test]
fn a_track_that_takes_nothing_leaves_the_others_alone() {
    let (mut room, mut doc) = (Room::new(), doc());
    doc.tracks[0].midi = None;
    room.keys.begin();
    room.play("Left", 100, &[0x90, 60, 9]);
    room.play("Right", 100, &[0x90, 72, 9]);
    let told = room.write(&mut doc, &[0, 1, 7], None);
    assert_eq!((told.written.notes, told.lost.len()), (1, 1));
    assert!(told.lost[0].starts_with("Left: "), "{:?}", told.lost);
    assert_eq!(notes(&doc, 1).len(), 1);
}
#[test]
fn merge_keeps_what_is_there_but_not_in_loop_record() {
    let (mut room, mut doc) = (Room::new(), doc());
    for (key, merge, want) in [
        (60, false, vec![60]),
        (62, true, vec![60, 62]),
        (64, false, vec![64]),
    ] {
        room.keys.merge = merge;
        room.keys.begin();
        room.play("Left", 100 + i64::from(key), &[0x90, key, 9]);
        room.play("Left", 200 + i64::from(key), &[0x80, key, 0]);
        room.write(&mut doc, &[0], None);
        let keys = notes(&doc, 0).into_iter().map(|n| n.2);
        assert_eq!(keys.collect::<Vec<_>>(), want);
    }
    room.keys.merge = true;
    room.keys.release = Merge::UntilNext;
    assert_eq!(room.keys.how(true), Overdub::Replace);
    assert_eq!(room.keys.how(false), Overdub::Merge(Merge::UntilNext));
}

#[test]
fn input_quantize_moves_what_is_played_on_every_track() {
    use brotools_engine::{Lines, Performed, Shape};
    let (mut room, mut doc) = (Room::new(), doc());
    // Sixteenths are 125 ms.
    let lines = Lines {
        note: 16,
        kind: Shape::Straight,
        tuplet: None,
        offset: 0,
        swing: 0,
    };
    let to = Quantize {
        starts: true,
        ends: false,
        keep: true,
        lines,
        include: None,
        exclude: None,
        strength: 100,
        random: 0,
    };
    let play = |room: &mut Room| {
        room.keys.begin();
        for (port, ms) in [("Left", 110), ("Right", 270)] {
            room.play(port, ms, &[0x90, 60, 9]);
            room.play(port, ms + 100, &[0x80, 60, 0]);
        }
    };
    room.quantize = Some(to);
    play(&mut room);
    let told = room.write(&mut doc, &[0, 1], None);
    assert_eq!((told.written.notes, &told.unmoved), (2, &vec![]));
    assert_eq!(notes(&doc, 0), [(6_000, 4_800, 60)]);
    assert_eq!(notes(&doc, 1), [(12_000, 4_800, 60)]);
    // As it was played.
    let all = doc.notes_in(&[0].into(), 0..96_000).unwrap();
    let timing = Performed {
        timing: true,
        duration: true,
        velocity: false,
        pitch: false,
    };
    doc.restore_notes(&all, timing).unwrap();
    assert_eq!(notes(&doc, 0), [(5_300, 4_800, 60)]);
    // A take is kept, also with settings that cannot work.
    room.quantize = Some(Quantize {
        strength: 200,
        ..to
    });
    play(&mut room);
    let told = room.write(&mut doc, &[0, 1], None);
    assert_eq!((told.lost.len(), told.unmoved.len()), (0, 2));
    assert!(told.unmoved[1].starts_with("Right: "), "{told:?}");
    assert_eq!(notes(&doc, 1), [(12_950, 4_800, 60)]);
}

#[test]
fn the_merge_button_turns_and_offers_both_releases() {
    use egui::{Event, Modifiers, PointerButton};
    let (ctx, mut keys) = (egui::Context::default(), KeyTake::default());
    let place = Rect::from_min_size(egui::pos2(20., 20.), vec2(31., 20.));
    let mut time = 0.;
    let mut frame = |keys: &mut KeyTake, looped, events| {
        time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 300.))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| keys.merge_button(ui, place, looped));
        });
        let words = out.shapes.into_iter().filter_map(|s| match s.shape {
            egui::Shape::Text(t) => {
                Some((t.galley.text().to_owned(), t.pos + t.galley.size() / 2.))
            }
            _ => None,
        });
        words.collect::<Vec<_>>()
    };
    let mut click = |keys: &mut KeyTake, looped, pos, button| {
        frame(keys, looped, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(keys, looped, vec![event]);
        }
        frame(keys, looped, vec![]);
        frame(keys, looped, vec![])
    };
    let (left, right) = (PointerButton::Primary, PointerButton::Secondary);
    click(&mut keys, false, place.center(), left);
    assert!(keys.merge);
    // In Loop Record it can be neither turned nor set up.
    click(&mut keys, true, place.center(), left);
    let words = click(&mut keys, true, place.center(), right);
    assert!(keys.merge && !words.iter().any(|w| w.0 == "Latch"));
    let words = click(&mut keys, false, place.center(), right);
    let at = words.iter().find(|w| w.0 == "Latch Until Next Event");
    click(&mut keys, false, at.expect("the menu").1, left);
    assert_eq!((keys.merge, keys.release), (true, Merge::UntilNext));
    click(&mut keys, false, place.center(), left);
    assert!(!keys.merge);
}
#[test]
fn a_loop_can_go_round_very_often() {
    for over in [Overdub::Replace, Overdub::Merge(Merge::Latch)] {
        let (mut room, mut doc) = (Room::new(), doc());
        room.keys.begin();
        // Two seconds of laps, most of them silent, and a pedal that stays.
        room.play("Left", 1, &[0x90, 60, 9]);
        room.play("Left", 20, &[0x80, 60, 0]);
        room.play("Left", 30, &[0xb0, 64, 127]);
        let laps = 1_000_000;
        let lap = 4800;
        room.play("Left", laps * 100 - 50, &[0x90, 62, 9]);
        room.play("Left", laps * 100 - 25, &[0x80, 62, 0]);
        let all = (0..laps).map(|n| Pass {
            from: n * lap,
            range: 0..lap as u64,
        });
        let way = Way {
            over: vec![(0, over)],
            release: Merge::Latch,
            heard_only: false,
            first: None,
            quantize: None,
        };
        let zero = room.zero;
        let clock = move |at: Instant| at.saturating_duration_since(zero).as_millis() as i64 * 48;
        let lanes = BTreeMap::from([(0, all)]);
        let since = Instant::now();
        room.keys.write(&mut doc, lanes, &way, clock).unwrap();
        assert!(since.elapsed() < Duration::from_secs(20));
        // The pedal is still down, so it rings to the end of the lap.
        let last = (2400, 2400, 62);
        match over {
            Overdub::Replace => assert_eq!(notes(&doc, 0), [last]),
            _ => assert_eq!(notes(&doc, 0), [(50, 4750, 60), last]),
        }
        let events = &doc.tracks[0].midi.as_ref().unwrap().events;
        let off = |e: &&brotools_engine::midi::Event| {
            e.data[0] == 62 && (e.status == 0x80 || e.status == 0x90 && e.data[1] == 0)
        };
        assert_eq!(events.iter().find(off).unwrap().tick, 72);
        let pedal = events.iter().find(|e| e.status == 0xb0).unwrap();
        // It was held from the start of every later lap.
        assert_eq!(pedal.tick, 0);
        assert_eq!(pedal.data, [64, 127]);
    }
}
#[test]
fn a_silent_lap_replaces_only_where_merge_was_off() {
    let (mut room, mut doc) = (Room::new(), doc());
    room.keys.begin();
    for at in [100, 700, 1300, 1900] {
        room.play("Left", at, &[0x90, 60, 9]);
        room.play("Left", at + 50, &[0x80, 60, 0]);
    }
    room.write(&mut doc, &[0], None);
    // Three silent laps, and Merge is off in the middle of the second.
    room.keys.begin();
    let long = 96_000;
    let all = (0..3).map(|n| Pass {
        from: n * long,
        range: 0..long as u64,
    });
    let merge = Overdub::Merge(Merge::Latch);
    let off = [long + 24_000, long + 72_000];
    let way = Way {
        over: vec![(0, merge), (off[0], Overdub::Replace), (off[1], merge)],
        release: Merge::Latch,
        heard_only: false,
        first: None,
        quantize: None,
    };
    room.keys
        .write(&mut doc, BTreeMap::from([(0, all)]), &way, |_| 0)
        .unwrap();
    let left = notes(&doc, 0);
    let left = left.iter().map(|n| n.0).collect::<Vec<_>>();
    assert_eq!(left, [4800, 91_200]);
}
