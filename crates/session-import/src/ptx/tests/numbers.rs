//! Files that were saved when strips did not follow the order of the tracks.
use super::super::container::unmask;
use super::index::Song;
use super::order::{all_stay, names, put, several, tables};
use super::remove::delete;
use super::*;
use std::collections::BTreeSet;

/// The file `new`, with the numbers in strips that they had in `old`.
fn stale(old: &[u8], new: &[u8]) -> Vec<u8> {
    let (a, b) = (check::order::tracks(old), check::order::tracks(new));
    let (old, mut out) = (unmask(old), unmask(new));
    for (id, spots) in &b.spots {
        for (from, to) in a.spots[id].iter().zip(spots) {
            out[*to..*to + 4].copy_from_slice(&old[*from..*from + 4]);
        }
    }
    unmask(&out)
}
/// Saves a session as it was opened. Then whether it names wrong numbers, and
/// whether a repair.
fn kept(raw: &[u8]) -> (Vec<u8>, Vec<String>, [bool; 2]) {
    let song = Song::new(raw);
    let (now, original) = song.open();
    let out = original.rewrite(&now).unwrap();
    let named = [out.wrong.is_some(), out.repaired.is_some()];
    (out.bytes, out.missing, named)
}
/// The same for a real session, with a new order or fewer tracks in `good`.
pub(super) fn comes_right(audio: &Path, raw: &[u8], good: &[u8]) {
    let fine = |raw: &[u8]| {
        let doc = Document::decode(raw).unwrap();
        let state = super::super::numbers::state(raw, &doc);
        assert!(matches!(state, super::super::numbers::State::Fine));
    };
    fine(raw);
    fine(good);
    if good == raw {
        return;
    }
    let bad = stale(raw, good);
    assert!(bad != good);
    let doc = Document::decode(&bad).unwrap();
    let project = audio.join("New.brotools");
    let place = super::super::Place::Keep(&project);
    let mut now = super::super::assemble(&doc, audio, true, place)
        .unwrap()
        .session;
    now.bind_media(&project).unwrap();
    let (bytes, lost) = saved(&bad, audio, &project, &now);
    assert_eq!(lost, Vec::<String>::new());
    assert!(bytes == good);
}

/// A session, its tracks in a new order, and those that go.
type Edit = (
    Vec<Vec<u8>>,
    &'static [&'static str],
    &'static [&'static str],
);
#[test]
fn a_save_puts_old_numbers_right() {
    let more = several(&[("Keys", 2), ("Keys", 3), ("Mono", 2)]);
    let sets: [Edit; 5] = [
        (tables(&[]), &["Wide", "Keys", "Room", "Mono", "Hall"], &[]),
        (tables(&[]), &[], &["Mono", "Room"]),
        (tables(&[]), &["Room", "Wide", "Keys"], &["Hall", "Mono"]),
        (more.clone(), &["Bass", "Wide", "Hall", "Keys", "Mono"], &[]),
        // The rows of other playlists are too high as well then.
        (more, &["Mono", "Hall", "Keys"], &["Bass", "Wide"]),
    ];
    for (blocks, order, gone) in sets {
        let raw = document(&blocks, 0xc5);
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        if !gone.is_empty() {
            delete(&mut now, gone);
        }
        put(&mut now, order);
        let good = original.rewrite(&now).unwrap();
        assert_eq!(good.missing, Vec::<String>::new());
        let good = good.bytes;
        let bad = stale(&raw, &good);
        assert!(bad != good);
        let (bytes, lost, named) = kept(&bad);
        assert_eq!((lost, named), (vec![], [false, true]));
        assert!(bytes == good, "{order:?} {gone:?}");
        let (bytes, _, named) = kept(&good);
        assert!(bytes == good && named == [false; 2]);
        // Tracks move and go in it like in any other.
        let song = Song::new(&bad);
        let (first, original) = song.open();
        let mut now = first.clone();
        put(&mut now, &["Hall", "Keys"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert!(check::order::reordered(&good, &out.bytes) > 0);
        assert_eq!(names(&Song::new(&out.bytes).open().0), names(&now));
    }
}
#[test]
fn numbers_that_do_not_fit_are_left_alone() {
    let more = [("Keys", 2), ("Wide", 2)];
    let raw = document(&several(&more), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    put(&mut now, &["Bass", "Wide", "Hall", "Keys", "Mono"]);
    let good = original.rewrite(&now).unwrap().bytes;
    let bad = stale(&raw, &good);
    let read = check::order::tracks(&good);
    let [bass, wide, hall, keys, mono] = read.order[..] else {
        panic!("not five tracks")
    };
    let word = |d: &[u8], at: usize| u32::from_le_bytes(d[at..at + 4].try_into().unwrap());
    // Sets numbers of a strip: the place, or all that are its row.
    let set = |all: &[([u8; 8], &[usize], u32)]| {
        let mut out = unmask(&bad);
        for (id, which, value) in all {
            for n in *which {
                let at = read.spots[id][*n];
                assert_ne!(word(&out, at), *value);
                out[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        unmask(&out)
    };
    let row = &[1, 2, 3][..];
    for (what, raw) in [
        // Mono has the rows 0, Wide 1 and 2, in the places 2 and 4.
        ("a row alone", set(&[(mono, &[1], 1)])),
        ("the row at the end", set(&[(mono, &[2], 1)])),
        ("a row twice", set(&[(mono, row, 1)])),
        (
            "rows against places",
            set(&[(mono, row, 1), (wide, row, 0)]),
        ),
        ("a place twice", set(&[(hall, &[0], 1)])),
        ("no place", set(&[(hall, &[0], 0)])),
        (
            "another playlist with a gap",
            set(&[(wide, &[4], 3), (keys, row, 1), (bass, row, 5)]),
        ),
        ("another playlist too low", set(&[(wide, &[4], 0)])),
        ("rows behind other playlists", set(&[(wide, row, 7)])),
        // Every place is there, so no track went.
        (
            "a missing row without a place",
            set(&[(mono, row, 1), (wide, row, 2), (wide, &[4], 3)]),
        ),
        // One track went, but a row of each kind is missing.
        (
            "two missing rows for one place",
            set(&[
                (mono, &[0], 3),
                (bass, &[0], 4),
                (wide, &[0], 5),
                (hall, &[0], 6),
                (mono, row, 1),
                (wide, row, 2),
                (wide, &[4], 3),
                (bass, row, 2),
                (keys, &[4], 3),
            ]),
        ),
    ] {
        let (bytes, lost, named) = kept(&raw);
        assert_eq!((lost, named), (vec![], [false; 2]), "{what}");
        assert!(bytes == raw, "{what}");
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        put(&mut now, &["Mono", "Keys"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order"], "{what}");
        assert!(out.bytes == raw && out.wrong.is_none(), "{what}");
    }
}
#[test]
fn a_repair_is_told_once() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    put(&mut now, &["Wide", "Keys", "Room", "Mono", "Hall"]);
    let good = original.rewrite(&now).unwrap().bytes;
    let song = Song::new(&stale(&raw, &good));
    let (now, mut original) = song.open();
    let out = original.rewrite(&now).unwrap();
    assert!(out.repaired.is_some());
    original.replace(out).unwrap();
    let out = original.rewrite(&now).unwrap();
    assert!(out.bytes == good && out.repaired.is_none() && out.wrong.is_none());
}
/// Another number of audio playlists.
fn resized(mut blocks: Vec<Vec<u8>>, rows: usize) -> Vec<Vec<u8>> {
    let own = blocks.iter_mut().find(|b| b[7..9] == [0x15, 0x10]).unwrap();
    let old = check::blocks(own, (9, own.len()));
    let old = old.iter().map(|b| own[b.1.0 - 9..b.1.1].to_vec());
    let mut all = old.collect::<Vec<_>>();
    all.resize(rows, track("Old take", &[0]));
    *own = super::list(0x1015, &all);
    blocks
}
/// Another audio playlist, and Hall in this place.
fn nobody(place: u8) -> Vec<Vec<u8>> {
    let mut blocks = resized(several(&[]), 3);
    // The place of Hall, the last track.
    let strips = blocks.iter_mut().find(|b| b[7..9] == [0x24, 0x26]).unwrap();
    let at = strips.windows(4).rposition(|w| w == [5, 0, 0, 0]).unwrap();
    strips[at] = place;
    blocks
}
#[test]
fn numbers_that_cannot_be_told_are_named_on_every_save() {
    // What is left when a track goes without its other playlist.
    let blocks = nobody(9);
    all_stay("nobody", &blocks);
    let raw = document(&blocks, 0xc5);
    let (bytes, lost, named) = kept(&raw);
    assert_eq!((lost, named), (vec![], [true, false]));
    assert!(bytes == raw);
    // Other edits are saved, and the next save names it again.
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    for name in ["One", "Two"] {
        let mono = now.tracks.iter_mut().find(|t| t.origin.is_some());
        mono.unwrap().name = name.into();
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert!(out.wrong.is_some() && out.repaired.is_none() && out.bytes != raw);
        original.replace(out).unwrap();
    }
}
#[test]
fn a_playlist_of_nobody_alone_is_no_fault() {
    let blocks = nobody(5);
    all_stay("nobody", &blocks);
    let raw = document(&blocks, 0xc5);
    let (bytes, lost, named) = kept(&raw);
    assert_eq!((lost, named), (vec![], [false; 2]));
    assert!(bytes == raw);
}
#[test]
fn other_playlists_have_to_fit_their_rows() {
    let several = |more: &[_], rows| resized(several(more), rows);
    for (what, blocks, wrong) in [
        ("a gap", several(&[("Mono", 2), ("Wide", 4)], 4), false),
        (
            "too few rows",
            several(&[("Mono", 2), ("Wide", 3)], 3),
            false,
        ),
        ("one of nobody", several(&[("Mono", 3)], 4), false),
        // The last track went, and the row of the other playlist went down.
        ("behind the last row", several(&[("Mono", 4)], 4), true),
    ] {
        all_stay(what, &blocks);
        let raw = document(&blocks, 0xc5);
        let (bytes, lost, named) = kept(&raw);
        assert_eq!((lost, named), (vec![], [wrong, false]), "{what}");
        assert!(bytes == raw, "{what}");
    }
}
#[test]
fn only_right_numbers_are_read() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    put(&mut now, &["Wide", "Keys", "Room", "Mono", "Hall"]);
    let good = original.rewrite(&now).unwrap().bytes;
    let read = |raw: &[u8]| {
        let c = super::super::container::Container::parse(raw).unwrap();
        super::super::numbers::Numbers::read(&c, &Document::decode(raw).unwrap()).is_ok()
    };
    assert!(read(&raw) && read(&good) && !read(&stale(&raw, &good)));
}
#[test]
fn rows_in_another_order_than_the_strips_are_left_alone() {
    // The strips point at the right names, and only their order is another one.
    let blocks = several(&[]);
    let read = check::order::tracks(&document(&blocks, 0xc5));
    let [_, mono, _, wide, _] = read.order[..] else {
        panic!("not five tracks")
    };
    let mut turned = blocks.clone();
    let own = turned.iter_mut().find(|b| b[7..9] == [0x15, 0x10]).unwrap();
    let rows = check::blocks(own, (9, own.len()));
    let mut rows = rows
        .iter()
        .map(|b| own[b.1.0 - 9..b.1.1].to_vec())
        .collect::<Vec<_>>();
    rows.reverse();
    *own = super::list(0x1015, &rows);
    let mut data = unmask(&document(&turned, 0xc5));
    let (mono, wide) = (&read.spots[&mono], &read.spots[&wide]);
    assert_eq!([mono.len(), wide.len()], [4, 4]);
    for (spots, place, row) in [(mono, 4u32, 1u32), (wide, 2, 0)] {
        for (n, at) in spots.iter().enumerate() {
            let value = if n == 0 { place } else { row };
            data[*at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    let raw = unmask(&data);
    let (bytes, lost, named) = kept(&raw);
    assert_eq!((lost, named), (vec![], [false; 2]));
    assert!(bytes == raw);
}
/// What is at a place: nothing, or a kind of track and its row. Kind 2 has none.
type Left = Option<(usize, usize)>;
#[test]
fn missing_rows_are_explained_like_in_every_small_session() {
    const SIZE: usize = 5;
    // Everything that can be left of a session with that many tracks.
    let mut real = BTreeSet::<Vec<Left>>::new();
    for kinds in 0..3usize.pow(SIZE as u32) {
        let mut rows = [0; 3];
        let all = (0..SIZE).map(|n| {
            let kind = kinds / 3usize.pow(n as u32) % 3;
            rows[kind] += 1;
            (kind, if kind == 2 { 0 } else { rows[kind] - 1 })
        });
        let all = all.collect::<Vec<_>>();
        for stay in 0..1usize << SIZE {
            let left = all.iter().enumerate();
            real.insert(
                left.map(|(n, t)| (stay >> n & 1 == 1).then_some(*t))
                    .collect(),
            );
        }
    }
    // Every way to number them, with rows that go up or not.
    let mut some = vec![None, Some((2, 0))];
    some.extend((0..2).flat_map(|kind| (0..SIZE).map(move |row| Some((kind, row)))));
    let mut agreed = 0;
    for n in 0..some.len().pow(SIZE as u32) {
        let pick = |i: usize| some[n / some.len().pow(i as u32) % some.len()];
        let left = (0..SIZE).map(pick).collect::<Vec<Left>>();
        let places = (0..SIZE).filter(|i| left[*i].is_some()).collect();
        let own = |kind| {
            let all = left.iter().enumerate();
            let all = all.filter_map(|(at, t)| t.filter(|t| t.0 == kind).map(|t| (at, t.1)));
            all.collect::<Vec<_>>()
        };
        let found = super::super::numbers::explained(&places, [&own(0), &own(1)]);
        assert_eq!(found, real.contains(&left), "{left:?}");
        agreed += usize::from(found);
    }
    assert_eq!(agreed, real.len());
}
