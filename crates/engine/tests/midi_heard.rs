//! What keyboards play, cut into passes with a made-up clock.
use brotools_engine::{
    Session, Song, Track,
    midi::{MidiTrack, Score},
    midi_heard::{Ears, Listen, Pass, Played, passes},
    midi_take::{Merge, Overdub, Round, Struck},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// Milliseconds of the computer, one of which is 48 frames.
struct Desk {
    zero: Instant,
    ears: Ears,
}
impl Desk {
    fn new() -> Self {
        Self {
            zero: Instant::now() + Duration::from_secs(100),
            ears: Ears::default(),
        }
    }
    fn play(&mut self, port: &str, all: &[(i64, [u8; 3])]) {
        let zero = self.zero;
        self.ears.hear(all.iter().map(|&(ms, bytes)| {
            let ahead = Duration::from_millis(ms.unsigned_abs());
            Played {
                port: port.into(),
                at: if ms < 0 { zero - ahead } else { zero + ahead },
                bytes,
            }
        }));
    }
    fn cut(&mut self, from: &Listen, all: &[Pass]) -> Vec<Round> {
        let take = self.ears.finish().unwrap();
        passes(&take, from, all, 0, |at| Some(frame(self.zero, at))).unwrap()
    }
}
fn frame(zero: Instant, at: Instant) -> i64 {
    let past = |a: Instant, b: Instant| (a - b).as_micros() as i64 * 48 / 1000;
    match at < zero {
        true => -past(zero, at),
        false => past(at, zero),
    }
}
/// A pass in milliseconds.
fn pass(from: i64, start: u64, end: u64) -> Pass {
    Pass {
        from: from * 48,
        range: start * 48..end * 48,
    }
}
fn struck(all: &[(i64, [u8; 3])]) -> Vec<Struck> {
    let all = all.iter().map(|&(ms, bytes)| Struck {
        frame: ms * 48,
        bytes,
    });
    all.collect()
}

#[test]
fn keys_that_are_down_ahead_of_a_take_count() {
    let mut desk = Desk::new();
    desk.play(
        "A",
        &[
            (-900, [0x90, 60, 9]),
            (-800, [0x90, 62, 9]),
            (-700, [0x80, 62, 0]),
            (-600, [0xb0, 64, 127]),
            (-500, [0xb0, 7, 20]),
        ],
    );
    desk.ears.begin();
    desk.play("A", &[(-100, [0x90, 64, 9]), (50, [0x80, 60, 0])]);
    let rounds = desk.cut(&Listen::default(), &[pass(0, 1000, 2000)]);
    let want = [
        (100, [0x90, 60, 9]),
        (400, [0xb0, 64, 127]),
        (900, [0x90, 64, 9]),
        (1050, [0x80, 60, 0]),
    ];
    assert_eq!(rounds[0].played, struck(&want));
    // Nothing is left for the next take but what is down.
    desk.ears.begin();
    let rounds = desk.cut(&Listen::default(), &[pass(0, 1000, 2000)]);
    assert_eq!(rounds[0].played, struck(&[want[1], want[2]]));
}
#[test]
fn a_key_that_is_held_round_a_loop_begins_once() {
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(900, [0x90, 60, 9]), (1100, [0x80, 60, 0])]);
    let two = [pass(0, 0, 1000), pass(1000, 0, 1000)];
    let rounds = desk.cut(&Listen::default(), &two);
    assert_eq!(rounds[0].played, struck(&[(900, [0x90, 60, 9])]));
    assert_eq!(rounds[1].played, struck(&[(100, [0x80, 60, 0])]));
    // Between two punches there is a break.
    desk.ears.begin();
    desk.play("A", &[(900, [0x90, 60, 9]), (2100, [0x80, 60, 0])]);
    let two = [pass(0, 0, 1000), pass(2000, 2000, 3000)];
    let rounds = desk.cut(&Listen::default(), &two);
    let want = [(900, [0x90, 60, 9]), (2100, [0x80, 60, 0])];
    assert_eq!(rounds[1].played, struck(&want));
}
#[test]
fn a_track_listens_to_one_keyboard_and_channel_or_to_all() {
    let heard = |port: Option<&str>, channel| {
        let mut desk = Desk::new();
        desk.ears.begin();
        desk.play("A", &[(10, [0x90, 60, 1]), (30, [0x91, 60, 2])]);
        desk.play("B", &[(20, [0x90, 60, 3]), (40, [0xc1, 5, 0])]);
        let port = port.map(Into::into);
        let rounds = desk.cut(&Listen { port, channel }, &[pass(0, 0, 100)]);
        let all = rounds[0].played.iter();
        all.map(|s| s.frame / 480).collect::<Vec<_>>()
    };
    assert_eq!(heard(None, None), [1, 2, 3, 4]);
    assert_eq!(heard(Some("A"), None), [1, 3]);
    assert_eq!(heard(None, Some(1)), [3, 4]);
    assert_eq!(heard(Some("B"), Some(0)), [2]);
    assert!(heard(Some("C"), None).is_empty());
}
#[test]
fn keyboards_come_in_the_order_they_were_played() {
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(10, [0x90, 60, 1]), (30, [0x80, 60, 0])]);
    desk.play("B", &[(20, [0x90, 62, 3])]);
    let take = desk.ears.finish().unwrap();
    let keys = take.iter().map(|p| p.bytes[1]).collect::<Vec<_>>();
    assert_eq!(keys, [60, 62, 60]);
    // Also where all of it falls into one frame.
    let all = [pass(0, 0, 100)];
    let rounds = passes(&take, &Listen::default(), &all, 0, |_| Some(5)).unwrap();
    let keys = rounds[0].played.iter().map(|s| s.bytes[1]);
    assert_eq!(keys.collect::<Vec<_>>(), [60, 62, 60]);
}
#[test]
fn a_clock_that_cannot_tell_gives_nothing() {
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(10, [0x90, 60, 1])]);
    let take = desk.ears.finish().unwrap();
    let all = [pass(0, 0, 100)];
    assert!(passes(&take, &Listen::default(), &all, 0, |_| None).is_err());
}

#[test]
fn a_key_sounds_until_no_keyboard_holds_it() {
    let one = [pass(0, 0, 1000)];
    let (a, b) = ([0x90, 60, 1], [0x90, 60, 2]);
    let up = [0x80, 60, 0];
    // Released by the other keyboard ahead of the pass.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(-90, a), (500, up)]);
    desk.play("B", &[(-80, b), (-70, up)]);
    let rounds = desk.cut(&Listen::default(), &one);
    assert_eq!(rounds[0].played, struck(&[(-90, a), (500, up)]));
    // Inside of it, in either order.
    for (first, second) in [("A", "B"), ("B", "A")] {
        let mut desk = Desk::new();
        desk.ears.begin();
        desk.play("A", &[(10, a)]);
        desk.play("B", &[(20, b)]);
        desk.play(first, &[(30, up)]);
        desk.play(second, &[(40, up)]);
        let rounds = desk.cut(&Listen::default(), &one);
        assert_eq!(rounds[0].played, struck(&[(10, a), (20, b), (40, up)]));
    }
}
#[test]
fn all_keys_up_and_all_controllers_back_are_followed() {
    let (key, pedal, wheel) = ([0x90, 60, 1], [0xb0, 64, 127], [0xe0, 0, 90]);
    let (up, off, centre) = ([0x80, 60, 64], [0xb0, 64, 0], [0xe0, 0, 64]);
    let all = [(-90, key), (-90, pedal), (-90, wheel)];
    let ends = [(-80, [0xb0, 123, 0]), (-80, [0xb0, 121, 0])];
    let sounds = |rounds: &[Round]| {
        let mut doc = session();
        let out = doc.record_midi(0, rounds, Overdub::Replace).unwrap();
        (out.notes, doc.tracks[0].midi.clone().unwrap())
    };
    // Ahead of the take, and between its start and the first pass.
    for early in [true, false] {
        let mut desk = Desk::new();
        if !early {
            desk.ears.begin();
        }
        desk.play("A", &all);
        desk.play("A", &ends);
        if early {
            desk.ears.begin();
        }
        let rounds = desk.cut(&Listen::default(), &[pass(0, 0, 1000)]);
        assert_eq!(rounds[0].played, struck(&[(-80, off), (-80, centre)]));
        let (notes, track) = sounds(&rounds);
        assert_eq!(
            (notes, track),
            (0, session().tracks[0].midi.clone().unwrap())
        );
    }
    // In a gap between two passes the pedal of the first has to come up.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play(
        "A",
        &[(10, pedal), (20, key), (1100, ends[0].1), (1100, ends[1].1)],
    );
    let two = [pass(0, 0, 1000), pass(1500, 2000, 3000)];
    let rounds = desk.cut(&Listen::default(), &two);
    assert_eq!(rounds[1].played, struck(&[(1600, off)]));
    assert_eq!(sounds(&rounds).0, 1);
    // Inside of a pass. The ends of the keys stand for the first message.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play(
        "A",
        &[(10, pedal), (20, key), (30, ends[0].1), (40, ends[1].1)],
    );
    let rounds = desk.cut(&Listen::default(), &[pass(0, 0, 1000)]);
    let want = [(10, pedal), (20, key), (30, up), (40, off)];
    assert_eq!(rounds[0].played, struck(&want));
    // Another channel and another keyboard are not meant.
    let mut desk = Desk::new();
    desk.play("A", &all);
    desk.play("A", &[(-80, [0xb1, 123, 0]), (-80, [0xb1, 121, 0])]);
    desk.play("B", &ends);
    desk.ears.begin();
    let rounds = desk.cut(&Listen::default(), &[pass(0, 0, 1000)]);
    assert_eq!(rounds[0].played, struck(&all));
}
#[test]
fn held_keys_keep_their_order_and_pressure() {
    let mut desk = Desk::new();
    let press = |key, value| (-90, [0xa0, key, value]);
    desk.play(
        "A",
        &[
            (-90, [0x90, 67, 1]),
            (-90, [0x90, 60, 2]),
            (-90, [0x90, 64, 3]),
            press(67, 90),
            press(60, 50),
            press(64, 70),
            // Gone with the key, and with a new strike.
            (-90, [0x80, 64, 0]),
            (-90, [0x90, 60, 4]),
            press(62, 80),
        ],
    );
    desk.ears.begin();
    let rounds = desk.cut(&Listen::default(), &[pass(0, 0, 1000)]);
    let want = [(-90, [0x90, 67, 1]), press(67, 90), (-90, [0x90, 60, 4])];
    assert_eq!(rounds[0].played, struck(&want));
    let mut doc = session();
    doc.record_midi(0, &rounds, Overdub::Replace).unwrap();
    let track = doc.tracks[0].midi.as_ref().unwrap();
    let all = track
        .events
        .iter()
        .filter(|e| e.tick == 0 && e.meta.is_none());
    let all = all.map(|e| (e.status, e.data[0], e.data[1]));
    let want = [(0x90, 67, 1), (0xa0, 67, 90), (0x90, 60, 4)];
    assert_eq!(all.collect::<Vec<_>>(), want);
}

#[test]
fn a_reset_leaves_the_other_keyboards_alone() {
    let (bend, back) = ([0xe0, 0, 90], [0xb0, 121, 0]);
    let one = [pass(0, 0, 1000)];
    let two = [pass(0, 0, 1000), pass(1500, 1500, 2500)];
    // A never moved its wheel, so nothing goes back.
    for at in [-50, 50, 1200] {
        let mut desk = Desk::new();
        desk.ears.begin();
        desk.play("B", &[(-90, bend)]);
        desk.play("A", &[(at, back)]);
        let rounds = desk.cut(&Listen::default(), &two);
        assert_eq!(rounds[0].played, struck(&[(-90, bend)]), "{at}");
        assert_eq!(rounds[1].played, struck(&[(-90, bend)]), "{at}");
    }
    // Where both did, the other counts again.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("B", &[(10, bend)]);
    desk.play("A", &[(20, [0xe0, 0, 10]), (30, back)]);
    let rounds = desk.cut(&Listen::default(), &one);
    let want = [(10, bend), (20, [0xe0, 0, 10]), (30, bend)];
    assert_eq!(rounds[0].played, struck(&want));
    // It counts too where A has gone back by itself.
    for at in [-50, 50, 1200] {
        for (on, off) in [
            (bend, [0xe0, 0, 64]),
            ([0xb0, 64, 127], [0xb0, 64, 0]),
            ([0xd0, 90, 0], [0xd0, 0, 0]),
        ] {
            let mut desk = Desk::new();
            desk.ears.begin();
            desk.play("B", &[(-90, on)]);
            desk.play("A", &[(-80, off), (at, back)]);
            let rounds = desk.cut(&Listen::default(), &two);
            let last = |n: usize| rounds[n].played.last().unwrap().bytes;
            assert_eq!(last(1), on, "{at}");
            assert_eq!(last(0), if at < 1000 { on } else { off }, "{at}");
        }
    }
    // Expression goes back to its full value, but is not sent ahead.
    let (low, full) = ([0xb0, 11, 20], [0xb0, 11, 127]);
    let mut desk = Desk::new();
    desk.play("A", &[(-90, low)]);
    desk.ears.begin();
    desk.play("A", &[(30, back)]);
    let rounds = desk.cut(&Listen::default(), &one);
    assert_eq!(rounds[0].played, struck(&[(30, full)]));
}
#[test]
fn all_sound_off_stops_notes_that_the_pedal_holds() {
    let (pedal, stop) = ([0xb0, 64, 127], [0xb0, 120, 0]);
    let (key, up) = ([0x90, 60, 1], [0x80, 60, 0]);
    let stops = |play: &dyn Fn(&mut Desk)| {
        let mut desk = Desk::new();
        desk.ears.begin();
        play(&mut desk);
        let rounds = desk.cut(&Listen::default(), &[pass(0, 0, 1000)]);
        let mut doc = session();
        doc.record_midi(0, &rounds, Overdub::Replace).unwrap();
        let score = Score::compile(&doc).unwrap();
        let all = score.notes[0].iter().map(|n| (n.key, (n.stop + 24) / 48));
        all.collect::<Vec<_>>()
    };
    let near = |all: Vec<(u8, u64)>, want: &[(u8, u64)]| {
        let fits = |(a, b): (&(u8, u64), &(u8, u64))| a.0 == b.0 && a.1.abs_diff(b.1) <= 1;
        assert!(
            all.len() == want.len() && all.iter().zip(want).all(fits),
            "{all:?} {want:?}"
        );
    };
    // The key is up already, or still down.
    for up in [&[(200, up)][..], &[]] {
        let all = stops(&|desk| {
            desk.play("A", &[(10, pedal), (100, key)]);
            desk.play("A", up);
            desk.play("A", &[(300, stop), (600, [0xb0, 64, 0])]);
        });
        near(all, &[(60, 300)]);
    }
    // The pedal stays down for what comes next, and other keys go on.
    let all = stops(&|desk| {
        desk.play("A", &[(10, pedal), (100, key), (200, up), (300, stop)]);
        desk.play("A", &[(400, [0x90, 62, 1]), (500, [0x80, 62, 0])]);
        desk.play("A", &[(800, [0xb0, 64, 0])]);
        desk.play("B", &[(150, [0x90, 64, 1]), (700, [0x80, 64, 0])]);
    });
    near(all, &[(60, 300), (64, 800), (62, 800)]);
    // B strikes the key again, which ends the note of A.
    let all = stops(&|desk| {
        desk.play("A", &[(10, pedal), (100, key)]);
        desk.play("B", &[(200, [0x90, 60, 2])]);
        desk.play("A", &[(250, up), (300, stop), (900, [0xb0, 64, 0])]);
        desk.play("B", &[(700, up)]);
    });
    near(all, &[(60, 300), (60, 900)]);
    // C ends the note that B struck and A holds.
    let all = stops(&|desk| {
        desk.play("A", &[(10, key)]);
        desk.play("B", &[(20, [0x90, 60, 2]), (30, up)]);
        desk.play("A", &[(40, pedal)]);
        desk.play("C", &[(100, [0x90, 60, 3])]);
        desk.play("B", &[(300, stop)]);
        desk.play("C", &[(500, up)]);
        desk.play("A", &[(600, up), (900, [0xb0, 64, 0])]);
    });
    near(all, &[(60, 20), (60, 300), (60, 900)]);
    // What B struck is the note of A, who still holds it.
    let all = stops(&|desk| {
        desk.play("A", &[(10, key)]);
        desk.play("B", &[(20, [0x90, 60, 2]), (30, up)]);
        desk.play("A", &[(40, pedal), (300, stop), (900, [0xb0, 64, 0])]);
    });
    near(all, &[(60, 20), (60, 300)]);
    // Another key that is let go right behind it rings on.
    let all = stops(&|desk| {
        desk.play("A", &[(10, pedal)]);
        desk.play("B", &[(50, [0x90, 62, 1])]);
        desk.play("A", &[(100, key), (100, stop)]);
        desk.play("B", &[(100, [0x80, 62, 0])]);
        desk.play("A", &[(800, [0xb0, 64, 0])]);
    });
    near(all, &[(62, 800), (60, 100)]);
    // Struck and stopped at once, it is only as long as it has to be.
    let all = stops(&|desk| {
        desk.play("A", &[(10, pedal), (100, key), (100, stop)]);
        desk.play("A", &[(400, [0x90, 62, 1]), (500, [0x80, 62, 0])]);
        desk.play("A", &[(800, [0xb0, 64, 0])]);
    });
    near(all, &[(60, 100), (62, 800)]);
    // What A played ahead of the pass is not in it, so it stops nothing.
    for early in [-300, -100] {
        let mut desk = Desk::new();
        let played = [(-200, pedal), (-190, key), (-180, up)];
        if early < -200 {
            desk.ears.begin();
        }
        desk.play("A", &played);
        if early > -200 {
            desk.ears.begin();
        }
        desk.play("B", &[(100, [0x90, 62, 1]), (200, [0x80, 62, 0])]);
        desk.play("A", &[(300, stop)]);
        let rounds = desk.cut(&Listen::default(), &[pass(0, 0, 1000)]);
        assert!(rounds[0].played.iter().all(|s| s.frame < 300 * 48));
    }
    // Nor is what is played ahead of bar 1.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(100, pedal), (200, key), (300, up)]);
    desk.play("B", &[(1100, [0x90, 62, 1]), (1200, [0x80, 62, 0])]);
    desk.play("A", &[(1300, stop)]);
    let take = desk.ears.finish().unwrap();
    for (bar, want) in [(1000, 3), (250, 7), (0, 7)] {
        let clock = |at| Some(frame(desk.zero, at));
        let all = [pass(0, 0, 2000)];
        let rounds = passes(&take, &Listen::default(), &all, bar * 48, clock).unwrap();
        assert_eq!(rounds[0].played.len(), want, "{bar}");
        assert_eq!(rounds[0].left_out, usize::from(bar == 1000));
    }
    // Nor is one that was held round a loop.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(10, pedal), (900, key), (1100, up), (1300, stop)]);
    desk.play("B", &[(1150, [0x90, 62, 1]), (1200, [0x80, 62, 0])]);
    let two = [pass(0, 0, 1000), pass(1000, 0, 1000)];
    let rounds = desk.cut(&Listen::default(), &two);
    assert!(rounds[1].played.iter().all(|s| s.frame < 300 * 48));
    // One that plays nothing stops nothing.
    let all = stops(&|desk| {
        desk.play("A", &[(10, pedal), (100, key), (200, up)]);
        desk.play("B", &[(300, stop)]);
        desk.play("A", &[(800, [0xb0, 64, 0])]);
    });
    near(all, &[(60, 800)]);
}
#[test]
fn a_shared_key_has_the_pressure_of_who_holds_it() {
    let (a, b) = ([0x90, 60, 1], [0x90, 60, 2]);
    let press = |value| [0xa0, 60, value];
    let first = |rounds: &[Round]| {
        let mut doc = session();
        doc.record_midi(0, rounds, Overdub::Replace).unwrap();
        let track = doc.tracks[0].midi.clone().unwrap();
        let all = track.events.iter().filter(|e| e.status == 0xa0);
        all.map(|e| (e.tick, e.data[1])).collect::<Vec<_>>()
    };
    let one = [pass(0, 0, 1000)];
    // Pressed ahead of the pass, with the other strike behind or ahead of it.
    for (x, y) in [(-90, -80), (-80, -90)] {
        let mut desk = Desk::new();
        desk.ears.begin();
        desk.play("A", &[(x, a), (x, press(90))]);
        desk.play("B", &[(y, b)]);
        let rounds = desk.cut(&Listen::default(), &one);
        assert_eq!(first(&rounds), [(0, 90)]);
    }
    // Struck once more, its own pressure is gone.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("B", &[(-95, b)]);
    desk.play("A", &[(-90, a), (-90, press(90)), (-80, a)]);
    let rounds = desk.cut(&Listen::default(), &one);
    assert_eq!(first(&rounds), []);
    // Inside of a pass only those that hold the key press it.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(10, a), (20, press(90))]);
    desk.play("B", &[(30, press(10)), (40, b), (50, press(20))]);
    desk.play("B", &[(60, [0x80, 60, 0]), (70, press(0))]);
    let two = [pass(0, 0, 1000), pass(1500, 1500, 2500)];
    let rounds = desk.cut(&Listen::default(), &two);
    let want = [
        (10, a),
        (20, press(90)),
        (40, b),
        (40, press(90)),
        (50, press(20)),
        (60, press(90)),
    ];
    assert_eq!(rounds[0].played, struck(&want));
    assert_eq!(rounds[1].played, struck(&want[..2]));
}

struct Dice(u64);
impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}
fn session() -> Session {
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(MidiTrack::empty(480, "Keys"));
    let text = r#"{"version":1,"sample_rate":48000,"tracks":[]}"#;
    let mut doc = serde_json::from_str::<Session>(text).unwrap();
    doc.tracks.push(keys);
    doc
}
#[test]
fn passes_say_as_much_as_all_that_was_played() {
    for seed in 1..=2_000u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut desk = Desk::new();
        let mut all = (0..dice.below(60)).map(|_| {
            let (key, value) = (60 + dice.below(3) as u8, (dice.below(3) * 63) as u8);
            let bytes = match dice.below(8) {
                0..=2 => [0x90, key, 1 + value],
                3..=5 => [0x80, key, 0],
                6 => [0xb0, 64, value],
                _ => [0xe0, 0, value],
            };
            (dice.below(6_000) as i64 - 1_000, bytes)
        });
        let mut all = all.by_ref().collect::<Vec<_>>();
        all.sort_by_key(|x| x.0);
        // The take begins somewhere ahead of its first pass.
        let early = all.partition_point(|x| x.0 < -(dice.0 as i64 & 511));
        desk.play("A", &all[..early]);
        desk.ears.begin();
        desk.play("A", &all[early..]);
        let (mut cuts, mut at) = (vec![], 0);
        for _ in 0..1 + dice.below(4) {
            let (start, long) = (dice.below(2_000), 1 + dice.below(1_500));
            cuts.push(pass(at, start, start + long));
            at += long as i64 + [0, dice.below(500) as i64][dice.below(2) as usize];
        }
        let rounds = desk.cut(&Listen::default(), &cuts);
        // All of it each time, but for strikes ahead of a loop's next pass.
        let mut last = None;
        let naive = cuts.iter().map(|p| {
            let follows = last == Some(p.from);
            let long = (p.range.end - p.range.start) as i64;
            last = Some(p.from + long);
            let played = all.iter().filter(|(ms, b)| {
                let at = ms * 48;
                let strikes = b[0] == 0x90 && at < p.from;
                at < p.from + long && !(follows && strikes)
            });
            Round {
                range: p.range.clone(),
                played: played
                    .map(|&(ms, bytes)| Struck {
                        frame: ms * 48 - p.from + p.range.start as i64,
                        bytes,
                    })
                    .collect(),
                ..Default::default()
            }
        });
        let naive = naive.collect::<Vec<_>>();
        for how in [Overdub::Replace, Overdub::Merge(Merge::Latch)] {
            let (mut a, mut b) = (session(), session());
            let one = a.record_midi(0, &rounds, how).unwrap();
            let two = b.record_midi(0, &naive, how).unwrap();
            assert_eq!(one, two, "seed {seed}");
            assert!(a == b, "seed {seed}");
            let score = Score::compile(&a);
            assert!(score.is_ok(), "seed {seed}, {how:?}: {:?}", score.err());
        }
    }
}
#[test]
fn several_keyboards_sound_as_long_as_one_holds_the_key() {
    for seed in 1..=2_000u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut desk = Desk::new();
        let ports = ["A", "B", "C"];
        let mut all = (0..dice.below(80))
            .map(|_| {
                let key = 60 + dice.below(3) as u8;
                let bytes = match dice.below(9) {
                    0..=3 => [0x90, key, 1],
                    4..=7 => [0x80, key, 0],
                    _ => [0xb0, [120, 123][dice.below(2) as usize], 0],
                };
                let at = dice.below(5_000) as i64 - 1_000;
                (at, dice.below(3) as usize, bytes)
            })
            .collect::<Vec<_>>();
        all.sort_by_key(|x| x.0);
        let early = dice.below(1 + all.len() as u64) as usize;
        let early = early.min(all.partition_point(|x| x.0 < 0));
        for (i, &(at, port, bytes)) in all.iter().enumerate() {
            if i == early {
                desk.ears.begin();
            }
            desk.play(ports[port], &[(at, bytes)]);
        }
        if early == all.len() {
            desk.ears.begin();
        }
        let cuts = [pass(0, 0, 1000), pass(1500, 1500, 4000)];
        let rounds = desk.cut(&Listen::default(), &cuts);
        for (cut, round) in cuts.iter().zip(&rounds) {
            for ms in (cut.range.start as i64 / 48..cut.range.end as i64 / 48).step_by(37) {
                let mut held = [[false; 3]; 3];
                for &(_, port, [status, first, _]) in all.iter().take_while(|x| x.0 <= ms) {
                    match status {
                        0x90 => held[port][usize::from(first) - 60] = true,
                        0x80 => held[port][usize::from(first) - 60] = false,
                        _ => held[port] = [false; 3],
                    }
                }
                let mut sounds = [false; 3];
                for s in round.played.iter().take_while(|s| s.frame <= ms * 48) {
                    sounds[usize::from(s.bytes[1]) - 60] = s.bytes[0] == 0x90;
                }
                let want = [0, 1, 2].map(|k| held.iter().any(|p| p[k]));
                assert_eq!(sounds, want, "seed {seed} at {ms}");
            }
        }
    }
}
/// Where everything is after these messages, without what rests.
fn state<'a>(all: impl Iterator<Item = &'a Struck>) -> BTreeMap<(u8, u8), [u8; 2]> {
    let mut now = BTreeMap::new();
    for Struck { bytes, .. } in all {
        let [status, first, second] = *bytes;
        let at = |kind| (kind | status & 15, first);
        match status >> 4 {
            9 => {
                now.insert(at(0x90), [0, 0]);
                now.remove(&at(0xa0));
            }
            8 => {
                now.remove(&at(0x90));
                now.remove(&at(0xa0));
            }
            // Expression is not sent ahead.
            0xb if first == 11 => {}
            0xa | 0xb if second > 0 => _ = now.insert((status, first), [second, 0]),
            0xa | 0xb => _ = now.remove(&(status, first)),
            _ if [first, second] == [0, 64] => _ = now.remove(&(status, 0)),
            _ => _ = now.insert((status, 0), [first, second]),
        }
    }
    now
}
#[test]
fn a_pass_begins_as_one_that_ran_up_to_there() {
    let most = std::env::var("SEEDS").map_or(3_000, |n| n.parse().unwrap());
    for seed in 1..=most {
        let mut dice = Dice(u64::wrapping_mul(seed, 0x9e37_79b9_7f4a_7c15));
        let mut desk = Desk::new();
        desk.ears.begin();
        let mut held = [[false; 2]; 3];
        let (mut at, long) = (0, 5 + dice.below(60));
        for _ in 0..long {
            at += dice.below(5) as i64;
            let (port, key) = (dice.below(3) as usize, dice.below(2) as usize);
            let value = [0, 30, 90][dice.below(3) as usize];
            let number = 60 + key as u8;
            let mut turn = |down| std::mem::replace(&mut held[port][key], down);
            let bytes = match dice.below(12) {
                0..=2 if !turn(true) => [0x90, number, 9],
                0..=4 => {
                    turn(false);
                    [0x80, number, 0]
                }
                5..=6 => [0xa0, number, value],
                7 => [0xb0, [1, 11, 64][dice.below(3) as usize], value],
                8 => [0xe0, 0, 64 + value / 2],
                9 => [0xb0, 121, 0],
                10 => {
                    held[port] = [false; 2];
                    [0xb0, [120, 123][dice.below(2) as usize], 0]
                }
                _ => [0xb0, 7, value],
            };
            desk.play(["A", "B", "C"][port], &[(at, bytes)]);
        }
        let take = desk.ears.finish().unwrap();
        let cut = |pass| {
            let clock = |t| Some(frame(desk.zero, t));
            passes(&take, &Listen::default(), &[pass], 0, clock)
                .unwrap()
                .remove(0)
        };
        let whole = cut(pass(0, 0, 1000));
        for ms in 0..=at + 1 {
            let ran = whole.played.iter().take_while(|s| s.frame < ms * 48);
            let begins = cut(pass(ms, ms as u64, ms as u64 + 1));
            let begins = begins.played.iter().take_while(|s| s.frame < ms * 48);
            // Volumes sent ahead are left out on purpose.
            let ran = ran.filter(|s| s.bytes[..2] != [0xb0, 7]);
            assert_eq!(state(begins), state(ran), "seed {seed} at {ms}");
        }
    }
}
#[test]
fn sound_off_stops_all_of_one_keyboard_and_no_key_of_another() {
    let most = std::env::var("SEEDS").map_or(2_000, |n| n.parse().unwrap());
    for seed in 1..=most {
        let mut dice = Dice(u64::wrapping_mul(seed, 0x9e37_79b9_7f4a_7c15));
        let mut desk = Desk::new();
        desk.ears.begin();
        let mut held = [[false; 2]; 3];
        // When, by whom, and what is held then.
        let mut offs = vec![];
        let mut at = 10;
        for _ in 0..5 + dice.below(50) {
            // Far enough apart for a tick of their own.
            at += 5 + dice.below(5) as i64;
            let (port, key) = (dice.below(3) as usize, dice.below(2) as usize);
            let number = 60 + key as u8;
            let bytes = match dice.below(10) {
                0..=3 => {
                    held[port][key] = true;
                    [0x90, number, 1 + port as u8]
                }
                4..=6 => {
                    held[port][key] = false;
                    [0x80, number, 0]
                }
                7..=8 => [0xb0, 64, [0, 127][dice.below(2) as usize]],
                _ => {
                    held[port] = [false; 2];
                    offs.push((at, port, held));
                    [0xb0, 120, 0]
                }
            };
            desk.play(["A", "B", "C"][port], &[(at, bytes)]);
        }
        let rounds = desk.cut(&Listen::default(), &[pass(0, 0, 2000)]);
        let mut doc = session();
        doc.record_midi(0, &rounds, Overdub::Replace).unwrap();
        let score = Score::compile(&doc).unwrap();
        for (at, port, held) in offs {
            let behind = (at as u64 + 2) * 48;
            let all = score.notes[0].iter();
            let sound = all.filter(|n| n.start < behind && n.stop > behind);
            let sound = sound.map(|n| (usize::from(n.key) - 60, usize::from(n.velocity) - 1));
            let sound = sound.collect::<Vec<_>>();
            let on = |key: usize| held.iter().any(|p| p[key]);
            for &(key, by) in &sound {
                assert!(by != port || on(key), "seed {seed} at {at}: {sound:?}");
            }
            for key in (0..2).filter(|&key| on(key)) {
                let on = sound.iter().any(|x| x.0 == key);
                assert!(on, "seed {seed} at {at}: {key} {sound:?}");
            }
        }
    }
}
#[test]
fn bar_one_finds_what_is_held_there() {
    // B strikes a key that A holds, and is gone before bar 1.
    let mut desk = Desk::new();
    desk.ears.begin();
    desk.play("A", &[(100, [0x90, 60, 9])]);
    desk.play("B", &[(200, [0x90, 60, 99]), (300, [0x80, 60, 0])]);
    desk.play("A", &[(1100, [0xb0, 64, 127]), (1200, [0x80, 60, 0])]);
    desk.play("C", &[(1300, [0x90, 62, 9]), (1400, [0x80, 62, 0])]);
    desk.play("B", &[(1500, [0xb0, 120, 0])]);
    let take = desk.ears.finish().unwrap();
    for start in [0, 1000] {
        let clock = |at| Some(frame(desk.zero, at));
        let all = [pass(start, start as u64, 2000)];
        let rounds = passes(&take, &Listen::default(), &all, 48_000, clock).unwrap();
        assert_eq!(rounds[0].left_out, usize::from(start == 0));
        let ups = rounds[0].played.iter().filter(|s| s.bytes == [0xb0, 64, 0]);
        assert_eq!(ups.count(), 0);
        let on = rounds[0].played.iter().find(|s| s.bytes[..2] == [0x90, 60]);
        assert_eq!(on.unwrap().bytes[2], 9);
    }
}
#[test]
fn a_pass_across_bar_one_sounds_like_one_from_there() {
    let most = std::env::var("SEEDS").map_or(2_000, |n| n.parse().unwrap());
    for seed in 1..=most {
        let mut dice = Dice(u64::wrapping_mul(seed, 0x9e37_79b9_7f4a_7c15));
        let mut desk = Desk::new();
        desk.ears.begin();
        let mut at = -20;
        let mut strikes = vec![];
        for _ in 0..5 + dice.below(60) {
            at += 1 + dice.below(8) as i64;
            let port = dice.below(3) as usize;
            let key = 60 + dice.below(2) as u8;
            let bytes = match dice.below(12) {
                0..=3 => {
                    strikes.push(at);
                    [0x90, key, 1 + dice.below(90) as u8]
                }
                4..=6 => [0x80, key, 0],
                7 => [0xa0, key, dice.below(90) as u8],
                8 | 9 => [0xb0, 64, [0, 127][dice.below(2) as usize]],
                10 => [0xe0, 0, 64 + dice.below(60) as u8],
                _ => [0xb0, [120, 121, 123][dice.below(3) as usize], 0],
            };
            desk.play(["A", "B", "C"][port], &[(at, bytes)]);
        }
        let bar = 1 + dice.below(at.max(1) as u64 + 5);
        let take = desk.ears.finish().unwrap();
        let cut = |start: u64| {
            let clock = |t| Some(frame(desk.zero, t));
            let all = [pass(start as i64, start, 2000)];
            passes(&take, &Listen::default(), &all, bar * 48, clock).unwrap()
        };
        let write = |start| {
            let (mut doc, rounds) = (session(), cut(start));
            doc.song = Some(std::sync::Arc::new(Song {
                start: bar * 48,
                ppq: 480,
                events: vec![],
                spread: vec![],
                was: vec![],
            }));
            let done = doc.record_midi(0, &rounds, Overdub::Replace).unwrap();
            let events = doc.tracks[0].midi.as_ref().unwrap().events.clone();
            (events, done)
        };
        let ((whole, all), (part, own)) = (write(0), write(bar));
        assert_eq!(whole, part, "seed {seed} bar {bar}");
        assert_eq!((all.notes, own.left_out), (own.notes, 0), "seed {seed}");
        // One that sounds over bar 1 was struck ahead of it or is new there.
        let ahead = strikes.iter().filter(|s| (0..bar as i64).contains(*s));
        assert!(all.left_out <= ahead.count(), "seed {seed}");
    }
}
