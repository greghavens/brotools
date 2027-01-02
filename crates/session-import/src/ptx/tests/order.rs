//! Tracks in another order.
use super::super::Before;
use super::index::{Song, tables_with};
use super::remove::delete;
use super::seen::{SURFACE, bare};
use super::*;
use brotools_engine::Track;
use std::collections::BTreeSet;

const ORDER: [(&str, u8); 6] = [
    ("Hall", 1),
    ("Mono", 2),
    ("Wide", 3),
    ("Room", 4),
    ("Keys", 5),
    ("Master", 6),
];
fn entry(n: u8) -> Vec<u8> {
    [&[0; 5][..], &[0x2a, 0, 0, 0], &mixer::id(n)].concat()
}
pub(super) fn folder(n: u8, inside: &[u8]) -> Vec<u8> {
    let mut out = entry(n);
    out.extend((inside.len() as u32).to_le_bytes());
    inside.iter().for_each(|n| out.extend(entry(*n)));
    out
}
pub(super) fn group(name: &str, tracks: &[u16]) -> Vec<u8> {
    // No VCA master.
    group_of(name, tracks, u16::MAX)
}
/// The table with these groups, which it has twice.
pub(super) fn table(groups: &[Vec<u8>]) -> Vec<u8> {
    let half = [&(groups.len() as u32).to_le_bytes()[..], &groups.concat()].concat();
    block(0x202b, 1, &[&half[..], &half, &[0, 0]].concat())
}
/// A group with the track in this row in charge of it.
pub(super) fn group_of(name: &str, tracks: &[u16], master: u16) -> Vec<u8> {
    let mut body = text(name);
    body.extend([1, 2, 0, 0, 0, 0, 0]);
    body.extend((tracks.len() as u32).to_le_bytes());
    tracks.iter().for_each(|t| body.extend(t.to_le_bytes()));
    let led = if master == u16::MAX { 0x10 } else { 0x19 };
    body.extend([0xfe, 0xff, led, 0x80, 1, 0, 0, 0, 0, 0]);
    body.extend(master.to_le_bytes());
    body.extend(block(0x258e, 1, &[0; 62]));
    block(0x202a, 1, &body)
}
/// One block for each track, each with another size and value.
pub(super) fn each(kind: u16, count: usize, seed: u8) -> Vec<u8> {
    let row = |n: usize| block(kind, 1, &vec![seed.wrapping_add(n as u8); 4 + n]);
    (0..count).map(row).collect::<Vec<_>>().concat()
}
/// Rows of a window layout, which start with a number for each track.
fn windows(numbers: &[u8]) -> Vec<u8> {
    let row = |n: &u8| {
        block(
            0x2589,
            1,
            &[&[*n, 0][..], &vec![60 + n; 2 + usize::from(*n)]].concat(),
        )
    };
    let rows = numbers.iter().map(row).collect::<Vec<_>>().concat();
    [&(numbers.len() as u32).to_le_bytes()[..], &rows].concat()
}
pub(super) fn layout_with(numbers: &[u8]) -> Vec<u8> {
    layout(&windows(numbers))
}
fn layout(rows: &[u8]) -> Vec<u8> {
    let list = block(0x258b, 1, &block(0x258a, 1, rows));
    block(0x2587, 1, &block(0x2551, 1, &list))
}
/// A session with everything that knows the order of its tracks. Hall and Room
/// are folders here if the list says so.
pub(super) fn tables(folders: &[Vec<u8>]) -> Vec<Vec<u8>> {
    tables_of(mixer::names::with(&ORDER), folders)
}
/// The same with Mono playing into Hall and Room alone.
pub(super) fn bused() -> Vec<Vec<u8>> {
    tables_of(mixer::names::with_bus(&ORDER), &[])
}
fn tables_of(mixer: Vec<Vec<u8>>, folders: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut blocks = tables_with(mixer);
    let groups = [group("All", &[0, 1, 2, 3, 4, 5]), group("Two", &[1, 4])];
    blocks.push(table(&groups));
    blocks.push(layout_with(&[3, 0, 5, 1, 4, 2]));
    let list = [&(folders.len() as u32).to_le_bytes()[..], &folders.concat()].concat();
    blocks.push(block(0x210c, 1, &list));
    blocks
}
/// The same, but every track is all of a group, so none of them can go.
pub(super) fn held(folders: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut blocks = tables(folders);
    let groups = (0..6).map(|n| group("Alone", &[n])).collect::<Vec<_>>();
    let own = blocks.iter_mut().find(|b| b[7..9] == [0x2b, 0x20]);
    *own.unwrap() = table(&groups);
    blocks
}
/// Gives the tracks these numbers in all three lists.
pub(super) fn numbered(blocks: &mut [Vec<u8>], numbers: [u8; 6]) {
    let list = blocks.iter_mut().find(|b| b[7..9] == [0x19, 0x25]).unwrap();
    for (n, number) in (1..).zip(numbers) {
        for at in 0..list.len() - 8 {
            if list[at..at + 8] == mixer::id(n) {
                list[at + 8] = number;
            }
        }
    }
}
/// The document with an index made for it from nothing.
pub(super) fn indexed(raw: &[u8]) -> Vec<u8> {
    let plain = super::super::container::unmask(raw);
    let all = check::blocks(&plain, (20, plain.len()));
    let own = all[3..all.len() - 1].iter();
    let own = own.map(|b| plain[b.1.0 - 9..b.1.1].to_vec());
    document(&own.collect::<Vec<_>>(), 0xc5)
}
fn song(blocks: &[Vec<u8>]) -> (Song, Vec<u8>) {
    let raw = document(blocks, 0xc5);
    (Song::new(&raw), raw)
}
/// The session with these tracks in this order. The inserts of the master stay
/// behind it.
pub(super) fn put(session: &mut Session, names: &[&str]) {
    let place = |t: &Track| {
        let name = t.name.trim_end_matches(" inserts");
        names.iter().position(|n| *n == name)
    };
    session
        .tracks
        .sort_by_key(|t| place(t).unwrap_or(usize::MAX));
}
pub(super) fn names(session: &Session) -> Vec<&str> {
    let names = session.tracks.iter().map(|t| t.name.as_str());
    names.filter(|n| !n.ends_with(" inserts")).collect()
}
const ALL: [&str; 6] = ["Hall", "Mono", "Wide", "Room", "Keys", "Master Fader"];

#[test]
fn tracks_go_anywhere() {
    let (song, raw) = song(&tables(&[]));
    for (order, moved) in [
        (["Wide", "Hall", "Mono", "Room", "Keys", "Master Fader"], 3),
        (["Master Fader", "Keys", "Room", "Wide", "Mono", "Hall"], 6),
        (["Hall", "Wide", "Mono", "Room", "Keys", "Master Fader"], 2),
    ] {
        let (mut now, original) = song.open();
        assert_eq!(names(&now)[..6], ALL);
        put(&mut now, &order);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::reordered(&raw, &out.bytes), moved);
        assert!(indexed(&out.bytes) == out.bytes);
        assert!(out.reopened == now);
        // The file opens in that order, and saving it again changes nothing.
        let again = Song::new(&out.bytes);
        let (now, original) = again.open();
        assert_eq!(names(&now)[..6], order);
        assert!(original.rewrite(&now).unwrap().bytes == out.bytes);
    }
}
#[test]
fn a_new_order_goes_with_other_edits() {
    let (song, raw) = song(&tables(&[]));
    let (mut now, mut original) = song.open();
    let first = now.clone();
    put(&mut now, &["Keys", "Wide", "Hall", "Mono", "Room"]);
    let find = |now: &Session, name: &str| {
        let mut all = now.tracks.iter();
        all.position(|t| t.name == name).unwrap()
    };
    let (wide, hall) = (find(&now, "Wide"), find(&now, "Hall"));
    now.tracks[wide].gain = 0.5;
    now.tracks[hall].name = "A much longer name".into();
    let clips = &mut now.tracks[wide].clips;
    clips.iter_mut().for_each(|c| c.start += 48_000);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert!(out.reopened == now);
    let bytes = out.bytes.clone();
    original.replace(out).unwrap();
    // The next save starts from the first file again, and the order can go back.
    let same = original.rewrite(&now).unwrap();
    assert!(same.bytes == bytes && same.missing.is_empty());
    let out = original.rewrite(&first).unwrap();
    assert!(out.bytes == raw && out.missing.is_empty());
}

#[test]
fn folders_keep_their_tracks() {
    // Hall holds Mono and Room, and Room holds Keys.
    let nested = [folder(1, &[2, 3, 4]), folder(4, &[5])];
    let (song, raw) = song(&tables(&nested));
    let allowed = [
        ["Master Fader", "Hall", "Mono", "Wide", "Room", "Keys"],
        ["Hall", "Room", "Keys", "Wide", "Mono", "Master Fader"],
    ];
    for order in allowed {
        let (mut now, original) = song.open();
        put(&mut now, &order);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert!(check::order::reordered(&raw, &out.bytes) > 0);
        assert_eq!(names(&Song::new(&out.bytes).open().0)[..6], order);
    }
    // Out of a folder, into one, and ahead of the own one.
    let refused = [
        ["Hall", "Mono", "Room", "Keys", "Master Fader", "Wide"],
        ["Hall", "Mono", "Wide", "Room", "Master Fader", "Keys"],
        ["Mono", "Hall", "Wide", "Room", "Keys", "Master Fader"],
        ["Hall", "Mono", "Keys", "Room", "Wide", "Master Fader"],
    ];
    for order in refused {
        let (mut now, original) = song.open();
        put(&mut now, &order);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order"], "{order:?}");
        assert!(out.bytes == raw);
    }
}

#[test]
fn groups_come_in_and_go_back_with_their_names_and_tracks() {
    let numbered = |name: &str, number: u32, tracks: &[u16]| {
        let mut out = group(name, tracks);
        let at = 14 + name.len();
        out[at..at + 4].copy_from_slice(&number.to_le_bytes());
        out
    };
    let mut blocks = tables(&[]);
    *blocks.iter_mut().find(|b| b[7..9] == [0x2b, 0x20]).unwrap() = table(&[
        numbered("<ALL>", u32::MAX, &[0, 1, 2, 3, 4, 5]),
        numbered("Drums", 2, &[1, 2, 4]),
        numbered("Keys", 5, &[3, 4]),
    ]);
    let (song, raw) = song(&blocks);
    let (mut now, original) = song.open();
    let all = |s: &Session| {
        let groups = s.grouping.groups.iter();
        let groups = groups.map(|g| {
            let members = s.group_members(g.id);
            let names = members.iter().map(|&t| s.tracks[t].name.clone());
            (g.letter(), g.name.clone(), names.collect::<Vec<_>>())
        });
        groups.collect::<Vec<_>>()
    };
    let group = |letter: &str, name: &str, tracks: &[&str]| {
        let tracks = tracks.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        (letter.to_owned(), name.to_owned(), tracks)
    };
    let drums = group("b", "Drums", &["Mono", "Wide", "Keys"]);
    assert_eq!(all(&now), [drums, group("e", "Keys", &["Room", "Keys"])]);
    let same = original.rewrite(&now).unwrap();
    assert!(same.bytes == raw && same.missing.is_empty());

    // One gets another name and another track, one goes, and one is new.
    now.grouping.groups.remove(1);
    now.grouping.groups[0].name = "Kit".into();
    let mut new = brotools_engine::Group::new(3, "Low");
    new.edit_on = false;
    now.grouping.groups.push(new);
    for t in &mut now.tracks {
        t.props.groups = match t.name.as_str() {
            "Hall" | "Mono" => [2].into(),
            "Wide" => [2, 3].into(),
            _ => BTreeSet::new(),
        };
    }
    put(
        &mut now,
        &["Wide", "Hall", "Mono", "Room", "Keys", "Master Fader"],
    );
    let out = original.rewrite(&now).unwrap();
    let unknown = "What groups are for and link, and whether they are on";
    assert_eq!(out.missing, [unknown]);
    assert!(indexed(&out.bytes) == out.bytes);
    let (opened, _) = Song::new(&out.bytes).open();
    let kit = group("b", "Kit", &["Wide", "Hall", "Mono"]);
    assert_eq!(all(&opened), [kit, group("c", "Low", &["Wide"])]);
}

#[test]
fn a_held_row_is_no_reason_if_a_folder_is_one() {
    // Hall holds Mono and Room, and stays in its row.
    let mut blocks = tables(&[folder(1, &[2, 3, 4]), folder(4, &[5])]);
    into_strips(&mut blocks, |_| super::held(0, u16::MAX));
    let (song, raw) = song(&blocks);
    for (first, why) in [("Hall", None), ("Master Fader", Some(HELD))] {
        let (mut now, original) = song.open();
        let order = match why {
            None => ["Hall", "Mono", "Room", "Keys", "Master Fader", "Wide"],
            Some(_) => ["Master Fader", "Hall", "Mono", "Wide", "Room", "Keys"],
        };
        assert_eq!(order[0], first);
        put(&mut now, &order);
        let out = original.rewrite(&now).unwrap();
        let lost = [Some("Track order"), why];
        assert_eq!(out.missing, lost.into_iter().flatten().collect::<Vec<_>>());
        assert!(out.bytes == raw);
    }
}

/// Changes the first marker, at its number of tracks, and leaves only that.
pub(super) fn in_a_marker(b: &mut Vec<u8>, change: fn(&mut Vec<u8>, usize)) {
    let (_, (a, z)) = check::blocks(b, (9, b.len()))[0];
    let mut row = b[a..z].to_vec();
    let name = u32::from_le_bytes(row[6..10].try_into().unwrap()) as usize;
    change(&mut row, 10 + name + 66);
    *b = super::list(0x2030, &[block(0x2077, 14, &row)]);
}
/// Where the blocks for the tracks start in a marker.
fn rows_in(row: &[u8]) -> Vec<usize> {
    let own = |n: &usize| row[*n] == 0x5a && row[n + 7..n + 9] == [0x06, 0x25];
    (0..row.len() - 9).filter(own).collect()
}
/// The bytes that each marker has for the tracks, with both of their numbers.
fn in_markers(raw: &[u8], copies: usize) -> Vec<(u8, Vec<u8>, u8)> {
    let raw = super::super::container::unmask(raw);
    let mut out = Vec::new();
    for name in ["Intro", "Verse", "Hook", "Layout"] {
        let all = raw.windows(name.len()).enumerate().rev();
        let all = all.filter(|w| w.1 == name.as_bytes()).take(copies);
        let all = all.map(|(at, _)| {
            let at = at + name.len() + 66;
            let count = usize::from(raw[at]);
            let own = raw[at + 4..at + 4 + count].to_vec();
            (
                raw[at],
                own,
                raw[at + 4 + count + super::index::to_second(raw[at + 4 + count])],
            )
        });
        let all = all.collect::<Vec<_>>();
        assert_eq!(all, vec![all[0].clone(); copies], "{name}");
        out.push(all[0].clone());
    }
    out
}
#[test]
fn markers_have_a_byte_that_goes_with_each_track() {
    let mut blocks = tables(&[]);
    markers_go_along(&blocks, 1);
    // Some sessions have them all once more.
    let own = blocks.iter().find(|b| b[7..9] == [0x30, 0x20]);
    let again = block(0x271a, 1, own.unwrap());
    blocks.push(again);
    markers_go_along(&blocks, 2);
}
fn markers_go_along(blocks: &[Vec<u8>], copies: usize) {
    let (song, raw) = song(blocks);
    let (first, original) = song.open();
    let start = |seed: u8| (0..6).map(move |n| seed + n);
    let all = |f: &dyn Fn(Vec<u8>) -> Vec<u8>| {
        let rows = [40, 80, 120, 160].map(|seed| f(start(seed).collect()));
        rows.map(|r| (r.len() as u8, r.clone(), r.len() as u8))
            .to_vec()
    };
    assert_eq!(in_markers(&raw, copies), all(&|r| r));
    let mut now = first.clone();
    put(
        &mut now,
        &["Master Fader", "Keys", "Room", "Wide", "Mono", "Hall"],
    );
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    let turned = |mut r: Vec<u8>| {
        r.reverse();
        r
    };
    assert_eq!(in_markers(&out.bytes, copies), all(&turned));
    let mut now = first.clone();
    now.tracks.retain(|t| t.name != "Room");
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    let place = ORDER.iter().position(|t| t.0 == "Room").unwrap();
    let less = |mut r: Vec<u8>| {
        r.remove(place);
        r
    };
    assert_eq!(in_markers(&out.bytes, copies), all(&less));
}
/// Leaves one marker, with less rows than there are tracks.
fn fewer_in_a_marker(b: &mut Vec<u8>) {
    let kids = check::blocks(b, (9, b.len()));
    let row = b[kids[0].1.0..kids[0].1.1].to_vec();
    let keep = check::blocks(&row, (0, row.len()))[0].1.0 - 9;
    let row = [&row[..keep], &each(0x2506, 3, 1)].concat();
    *b = super::list(0x2030, &[block(0x2077, 14, &row)]);
}
/// Another number of tracks and four zeros ahead of the real one. The bytes behind the
/// zeros and that number then are where those for the tracks would be.
fn shifted(row: &mut Vec<u8>, at: usize) {
    row.splice(at..at, [6, 0, 0, 0, 0, 0, 0, 0]);
}
/// Something the lists of tracks never had, and the table that has it.
type Edit = (&'static str, u16, fn(&mut Vec<u8>));
pub(super) fn odd_layouts() -> [Edit; 33] {
    [
        (
            "eight bytes ahead of the first number of a marker",
            0x2030,
            |b| {
                in_a_marker(b, shifted);
            },
        ),
        (
            "the short form of a marker called the long one",
            0x2030,
            |b| {
                in_a_marker(b, |row, at| row[at + 4 + 6] ^= 8);
            },
        ),
        (
            "another first byte behind the tracks of a marker",
            0x2030,
            |b| {
                in_a_marker(b, |row, at| row[at + 4 + 6] = 3);
            },
        ),
        (
            "a small number ahead of the tracks of a marker",
            0x2030,
            |b| {
                in_a_marker(b, |row, at| row[at - 4..at].copy_from_slice(&[5, 0, 0, 0]));
            },
        ),
        (
            "another fixed number ahead of the tracks of a marker",
            0x2030,
            |b| {
                in_a_marker(b, |row, at| row[at - 5] = 0);
            },
        ),
        (
            "something in the zeros behind the tracks of a marker",
            0x2030,
            |b| {
                in_a_marker(b, |row, at| row[at + 4 + 6 + 16] = 1);
            },
        ),
        ("something in the fixed bytes of a marker", 0x2030, |b| {
            in_a_marker(b, |row, at| {
                let second = at + 4 + 6 + super::index::to_second(row[at + 4 + 6]);
                row[second - 34] = 0;
            });
        }),
        (
            "a number near the end of a marker that a track has",
            0x2030,
            |b| {
                in_a_marker(b, |row, at| {
                    let second = at + 4 + 6 + super::index::to_second(row[at + 4 + 6]);
                    row[second - 2..second].copy_from_slice(&[5, 0]);
                });
            },
        ),
        ("other blocks for the tracks of a marker", 0x2030, |b| {
            in_a_marker(b, |row, _| {
                for at in rows_in(row) {
                    row[at + 7] = 7;
                }
            });
        }),
        ("a byte between the rows of a marker", 0x2030, |b| {
            in_a_marker(b, |row, _| row.insert(rows_in(row)[1], 0));
        }),
        ("number of a track", 0x2519, |b| *b.last_mut().unwrap() = 1),
        ("list of all tracks", 0x2107, |b| {
            *b = block(0x2107, 1, &[0; 12]);
        }),
        ("fewer in a layout", 0x2587, |b| {
            *b = layout_with(&[3, 0, 1, 4, 2]);
        }),
        ("fewer in a marker", 0x2030, fewer_in_a_marker),
        ("first number of a marker", 0x2030, |b| {
            in_a_marker(b, |row, at| row[at] = 5);
        }),
        ("second number of a marker", 0x2030, |b| {
            in_a_marker(b, |row, at| {
                let behind = at + 4 + 6;
                let second = behind + super::index::to_second(row[behind]);
                row[second] = 5;
            });
        }),
        ("a layout of windows that is not there", 0x2030, |b| {
            in_a_marker(b, |row, _| {
                let at = row.len() - 47;
                row[at] = 3;
            });
        }),
        ("no fixed bytes in a marker", 0x2030, |b| {
            in_a_marker(b, |row, _| {
                let at = row.len() - 26;
                row[at] = 0;
            });
        }),
        ("a byte more behind a marker", 0x2030, |b| {
            in_a_marker(b, |row, _| row.push(0xff));
        }),
        ("a block more in a marker", 0x2030, |b| {
            in_a_marker(b, |row, _| row.extend(block(0x4826, 1, &[0; 7])));
        }),
        ("a byte more in a marker", 0x2030, |b| {
            in_a_marker(b, |row, at| row.insert(at + 4 + 6, 0));
        }),
        ("group without a track", 0x202b, |b| {
            *b = table(&[group("Odd", &[0, 6])]);
        }),
        ("group out of order", 0x202b, |b| {
            *b = table(&[group("Odd", &[3, 1])]);
        }),
        ("groups without their number", 0x202b, |b| {
            *b = block(0x202b, 1, &group("Odd", &[1, 3]));
        }),
        ("bytes between the groups", 0x202b, |b| {
            let two = [group("All", &[0, 1, 2]), vec![0; 3], group("Odd", &[1, 3])].concat();
            let half = [&2u32.to_le_bytes()[..], &two].concat();
            *b = block(0x202b, 1, &[&half[..], &half, &[0, 0]].concat());
        }),
        ("fewer groups than their number", 0x202b, |b| b[9] += 1),
        ("groups in one list alone", 0x202b, |b| {
            let one = [&1u32.to_le_bytes()[..], &group("Odd", &[1, 3])].concat();
            *b = block(0x202b, 1, &[&one[..], &[0; 6]].concat());
        }),
        ("bytes behind the groups", 0x202b, |b| {
            *b.last_mut().unwrap() = 1
        }),
        ("folder of nobody", 0x210c, |b| {
            let list = [&1u32.to_le_bytes()[..], &folder(9, &[1])].concat();
            *b = block(0x210c, 1, &list);
        }),
        ("folder behind its tracks", 0x210c, |b| {
            let list = [&1u32.to_le_bytes()[..], &folder(4, &[1])].concat();
            *b = block(0x210c, 1, &list);
        }),
        ("folders inside each other", 0x210c, |b| {
            let all = [folder(1, &[4]), folder(4, &[1])].concat();
            *b = block(0x210c, 1, &[&2u32.to_le_bytes()[..], &all].concat());
        }),
        ("folder of tracks further down", 0x210c, |b| {
            let list = [&1u32.to_le_bytes()[..], &folder(4, &[6])].concat();
            *b = block(0x210c, 1, &list);
        }),
        ("bytes behind the folders", 0x210c, |b| {
            *b = block(0x210c, 1, &[0; 5]);
        }),
    ]
}
#[test]
fn an_unknown_layout_keeps_its_order() {
    // The second list of markers that some sessions have is as strict.
    let second = odd_layouts().into_iter().filter(|e| e.1 == 0x2030);
    let second = second.map(|e| (e, true));
    let all = odd_layouts().into_iter().map(|e| (e, false)).chain(second);
    for ((what, kind, edit), again) in all {
        let mut blocks = tables(&[]);
        let own = kind.to_le_bytes();
        let own = blocks.iter_mut().find(|b| b[7..9] == own).unwrap();
        if again {
            let mut own = own.clone();
            edit(&mut own);
            blocks.push(block(0x271a, 1, &own));
        } else {
            edit(own);
        }
        let (song, raw) = song(&blocks);
        let (mut now, original) = song.open();
        put(&mut now, &["Wide", "Hall", "Mono"]);
        now.tracks[0].gain = 0.5;
        let out = original.rewrite(&now).unwrap();
        // The other edits go in all the same.
        let why = (kind == 0x202b).then_some(GROUPS);
        let named = ["Track order"].into_iter().chain(why);
        assert_eq!(out.missing, named.collect::<Vec<_>>(), "{what}");
        assert!(out.bytes != raw && out.bytes.len() == raw.len());
    }
}

#[test]
fn tracks_out_of_sight_have_no_number() {
    let mut blocks = tables(&[]);
    numbered(&mut blocks, [1, 0, 0, 2, 3, 4]);
    let (song, raw) = song(&blocks);
    let (mut now, original) = song.open();
    put(
        &mut now,
        &["Mono", "Keys", "Hall", "Wide", "Master Fader", "Room"],
    );
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(check::order::reordered(&raw, &out.bytes), 6);
    let numbers = check::order::tracks(&out.bytes).numbers;
    assert_eq!(numbers, [0, 1, 2, 0, 3, 4]);
    // Numbers that count in another way are left alone.
    numbered(&mut blocks, [1, 3, 2, 4, 5, 6]);
    keeps_its_order(&blocks);
}
/// Nothing is moved, and all else is saved.
fn keeps_its_order(blocks: &[Vec<u8>]) {
    let (song, raw) = song(blocks);
    let (mut now, original) = song.open();
    now.tracks[0].gain = 0.5;
    let still = original.rewrite(&now).unwrap();
    assert_eq!(still.missing, Vec::<String>::new());
    let last = now.tracks.iter().position(|t| t.name.starts_with("Master"));
    now.tracks[..last.unwrap()].reverse();
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Track order"]);
    assert!(out.bytes == still.bytes && out.bytes != raw);
}

#[test]
fn folders_that_do_not_match_the_tracks_stay() {
    // Master is in Room, but Keys lies between them.
    let (song, raw) = song(&tables(&[folder(4, &[6])]));
    let (mut now, original) = song.open();
    put(
        &mut now,
        &["Hall", "Mono", "Wide", "Room", "Master Fader", "Keys"],
    );
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Track order"]);
    assert!(out.bytes == raw);
}

#[test]
fn tracks_with_one_identifier_stay() {
    let mut order = ORDER;
    order[3].1 = 1;
    let mut blocks = tables(&[]);
    for (old, new) in tables_with(mixer::names::with(&order))
        .into_iter()
        .enumerate()
    {
        if [[0x19, 0x25], [0x07, 0x21], [0x24, 0x26]].contains(&[new[7], new[8]]) {
            blocks[old] = new;
        }
    }
    keeps_its_order(&blocks);
}

pub(super) const PORTS: &str = "Tracks that a list of MIDI inputs or outputs names cannot be \
                                removed yet in a PTX file";
pub(super) const PATHS: &str = "Tracks that own paths of the session cannot be removed yet in \
                                a PTX file";
pub(super) const MASTER: &str = "Tracks cannot be moved or removed in this PTX file, because \
                                 its VCA master does not match its groups";
/// A row with a MIDI input or output, as real sessions have it.
pub(super) fn port(output: bool, number: u32, id: &[u8; 16]) -> Vec<u8> {
    ports(
        output,
        &[(
            0x2097,
            [&[1][..], &number.to_le_bytes(), &[0; 8], id].concat(),
        )],
    )
}
/// A row with ports that have these blocks at their ends.
fn ports(output: bool, ends: &[(u16, Vec<u8>)]) -> Vec<u8> {
    // The name is at each level, with other bytes around it.
    let (out, name) = (u8::from(output), text("Port 1"));
    let one = |(kind, body): &(u16, Vec<u8>)| {
        let end = block(*kind, 1, body);
        let end = block(0x208c, 1, &[&[0; 2], &name[..], &[1], &end].concat());
        let end = [&[0], &name[..], &[out, 0, 0, 0], &end].concat();
        let end = block(0x2086, 1, &end);
        block(
            0x2006,
            1,
            &[&[0xff; 2], &name[..], &[0xff * out], &end, &[0; 4]].concat(),
        )
    };
    let all = ends.iter().flat_map(one).collect::<Vec<_>>();
    let count = (ends.len() as u32).to_le_bytes();
    block(0x2005, 1, &[&[0; 4][..], &count, &all].concat())
}
/// The list of outputs, with two others ahead of its three rows.
fn outputs(rows: &[Vec<u8>]) -> Vec<u8> {
    let ahead = [
        vec![2; 111],
        block(0x2434, 1, &[0; 9]),
        vec![1],
        block(0x2435, 1, &[0; 75]),
        vec![0xfa, 0],
    ];
    let body = [ahead.concat(), rows.concat(), vec![0, 1, 1, 1]].concat();
    block(0x2023, 1, &body)
}
pub(super) const LISTS: &str = "Tracks cannot be moved or removed in this PTX file, because \
                                its lists of MIDI inputs and outputs have an unknown layout";
pub(super) const GROUPS: &str = "Tracks cannot be moved or removed in this PTX file, because \
                                 its groups have an unknown layout";
/// Where the strip in this row starts in the table of the mixer, and where it ends.
pub(super) fn strip(mixer: &[u8], row: usize) -> (usize, usize) {
    check::blocks(mixer, (9, mixer.len()))[row].1
}
/// Two instruments, with an input that Bass is named by and rows without one.
pub(super) fn linked(table: u16) -> Vec<Vec<u8>> {
    let mut blocks = instruments(0);
    let mixer = blocks.iter_mut().find(|b| b[7..9] == [0x24, 0x26]).unwrap();
    let (a, z) = strip(mixer, 2);
    let own = check::blocks(mixer, (a, z));
    let at = own.iter().rfind(|b| b.0 == 0x2611).unwrap().1.1 + 38;
    let id = [0xb5; 16];
    mixer[at..at + 16].copy_from_slice(&id);
    let output = table == 0x2023;
    let rows = [
        ports(output, &[(0x208e, vec![3; 8]), (0x208e, vec![4; 8])]),
        port(output, 7, &[0xa4; 16]),
        port(output, 9, &id),
    ];
    if output {
        blocks.push(outputs(&rows));
        return blocks;
    }
    // There is an empty list of inputs already.
    blocks.retain(|b| b[7..9] != table.to_le_bytes());
    let none = [block(0x2005, 1, &[0; 8])];
    blocks.push(super::list(table, &[&none[..], &rows].concat()));
    blocks
}
pub(super) const HELD: &str = "Some tracks have to keep their place in this PTX file, \
                               because it may name them by their number";
/// Two instruments, where Bass has to stay in its row.
fn held_in_place() -> Vec<Vec<u8>> {
    let mut blocks = instruments(0);
    into_strips(&mut blocks, |n| match n {
        0 => super::held(2, u16::MAX),
        _ => super::held(u16::MAX, u16::MAX),
    });
    blocks
}
/// Two instruments, and this many rows of inputs that cannot be read.
pub(super) fn instruments(count: u8) -> Vec<Vec<u8>> {
    let order = [("Keys", 1), ("Mono", 2), ("Bass", 3), ("Wide", 4)];
    let midi = |name| playlist(0x1057, 0x1056, name, &[At(0, MUSICAL | ORIGIN, PLAIN)]);
    let mut blocks = tables_with(mixer::names::with(&order));
    let own = blocks.iter_mut().find(|b| b[7..9] == [0x58, 0x10]);
    *own.unwrap() = super::list(0x1058, &[midi("Keys"), midi("Bass")]);
    let rows = (1..=count).map(|n| block(0x2005, 1, &vec![n; 8 + usize::from(n)]));
    blocks.push(super::list(0x2004, &rows.collect::<Vec<_>>()));
    blocks
}
#[test]
fn instruments_have_lists_of_their_own() {
    // Rows that cannot be read could name any track.
    for (count, lost) in [(0, &[][..]), (2, &["Track order", LISTS])] {
        let (song, raw) = song(&instruments(count));
        let (mut now, original) = song.open();
        for wish in [
            ["Bass", "Mono", "Keys", "Wide"],
            ["Mono", "Keys", "Bass", "Wide"],
        ] {
            put(&mut now, &wish);
            let out = original.rewrite(&now).unwrap();
            assert_eq!(out.missing, lost);
            assert_eq!(out.bytes == raw, count > 0);
            if count == 0 {
                assert_eq!(check::order::reordered(&raw, &out.bytes), 2);
                assert!(indexed(&out.bytes) == out.bytes);
            }
        }
    }
}

#[test]
fn lists_of_ports_stay_when_instruments_move() {
    for table in [0x2004, 0x2023] {
        let (song, raw) = song(&linked(table));
        let (mut now, original) = song.open();
        put(&mut now, &["Bass", "Mono", "Keys", "Wide"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::reordered(&raw, &out.bytes), 2);
        assert!(indexed(&out.bytes) == out.bytes);
    }
    // They are sorted by number, and have no other rows and no other bytes.
    let good = port(false, 7, &[1; 16]);
    let out = port(true, 7, &[1; 16]);
    let framed = outputs(&[
        out.clone(),
        port(true, 8, &[2; 16]),
        port(true, 9, &[3; 16]),
    ]);
    let body = &framed[9..];
    let mut swapped = body.to_vec();
    let at = |kind: u16| {
        let kind = kind.to_le_bytes();
        let at = body.windows(3).position(|w| w[0] == 0 && w[1..] == kind);
        at.unwrap() + 1
    };
    swapped[at(0x2434)..][..2].copy_from_slice(&0x2435u16.to_le_bytes());
    swapped[at(0x2435)..][..2].copy_from_slice(&0x2434u16.to_le_bytes());
    let with = |at: usize| [&body[..at], &[0], &body[at..]].concat();
    let ends = [
        with(0),
        // Between the two ahead of the rows, and behind them.
        with(111 + 18),
        with(111 + 18 + 1 + 84),
        with(body.len()),
        swapped,
        outputs(std::slice::from_ref(&out))[9..].to_vec(),
        outputs(&[&out[..], &[0]].map(|b| b.to_vec()))[9..].to_vec(),
        // One that has the form of an input.
        outputs(&[out, port(false, 8, &[2; 16]), port(true, 9, &[3; 16])])[9..].to_vec(),
    ];
    let count = |n: u32, rows: &[&[u8]]| [&n.to_le_bytes()[..], &rows.concat()].concat();
    let row = |body: &[&[u8]]| count(1, &[&block(0x2005, 1, &body.concat())]);
    let own = &good[9..];
    let other = |kind: u16| {
        let mut port = own[8..].to_vec();
        let at = port.windows(2).position(|w| w == kind.to_le_bytes());
        port[at.unwrap()] ^= 1;
        port
    };
    let mut skipped = good.clone();
    skipped[0] = 0;
    let starts = [
        // Fewer rows than it says, or one that is no block.
        count(1, &[]),
        count(2, &[&good]),
        count(0, &[&good]),
        count(3, &[&good, &skipped, &port(false, 9, &[3; 16])]),
        count(1, &[&good, &[0]]),
        // The same for the ports in a row, which has no name.
        row(&[&[0, 0, 0, 0, 1, 0, 0, 0]]),
        row(&[&[0, 0, 0, 0, 0, 0, 0, 0], &own[8..]]),
        row(&[&[1, 0, 0, 0, 1, 0, 0, 0], &own[8..]]),
        row(&[own, &[0]]),
        // Other kinds of blocks on the way to an identifier.
        row(&[&own[..8], &block(0x2007, 1, &own[17..])]),
        row(&[&own[..8], &other(0x2086)]),
        row(&[&own[..8], &other(0x208c)]),
        // Something else than four zeros at the end of a port.
        row(&[&own[..own.len() - 1], &[1]]),
        row(&[&own[..8], &block(0x2006, 1, &own[17..own.len() - 4])]),
        row(&[&own[..8], &block(0x2006, 1, &[&own[17..], &[0]].concat())]),
    ];
    // A block that cannot be read ahead of a good one, and other bytes around the name.
    let spots = [0x2006, 0x2086, 0x208c].map(|kind: u16| {
        let at = good.windows(2).position(|w| w == kind.to_le_bytes());
        at.unwrap() + 2
    });
    let ahead = [0x2086, 0x208c, 0x2097].map(|kind: u16| {
        let at = good.windows(2).position(|w| w == kind.to_le_bytes());
        at.unwrap() - 7
    });
    let mut damaged = block(0x2097, 1, &[1; 29]);
    damaged[0] = 0;
    let mut levels = Vec::new();
    for (level, (spot, ahead)) in spots.into_iter().zip(ahead).enumerate() {
        let mut port = good.clone();
        port.splice(ahead..ahead, damaged.iter().copied());
        // The sizes of all blocks around it, the row included.
        for at in [2].into_iter().chain(spots[..=level].iter().map(|s| s - 6)) {
            let at = if at == 2 { 3 } else { at };
            let size = u32::from_le_bytes(port[at..at + 4].try_into().unwrap());
            let size = size + damaged.len() as u32;
            port[at..at + 4].copy_from_slice(&size.to_le_bytes());
        }
        levels.push(count(1, &[&port]));
        for at in [spot, ahead - 1] {
            let mut port = good.clone();
            port[at] ^= 1;
            levels.push(count(1, &[&port]));
        }
    }
    assert_eq!(levels.len(), 9);
    let starts = starts.into_iter().chain(levels);
    let ends = ends.into_iter().map(|b| (0x2023, b));
    let starts = starts.into_iter().map(|b| (0x2004, b));
    let bad = [
        (
            0x2004,
            vec![port(false, 9, &[1; 16]), port(false, 7, &[2; 16])],
        ),
        (0x2004, vec![good.clone(), port(false, 7, &[2; 16])]),
        (0x2004, vec![block(0x2005, 1, &[0; 9])]),
        (0x2004, vec![block(0x2005, 1, &[1; 8])]),
        (0x2004, vec![block(0x2006, 1, &[0; 8])]),
        (0x2004, vec![block(0x2005, 1, &block(0x2097, 1, &[1; 29]))]),
        (0x2004, vec![ports(false, &[(0x2097, vec![1; 30])])]),
        (0x2004, vec![ports(false, &[(0x208e, vec![1; 9])])]),
        (0x2004, vec![ports(false, &[(0x208f, vec![1; 8])])]),
    ];
    let bad = bad.map(|(table, rows)| (table, super::list(table, &rows)[9..].to_vec()));
    for (n, (table, body)) in bad.into_iter().chain(starts).chain(ends).enumerate() {
        let mut blocks = instruments(0);
        blocks.retain(|b| b[7..9] != u16::to_le_bytes(table));
        blocks.push(block(table, 1, &body));
        let (song, raw) = song(&blocks);
        let (mut now, original) = song.open();
        put(&mut now, &["Bass", "Mono", "Keys", "Wide"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order", LISTS], "case {n}");
        assert!(out.bytes == raw);
    }
}

#[test]
fn no_master_can_have_the_row_that_says_none() {
    use super::super::order::master_row;
    assert_eq!(master_row(65_534).unwrap(), [0xfe, 0xff]);
    assert!(master_row(65_535).is_err() && master_row(65_536).is_err());
}

/// What saving over an earlier save leaves, however that one is known.
fn over(song: &Song, raw: &[u8], first: &[&str], change: impl Fn(&mut Session)) -> Vec<String> {
    over_both(song, raw, first, |_| (), change)
}
pub(super) fn over_both(
    song: &Song,
    raw: &[u8],
    first: &[&str],
    prepare: impl Fn(&mut Session),
    change: impl Fn(&mut Session),
) -> Vec<String> {
    let (mut now, mut original) = song.open();
    put(&mut now, first);
    prepare(&mut now);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    let disk = out.bytes.clone();
    original.replace(out).unwrap();
    change(&mut now);
    let known = original.rewrite(&now).unwrap();
    let project = song.path.with_extension("brotools");
    let last = Before::File(&disk).into();
    let folder = song.dir.path();
    let file = super::super::save(raw, folder, false, &project, &now, last).unwrap();
    assert_eq!(known.missing, file.missing);
    assert!(known.bytes == file.bytes);
    fs::write(&song.path, raw).unwrap();
    let again = Song::new(&known.bytes);
    let mut shown = names(&again.open().0)
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    shown.truncate(first.len());
    shown.extend(known.missing);
    shown
}
#[test]
fn a_track_that_cannot_be_removed_keeps_its_place() {
    let first = ["Wide", "Hall", "Mono", "Room", "Keys", "Master Fader"];
    // Hall holds Mono, and Room holds Keys.
    for folders in [vec![], vec![folder(1, &[2]), folder(4, &[5])]] {
        let (song, raw) = song(&held(&folders));
        let first = match folders.is_empty() {
            true => first,
            false => ["Room", "Keys", "Wide", "Hall", "Mono", "Master Fader"],
        };
        for gone in &first[..5] {
            let left = over(&song, &raw, &first, |now| {
                now.tracks.retain(|t| t.name != *gone);
            });
            assert_eq!(left[..6], first);
            // A stereo track is named with its sides.
            let named = |l: &String| l.starts_with(gone) && l.ends_with(": removed track");
            assert!(left.len() > 6 && left[6..].iter().all(named));
        }
    }
    let (song, raw) = song(&held(&[]));
    // Others can still go anywhere, and it stays behind the one it followed.
    let left = over(&song, &raw, &first, |now| {
        now.tracks.retain(|t| t.name != "Mono");
        put(now, &["Keys", "Hall", "Wide", "Room", "Master Fader"]);
    });
    let new = ["Keys", "Hall", "Mono", "Wide", "Room", "Master Fader"];
    assert_eq!(left[..6], new);
    assert_eq!(left[6..], ["Mono: removed track"]);
}
#[test]
fn a_kept_track_holds_up_no_folder() {
    // Room holds Keys and Master, and Keys is removed while Room moves.
    let (song, raw) = song(&held(&[folder(4, &[5, 6])]));
    let left = over(&song, &raw, &ALL, |now| {
        now.tracks.retain(|t| t.name != "Keys");
        put(now, &["Room", "Master Fader", "Hall", "Mono", "Wide"]);
    });
    let new = ["Room", "Keys", "Master Fader", "Hall", "Mono", "Wide"];
    assert_eq!(left[..6], new);
    assert_eq!(left[6..], ["Keys: removed track"]);
}
#[test]
fn a_kept_track_holds_up_no_other() {
    // Room follows Wide, which goes ahead of Mono inside of Hall.
    let (song, raw) = song(&held(&[folder(1, &[2, 3])]));
    let left = over(&song, &raw, &ALL, |now| {
        now.tracks.retain(|t| t.name != "Room");
        put(now, &["Hall", "Wide", "Mono", "Keys", "Master Fader"]);
    });
    let new = ["Hall", "Wide", "Mono", "Room", "Keys", "Master Fader"];
    assert_eq!(left[..6], new);
    assert_eq!(left[6..], ["Room: removed track"]);
    // Room holds Keys, which is removed, and Master, which goes to the end.
    let blocks = held(&[folder(4, &[5, 6])]);
    let (song, raw) = self::song(&blocks);
    let first = ["Hall", "Room", "Keys", "Master Fader", "Mono", "Wide"];
    let left = over(&song, &raw, &first, |now| {
        now.tracks
            .retain(|t| !["Keys", "Room"].contains(&t.name.as_str()));
        put(now, &["Hall", "Mono", "Wide", "Master Fader"]);
    });
    let new = ["Hall", "Mono", "Wide", "Room", "Keys", "Master Fader"];
    assert_eq!(left[..6], new);
    assert_eq!(left[6..].len(), 2);
}

#[test]
fn an_order_that_cannot_be_saved_leaves_the_one_before() {
    let (song, raw) = song(&held_in_place());
    let first = ["Mono", "Keys", "Bass", "Wide"];
    let left = over(&song, &raw, &first, |now| {
        put(now, &["Mono", "Bass", "Keys", "Wide"]);
    });
    assert_eq!(left[..4], first);
    assert_eq!(left[4..], ["Track order", HELD]);
}

#[test]
fn a_kept_track_stays_among_its_own() {
    // Hall and Mono are removed, and Wide takes their folder to the front.
    let (song, raw) = song(&held(&[folder(1, &[2, 3])]));
    let first = ["Room", "Hall", "Mono", "Wide", "Keys", "Master Fader"];
    let left = over(&song, &raw, &first, |now| {
        now.tracks
            .retain(|t| !["Hall", "Mono"].contains(&t.name.as_str()));
        put(now, &["Wide", "Room", "Keys", "Master Fader"]);
    });
    assert_eq!(left[..6], ALL);
    let mut named = left[6..].to_vec();
    named.sort_unstable();
    assert_eq!(named, ["Hall: removed track", "Mono: removed track"]);
}
#[test]
fn a_kept_track_can_be_what_stops_an_order() {
    // Keys stays behind the track ahead of it, which would put Bass in another row.
    let (song, raw) = song(&held_in_place());
    for (first, then) in [
        (["Mono", "Keys", "Bass", "Wide"], ["Wide", "Bass", "Mono"]),
        // Without Keys this is how the file was opened, so nothing else shows it.
        (["Wide", "Keys", "Bass", "Mono"], ["Mono", "Bass", "Wide"]),
    ] {
        let left = over(&song, &raw, &first, |now| {
            now.tracks.retain(|t| t.name != "Keys");
            put(now, &then);
        });
        assert_eq!(left[..4], first);
        let mut named = left[4..].to_vec();
        named.sort_unstable();
        assert_eq!(named, ["Keys: removed track", HELD, "Track order"]);
    }
}

#[test]
fn an_order_that_goes_back_to_the_first_is_named() {
    // The only marker does not have all tracks, so no order can be saved with it.
    let mut blocks = held(&[]);
    let own = blocks.iter_mut().find(|b| b[7..9] == [0x30, 0x20]);
    fewer_in_a_marker(own.unwrap());
    let (song, raw) = song(&blocks);
    let markers = song.open().0.locations;
    assert_eq!(markers.len(), 1);
    let first = ["Wide", "Hall", "Mono", "Room", "Keys", "Master Fader"];
    let left = over_both(
        &song,
        &raw,
        &first,
        |now| now.locations.clear(),
        |now| {
            now.locations.clone_from(&markers);
            now.tracks.retain(|t| t.name != "Hall");
            put(now, &["Mono", "Wide", "Room", "Keys", "Master Fader"]);
        },
    );
    assert_eq!(left[..6], ALL);
    let back = "Track order, and what was saved of it before goes back to how it was opened";
    assert_eq!(left[6..], ["Hall: removed track", back]);
}

/// Puts more into the block of each track in the mixer, ahead of what it has.
pub(super) fn into_strips(blocks: &mut [Vec<u8>], more: impl Fn(u8) -> Vec<u8>) {
    let strips = blocks.iter_mut().find(|b| b[7..9] == [0x24, 0x26]).unwrap();
    let kids = check::blocks(strips, (9, strips.len()));
    let rows = (0..)
        .zip(kids)
        .map(|(n, (kind, (a, z)))| block(kind, strips[a - 8], &[&more(n), &strips[a..z]].concat()));
    *strips = super::list(0x2624, &rows.collect::<Vec<_>>());
}
#[test]
fn settings_that_look_like_a_list_of_tracks_are_left_alone() {
    let marks = |seed| block(0x2030, 1, &block(0x2077, 1, &each(0x2506, 6, seed)));
    let mut blocks = tables(&[]);
    into_strips(&mut blocks, |n| {
        let rows = [&6u32.to_le_bytes()[..], &each(0x2589, 6, 20 * n)].concat();
        super::seen::settings(&[layout(&rows), marks(90 + n)].concat())
    });
    let (song, raw) = song(&blocks);
    let (mut now, original) = song.open();
    put(
        &mut now,
        &["Master Fader", "Keys", "Room", "Wide", "Mono", "Hall"],
    );
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    // Compares every byte of each strip.
    assert_eq!(check::order::reordered(&raw, &out.bytes), 6);
    // In another table nobody knows if it is about tracks.
    let mut blocks = tables(&[]);
    blocks.push(block(0x7001, 1, &marks(1)));
    keeps_its_order(&blocks);
}
#[test]
fn all_tracks_are_known_by_their_own_identifier() {
    let mut blocks = tables(&[]);
    let list = blocks.iter_mut().find(|b| b[7..9] == [0x07, 0x21]).unwrap();
    let rows = check::blocks(list, (9, list.len()));
    let mut row = |n: usize| list[rows[n].1.0..rows[n].1.1].to_vec();
    let mark = |n: u8| [&[0x2a, 0, 0, 0][..], &mixer::id(n)].concat();
    // Each of the first two is the other one, and mentions the right one.
    let odd = [[row(1), mark(1)].concat(), [row(0), mark(2)].concat()];
    let rest = (2..6).map(&mut row).collect::<Vec<_>>();
    let all = odd.into_iter().chain(rest);
    let all = all.map(|r| block(0x210b, 1, &r)).collect::<Vec<_>>();
    let head = list[9..rows[0].1.0 - 9].to_vec();
    *list = block(0x2107, 1, &[head, all.concat()].concat());
    keeps_its_order(&blocks);
}
#[test]
fn entries_of_other_tables_do_not_part_the_rows() {
    let plain = document(&tables(&[]), 0xc5);
    let kind = |e: &[u8]| (e[0], u16::from_le_bytes([e[4], e[5]]));
    // The entry of another table goes between those of the first two strips.
    let (mut from, mut to) = (0, 0);
    let raw = super::index::relisted(&plain, |all| {
        from = all.iter().position(|e| kind(e) == (1, 0x7000)).unwrap();
        let other = all.remove(from);
        to = all.iter().position(|e| kind(e) == (3, 0x2624)).unwrap() + 1;
        all.insert(to, other);
    });
    assert!(raw != plain);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    put(&mut now, &["Mono", "Hall", "Master Fader"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    let back = super::index::relisted(&out.bytes, |all| {
        let other = all.remove(to);
        assert_eq!(kind(&other), (1, 0x7000));
        all.insert(from, other);
    });
    assert!(indexed(&back) == back);
}

/// Whether the mixer has a VCA master.
pub(super) fn has_master(raw: &[u8]) -> bool {
    let doc = Document::decode(raw).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let vca = super::super::mixer::Kind::Vca;
    strips.iter().any(|s| s.kind == vca)
}
/// Turns the tracks of a real session around, with folders as they are.
pub(super) fn survives_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    if check::order::tracks(raw).surface {
        let now = turned(song, audio, raw, true, None);
        let (bytes, lost) = saved(raw, audio, &project, &now);
        assert_eq!(lost, ["Track order", SURFACE]);
        assert!(bytes == raw);
        println!("control surface: no track moved, the next without its layout");
        return survives_saving(song, audio, &bare(raw));
    }
    let last = check::order::tracks(raw).held.last().copied();
    for calm in [false, true] {
        let now = turned(song, audio, raw, calm, last);
        let (bytes, lost) = saved(raw, audio, &project, &now);
        assert_eq!(lost, Vec::<String>::new());
        written(audio, raw, &bytes);
        if last.is_some() {
            let now = turned(song, audio, raw, calm, None);
            let (bytes, lost) = saved(raw, audio, &project, &now);
            assert_eq!(lost, ["Track order", HELD]);
            assert!(bytes == raw);
        }
    }
}
fn written(audio: &Path, raw: &[u8], bytes: &[u8]) {
    super::stale::is_told_only_if_it_is_there(bytes);
    let moved = check::order::reordered(raw, bytes);
    numbers::comes_right(audio, raw, bytes);
    println!("{moved} tracks moved");
    assert!(moved > 2);
    let out = tempfile::tempdir().unwrap();
    let again = out.path().join("Again.ptx");
    fs::write(&again, bytes).unwrap();
    let folder = out.path().join("New");
    convert(&again, audio, &folder).unwrap();
    check::matches(bytes, &folder, audio);
}
/// The session with the last track first. `keep` leaves instruments, and the
/// folders that have some, in their order behind all others. Tracks up to `held` stay.
pub(super) fn turned(
    song: &Path,
    audio: &Path,
    raw: &[u8],
    keep: bool,
    held: Option<usize>,
) -> Session {
    let project = song.with_extension("brotools");
    let doc = Document::decode(raw).unwrap();
    let opened = super::super::assemble(&doc, audio, true, super::super::Place::Keep(&project));
    let opened = opened.unwrap();
    let mut now = opened.session;
    now.bind_media(&project).unwrap();
    let read = check::order::tracks(raw);
    let place = |id| read.order.iter().position(|o| o == id).unwrap();
    let mut still = std::collections::BTreeSet::new();
    for id in read.instruments.iter().filter(|_| keep) {
        let mut id = Some(id);
        while let Some(own) = id {
            still.insert(place(own));
            id = read.parents.get(own);
        }
    }
    let count = read.order.len();
    let key = |at: usize| match still.contains(&at) {
        _ if held.is_some_and(|last| at <= last) => at,
        true => 3 * count + at,
        false => 2 * count - at,
    };
    // The folders around a strip, and the strip itself.
    let path = |strip: usize| {
        let mut path = vec![key(strip)];
        let mut id = &read.order[strip];
        while let Some(folder) = read.parents.get(id) {
            path.insert(0, key(place(folder)));
            id = folder;
        }
        path
    };
    let mut last = (vec![], String::new());
    let mut keys = Vec::new();
    for t in &now.tracks {
        let mut homes = opened.homes.iter();
        if let Some(home) = homes.find(|h| t.origin == Some(h.origin)) {
            last = (path(home.strip), t.name.clone());
        }
        // Sides and the inserts of a master go with their track. Others have no
        // strip, and stay at the end.
        let own = t.name.trim_start().strip_prefix(last.1.trim_start());
        let own = own.is_some_and(|o| ["", " · L", " · R", " inserts"].contains(&o));
        keys.push(match own && t.origin.is_some() {
            true => last.0.clone(),
            false => vec![usize::MAX],
        });
    }
    let tracks = std::mem::take(&mut now.tracks).into_iter().zip(keys);
    let mut tracks = tracks.collect::<Vec<_>>();
    tracks.sort_by(|a, b| a.1.cmp(&b.1));
    now.tracks = tracks.into_iter().map(|t| t.0).collect();
    now
}

/// A session where these tracks have more playlists, behind those of the others.
pub(super) fn several(more: &[(&str, u32)]) -> Vec<Vec<u8>> {
    let order = [
        ("Keys", 1),
        ("Mono", 2),
        ("Bass", 3),
        ("Wide", 4),
        ("Hall", 5),
    ];
    let midi = |name| playlist(0x1057, 0x1056, name, &[At(0, MUSICAL | ORIGIN, PLAIN)]);
    let mut blocks = tables_with(mixer::names::with_more(&order, more));
    let mut put = |kind: u16, rows: &[Vec<u8>]| {
        let own = blocks.iter_mut().find(|b| b[7..9] == kind.to_le_bytes());
        *own.unwrap() = super::list(kind, rows);
    };
    // A row for each that some track has.
    let count = |tracks: [&str; 2]| {
        let own = more.iter().filter(|m| tracks.contains(&m.0));
        own.map(|m| m.1).collect::<BTreeSet<_>>().len()
    };
    let mut notes = vec![midi("Keys"), midi("Bass")];
    notes.resize(2 + count(["Keys", "Bass"]), midi("Old notes"));
    put(0x1058, &notes);
    let mut audio = vec![track("Mono", &[0]), track("Wide", &[1, 2])];
    audio.resize(2 + count(["Mono", "Wide"]), track("Old take", &[0]));
    put(0x1015, &audio);
    blocks
}
/// Puts bytes into a strip, ahead of its first block of a kind or behind all.
fn stretched(blocks: &mut [Vec<u8>], strip: usize, ahead: Option<u16>, bytes: &[u8]) {
    let own = blocks.iter_mut().find(|b| b[7..9] == [0x24, 0x26]).unwrap();
    let span = check::blocks(own, (9, own.len()))[strip].1;
    let kids = check::blocks(own, span);
    let place = |kind| kids.iter().find(|b| b.0 == kind).unwrap().1.0 - 9;
    let at = ahead.map_or(span.1, place);
    own.splice(at..at, bytes.iter().copied());
    for at in [0, span.0 - 9] {
        let size = u32::from_le_bytes(own[at + 3..at + 7].try_into().unwrap());
        own[at + 3..at + 7].copy_from_slice(&(size + bytes.len() as u32).to_le_bytes());
    }
}
/// No track moves and none goes, and both are named.
pub(super) fn all_stay(what: &str, blocks: &[Vec<u8>]) {
    let (song, raw) = song(blocks);
    let (first, original) = song.open();
    let mut now = first.clone();
    put(&mut now, &["Wide", "Bass", "Mono", "Keys"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Track order"], "{what}");
    assert!(out.bytes == raw, "{what}");
    for name in ["Mono", "Hall"] {
        let mut now = first.clone();
        delete(&mut now, &[name]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, [format!("{name}: removed track")], "{what}");
        assert!(out.bytes == raw, "{what}");
    }
}
#[test]
fn playlists_of_nobody_keep_the_tracks() {
    let midi = playlist(
        0x1057,
        0x1056,
        "Old notes",
        &[At(0, MUSICAL | ORIGIN, PLAIN)],
    );
    for (what, kind, row) in [
        ("audio", 0x1015u16, track("Old take", &[0])),
        ("midi", 0x1058, midi),
    ] {
        let mut blocks = several(&[]);
        let own = blocks.iter_mut().find(|b| b[7..9] == kind.to_le_bytes());
        let own = own.unwrap();
        let mut rows = check::blocks(own, (9, own.len()))
            .iter()
            .map(|b| own[b.1.0 - 9..b.1.1].to_vec())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2);
        rows.push(row);
        *own = super::list(kind, &rows);
        all_stay(what, &blocks);
    }
}
#[test]
fn strips_with_more_in_them_keep_the_tracks() {
    // The rows once more, with a block between them and the next known one.
    let twice = |row: u8, end: &[u8]| {
        let rows = [&[row, 0, 0, 0, 1, 0, row, 0, 0, 0][..], end].concat();
        [block(0x1234, 1, &[1]), rows].concat()
    };
    for (what, strip, ahead, bytes) in [
        ("end of an instrument", 0, None, vec![0]),
        (
            "block behind an instrument",
            0,
            None,
            block(0x1234, 1, &[0]),
        ),
        ("rows of an instrument", 0, Some(0x2010), twice(0, &[1])),
        (
            "block behind an audio track",
            1,
            None,
            block(0x1234, 1, &[0]),
        ),
        (
            "rows of an audio track",
            1,
            Some(0x200b),
            twice(0, &[0xff; 2]),
        ),
    ] {
        let mut blocks = several(&[]);
        stretched(&mut blocks, strip, ahead, &bytes);
        all_stay(what, &blocks);
    }
}
#[test]
fn a_track_can_have_very_many_playlists() {
    let more = (2..102).map(|n| ("Keys", n)).collect::<Vec<_>>();
    let (song, raw) = song(&several(&more));
    let (first, original) = song.open();
    let mut now = first.clone();
    put(&mut now, &["Bass", "Wide", "Hall", "Keys", "Mono"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(check::order::reordered(&raw, &out.bytes), 5);
    let mut now = first.clone();
    delete(&mut now, &["Bass", "Mono"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Mono", "Bass"]);
}
#[test]
fn strips_know_all_playlists_of_their_track() {
    for more in [[("Keys", 2), ("Mono", 2)], [("Bass", 2), ("Wide", 2)]] {
        let (song, raw) = song(&several(&more));
        let (mut now, original) = song.open();
        let find = |name: &str| now.tracks.iter().position(|t| t.name == name).unwrap();
        let (main, alt) = (find(more[0].0), find("Old notes"));
        let other = find(if more[0].0 == "Keys" { "Bass" } else { "Keys" });
        assert_eq!(original.instrument_choices(&now, main).unwrap(), [alt]);
        assert_eq!(original.instrument_choices(&now, alt).unwrap(), [main]);
        let mut duplicate = now.clone();
        duplicate.tracks[other].origin = duplicate.tracks[alt].origin;
        assert!(
            original
                .instrument_choices(&duplicate, main)
                .unwrap()
                .is_empty()
        );
        assert!(original.switch_instrument(&mut now, other, alt).is_err());
        let events = &mut now.tracks[alt].midi.as_mut().unwrap().events;
        for event in std::sync::Arc::make_mut(events) {
            if matches!(event.status >> 4, 8 | 9) {
                event.data[0] ^= 1;
            }
        }
        let before = now.clone();
        let keys = |t: &brotools_engine::Track| {
            t.midi
                .as_ref()
                .unwrap()
                .events
                .iter()
                .filter(|e| e.status >> 4 == 9)
                .map(|e| e.data[0])
                .collect::<Vec<_>>()
        };
        assert_ne!(keys(&before.tracks[alt]), keys(&before.tracks[main]));
        original.switch_instrument(&mut now, main, alt).unwrap();
        assert_eq!(keys(&now.tracks[main]), keys(&before.tracks[alt]));
        assert!(now.tracks[alt].mute);
        original.switch_instrument(&mut now, alt, main).unwrap();
        assert_eq!(now, before);

        // The alternate has a different performance. Its two windows
        // include a muted section and hidden notes beyond the cut.
        for i in [main, alt] {
            now.show_note_clips(i, true).unwrap();
        }
        now.settle(None).unwrap();
        let visible = now.clone();
        let cut = &now.tracks[alt].clips[0];
        now.split(alt, 0, cut.start + cut.frames / 2).unwrap();
        now.settle(Some(&visible)).unwrap();
        now.tracks[alt].clips[0].props.name = Some("Edited take".into());
        now.tracks[alt].clips[1].muted = true;
        now.mark_clips();
        let edited = now.clone();
        assert_eq!(original.instrument_choices(&now, main).unwrap(), [alt]);
        for case in 0..5 {
            let mut refused = now.clone();
            let row = &mut refused.tracks[alt];
            match case {
                0 => row.clips[1].props.lock.edit = true,
                1 => row.clips[0].props.lock.time = true,
                2 => row.props.note_clips = false,
                3 => row.props.notes_end = Some(1),
                _ => row.clips[0].props.groups.push(brotools_engine::ClipGroup {
                    id: 1,
                    start: 0,
                    frames: 1,
                    cut_from: None,
                    name: "held".into(),
                    pass: None,
                }),
            }
            let prior = refused.clone();
            assert!(
                original
                    .instrument_choices(&refused, main)
                    .unwrap()
                    .is_empty()
            );
            assert!(original.switch_instrument(&mut refused, main, alt).is_err());
            assert_eq!(refused, prior);
        }
        original.switch_instrument(&mut now, main, alt).unwrap();
        now.settle(Some(&edited)).unwrap();
        let switched = now.clone();
        let windows = |d: &Session, i: usize| {
            let score = brotools_engine::midi::Score::compile(d).unwrap();
            d.tracks[i]
                .clips
                .iter()
                .map(|c| {
                    let notes = c.note_window(&score).unwrap();
                    let events = notes
                        .window_events()
                        .collect::<brotools_engine::Result<Vec<_>>>()
                        .unwrap();
                    (
                        c.title(),
                        c.muted,
                        c.start,
                        c.offset,
                        c.frames,
                        notes.window_ticks(),
                        events,
                    )
                })
                .collect::<Vec<_>>()
        };
        let metadata = |t: &Track| {
            t.midi
                .as_ref()
                .unwrap()
                .events
                .iter()
                .filter(|e| e.meta.is_some() && e.meta != Some(47))
                .cloned()
                .collect::<Vec<_>>()
        };
        for (to, from) in [(main, alt), (alt, main)] {
            assert_eq!(windows(&now, to), windows(&edited, from));
            assert_eq!(keys(&now.tracks[to]), keys(&edited.tracks[from]));
            assert_eq!(metadata(&now.tracks[to]), metadata(&edited.tracks[to]));
            assert_eq!(now.tracks[to].mute, edited.tracks[to].mute);
            assert_eq!(now.tracks[to].origin, edited.tracks[to].origin);
            assert_eq!(now.tracks[to].name, edited.tracks[to].name);
        }
        let mut history = brotools_engine::History::default();
        history.record(edited.clone());
        assert!(history.undo(&mut now));
        assert_eq!(now, edited);
        assert!(history.redo(&mut now));
        assert_eq!(now, switched);
        let native = song.dir.path().join("Switched.brotools");
        now.save_new(&native).unwrap();
        let loaded = Session::load(&native).unwrap();
        loaded.prepare(&native).unwrap();
        for i in [main, alt] {
            assert_eq!(windows(&loaded, i), windows(&switched, i));
        }
        original.switch_instrument(&mut now, alt, main).unwrap();
        now.settle(Some(&switched)).unwrap();
        let mut restored = edited.clone();
        restored.settle_note_clips(None).unwrap();
        assert_eq!(now, restored);
        assert_eq!(fs::read(&song.path).unwrap(), raw);
        let (mut now, original) = song.open();
        put(&mut now, &["Bass", "Wide", "Hall", "Keys", "Mono"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::reordered(&raw, &out.bytes), 5);
        assert!(out.reopened == now);
    }
}
/// Every way that a strip can say something else, by where in the document.
pub(super) fn odd_strips(raw: &[u8]) -> Vec<(String, Vec<u8>)> {
    let tracks = check::order::tracks(raw);
    let mut out = Vec::new();
    let mut add = |what: String, at: usize| {
        let mut plain = super::super::container::unmask(raw);
        plain[at] ^= 0x40;
        out.push((what, super::super::container::unmask(&plain)));
    };
    for (n, id) in tracks.order.iter().enumerate() {
        let spots = &tracks.spots[id];
        for (i, at) in spots.iter().enumerate() {
            // A place or the only other playlist can be put right.
            if (1..4).contains(&i) {
                add(format!("number {i} of {n}"), *at);
            }
        }
        let &[_, own, end, mine, ..] = &spots[..] else {
            continue;
        };
        add(format!("count of {n}"), own + 4);
        add(format!("behind the rows of {n}"), mine + 4);
        if tracks.instruments.contains(id) {
            add(format!("ahead of the row of {n}"), own - 1);
            // One byte less in the block ahead, so there is one more behind it.
            add(format!("size of the end of {n}"), end - 199 - 20 - 6);
        } else {
            add(format!("flag of {n}"), end + 4);
            add(format!("value of {n}"), end - 4);
            add(format!("ahead of the value of {n}"), end - 5);
        }
    }
    out
}
#[test]
fn odd_numbers_in_strips_keep_the_order() {
    let blocks = several(&[("Keys", 2), ("Wide", 2)]);
    let raw = document(&blocks, 0xc5);
    let all = odd_strips(&raw);
    assert_eq!(all.len(), 4 * 3 + 2 * 4 + 2 * 5);
    for (what, raw) in all {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        put(&mut now, &["Mono", "Keys"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order"], "{what}");
        assert!(out.bytes == raw, "{what}");
        put(&mut now, &["Keys", "Mono", "Bass", "Wide", "Hall"]);
        delete(&mut now, &["Hall"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Hall: removed track"], "{what}");
        assert!(out.bytes == raw, "{what}");
    }
}
#[test]
fn three_tracks_of_a_kind_can_take_turns() {
    let order = [
        ("Mono", 1),
        ("Wide", 2),
        ("Solo", 3),
        ("Hall", 4),
        ("Keys", 5),
    ];
    let mut blocks = tables_with(mixer::names::with(&order));
    let audio = [("Mono", &[0][..]), ("Wide", &[1, 2]), ("Solo", &[0])];
    let own = blocks.iter_mut().find(|b| b[7..9] == [0x15, 0x10]);
    *own.unwrap() = super::list(0x1015, &audio.map(|(name, lists)| track(name, lists)));
    let (song, raw) = song(&blocks);
    for wish in [["Wide", "Solo", "Mono"], ["Solo", "Mono", "Wide"]] {
        let (mut now, original) = song.open();
        put(&mut now, &wish);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::reordered(&raw, &out.bytes), 3);
    }
}
#[test]
fn a_playlist_belongs_to_one_track() {
    // Two tracks want the same one, or one wants that of a track.
    for more in [[("Mono", 2), ("Wide", 2)], [("Mono", 1), ("Hall", 0)]] {
        let (song, raw) = song(&several(&more));
        let (mut now, original) = song.open();
        put(&mut now, &["Mono", "Keys"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order"], "{more:?}");
        assert!(out.bytes == raw);
    }
}
