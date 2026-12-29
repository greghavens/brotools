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

struct Song {
    dir: tempfile::TempDir,
    path: PathBuf,
}
impl Song {
    fn new(raw: &[u8]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("Audio Files");
        fs::create_dir(&files).unwrap();
        wav(&files.join("Mono.wav"), 1, 96_000);
        wav(&files.join("Wide.wav"), 2, 48_000);
        let path = dir.path().join("Song.ptx");
        fs::write(&path, raw).unwrap();
        Self { dir, path }
    }
    fn open(&self) -> (Session, Original) {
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
    let mut blocks = recordings::blocks(0);
    blocks.pop();
    blocks.push(list(0x2030, &save::some_markers()));
    blocks.extend(mixer::names::four());
    document(&blocks, 0xc5)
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
    assert!(refused(&moved(&raw, |s| s[1] = s[0])).contains(odd));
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
