//! Tracks in another order.
use super::index::{Song, tables_with};
use super::*;
use brotools_engine::Track;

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
fn folder(n: u8, inside: &[u8]) -> Vec<u8> {
    let mut out = entry(n);
    out.extend((inside.len() as u32).to_le_bytes());
    inside.iter().for_each(|n| out.extend(entry(*n)));
    out
}
fn group(name: &str, tracks: &[u16]) -> Vec<u8> {
    let mut body = text(name);
    body.extend([1, 2, 0, 0, 0, 0, 0]);
    body.extend((tracks.len() as u32).to_le_bytes());
    tracks.iter().for_each(|t| body.extend(t.to_le_bytes()));
    body.extend([0xfe; 12]);
    block(0x202a, 1, &body)
}
/// One block for each track, each with another size and value.
fn each(kind: u16, count: usize, seed: u8) -> Vec<u8> {
    let row = |n: usize| block(kind, 1, &vec![seed + n as u8; 4 + n]);
    (0..count).map(row).collect::<Vec<_>>().concat()
}
/// A session with everything that knows the order of its tracks. Hall and Room
/// are folders here if the list says so.
fn tables(folders: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut blocks = tables_with(mixer::names::with(&ORDER));
    let count = ORDER.len();
    let groups = [group("All", &[0, 1, 2, 3, 4, 5]), group("Two", &[1, 4])];
    let half = [&2u32.to_le_bytes()[..], &groups.concat()].concat();
    blocks.push(block(0x202b, 1, &[&half[..], &half, &[0, 0]].concat()));
    let rows = [&6u32.to_le_bytes()[..], &each(0x2589, count, 60)].concat();
    let window = block(0x258b, 1, &block(0x258a, 1, &rows));
    blocks.push(block(0x2587, 1, &window));
    let list = [&(folders.len() as u32).to_le_bytes()[..], &folders.concat()].concat();
    blocks.push(block(0x210c, 1, &list));
    let markers = blocks.iter_mut().find(|b| b[7..9] == [0x30, 0x20]).unwrap();
    let mut rows = Vec::new();
    for (n, span) in (1..).zip(check::blocks(markers, (9, markers.len()))) {
        let row = [&markers[span.1.0..span.1.1], &each(0x2506, count, 9 * n)].concat();
        rows.push(block(0x2077, 14, &row));
    }
    *markers = super::list(0x2030, &rows);
    blocks
}
/// Gives the tracks these numbers in all three lists.
fn numbered(blocks: &mut [Vec<u8>], numbers: [u8; 6]) {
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
fn indexed(raw: &[u8]) -> Vec<u8> {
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
fn put(session: &mut Session, names: &[&str]) {
    let place = |t: &Track| {
        let name = t.name.trim_end_matches(" inserts");
        names.iter().position(|n| *n == name)
    };
    session
        .tracks
        .sort_by_key(|t| place(t).unwrap_or(usize::MAX));
}
fn names(session: &Session) -> Vec<&str> {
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
fn an_unknown_layout_keeps_its_order() {
    type Edit = (&'static str, u16, fn(&mut Vec<u8>));
    let cases: [Edit; 11] = [
        ("number of a track", 0x2519, |b| *b.last_mut().unwrap() = 1),
        ("list of all tracks", 0x2107, |b| {
            *b = block(0x2107, 1, &[0; 12]);
        }),
        ("fewer in a layout", 0x2587, |b| {
            let rows = [&5u32.to_le_bytes()[..], &each(0x2589, 5, 60)].concat();
            *b = block(0x2587, 1, &block(0x258a, 1, &rows));
        }),
        ("fewer in a marker", 0x2030, |b| {
            let end = b.len();
            let kids = check::blocks(b, (9, end));
            let row = b[kids[0].1.0..kids[0].1.1].to_vec();
            let keep = check::blocks(&row, (0, row.len()))[0].1.0 - 9;
            let row = [&row[..keep], &each(0x2506, 3, 1)].concat();
            *b = super::list(0x2030, &[block(0x2077, 14, &row)]);
        }),
        ("group without a track", 0x202b, |b| {
            *b = block(0x202b, 1, &group("Odd", &[0, 6]));
        }),
        ("group out of order", 0x202b, |b| {
            *b = block(0x202b, 1, &group("Odd", &[3, 1]));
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
    ];
    for (what, kind, edit) in cases {
        let mut blocks = tables(&[]);
        let own = kind.to_le_bytes();
        edit(blocks.iter_mut().find(|b| b[7..9] == own).unwrap());
        let (song, raw) = song(&blocks);
        let (mut now, original) = song.open();
        put(&mut now, &["Wide", "Hall", "Mono"]);
        now.tracks[0].gain = 0.5;
        let out = original.rewrite(&now).unwrap();
        // The other edits go in all the same.
        assert_eq!(out.missing, ["Track order"], "{what}");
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

#[test]
fn instruments_have_lists_of_their_own() {
    let order = [("Keys", 1), ("Mono", 2), ("Bass", 3), ("Wide", 4)];
    let inputs = |count: u8| {
        let rows = (1..=count).map(|n| block(0x2005, 1, &vec![n; 8 + usize::from(n)]));
        super::list(0x2004, &rows.collect::<Vec<_>>())
    };
    let midi = |name| playlist(0x1057, 0x1056, name, &[At(0, MUSICAL | ORIGIN, PLAIN)]);
    let with = |count: u8| {
        let mut blocks = tables_with(mixer::names::with(&order));
        let own = blocks.iter_mut().find(|b| b[7..9] == [0x58, 0x10]);
        *own.unwrap() = super::list(0x1058, &[midi("Keys"), midi("Bass")]);
        blocks.push(inputs(count));
        blocks
    };
    for (count, lost) in [(2, vec![]), (3, vec!["Track order".to_string()])] {
        let (song, raw) = song(&with(count));
        let (mut now, original) = song.open();
        put(&mut now, &["Bass", "Mono", "Keys", "Wide"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, lost);
        assert_eq!(out.bytes == raw, count == 3);
        if count == 2 {
            assert_eq!(check::order::reordered(&raw, &out.bytes), 2);
            assert!(indexed(&out.bytes) == out.bytes);
        }
        // Their own order has not changed here, so the list does not matter.
        put(&mut now, &["Mono", "Keys", "Bass", "Wide"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::reordered(&raw, &out.bytes), 2);
    }
}

/// Turns the tracks of a real session around, with folders as they are.
pub(super) fn survives_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let read = check::order::tracks(raw);
    // One row too many says nothing about which instrument has which.
    let clear = read.inputs.0 == read.inputs.1;
    let (bytes, lost) = saved(raw, audio, &project, &turned(song, audio, raw, false));
    if clear {
        assert_eq!(lost, Vec::<String>::new());
        written(audio, raw, &bytes);
        return;
    }
    assert_eq!(lost, ["Track order"]);
    assert!(bytes == raw);
    println!("instruments stay, as their inputs are not clear");
    let (bytes, lost) = saved(raw, audio, &project, &turned(song, audio, raw, true));
    assert_eq!(lost, Vec::<String>::new());
    written(audio, raw, &bytes);
}
fn written(audio: &Path, raw: &[u8], bytes: &[u8]) {
    let moved = check::order::reordered(raw, bytes);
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
/// folders that have some, in their order behind all others.
fn turned(song: &Path, audio: &Path, raw: &[u8], keep: bool) -> Session {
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
        true => count + at,
        false => count - at,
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
