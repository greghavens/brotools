//! What keeps the tracks of a file because it could name them.
use super::super::tree;
use super::{
    block, check, document,
    index::Song,
    order::{PATHS, into_strips, put, tables},
    remove::delete,
};

/// One chunk of a plug-in with this name and data.
fn chunk(name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut head = u32::to_be_bytes(56 + data.len() as u32).to_vec();
    head.extend([0xff; 4]);
    head.extend(b"DigiTestTeStelck");
    head.extend(name);
    head.resize(56, 0);
    [&head, data].concat()
}
fn framed(chunks: &[u8]) -> Vec<u8> {
    let size = (chunks.len() as u32).to_le_bytes();
    [&[1, 0, 0, 0][..], &size, chunks, &[0; 4]].concat()
}
/// Settings of a plug-in in the form that files have, with this data.
pub(super) fn settings(data: &[u8]) -> Vec<u8> {
    let first = chunk(b"Complete Controls State", data);
    block(0x1038, 1, &framed(&[first, chunk(b"", &[7; 5])].concat()))
}

pub(super) const SURFACE: &str = "Tracks cannot be moved or removed in this Pro Tools file, because its \
                       layout for a control surface has places of tracks";
const OTHER: &str = "Tracks cannot be moved or removed in this Pro Tools file, because windows \
                     or plug-ins in it have an unknown layout";

/// A real session with its layout for a control surface as empty as that of others.
pub(super) fn bare(raw: &[u8]) -> Vec<u8> {
    let mut tree = tree::Document::read(raw).unwrap();
    let list = tree.table(0x2302).unwrap();
    for part in &mut list.parts {
        if let tree::Part::Node(one) = part {
            one.parts = vec![tree::Part::Bytes(vec![0; 23])];
        }
    }
    let out = tree.write().unwrap();
    assert!(!check::order::tracks(&out).surface && check::indexed(&out).is_ok());
    out
}
const UNKNOWN_PATHS: &str = "Tracks cannot be moved or removed in this Pro Tools file, because \
                             its paths have an unknown layout";
/// Paths that belong to the track with this identifier.
pub(super) fn paths(id: &[u8], change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut owner = [&[0, 0, 0, 0, 0x2a, 0, 0, 0][..], id, &[4, 0, 0, 0], b"Many"].concat();
    change(&mut owner);
    let path = [&[0; 7][..], &block(0x1059, 1, &owner)].concat();
    block(0x1022, 1, &block(0x1021, 1, &path))
}
#[test]
fn a_track_that_owns_paths_stays() {
    let plain = document(&tables(&[]), 0xc5);
    let room = check::order::tracks(&plain).order[3];
    let raw = document(&with(paths(&room, |_| ())), 0xc5);
    let song = Song::new(&raw);
    let (first, original) = song.open();
    for (gone, left) in [("Room", true), ("Mono", false)] {
        let mut now = first.clone();
        delete(&mut now, &[gone]);
        let out = original.rewrite(&now).unwrap();
        let named = [format!("{gone}: removed track"), PATHS.into()];
        assert_eq!(out.missing, if left { &named[..] } else { &[] });
        assert_eq!(out.bytes == raw, left);
    }
    // Its place is not named, so it can move.
    let mut now = first.clone();
    let order = ["Room", "Mono", "Hall", "Wide", "Keys", "Master Fader"];
    put(&mut now, &order);
    assert_eq!(
        original.rewrite(&now).unwrap().missing,
        Vec::<String>::new()
    );
    // Anywhere else, alone or next to one in the right place, it is unknown.
    let own = paths(&room, |_| ());
    let owner = own[9 + 9 + 7..].to_vec();
    let path = |body: &[u8]| block(0x1021, 1, &[&[0; 7][..], body].concat());
    let deep = path(&block(0x1021, 1, &owner));
    let table = |rows: &[Vec<u8>]| block(0x1022, 1, &rows.concat());
    let misplaced = [
        table(std::slice::from_ref(&owner)),
        table(std::slice::from_ref(&deep)),
        table(&[path(&owner), owner.clone()]),
        table(&[path(&owner), deep]),
        owner.clone(),
        block(0x2597, 1, &owner),
    ];
    for (n, odd) in misplaced.into_iter().enumerate() {
        tried(&with(odd), Some(UNKNOWN_PATHS), &format!("place {n}"));
    }
    // Nor is it lost where blocks are not read any more.
    let within = |count: usize, own: &[u8]| {
        let wrap = |b: Vec<u8>, _| block(0x2597, 1, &b);
        (0..count).fold(own.to_vec(), wrap)
    };
    for count in 22..=27 {
        let odd = with(within(count, &owner));
        tried(&odd, Some(UNKNOWN_PATHS), &format!("{count} deep"));
    }
    // The deepest block that is read can have anything but blocks.
    tried(&with(within(25, &[0x5a; 40])), None, "nothing deep");
    let odd: [fn(&mut Vec<u8>); 4] = [
        |b| b[0] = 1,
        |b| b[4] = 0x2b,
        |b| b.push(0),
        |b| b.truncate(14),
    ];
    for (n, odd) in odd.into_iter().enumerate() {
        tried(
            &with(paths(&room, odd)),
            Some(UNKNOWN_PATHS),
            &n.to_string(),
        );
    }
}

/// Tries to delete a track, and to move one, in a file with these blocks.
fn tried(blocks: &[Vec<u8>], why: Option<&str>, case: &str) {
    let raw = document(blocks, 0xc5);
    let song = Song::new(&raw);
    for (what, gone) in [("Room: removed track", true), ("Track order", false)] {
        let (mut now, original) = song.open();
        if gone {
            delete(&mut now, &["Room"]);
        } else {
            let order = ["Mono", "Hall", "Wide", "Room", "Keys", "Master Fader"];
            put(&mut now, &order);
        }
        let out = original.rewrite(&now).unwrap();
        let expected = why.map(|why| vec![what.to_owned(), why.to_owned()]);
        assert_eq!(out.missing, expected.unwrap_or_default(), "{case}, {what}");
        assert_eq!(out.bytes == raw, why.is_some(), "{case}, {what}");
    }
}
/// The document with one more block at its top.
fn with(more: Vec<u8>) -> Vec<Vec<u8>> {
    let mut blocks = tables(&[]);
    blocks.push(more);
    blocks
}

#[test]
fn windows_have_one_of_two_numbers_in_places_that_are_known() {
    let window = |number: u8| {
        let mut body = [0; 41];
        body[13] = number;
        block(0x2056, 1, &body)
    };
    let nested = |kinds: &[u16], inner: Vec<u8>| {
        let kinds = kinds.iter().rev();
        kinds.fold(inner, |inner, kind| block(*kind, 1, &inner))
    };
    for number in [2, 4] {
        tried(&with(window(number)), None, "top");
        let copy = nested(&[0x2597, 0x2588], window(number));
        tried(&with(copy), None, "copy");
    }
    for number in [0, 1, 3, 5] {
        tried(&with(window(number)), Some(OTHER), "number");
    }
    let mut wide = [0; 41];
    (wide[13], wide[15]) = (4, 1);
    tried(&with(block(0x2056, 1, &wide)), Some(OTHER), "wide number");
    for size in [40, 42] {
        let mut body = vec![0; size];
        body[13] = 4;
        tried(&with(block(0x2056, 1, &body)), Some(OTHER), "size");
    }
    for place in [&[0x2597][..], &[0x2588], &[0x2597, 0x2588, 0x2588]] {
        tried(&with(nested(place, window(4))), Some(OTHER), "place");
    }
}

#[test]
fn a_layout_for_a_control_surface_keeps_the_tracks() {
    let full = |size: usize| block(0x2301, 1, &vec![0x20; size]);
    let list = |count: u32, rest: &[u8]| block(0x2302, 1, &[&count.to_le_bytes(), rest].concat());
    tried(&with(list(0, &[])), None, "none");
    tried(&with(list(1, &full(23))), None, "empty");
    for size in [22, 24, 9000] {
        tried(&with(list(1, &full(size))), Some(SURFACE), "tracks");
    }
    let odd = [
        list(0, &full(23)),
        list(1, &[]),
        list(2, &[full(23), full(23)].concat()),
        list(1, &[full(23), vec![0]].concat()),
        list(1, &block(0x2303, 1, &[0; 23])),
        list(1, &[&[3, 0, 0, 0][..], &full(23)].concat()),
        list(1, &[&[0][..], &full(23)].concat()),
    ];
    for (n, odd) in odd.into_iter().enumerate() {
        tried(&with(odd), Some(OTHER), &n.to_string());
    }
}

#[test]
fn settings_of_plug_ins_are_chunks_to_the_last_byte() {
    let put = |body: &[u8], why, case: &str| {
        let mut blocks = tables(&[]);
        let one = block(0x1038, 1, body);
        into_strips(&mut blocks, |n| if n == 4 { one.clone() } else { vec![] });
        tried(&blocks, why, case);
    };
    let good = framed(&chunk(b"", &[9; 12]));
    put(&good, None, "good");
    let instance = |number: u8| {
        let data = [&b"abl_Instance ID\0\0\0\0\0\0"[..], &[number]].concat();
        framed(&chunk(b"Complete Controls State", &data))
    };
    put(&instance(0), None, "instance");
    put(&instance(3), Some(OTHER), "other instance");
    let cut = [&[0; 3][..], b"l_Instance ID\0\0\0\0\0"].concat();
    put(&framed(&chunk(b"", &cut)), Some(OTHER), "cut instance");
    let changed = |at: usize| {
        let mut body = good.clone();
        body[at] ^= 1;
        body
    };
    // The first number, the sizes, the text and its end, and the last zeros.
    for at in [0, 3, 4, 11, 8 + 24, 8 + 40, 8 + 55, good.len() - 1] {
        put(&changed(at), Some(OTHER), &at.to_string());
    }
    put(&framed(&[]), Some(OTHER), "no chunk");
    put(&framed(&chunk(b"", &[])[..55]), Some(OTHER), "half a head");
    let small = [&[0, 0, 0, 55][..], &[0; 51]].concat();
    put(&framed(&small), Some(OTHER), "small chunk");
    put(&framed(&[0; 60]), Some(OTHER), "chunk without a size");
    put(&good[..9], Some(OTHER), "cut");
    put(&[], Some(OTHER), "empty");
}
