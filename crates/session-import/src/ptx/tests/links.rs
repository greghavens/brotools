//! Sessions whose tracks have other places in the file than when it was opened.
use super::super::{
    Before,
    document::Document,
    links::{Links, STRAY},
    save,
};
use super::index::{Song, tables_with};
use super::*;
use brotools_engine::Track;
use std::collections::BTreeMap;

const LISTS: [u16; 4] = [0x1015, 0x1058, 0x2519, 0x2624];

/// The blocks of a list the other way around, in each of its sets.
fn turned(block: &[u8]) -> Vec<u8> {
    let kids = check::blocks(block, (9, block.len()));
    let of = |b: &(u16, check::Span)| &block[b.1.0 - 9..b.1.1];
    let mut out = Vec::new();
    let mut at = 0;
    for set in kids.chunk_by(|a, b| a.1.1 == b.1.0 - 9) {
        out.extend(&block[at..set[0].1.0 - 9]);
        set.iter().rev().for_each(|b| out.extend(of(b)));
        at = set.last().unwrap().1.1;
    }
    out.extend(&block[at..]);
    assert_eq!(out.len(), block.len());
    out
}
fn tables() -> Vec<Vec<u8>> {
    tables_with(mixer::names::four())
}
fn other_way(blocks: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let turn = |b: &Vec<u8>| match LISTS.contains(&u16::from_le_bytes([b[7], b[8]])) {
        true => turned(b),
        false => b.clone(),
    };
    blocks.iter().map(turn).collect()
}
fn places(session: &Session) -> BTreeMap<&str, u64> {
    let place = |t: &'_ Track| t.origin;
    let tracks = session.tracks.iter();
    tracks
        .filter_map(|t| Some((t.name.as_str(), place(t)?)))
        .collect()
}
/// What opening shows, with both sides of stereo tracks.
fn sides(song: &Song, raw: &[u8]) -> Session {
    let folder = song.dir.path();
    super::super::open(raw, folder, false, &song.path.with_extension("brotools"))
        .unwrap()
        .0
}
fn carried(song: &Song, from: &[u8], to: &[u8]) -> Session {
    let mut session = sides(song, from);
    let [a, b] = [from, to].map(|raw| Document::decode(raw).unwrap());
    Links::between(&a, &b).carry(&mut session);
    session
}

#[test]
fn tracks_are_known_wherever_they_are() {
    let blocks = tables();
    let [raw, moved] = [&blocks, &other_way(&blocks)].map(|b| document(b, 0xc5));
    let song = Song::new(&raw);
    let (first, second) = (sides(&song, &raw), sides(&song, &moved));
    let (a, b) = (places(&first), places(&second));
    // Mono, both sides of Wide and what they play into, Hall and Keys.
    assert_eq!(a.len(), 6);
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    // There is only one MIDI track to begin with.
    let stays = |name: &str| b[name] == a[name];
    assert!(a.keys().all(|name| stays(name) == (*name == "Keys")));
    assert_eq!(places(&carried(&song, &moved, &raw)), a);
    assert_eq!(places(&carried(&song, &raw, &moved)), b);
    assert_eq!(places(&carried(&song, &raw, &raw)), a);
}

#[test]
fn names_do_not_tell_which_track_it_is() {
    let blocks = tables();
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    // Two tracks trade names in the file, and then all change places.
    let (mut now, original) = song.open();
    let keys = now.tracks.iter().position(|t| t.name == "Keys").unwrap();
    now.tracks[keys].name = "Else".into();
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    let plain = super::super::container::unmask(&out.bytes);
    let all = check::blocks(&plain, (20, plain.len()));
    let named = all[3..all.len() - 1].iter();
    let named = named.map(|b| plain[b.1.0 - 9..b.1.1].to_vec());
    let moved = document(&other_way(&named.collect::<Vec<_>>()), 0xc5);
    let first = sides(&song, &raw);
    let (a, b) = (places(&first)["Keys"], carried(&song, &moved, &raw));
    assert_eq!(places(&b)["Else"], a);
}

#[test]
fn what_an_earlier_save_wrote_stays_with_its_track() {
    let blocks = tables();
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    // An earlier save gave Hall another name and level, and moved it.
    let (mut now, original) = song.open();
    let hall = now.tracks.iter().position(|t| t.name == "Hall").unwrap();
    now.tracks[hall].gain = 0.5;
    let out = original.rewrite(&now).unwrap();
    let plain = super::super::container::unmask(&out.bytes);
    let all = check::blocks(&plain, (20, plain.len()));
    let saved = all[3..all.len() - 1].iter();
    let saved = saved.map(|b| plain[b.1.0 - 9..b.1.1].to_vec());
    let disk = document(&other_way(&saved.collect::<Vec<_>>()), 0xc5);
    // Now it gets a level that cannot be written, so the file keeps the other.
    let mut now = sides(&song, &raw);
    let hall = now.tracks.iter().position(|t| t.name == "Hall").unwrap();
    now.tracks[hall].gain = 100.;
    let project = song.path.with_extension("brotools");
    let last = Before::File(&disk).into();
    let folder = song.dir.path();
    let out = super::super::save(&raw, folder, false, &project, &now, last).unwrap();
    assert_eq!(out.missing, ["Hall: fader"]);
    for (a, b) in now.tracks.iter().zip(&sides(&song, &out.bytes).tracks) {
        let gain = if a.name == "Hall" { 0.5 } else { a.gain };
        assert!((b.gain - gain).abs() < 0.01, "{}: {}", a.name, b.gain);
    }
}

#[test]
fn tracks_that_cannot_be_told_apart_are_none() {
    let blocks = tables();
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    // Mono and Hall get one identifier.
    let twins = |blocks: &[Vec<u8>]| {
        let [mono, hall] = [1, 3].map(mixer::id);
        let mut blocks = blocks.to_vec();
        // The track list and the strips have it.
        for list in &mut blocks {
            let at = list.windows(8).enumerate().filter(|(_, w)| *w == hall);
            for at in at.map(|(at, _)| at).collect::<Vec<_>>() {
                list[at..at + 8].copy_from_slice(&mono);
            }
        }
        blocks
    };
    let [same, moved] = [twins(&blocks), other_way(&twins(&blocks))].map(|b| document(&b, 0xc5));
    let known = carried(&song, &moved, &same);
    let known = places(&known);
    assert!(known["Hall"] & STRAY != 0);
    let right = sides(&song, &same);
    let right = places(&right);
    assert!(
        right
            .iter()
            .all(|(name, at)| *name == "Hall" || known[name] == *at)
    );
    // Nothing moved here, so the places say it all.
    assert_eq!(places(&carried(&song, &same, &same)).len(), 6);
}

#[test]
fn playlists_without_a_track_are_counted() {
    let blocks = tables();
    let decode = |blocks: &[Vec<u8>], spare: usize| {
        let mut doc = Document::decode(&document(blocks, 0xc5)).unwrap();
        for _ in 0..spare {
            let rows = Document::decode(&document(&blocks_of_one(), 0xc5)).unwrap();
            doc.tracks.extend(rows.tracks);
            doc.midi_playlists.extend(rows.midi_playlists);
        }
        doc
    };
    let song = Song::new(&document(&blocks, 0xc5));
    let session = sides(&song, &document(&blocks, 0xc5));
    // Three channels and one MIDI track come first. Each place counts by four.
    let spare = |from: usize, to: usize, place: u64| {
        let (a, b) = (decode(&blocks, from), decode(&other_way(&blocks), to));
        let mut one = session.clone();
        one.tracks.truncate(1);
        one.tracks[0].origin = Some(place);
        Links::between(&a, &b).carry(&mut one);
        one.tracks[0].origin
    };
    let audio = |n: u64| (3 + n) * 4 + 1;
    let midi = |n: u64| (1 + n) * 4 + 2;
    for n in [0, 1] {
        assert_eq!(spare(2, 2, audio(n)), Some(audio(n)));
        assert_eq!(spare(2, 2, midi(n)), Some(midi(n)));
        assert_eq!(spare(2, 1, audio(n)), Some(audio(n) | STRAY));
        assert_eq!(spare(2, 1, midi(n)), Some(midi(n) | STRAY));
    }
}
/// Tables with one audio track of one channel, and one MIDI track.
fn blocks_of_one() -> Vec<Vec<u8>> {
    let mut blocks = sample();
    blocks[4] = list(0x1015, &[track("Spare", &[0])]);
    blocks
}

#[test]
fn a_file_that_was_read_again_takes_over_what_was_known() {
    let blocks = tables();
    let [raw, moved] = [&blocks, &other_way(&blocks)].map(|b| document(b, 0xc5));
    let song = Song::new(&raw);
    let project = song.path.with_extension("brotools");
    let new = |raw: &Vec<u8>| crate::Original::new(&song.path, raw.clone(), None, &project);
    let mut known = sides(&song, &raw);
    new(&moved).adopt(&mut known, &new(&raw)).unwrap();
    assert_eq!(places(&known), places(&sides(&song, &moved)));
    let same = known.clone();
    new(&moved).adopt(&mut known, &new(&moved)).unwrap();
    assert!(known == same);
}
fn with(order: &[(&str, u8)]) -> Vec<u8> {
    let mut blocks = tables_with(mixer::names::with(order));
    // The audio rows follow the mixer.
    let place = |name| order.iter().position(|t| t.0 == name);
    if place("Wide") < place("Mono") {
        let rows = blocks.iter_mut().find(|b| b[7..9] == [0x15, 0x10]);
        let rows = rows.unwrap();
        *rows = turned(rows);
    }
    document(&blocks, 0xc5)
}

#[test]
fn two_tracks_with_one_identifier_do_not_trade_places() {
    let a = with(&[
        ("Mono", 1),
        ("Wide", 2),
        ("Hall", 3),
        ("Room", 3),
        ("Keys", 4),
    ]);
    let b = with(&[
        ("Mono", 1),
        ("Wide", 2),
        ("Room", 3),
        ("Hall", 3),
        ("Keys", 4),
    ]);
    let song = Song::new(&a);
    let known = carried(&song, &b, &a);
    let (known, right) = (places(&known), sides(&song, &a));
    for (name, place) in places(&right) {
        let twin = ["Hall", "Room"].contains(&name);
        assert_eq!(known[name] == place, !twin, "{name}");
        assert!(!twin || known[name] & STRAY != 0);
    }
    assert_eq!(places(&carried(&song, &a, &a)), places(&right));
    // Their names are all that tells them apart, so they keep them.
    let (mut now, original) = song.open();
    let hall = now.tracks.iter().position(|t| t.name == "Hall").unwrap();
    now.tracks[hall].name = "Church".into();
    assert_eq!(original.rewrite(&now).unwrap().missing, ["Church: name"]);
}

#[test]
fn a_track_that_lost_its_place_is_not_a_new_one_of_that_name() {
    let song = Song::new(&document(&tables(), 0xc5));
    let before = sides(&song, &document(&tables(), 0xc5));
    let mut read = before.clone();
    Links::between(
        &Document::decode(&with(&[("Mono", 1), ("Wide", 2), ("Hall", 9), ("Keys", 4)])).unwrap(),
        &Document::decode(&document(&tables(), 0xc5)).unwrap(),
    )
    .carry(&mut read);
    let mut now = before.clone();
    let hall = now.tracks.iter_mut().find(|t| t.name == "Hall").unwrap();
    hall.origin = None;
    let lost = save::unwritten(
        &now,
        (&read, &Default::default()),
        save::Was {
            opened: &before,
            last: None,
        },
    );
    let lost = lost.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    assert_eq!(lost, ["Hall: new track", "Hall: removed track"]);
}

#[test]
fn only_a_master_has_a_track_for_its_inserts() {
    let a = with(&[
        ("Mono", 1),
        ("Wide", 2),
        ("Hall", 3),
        ("Keys", 4),
        ("Master", 3),
    ]);
    let b = with(&[
        ("Mono", 1),
        ("Wide", 2),
        ("Master", 3),
        ("Hall", 3),
        ("Keys", 4),
    ]);
    let song = Song::new(&a);
    let (known, right) = (carried(&song, &b, &a), sides(&song, &a));
    let (known, right) = (places(&known), places(&right));
    let rack = "Master Fader inserts";
    assert!(right.contains_key(rack));
    assert_eq!(known[rack], right[rack]);
}

#[test]
fn audio_without_channels_is_not_taken_for_midi() {
    let raw = document(&sample(), 0xc5);
    let song = Song::new(&raw);
    let decode = |audio: &[&str], midi: &[&str]| {
        let mut doc = Document::decode(&raw).unwrap();
        assert!(!matches!(doc.mixer, Ok(Some(_))));
        doc.tracks = vec![];
        for name in audio {
            let mut row = Document::decode(&raw).unwrap().tracks.remove(0);
            (row.name, row.channels) = ((*name).into(), vec![]);
            doc.tracks.push(row);
        }
        doc.midi_playlists = vec![];
        for name in midi {
            let mut list = Document::decode(&raw).unwrap().midi_playlists.remove(0);
            list.name = (*name).into();
            doc.midi_playlists.push(list);
        }
        doc
    };
    let session = sides(&song, &raw);
    let first = |a: &Document, b: &Document| {
        let mut one = session.clone();
        one.tracks.truncate(1);
        one.tracks[0].origin = Some(2);
        Links::between(a, b).carry(&mut one);
        one.tracks[0].origin
    };
    // The first MIDI track is B in one file and A in the other.
    let (a, b) = (decode(&["A"], &["B"]), decode(&[], &["A", "B"]));
    assert_eq!(first(&a, &b), Some(2 | STRAY));
    assert_eq!(first(&a, &decode(&["A"], &["B"])), Some(2));
}

#[test]
fn sides_of_a_lost_track_pair_with_no_other() {
    let ids = |wide| [("Wide", wide), ("Mono", 1), ("Hall", 3), ("Keys", 4)];
    let here = with(&ids(2));
    let song = Song::new(&here);
    let pair = |s: &Session| {
        let of = |t: &Track| Some((t.name.contains("Wide"), t.take?.group));
        let all = s.tracks.iter().filter_map(of);
        all.filter(|t| t.0).map(|t| t.1).collect::<Vec<_>>()
    };
    let there = with(&[("Mono", 1), ("Wide", 2), ("Hall", 3), ("Keys", 4)]);
    assert_eq!(pair(&sides(&song, &there)), [2, 2]);
    assert_eq!(pair(&carried(&song, &there, &here)), [1, 1]);
    let lost = pair(&carried(&song, &there, &with(&ids(9))));
    assert_eq!(lost, [2 | 1 << 31; 2]);
}
