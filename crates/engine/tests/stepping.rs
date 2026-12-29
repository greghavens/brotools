//! Step Input through its public API.
use brotools_engine::{
    Shape,
    stepping::{Change, Entered, Step, Stepper},
};

fn step(note: u8) -> Step {
    Step {
        note,
        ..Default::default()
    }
}
/// Press and release these keys together.
fn play(s: &mut Stepper, keys: &[u8], how: &Step) -> Vec<Entered> {
    for &key in keys {
        s.press(0, key, 90, how).unwrap();
    }
    let mut out = None;
    for &key in keys {
        assert_eq!(out, None);
        out = s.release(0, key).unwrap();
    }
    match out {
        Some(Change::Write(notes)) => notes,
        other => panic!("{other:?}"),
    }
}
fn places(notes: &[Entered]) -> Vec<(u8, u64, u64)> {
    notes.iter().map(|n| (n.key, n.tick, n.length)).collect()
}

#[test]
fn chords_and_rests_follow_each_other() {
    let mut s = Stepper::new(960, 1_000).unwrap();
    let eighth = step(8);
    let chord = play(&mut s, &[60, 64, 67], &eighth);
    assert_eq!(
        places(&chord),
        [(60, 1_000, 480), (64, 1_000, 480), (67, 1_000, 480)]
    );
    s.next(&step(4)).unwrap();
    let short = Step {
        length: 80,
        ..eighth
    };
    assert_eq!(places(&play(&mut s, &[62], &short)), [(62, 2_440, 384)]);
    assert_eq!(s.place().unwrap(), 2_920);
}
#[test]
fn a_key_held_twice_has_to_come_up_twice() {
    let mut s = Stepper::new(960, 0).unwrap();
    let how = step(4);
    s.press(0, 60, 90, &how).unwrap();
    s.press(0, 60, 40, &how).unwrap();
    assert_eq!(s.release(0, 60).unwrap(), None);
    assert!(s.holds());
    s.press(0, 64, 90, &how).unwrap();
    assert_eq!(s.release(0, 60).unwrap(), None);
    let Some(Change::Write(notes)) = s.release(0, 64).unwrap() else {
        panic!("nothing was written");
    };
    assert_eq!(places(&notes), [(60, 0, 960), (64, 0, 960)]);
}
#[test]
fn any_move_can_be_cancelled() {
    let mut state = 77_u64;
    let mut random = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) % n
    };
    let mut s = Stepper::new(960, 0).unwrap();
    let known = |s: &Stepper| {
        let (mut back, mut on) = (s.clone(), s.clone());
        let steps = |s: &mut Stepper, undo: bool| {
            let mut all = vec![];
            while if undo { s.can_undo() } else { s.can_redo() } {
                let change = if undo { s.undo() } else { s.redo() };
                all.push((change, s.place().unwrap()));
            }
            all
        };
        (
            s.place().unwrap(),
            steps(&mut back, true),
            steps(&mut on, false),
        )
    };
    for _ in 0..3_000 {
        let before = known(&s);
        let how = step(1 << random(7));
        match random(5) {
            0 | 1 => _ = play(&mut s, &[60 + random(9) as u8], &how),
            2 => s.next(&how).unwrap(),
            3 if s.can_undo() => _ = s.undo(),
            4 if s.can_redo() => _ = s.redo(),
            _ => continue,
        }
        if random(2) == 0 {
            s.cancel();
            assert_eq!(known(&s), before);
            // Only once.
            s.cancel();
            assert_eq!(known(&s), before);
        }
        if random(40) == 0 {
            s = Stepper::new(960, random(5_000)).unwrap();
        }
    }
}
#[test]
fn a_held_note_grows_and_shrinks() {
    let mut s = Stepper::new(960, 0).unwrap();
    s.press(0, 60, 90, &step(4)).unwrap();
    s.next(&step(8)).unwrap();
    s.next(&step(16)).unwrap();
    assert!(s.can_undo());
    assert_eq!(s.undo(), None);
    let Some(Change::Write(notes)) = s.release(0, 60).unwrap() else {
        panic!("nothing was written");
    };
    assert_eq!(places(&notes), [(60, 0, 1_440)]);
    // The first step of a held note stays.
    s.press(0, 62, 90, &step(4)).unwrap();
    assert!(!s.can_undo());
    assert_eq!(s.undo(), None);
    let Some(Change::Write(notes)) = s.release(0, 62).unwrap() else {
        panic!("nothing was written");
    };
    assert_eq!(places(&notes), [(62, 1_440, 960)]);
}
#[test]
fn steps_are_undone_and_redone_in_order() {
    let mut s = Stepper::new(480, 0).unwrap();
    let one = play(&mut s, &[60], &step(4));
    s.next(&step(4)).unwrap();
    let two = play(&mut s, &[62, 65], &step(4));
    assert_eq!(s.undo(), Some(Change::Remove(two.clone())));
    assert_eq!((s.undo(), s.place().unwrap()), (None, 480));
    assert_eq!(s.undo(), Some(Change::Remove(one.clone())));
    assert!(!s.can_undo() && s.undo().is_none());
    assert_eq!(s.redo(), Some(Change::Write(one)));
    assert_eq!(s.redo(), None);
    assert_eq!(s.redo(), Some(Change::Write(two)));
    assert_eq!(s.place().unwrap(), 1_440);
    // A new step takes the place of undone ones.
    s.undo();
    play(&mut s, &[70], &step(4));
    assert!(!s.can_redo());
}
#[test]
fn tuplets_never_drift() {
    for ppq in [1, 96, 480, 481, 960, 32_767] {
        for own in 1..=16_u8 {
            for note in [1, 2, 4, 8, 16, 32, 64] {
                for shape in [Shape::Straight, Shape::Dotted] {
                    let how = Step {
                        note,
                        shape,
                        tuplet: Some((own, 2)),
                        length: 100,
                    };
                    let mut s = Stepper::new(ppq, 7).unwrap();
                    for _ in 0..u32::from(own) * 32 {
                        s.next(&how).unwrap();
                    }
                    // So many of them last exactly as long as two.
                    let of = if shape == Shape::Dotted { 3 } else { 2 };
                    let ticks = 64 * 4 * u64::from(ppq) * of / (2 * u64::from(note));
                    assert_eq!(s.place().unwrap(), 7 + ticks, "{ppq} {how:?}");
                }
            }
        }
    }
    let triplet = Step {
        tuplet: Some((3, 2)),
        ..step(8)
    };
    let mut s = Stepper::new(960, 0).unwrap();
    s.next(&triplet).unwrap();
    assert_eq!(s.place().unwrap(), 320);
    let same = Step {
        shape: Shape::Triplet,
        ..step(8)
    };
    s.next(&same).unwrap();
    assert_eq!(s.place().unwrap(), 640);
}
#[test]
fn what_makes_no_sense_changes_nothing() {
    let mut s = Stepper::new(480, 0).unwrap();
    assert!(Stepper::new(0, 0).is_err());
    let odd = [
        step(0),
        step(3),
        step(128),
        Step {
            length: 0,
            ..step(4)
        },
        Step {
            tuplet: Some((0, 2)),
            ..step(4)
        },
        Step {
            tuplet: Some((3, 17)),
            ..step(4)
        },
    ];
    for how in odd {
        assert!(s.next(&how).is_err(), "{how:?}");
        assert!(s.press(0, 60, 90, &how).is_err());
    }
    assert!(s.press(16, 60, 90, &step(4)).is_err());
    assert!(s.press(0, 60, 0, &step(4)).is_err());
    assert_eq!(
        (s.holds(), s.can_undo(), s.place().unwrap()),
        (false, false, 0)
    );
    // A key that was never pressed, and one that is let go by losing the port.
    assert_eq!(s.release(0, 60).unwrap(), None);
    s.press(0, 60, 90, &step(4)).unwrap();
    s.let_go();
    assert_eq!(s.release(0, 60).unwrap(), None);
    assert_eq!(s.place().unwrap(), 0);
    let mut far = Stepper::new(480, u64::MAX - 100).unwrap();
    assert!(far.next(&step(4)).is_err());
    assert!(far.press(0, 60, 90, &step(4)).is_err());
    assert_eq!((far.holds(), far.place().unwrap()), (false, u64::MAX - 100));
}
