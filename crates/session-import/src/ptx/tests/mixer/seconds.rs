//! Second values that an earlier version of Bro Tools left behind.
use super::super::super::tree::{Document as Tree, Node};
use super::super::{index::Song, numbers, order};
use super::drawn::{each_values, volumes};
use super::*;
use crate::{Choices, Original, Rewritten, Second, open};
use brotools_engine::{Pan, PanPoint};

/// Where the four second values are.
const SECOND: [usize; 4] = [87, 91, 99, 127];
/// What the earlier version made of a save: the same with the second values of the
/// document that was opened.
fn behind(saved: &[u8], opened: &[u8]) -> Vec<u8> {
    let mut old = vec![];
    let mut tree = Tree::read(opened).unwrap();
    for main in mains(&mut tree) {
        each_values(main, &mut |v| old.push(v.clone()));
    }
    let mut tree = Tree::read(saved).unwrap();
    let mut old = old.into_iter();
    for main in mains(&mut tree) {
        each_values(main, &mut |v| {
            let old = old.next().unwrap();
            for at in SECOND {
                v[at..at + 4].copy_from_slice(&old[at..at + 4]);
            }
        });
    }
    tree.write().unwrap()
}
/// The main output of every strip.
fn mains(tree: &mut Tree) -> Vec<&mut Node> {
    let strips = tree.tables.iter_mut().find(|t| t.kind == 0x2624).unwrap();
    let strips = strips
        .nodes()
        .filter(|s| ![0x263b, 0x261f].contains(&s.kind));
    strips
        .map(|s| match s.kind {
            0x2621 => s,
            _ => s.child(0x261b).unwrap(),
        })
        .map(|b| b.child(0x260d).unwrap())
        .collect()
}
fn blocks() -> Vec<Vec<u8>> {
    let mut all = sample();
    all.extend(names::four());
    all
}
/// Edits of all kinds: the document that was opened, a right save, and the old one.
fn old() -> [Vec<u8>; 3] {
    let raw = document(&blocks(), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    let track = |now: &mut Session, name: &str, edit: &dyn Fn(&mut Track)| {
        edit(now.tracks.iter_mut().find(|t| t.name == name).unwrap());
    };
    track(&mut now, "Mono", &|t| (t.gain, t.mute) = (0.5, true));
    track(&mut now, "Wide", &|t| {
        let right = Some(0.25);
        t.pan = Some(Pan {
            left: -0.5,
            right,
            ..t.pan.unwrap()
        });
    });
    track(&mut now, "Hall", &|t| t.gain = 0.);
    track(&mut now, "Keys", &|t| t.mute = true);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert!(out.seconds.open.is_empty());
    let old = behind(&out.bytes, &raw);
    assert!(old != out.bytes);
    [raw, out.bytes, old]
}
const ALL: [&str; 6] = [
    "Mono: volume",
    "Mono: mute",
    "Wide: left pan",
    "Wide: right pan",
    "Hall: volume",
    "Keys: mute",
];
fn names(all: &[Second]) -> Vec<&str> {
    all.iter().map(|s| &*s.name).collect()
}
/// How many are open, repaired, left and stuck.
fn counts(out: &Rewritten) -> [usize; 4] {
    let s = &out.seconds;
    [&s.open, &s.repaired, &s.left, &s.stuck].map(Vec::len)
}
fn mute(session: &mut Session, name: &str) {
    let mut tracks = session.tracks.iter_mut();
    tracks.find(|t| t.name == name).unwrap().mute ^= true;
}

#[test]
fn old_second_values_are_repaired_only_if_the_user_says_so() {
    let [_, good, old] = old();
    let song = Song::new(&old);
    let (now, original) = song.open();
    let mut out = original.rewrite(&now).unwrap();
    assert_eq!(names(&out.seconds.open), ALL);
    assert!(out.bytes == old && out.missing.is_empty());
    out.answer_seconds(false).unwrap();
    assert_eq!(names(&out.seconds.left), ALL);
    assert!(out.bytes == old && counts(&out) == [0, 0, 6, 0]);
    // Nothing was saved, so nothing is remembered.
    let mut out = original.rewrite(&now).unwrap();
    assert_eq!(counts(&out), [6, 0, 0, 0]);
    out.answer_seconds(true).unwrap();
    assert_eq!(names(&out.seconds.repaired), ALL);
    assert!(out.bytes == good && counts(&out) == [0, 6, 0, 0]);
}
#[test]
fn an_answer_lasts_until_the_file_is_opened_again() {
    let [_, good, old] = old();
    for repair in [false, true] {
        let song = Song::new(&old);
        let (mut now, mut original) = song.open();
        let mut out = original.rewrite(&now).unwrap();
        out.answer_seconds(repair).unwrap();
        original.replace(out).unwrap();
        let saved = if repair { &good } else { &old };
        assert!(fs::read(&song.path).unwrap() == *saved);
        // The document that was opened still has them.
        let same = original.rewrite(&now).unwrap();
        let after = [0, 0, if repair { 0 } else { 6 }, 0];
        assert!(same.bytes == *saved && counts(&same) == after);
        mute(&mut now, "Wide");
        let out = original.rewrite(&now).unwrap();
        assert_eq!((counts(&out), &*out.missing), (after, &[][..]));
        original.replace(out).unwrap();
        // The same goes for a copy.
        let copy = song.path.with_file_name("Copy.ptx");
        let out = original.rewrite(&now).unwrap();
        let plan = original.plan_copies(&copy, &out).unwrap();
        let moved = original.save_as(&copy, out, &plan, &now).unwrap();
        let out = moved.original.rewrite(&moved.session).unwrap();
        assert_eq!(counts(&out), after);
        for path in [&song.path, &copy] {
            let again = open(path, &Choices::default()).unwrap();
            let out = again.original.unwrap().rewrite(&again.session).unwrap();
            let asked = if repair { 0 } else { 6 };
            assert_eq!(counts(&out), [asked, 0, 0, 0], "{}", path.display());
        }
        // An answer that comes with a copy counts for it, and not for the file.
        let (now, original) = song.open();
        let other = song.path.with_file_name("Other.ptx");
        let mut out = original.rewrite(&now).unwrap();
        let open = out.seconds.open.len();
        out.answer_seconds(repair).unwrap();
        let plan = original.plan_copies(&other, &out).unwrap();
        let moved = original.save_as(&other, out, &plan, &now).unwrap();
        let out = moved.original.rewrite(&moved.session).unwrap();
        assert!(out.seconds.open.is_empty());
        assert_eq!(original.rewrite(&now).unwrap().seconds.open.len(), open);
    }
}
#[test]
fn an_edited_control_is_not_asked_about_until_the_edit_is_undone() {
    let old = old()[2].clone();
    let song = Song::new(&old);
    let (mut now, mut original) = song.open();
    mute(&mut now, "Mono");
    let mut out = original.rewrite(&now).unwrap();
    let rest = ALL.into_iter().filter(|n| *n != "Mono: mute");
    assert_eq!(names(&out.seconds.open), rest.collect::<Vec<_>>());
    out.answer_seconds(true).unwrap();
    original.replace(out).unwrap();
    mute(&mut now, "Mono");
    let out = original.rewrite(&now).unwrap();
    assert_eq!(names(&out.seconds.open), ["Mono: mute"]);
    assert_eq!(counts(&out), [1, 0, 0, 0]);
}
/// The document with other values in the strip in this place.
fn with(raw: &[u8], strip: usize, edit: &mut dyn FnMut(&mut Vec<u8>)) -> Vec<u8> {
    let mut tree = Tree::read(raw).unwrap();
    each_values(mains(&mut tree).swap_remove(strip), edit);
    tree.write().unwrap()
}
fn put(at: usize, value: i32) -> impl FnMut(&mut Vec<u8>) {
    move |v| v[at..at + 4].copy_from_slice(&value.to_le_bytes())
}
/// The fader and the mute of a strip below a VCA master, both old.
fn below() -> Vec<u8> {
    grouped(order::table(&[order::group_of("Two", &[0, 3], 1)]))
}
fn grouped(groups: Vec<u8>) -> Vec<u8> {
    let mut all = blocks();
    all.push(groups);
    let raw = document(&all, 0xc5);
    let raw = with(&raw, 0, &mut put(87, -70));
    with(&raw, 0, &mut put(91, 1))
}
#[test]
fn each_side_of_a_panner_is_asked_about() {
    let raw = old()[2].clone();
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    let right = |now: &mut Session, to| {
        let wide = now.tracks.iter_mut().find(|t| t.name == "Wide").unwrap();
        std::mem::replace(&mut wide.pan.as_mut().unwrap().right, to)
    };
    let was = right(&mut now, Some(0.75));
    let mut out = original.rewrite(&now).unwrap();
    let shown = out.seconds.open.clone();
    assert!(names(&shown).contains(&"Wide: left pan"));
    assert!(!names(&shown).contains(&"Wide: right pan"));
    out.answer_seconds(true).unwrap();
    original.replace(out).unwrap();
    right(&mut now, was);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(names(&out.seconds.open), ["Wide: right pan"]);
    assert!(out.seconds.open != shown);
}
#[test]
fn strips_with_one_identifier_are_asked_about_apart() {
    let tracks = [("Hall", 1), ("Mono", 2), ("Wide", 3), ("Room", 1)];
    let raw = document(
        &super::super::index::tables_with(names::with(&tracks)),
        0xc5,
    );
    let raw = with(&raw, 0, &mut put(91, 1));
    let raw = with(&raw, 3, &mut put(91, 1));
    for repair in [false, true] {
        let song = Song::new(&raw);
        let (mut now, mut original) = song.open();
        mute(&mut now, "Room");
        let mut out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(names(&out.seconds.open), ["Hall: mute"]);
        let shown = out.seconds.open.clone();
        out.answer_seconds(repair).unwrap();
        original.replace(out).unwrap();
        mute(&mut now, "Room");
        let out = original.rewrite(&now).unwrap();
        assert_eq!(names(&out.seconds.open), ["Room: mute"]);
        assert!(out.seconds.open != shown);
        // The answer still counts for the other one.
        assert_eq!(names(&out.seconds.left).len(), usize::from(!repair));
    }
}
#[test]
fn groups_that_cannot_be_read_protect_every_volume() {
    let whole = order::table(&[order::group_of("Two", &[0, 3], 1)]);
    let two = 2u32.to_le_bytes();
    for (what, groups) in [
        ("no rows", block(0x202b, 1, &1u32.to_le_bytes())),
        (
            "less than the number",
            block(0x202b, 1, &[&two[..], &whole[13..]].concat()),
        ),
        ("nothing", block(0x202b, 1, &[])),
    ] {
        let raw = grouped(groups);
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        let out = original.rewrite(&now).unwrap();
        assert_eq!(names(&out.seconds.stuck), ["Mono: volume"], "{what}");
        assert_eq!(names(&out.seconds.open), ["Mono: mute"], "{what}");
        let mono = now.tracks.iter_mut().find(|t| t.name == "Mono").unwrap();
        mono.gain = 0.5;
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Mono: fader"], "{what}");
        assert_eq!(volumes(&out.bytes, "Mono"), (0, Some(-70), vec![0]));
    }
    // Nor does a list without groups hide a master that is in the mixer.
    for (master, stuck) in [(false, 0), (true, 1)] {
        let mut all = names::with(&[("Mono", 1), ("Wide", 2), ("Master", 3)]);
        all.push(order::table(&[]));
        let strips = all.iter_mut().find(|b| b[7..9] == [0x24, 0x26]).unwrap();
        let mut at = (7..strips.len()).filter(|&n| strips[n - 7] == 0x5a);
        let at = at.find(|&n| strips[n..n + 2] == [0x1d, 0x26]).unwrap();
        strips[at] += if master { 2 } else { 0 };
        let raw = with(&document(&all, 0xc5), 0, &mut put(87, -70));
        assert_eq!(order::has_master(&raw), master);
        let song = Song::new(&raw);
        let (now, original) = song.open();
        let out = original.rewrite(&now).unwrap();
        assert_eq!(counts(&out), [1 - stuck, 0, 0, stuck]);
    }
}
#[test]
fn a_volume_below_a_vca_master_is_never_repaired() {
    let raw = below();
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    let mut out = original.rewrite(&now).unwrap();
    assert_eq!(names(&out.seconds.stuck), ["Mono: volume"]);
    assert_eq!(names(&out.seconds.open), ["Mono: mute"]);
    out.answer_seconds(true).unwrap();
    assert!(out.bytes == with(&raw, 0, &mut put(91, 0)));
    original.replace(out).unwrap();
    // It is told on every save, and a new level would lose what the master adds.
    now.tracks[0].gain = 0.5;
    assert_eq!(now.tracks[0].name, "Mono");
    let out = original.rewrite(&now).unwrap();
    assert_eq!(names(&out.seconds.stuck), ["Mono: volume"]);
    assert_eq!(counts(&out), [0, 0, 0, 1]);
    assert_eq!(out.missing, ["Mono: fader"]);
    assert_eq!(volumes(&out.bytes, "Mono"), (0, Some(-70), vec![0]));
}
#[test]
fn other_differences_are_not_mentioned() {
    let with_mono = |mono: Feed| {
        let mut all = sample();
        all.extend(tables(&sources(vec![mono], vec![PLAIN_FEED])));
        document(&all, 0xc5)
    };
    let plain = with_mono(PLAIN_FEED);
    let master = Feed {
        volume: -60,
        vca: -20,
        ..PLAIN_FEED
    };
    let moving = Feed {
        volumes: &[(0, 0), (48_000, -60)],
        ..PLAIN_FEED
    };
    let bare = Feed {
        base: Base::Missing,
        ..PLAIN_FEED
    };
    for (what, raw) in [
        ("nothing", plain.clone()),
        ("the share of a master", with_mono(master)),
        (
            "volume moves",
            with(&with_mono(moving), 0, &mut put(87, -70)),
        ),
        ("no lanes", with(&with_mono(bare), 0, &mut put(87, -70))),
        (
            "first volume and lane differ",
            with(&plain, 0, &mut put(1, -70)),
        ),
        (
            "first mute and lane differ",
            with(&plain, 0, &mut put(5, 1)),
        ),
        (
            "first pan and lane differ",
            with(&plain, 0, &mut put(13, 40)),
        ),
        ("part of a copy", with(&plain, 0, &mut |v| v.truncate(171))),
    ] {
        let song = Song::new(&raw);
        let (now, original) = song.open();
        let out = original.rewrite(&now).unwrap();
        assert_eq!(counts(&out), [0; 4], "{what}");
        assert!(out.bytes == raw, "{what}");
    }
}
#[test]
fn a_panner_that_moves_can_have_old_values() {
    let raw = document(&blocks(), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    let wide = now.tracks.iter_mut().find(|t| t.name == "Wide").unwrap();
    let at = |frame, left| PanPoint {
        frame,
        left,
        right: Some(0.5),
        step: false,
    };
    wide.pan_points = vec![at(0, -0.25), at(48_000, 0.75)].into();
    let good = original.rewrite(&now).unwrap();
    assert_eq!(good.missing, Vec::<String>::new());
    let song = Song::new(&behind(&good.bytes, &raw));
    let (now, original) = song.open();
    let mut out = original.rewrite(&now).unwrap();
    assert_eq!(
        names(&out.seconds.open),
        ["Wide: left pan", "Wide: right pan"]
    );
    out.answer_seconds(true).unwrap();
    assert!(out.bytes == good.bytes);
}
/// The tests of the window open these files. To make them again, run this with
/// BROTOOLS_WRITE_SAMPLES set.
#[test]
fn the_samples_of_the_app_have_old_values() {
    // Tracks moved without their numbers, and one of them was muted.
    let both = with(&numbers::old_numbers(), 0, &mut put(91, 1));
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ptx/tests");
    for (name, raw) in [
        ("old-seconds.dat", old()[2].clone()),
        ("old-share.dat", below()),
        ("old-both.dat", both.clone()),
    ] {
        let path = folder.join(name);
        if std::env::var_os("BROTOOLS_WRITE_SAMPLES").is_some() {
            fs::write(&path, &raw).unwrap();
        }
        assert!(fs::read(&path).unwrap() == raw, "{name}");
    }
}
/// No real session is asked about, neither untouched nor after another edit. With old
/// values put in, all of them are found and repaired.
pub(in super::super) fn survive_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let choices = Choices {
        audio: Some(audio.to_owned()),
        main_only: false,
    };
    let start = |name: &str, raw: &[u8]| -> (Session, Original) {
        let path = dir.path().join(name);
        fs::write(&path, raw).unwrap();
        let opened = open(&path, &choices).unwrap();
        (opened.session, opened.original.unwrap())
    };
    let (mut now, original) = start("Song.ptx", raw);
    let out = original.rewrite(&now).unwrap();
    assert!(
        out.bytes == raw && counts(&out) == [0; 4],
        "{}",
        song.display()
    );
    let clean = now.clone();
    now.tracks[0].name += " 2";
    let out = original.rewrite(&now).unwrap();
    assert!(out.bytes != raw && counts(&out) == [0; 4]);
    now = clean;
    // Earlier versions never wrote the button of a mute that moves.
    let resting = now.tracks.iter_mut().filter(|t| t.mute_points.is_empty());
    resting.for_each(|t| t.mute ^= true);
    let good = original.rewrite(&now).unwrap();
    assert_eq!(counts(&good), [0; 4]);
    let old = behind(&good.bytes, raw);
    let (now, original) = start("Old.ptx", &old);
    let mut out = original.rewrite(&now).unwrap();
    println!("{} old second values", out.seconds.open.len());
    assert!(out.bytes == old && !out.seconds.open.is_empty());
    assert!(
        names(&out.seconds.open)
            .iter()
            .all(|n| n.ends_with(": mute"))
    );
    assert!(out.seconds.stuck.is_empty());
    out.answer_seconds(true).unwrap();
    assert!(out.bytes == good.bytes);
}
