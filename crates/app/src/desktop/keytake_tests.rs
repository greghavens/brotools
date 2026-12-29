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
    /// Where the take is heard to begin.
    zero: Instant,
}
impl Room {
    fn new() -> Self {
        let zero = Instant::now() + Duration::from_secs(10);
        let keys = KeyTake::default();
        Self { keys, zero }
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
        let lanes = tracks.iter().map(|&i| (i, vec![pass.clone()])).collect();
        let (zero, how) = (self.zero, self.keys.how(false));
        let clock = move |at: Instant| match at.checked_duration_since(zero) {
            Some(past) => past.as_millis() as i64 * 48,
            None => -((zero - at).as_millis() as i64) * 48,
        };
        let first = first.map(|ms| self.at(ms));
        self.keys.write(doc, &lanes, how, first, clock).unwrap()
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
