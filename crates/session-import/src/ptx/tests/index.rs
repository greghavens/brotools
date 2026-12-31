//! The table that says where every block starts.
use super::super::{
    container::{Container, unmask},
    index, tree,
};
use super::*;
use crate::{Choices, Original, open};
use brotools_engine::GainPoint;
use std::{ops::Range, path::PathBuf};

const POINTER: std::ops::Range<usize> = 27..31;
const RENAMED: &str = "Something longer";

pub(super) struct Song {
    pub dir: tempfile::TempDir,
    pub path: PathBuf,
}
impl Song {
    pub fn new(raw: &[u8]) -> Self {
        Self::new_with(raw, |_| ())
    }
    /// The same with more recordings.
    pub fn new_with(raw: &[u8], more: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("Audio Files");
        fs::create_dir(&files).unwrap();
        wav(&files.join("Mono.wav"), 1, 96_000);
        wav(&files.join("Wide.wav"), 2, 48_000);
        more(&files);
        let path = dir.path().join("Song.ptx");
        fs::write(&path, raw).unwrap();
        Self { dir, path }
    }
    pub fn open(&self) -> (Session, Original) {
        let opened = open(&self.path, &Choices::default()).unwrap();
        (opened.session, opened.original.unwrap())
    }
}
/// Where the index of a plain document begins and ends.
fn table(plain: &[u8]) -> Range<usize> {
    let start = u32::from_le_bytes(plain[POINTER].try_into().unwrap()) as usize;
    start + 9..plain.len()
}
/// What the first versions wrote: the index and its place as they were opened.
fn stale(saved: &[u8], opened: &[u8]) -> Vec<u8> {
    let (mut new, old) = (unmask(saved), unmask(opened));
    let (to, from) = (table(&new), table(&old));
    assert_eq!(to.len(), from.len());
    new[to].copy_from_slice(&old[from]);
    new[POINTER].copy_from_slice(&old[POINTER]);
    unmask(&new)
}
/// The document with other bytes in its index.
fn altered(raw: &[u8], change: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut plain = unmask(raw);
    let table = table(&plain);
    change(&mut plain[table]);
    unmask(&plain)
}
fn refused(raw: &[u8]) -> String {
    let error = tree::Document::read(raw).unwrap().write().err();
    error.expect("a document with a wrong index").to_string()
}

/// The generated session with everything that saves can change.
fn session() -> Vec<u8> {
    session_with(mixer::names::four())
}
fn session_with(mixer: Vec<Vec<u8>>) -> Vec<u8> {
    document(&tables_with(mixer), 0xc5)
}
/// What newer sessions have behind the rows for tracks of a marker.
pub(super) const END: [u8; 47] = {
    let mut end = [0; 47];
    (end[21], end[22]) = (0xff, 0xff);
    let mut at = 39;
    while at < 47 {
        end[at] = 0xff;
        at += 1;
    }
    end
};
/// The rest of a marker as real ones have it, with a byte for each track.
fn marked(own: &[u8], count: usize, seed: u8) -> Vec<u8> {
    let number = (count as u32).to_le_bytes();
    let name = 10 + u32::from_le_bytes(own[6..10].try_into().unwrap()) as usize;
    let place = &own[name..name + 8];
    let heights = (0..count)
        .map(|n| seed.wrapping_add(n as u8))
        .collect::<Vec<_>>();
    let two = 2f64.to_le_bytes();
    let ahead = [&own[..name], place, place, &(-1f64).to_le_bytes(), &[0; 22]].concat();
    let ahead = [&ahead[..], &two, &two, &[0xff; 4]].concat();
    // Every other one has the eight bytes more that newer sessions have.
    let long = (seed / 40).is_multiple_of(2);
    let more = if long {
        &[0x88, 0xd1, 0xe5, 0x7c, 0xf2, 0x75, 3, 0x41][..]
    } else {
        &[]
    };
    let first = [if long { 9 } else { 1 }];
    // Real ones have a number below zero or past the last track there.
    let signed = if long { -2 } else { 19.max(count as i16) };
    let signed = signed.to_le_bytes();
    let fixed = [&[0xff; 4][..], &[0; 12], &[0xff; 4], &[0; 12], &signed].concat();
    [
        &ahead[..],
        &number,
        &heights,
        &first,
        &[0; 16],
        more,
        &fixed,
        &number,
    ]
    .concat()
}
/// How far the second number of tracks is behind the bytes for them.
pub(super) fn to_second(first: u8) -> usize {
    match first {
        1 => 51,
        9 => 59,
        _ => panic!("no marker of a real session starts like that"),
    }
}
pub(super) fn tables_with(mixer: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut blocks = recordings::blocks(0);
    blocks.pop();
    let strips = mixer.iter().find(|b| b[7..9] == [0x24, 0x26]);
    let count = strips.map_or(0, |b| check::blocks(b, (9, b.len())).len());
    let full = |(n, own): (u8, Vec<u8>)| {
        let rows = order::each(0x2506, count, 9 * n);
        block(
            0x2077,
            14,
            &[marked(&own[9..], count, 40 * n), rows, END.to_vec()].concat(),
        )
    };
    let markers = (1..).zip(save::some_markers()).map(full);
    blocks.push(list(0x2030, &markers.collect::<Vec<_>>()));
    blocks.extend(mixer);
    blocks
}
fn mono(session: &mut Session) -> &mut brotools_engine::Track {
    let mut tracks = session.tracks.iter_mut();
    tracks
        .find(|t| ["Mono", RENAMED].contains(&t.name.as_str()))
        .unwrap()
}

/// One edit of each kind that changes sizes in the document.
type Edit = (&'static str, fn(&Path, &mut Session));
const EDITS: [Edit; 5] = [
    ("Cut clip", |_, s| {
        let clips = &mut mono(s).clips;
        let last = clips.last_mut().unwrap();
        let mut rest = last.clone();
        last.frames = 4_000;
        (rest.start, rest.offset) = (rest.start + 4_000, rest.offset + 4_000);
        rest.frames -= 4_000;
        clips.push(rest);
    }),
    ("Marker", |_, s| {
        let mut new = s.locations[0].clone();
        (new.number, new.start) = (40, 12_345);
        new.name = "A new place".into();
        s.locations.push(new);
    }),
    ("New name", |_, s| mono(s).name = RENAMED.into()),
    ("Automation", |_, s| {
        let point = |(frame, gain)| GainPoint {
            frame,
            gain,
            step: false,
        };
        let line = [(0, 1.), (24_000, 0.5), (48_000, 1.)].map(point);
        mono(s).gain_points = line.to_vec().into();
    }),
    ("New recording", |home, s| {
        wav(&home.join("Audio Files/Take.wav"), 1, 9_000);
        let clips = &mut mono(s).clips;
        let mut new = clips[0].clone();
        new.media = "Audio Files/Take.wav".into();
        new.sha256 = brotools_engine::file_sha256(&home.join(&new.media)).ok();
        new.fades = None;
        (new.start, new.offset, new.frames) = (0x20_0000, 0, 9_000);
        clips.push(new);
    }),
];

#[test]
fn every_kind_of_edit_leaves_an_index_that_leads_to_its_blocks() {
    let raw = session();
    for (what, edit) in EDITS {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        edit(song.dir.path(), &mut now);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new(), "{what}");
        assert_ne!(out.bytes.len(), raw.len(), "{what}");
        assert_eq!(check::indexed(&out.bytes), check::indexed(&raw), "{what}");
        assert!(check::indexed(&stale(&out.bytes, &raw)).is_err(), "{what}");
    }
}

#[test]
fn a_file_with_an_old_index_is_repaired_by_the_next_save() {
    let raw = session();
    for (what, edit) in EDITS {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        edit(song.dir.path(), &mut now);
        let good = original.rewrite(&now).unwrap().bytes;
        let bad = stale(&good, &raw);
        fs::write(&song.path, &good).unwrap();
        let whole = song.open().0;
        fs::write(&song.path, &bad).unwrap();
        // It opens with all edits, and saving it as it is mends it.
        let (mut again, mut original) = song.open();
        assert_eq!(again, whole, "{what}");
        let out = original.rewrite(&again).unwrap();
        assert!(out.bytes == good && out.missing.is_empty(), "{what}");
        let backup = original.replace(out).unwrap().unwrap();
        assert!(fs::read(backup).unwrap() == bad, "{what}");
        assert!(fs::read(&song.path).unwrap() == good, "{what}");
        // So does saving more edits.
        fs::write(&song.path, &bad).unwrap();
        let (_, original) = song.open();
        for (_, more) in EDITS.iter().filter(|e| e.0 != what) {
            more(song.dir.path(), &mut again);
        }
        let out = original.rewrite(&again).unwrap();
        assert_eq!(out.missing, Vec::<String>::new(), "{what}");
        check::indexed(&out.bytes).unwrap();
        fs::write(&song.path, &out.bytes).unwrap();
        // The file has clips in the order they play, and moves in its own steps.
        let shown = |s: &Session| {
            let tracks = s.tracks.iter();
            let tracks = tracks.map(|t| {
                let mut clips = t.clips.clone();
                clips.sort_by_key(|c| c.start);
                (t.name.clone(), clips, t.gain_points.is_empty())
            });
            (tracks.collect::<Vec<_>>(), s.locations.clone())
        };
        assert_eq!(shown(&song.open().0), shown(&out.reopened), "{what}");
    }
}

#[test]
fn an_index_that_is_not_understood_stops_the_save_and_changes_nothing() {
    let raw = session();
    let word = |t: &[u8], at: usize| u32::from_le_bytes(t[at..at + 4].try_into().unwrap());
    // The first entry has one level and one item. Its start lies at 28.
    type Change = fn(&mut [u8]);
    let changes: [(&str, Change); 9] = [
        ("entries", |t| t[0] += 1),
        ("fewer entries", |t| t[0] -= 1),
        ("levels", |t| t[4] = 0),
        ("kind", |t| t[8] ^= 0x40),
        ("outermost", |t| t[10] = 1),
        ("list", |t| t[14] = 2),
        ("size", |t| t[24] = 8),
        ("padding", |t| t[32] = 1),
        ("order", |t| t[30] = 1),
    ];
    for (what, change) in changes {
        let odd = altered(&raw, change);
        assert_ne!(odd, raw);
        let song = Song::new(&odd);
        let (mut now, original) = song.open();
        EDITS[0].1(song.dir.path(), &mut now);
        let error = original.rewrite(&now).err().expect(what).to_string();
        assert!(error.contains("cannot be saved"), "{what}: {error}");
        assert!(fs::read(&song.path).unwrap() == odd, "{what}");
    }
    altered(&raw, |t| assert_eq!((word(t, 4), word(t, 19)), (1, 1)));
    // No index at all.
    let plain = unmask(&raw);
    let cut = unmask(&plain[..table(&plain).start - 9]);
    assert!(refused(&cut).contains("no block index"));
}

#[test]
fn rows_the_index_does_not_have_stop_the_save() {
    let raw = session();
    let mut tree = tree::Document::read(&raw).unwrap();
    let list = tree.table(0x1054).unwrap();
    let row = list.of(0x1052).next().unwrap().clone();
    list.refill(0, 0x1052, vec![row], false).unwrap();
    let error = tree.write().err().unwrap().to_string();
    assert!(error.contains("does not have all tracks"), "{error}");
}

/// The document with other starts in its index.
fn moved(raw: &[u8], change: impl FnOnce(&mut [u32])) -> Vec<u8> {
    let mut plain = unmask(raw);
    let c = Container::parse(raw).unwrap();
    let entries = index::entries(&plain, c.blocks.last().unwrap()).unwrap();
    let places = entries
        .iter()
        .flat_map(|e| e.spots())
        .map(|s| s.at..s.at + 4);
    let places = places.collect::<Vec<_>>();
    let number = |at: &Range<usize>| u32::from_le_bytes(plain[at.clone()].try_into().unwrap());
    let mut starts = places.iter().map(number).collect::<Vec<_>>();
    change(&mut starts);
    for (at, start) in places.into_iter().zip(starts) {
        plain[at].copy_from_slice(&start.to_le_bytes());
    }
    unmask(&plain)
}

#[test]
fn starts_that_contradict_the_document_stop_the_save() {
    let raw = session();
    assert!(rewritten(&moved(&raw, |_| ())) == raw);
    let odd = "unknown layout";
    assert!(refused(&moved(&raw, |s| s.swap(0, 1))).contains(odd));
    // One table twice and another not at all.
    let twice = refused(&moved(&raw, |s| s[1] = s[0]));
    assert!(twice.contains("does not have all"), "{twice}");
    // In order, but behind the index itself.
    let beyond = moved(&raw, |s| *s.iter_mut().max().unwrap() = u32::MAX - 5);
    assert!(refused(&beyond).contains(odd));
}

#[test]
fn blocks_the_index_cannot_place_stop_the_save() {
    // A second table of any kind.
    let tree = tree::Document::read(&session()).unwrap();
    for n in 1..tree.tables.len() - 1 {
        let mut twice = tree.clone();
        twice.tables.insert(n, tree.tables[n].clone());
        let error = twice.write().err().unwrap().to_string();
        assert!(error.contains("cannot be saved"), "{n}: {error}");
    }
    let error = |change: fn(&mut tree::Document)| {
        let mut tree = tree::Document::read(&session()).unwrap();
        change(&mut tree);
        tree.write().err().unwrap().to_string()
    };
    let behind = error(|tree| tree.tables.push(tree::Node::new(0x7777, 1, vec![0; 8])));
    assert!(behind.contains("unknown layout"), "{behind}");
    let apart = error(|tree| {
        let list = tree.table(0x1054).unwrap();
        assert!(list.of(0x1052).count() > 1);
        let second = list.parts.iter().rposition(|p| p.is(0x1052)).unwrap();
        list.parts.insert(second, tree::Part::Bytes(vec![0; 3]));
    });
    assert!(apart.contains("does not have all tracks"), "{apart}");
}

/// The document with other entries in its index.
pub(super) fn relisted(raw: &[u8], change: impl FnOnce(&mut Vec<Vec<u8>>)) -> Vec<u8> {
    let mut plain = unmask(raw);
    let table = table(&plain);
    let word = |at: usize| u32::from_le_bytes(plain[at..at + 4].try_into().unwrap()) as usize;
    let mut at = table.start + 4;
    let mut entries = Vec::new();
    for _ in 0..word(table.start) {
        let first = at;
        at += 4 + 11 * word(at);
        let items = word(at);
        at += 4;
        for _ in 0..items {
            let starts = u16::from_le_bytes(plain[at + 3..at + 5].try_into().unwrap());
            at += 11 + 4 * usize::from(starts);
        }
        entries.push(plain[first..at].to_vec());
    }
    assert_eq!(at, plain.len());
    change(&mut entries);
    plain.truncate(table.start - 9);
    plain.extend(list(2, &entries));
    unmask(&plain)
}
/// Neither the writer nor the separate reading takes it.
fn wrong(raw: &[u8]) {
    let error = refused(raw);
    assert!(error.contains("cannot be saved"), "{error}");
    assert!(check::indexed(raw).is_err());
}

#[test]
fn every_table_needs_one_entry() {
    let raw = session();
    assert!(rewritten(&relisted(&raw, |_| ())) == raw);
    let mut count = 0;
    relisted(&raw, |e| count = e.len());
    let single = |e: &[u8]| e[0] == 1;
    for n in 0..count {
        let mut table = false;
        let fewer = relisted(&raw, |e| table = single(&e.remove(n)));
        if table {
            wrong(&fewer);
        }
        let twice = relisted(&raw, |e| e.push(e[n].clone()));
        if table {
            wrong(&twice);
        }
    }
    wrong(&relisted(&raw, Vec::clear));
}

#[test]
fn an_entry_that_names_another_row_stops_the_save() {
    let raw = session();
    // A block in a row of the mixer. The row is the last number of a level.
    let strip = |e: &Vec<u8>| e[0] == 3 && e[4..6] == [0x24, 0x26] && e[11..15] == [1, 0, 0, 0];
    for row in [0, 2, 4, 5] {
        wrong(&relisted(&raw, |e| {
            e.iter_mut().find(|e| strip(e)).unwrap()[11] = row;
        }));
    }
    // A row in a level that is no list, and a list that is said to be none.
    wrong(&relisted(&raw, |e| {
        e.iter_mut().find(|e| strip(e)).unwrap()[21] = 1;
    }));
    wrong(&relisted(&raw, |e| {
        e.iter_mut().find(|e| strip(e)).unwrap()[10..12].fill(0);
    }));
}

#[test]
fn starts_inside_a_row_stand_for_one_block() {
    let raw = session();
    let strip = |e: &Vec<u8>| e[0] == 3 && e[4..6] == [0x24, 0x26];
    // Two starts, of which only one can be in the row.
    let two = relisted(&raw, |e| {
        let e = e.iter_mut().find(|e| strip(e)).unwrap();
        e[42..46].copy_from_slice(&[8, 0, 2, 0]);
        let start = e[46..50].to_vec();
        e.splice(50..50, start);
    });
    assert!(refused(&two).contains("unknown layout"));
    // The number of the row is also that of the block in it.
    let same = relisted(&raw, |e| {
        let e = e.iter_mut().find(|e| strip(e)).unwrap();
        e.copy_within(28..32, 46);
    });
    assert!(refused(&same).contains("unknown layout"));
    // One more block of a kind than the index has.
    let mut tree = tree::Document::read(&raw).unwrap();
    let row = tree.table(0x2624).unwrap().nodes().last().unwrap();
    let first = row.parts.iter().find(|p| matches!(p, tree::Part::Node(_)));
    let first = first.unwrap().clone();
    row.parts.push(first);
    let error = tree.write().err().unwrap().to_string();
    assert!(error.contains("unknown layout"), "{error}");
}

/// Changes the first entry whose levels are of these kinds.
fn with_entry(raw: &[u8], kinds: &[u16], change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let is = |e: &Vec<u8>| {
        let kind = |n: usize| u16::from_le_bytes([e[4 + 11 * n], e[5 + 11 * n]]);
        usize::from(e[0]) == kinds.len() && (0..kinds.len()).all(|n| kind(n) == kinds[n])
    };
    relisted(raw, |e| change(e.iter_mut().find(|e| is(e)).unwrap()))
}

#[test]
fn levels_that_are_about_no_row_name_none() {
    let raw = session();
    wrong(&with_entry(&raw, &[0x1028], |e| e[11] = 1));
    wrong(&with_entry(&raw, &[0x1028], |e| e[10] = 2));
    wrong(&with_entry(&raw, &[0x1015], |e| e[11] = 1));
    // The first set of tracks is not the rows.
    wrong(&with_entry(&raw, &[0x2519, 0x251a], |e| e[10] = 1));
    wrong(&with_entry(&raw, &[0x2519, 0x251a], |e| {
        (e[10], e[11]) = (1, 1)
    }));
}

#[test]
fn only_rows_are_taken_for_rows() {
    // Between the number of tracks and the first one, and in lists of other kinds.
    for kind in [0x1015, 0x1054, 0x2519, 0x2624] {
        let raw = session();
        let mut tree = tree::Document::read(&raw).unwrap();
        let list = tree.table(kind).unwrap();
        let own = |p: &tree::Part| matches!(p, tree::Part::Node(_));
        let first = list.parts.iter().position(own).unwrap();
        let other = tree::Part::Node(tree::Node::new(0x7777, 1, vec![0; 8]));
        list.parts.insert(first, other);
        let error = tree.write().err().unwrap().to_string();
        assert!(error.contains("does not have all"), "{kind:04x}: {error}");
        // The separate reading alone, with an index that was right before.
        let plain = unmask(&raw);
        let start = u32::from_le_bytes(plain[POINTER].try_into().unwrap()) as usize;
        let c = Container::parse(&raw).unwrap();
        let at = c.top(kind).unwrap().unwrap().children[0].body.start - 9;
        let mut odd = plain.clone();
        odd[at + 7..at + 9].copy_from_slice(&0x7777u16.to_le_bytes());
        assert!(at < start && check::indexed(&unmask(&odd)).is_err());
    }
}

#[test]
fn a_track_can_end_in_what_looks_like_the_number_of_tracks() {
    let raw = session();
    let c = Container::parse(&raw).unwrap();
    let tracks = c.top(0x2519).unwrap().unwrap();
    let tracks = tracks.children.iter().filter(|k| k.kind == 0x251a);
    let ends = tracks.map(|k| k.body.end).collect::<Vec<_>>();
    let half = ends.len() / 2;
    let mut plain = unmask(&raw);
    let end = ends[ends.len() - 2];
    plain[end - 4..end].copy_from_slice(&1u32.to_le_bytes());
    // Only the last track, as if there were no more.
    wrong(&with_entry(&unmask(&plain), &[0x2519], |e| {
        assert_eq!(usize::from(e[15]), half + 1);
        e[15] = 2;
        e.drain(19 + 15..19 + 15 * half);
    }));
}

#[test]
fn a_list_with_another_number_of_rows_stops_the_save() {
    let raw = session();
    let c = Container::parse(&raw).unwrap();
    let mut plain = unmask(&raw);
    let at = c.top(0x1054).unwrap().unwrap().body.start;
    plain[at] += 1;
    wrong(&unmask(&plain));
}

#[test]
fn both_sets_of_tracks_have_the_same_size() {
    let mut mixer = mixer::names::four();
    let tracks = mixer.iter_mut().find(|b| b[7..9] == [0x19, 0x25]).unwrap();
    let (_, first) = check::blocks(tracks, (9, tracks.len()))[0];
    tracks.drain(first.0 - 9..first.1);
    let size = tracks.len() as u32 - 7;
    tracks[3..7].copy_from_slice(&size.to_le_bytes());
    // Its index leads to all of its blocks.
    wrong(&session_with(mixer));
}

#[test]
fn rows_can_end_in_what_looks_like_their_number() {
    let mut blocks = sample();
    let mut first = track("Mono", &[0]);
    let end = first.len();
    first[end - 4..].copy_from_slice(&2u32.to_le_bytes());
    blocks[4] = list(0x1015, &[first, track("Wide", &[1, 2])]);
    let raw = document(&blocks, 0xc5);
    assert!(rewritten(&raw) == raw);
    // With one row in the index, the end of the first must not pass for that.
    let mut first = track("Mono", &[0]);
    first[end - 4..].copy_from_slice(&1u32.to_le_bytes());
    blocks[4] = list(0x1015, &[first, track("Wide", &[1, 2])]);
    let raw = document(&blocks, 0xc5);
    wrong(&relisted(&raw, |e| {
        let tracks = |e: &&mut Vec<u8>| e[0] == 1 && e[4..6] == [0x15, 0x10];
        let e = e.iter_mut().find(tracks).unwrap();
        assert_eq!(e[15], 3);
        e[15] = 2;
        e.truncate(19 + 2 * 15);
    }));
}

#[test]
fn a_huge_index_is_refused_at_once() {
    let raw = session();
    let start = std::time::Instant::now();
    let huge = relisted(&raw, |e| {
        // One start again and again.
        let mut item = vec![1];
        item.extend(65_532u16.to_le_bytes());
        item.extend(16_383u16.to_le_bytes());
        item.extend(e[0][24..28].repeat(16_383));
        item.extend([0; 6]);
        e[0].splice(15..19, 101u32.to_le_bytes());
        e[0].extend(item.repeat(100));
    });
    assert!(refused(&huge).contains("unknown layout"));
    // One list again and again.
    let again = relisted(&raw, |e| {
        let list = e.iter().find(|e| e[0] == 1 && e[10] == 1).unwrap().clone();
        e.extend(vec![list; 20_000]);
    });
    assert!(refused(&again).contains("unknown layout"));
    assert!(start.elapsed().as_secs() < 20);
}

/// Real sessions have entries that generated ones lack.
pub(super) fn is_rebuilt(raw: &[u8]) {
    let count = check::indexed(raw).unwrap();
    // Every number is wrong, but in the right order.
    let mut plain = unmask(raw);
    let c = Container::parse(raw).unwrap();
    let entries = index::entries(&plain, c.blocks.last().unwrap()).unwrap();
    for at in entries.iter().flat_map(|e| e.spots()).map(|s| s.at) {
        let old = u32::from_le_bytes(plain[at..at + 4].try_into().unwrap());
        plain[at..at + 4].copy_from_slice(&(old + old / 7 + 90).to_le_bytes());
    }
    plain[POINTER].copy_from_slice(&(u32::MAX - 1).to_le_bytes());
    let shifted = unmask(&plain);
    assert!(shifted != raw && check::indexed(&shifted).is_err());
    assert!(rewritten(&shifted) == raw, "the index was not rebuilt");
    println!("{count} places in the index");
}
