//! Files that earlier versions took tracks out of, without the bytes that their markers
//! had for those or the paths that belonged to them.
use super::super::{Stale, marks, original::Strips, tree};
use super::order::{odd_layouts, put, several, tables};
use super::remove::delete;
use super::{block, check, document, index::Song, numbers, seen};
use std::{fs, path::Path};

/// Changes the bytes ahead of the first track in each marker, at the number of tracks.
fn markers(raw: &[u8], mut change: impl FnMut(usize, &mut Vec<u8>, usize)) -> Vec<u8> {
    let mut tree = tree::Document::read(raw).unwrap();
    for (n, marker) in tree.table(0x2030).unwrap().nodes().enumerate() {
        let b = marker.head(10).unwrap();
        let name = u32::from_le_bytes(b[6..10].try_into().unwrap()) as usize;
        change(n, b, 10 + name + 66);
    }
    tree.write().unwrap()
}
fn number(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}
/// The same markers with a byte for one track more, or for one less.
fn sized(raw: &[u8], more: fn(usize) -> bool) -> Vec<u8> {
    markers(raw, |n, b, at| {
        let count = number(b, at);
        let second = at + 4 + count;
        let second = second + super::index::to_second(b[second]);
        let now = if more(n) { count + 1 } else { count - 1 };
        for at in [second, at] {
            b[at..at + 4].copy_from_slice(&(now as u32).to_le_bytes());
        }
        if more(n) {
            b.insert(at + 4, 0xb1);
        } else {
            b.remove(at + 4);
        }
    })
}
pub(super) fn aged(raw: &[u8]) -> Vec<u8> {
    sized(raw, |_| true)
}
/// The same with something unknown behind the bytes for tracks of each marker.
fn odd_markers(raw: &[u8]) -> Vec<u8> {
    markers(raw, |_, b, at| {
        let behind = at + 4 + number(b, at);
        b[behind] = 2;
    })
}
/// The same with a byte between the rows of the first two tracks in each marker.
fn parted_markers(raw: &[u8]) -> Vec<u8> {
    let mut tree = tree::Document::read(raw).unwrap();
    for marker in tree.table(0x2030).unwrap().nodes() {
        marker.parts.insert(2, tree::Part::Bytes(vec![0]));
    }
    tree.write().unwrap()
}
fn left(markers: bool, paths: bool, marked: bool) -> Stale {
    Stale {
        markers,
        paths,
        marked,
    }
}
/// Paths of a track that is not there.
fn orphans() -> Vec<u8> {
    seen::paths(&[0xe7; 8], |_| ())
}
fn old_markers() -> Vec<u8> {
    let mut blocks = several(&[]);
    blocks.push(orphans());
    aged(&document(&blocks, 0xc5))
}

#[test]
fn what_earlier_versions_left_is_told_on_every_save() {
    let plain = document(&tables(&[]), 0xc5);
    let mut blocks = tables(&[]);
    blocks.push(orphans());
    let paths = document(&blocks, 0xc5);
    for (raw, what) in [
        (plain.clone(), left(false, false, true)),
        (aged(&plain), left(true, false, true)),
        (aged(&paths), left(true, true, true)),
        (paths, left(false, true, true)),
    ] {
        let song = Song::new(&raw);
        let (mut now, mut original) = song.open();
        let out = original.rewrite(&now).unwrap();
        assert_eq!((out.stale, out.missing.len()), (what, 0));
        assert!(out.bytes == raw);
        for name in ["One", "Two"] {
            now.tracks[0].name = name.into();
            let out = original.rewrite(&now).unwrap();
            assert_eq!((out.stale, out.missing.len()), (what, 0));
            // Nothing of it changes along with the edit.
            let table = |raw: &[u8], kind| {
                let raw = super::super::container::unmask(raw);
                let own = check::blocks(&raw, (20, raw.len()));
                let own = own.iter().find(|b| b.0 == kind).map(|b| b.1);
                own.map(|(a, z)| raw[a..z].to_vec())
            };
            for kind in [0x2030, 0x1022] {
                assert!(table(&out.bytes, kind) == table(&raw, kind));
            }
            assert!(out.bytes != raw);
            original.replace(out).unwrap();
        }
        // One of them has no place and only recalls windows. It stays, with what it has.
        now.locations.clear();
        let out = original.rewrite(&now).unwrap();
        assert_eq!((out.stale, out.missing.len()), (what, 0));
    }
}
#[test]
fn tracks_stay_in_files_with_old_markers() {
    let raw = aged(&document(&tables(&[]), 0xc5));
    let song = Song::new(&raw);
    for (what, gone) in [("Room: removed track", true), ("Track order", false)] {
        let (mut now, original) = song.open();
        if gone {
            delete(&mut now, &["Room"]);
        } else {
            put(&mut now, &["Wide", "Hall", "Mono"]);
        }
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, [what]);
        assert!(out.stale.markers && out.bytes == raw);
    }
}
#[test]
fn what_is_only_unknown_is_not_told() {
    let told = |blocks: &[Vec<u8>]| Stale::of(&document(blocks, 0xc5));
    for (what, kind, edit) in odd_layouts() {
        let mut blocks = tables(&[]);
        let own = blocks.iter_mut().find(|b| b[7..9] == kind.to_le_bytes());
        edit(own.unwrap());
        let told = told(&blocks);
        assert!(!told.markers && !told.paths, "{what}");
    }
    let room = check::order::tracks(&document(&tables(&[]), 0xc5)).order[3];
    let with = |more: Vec<u8>| {
        let mut blocks = tables(&[]);
        blocks.push(more);
        told(&blocks).paths
    };
    assert!(with(orphans()));
    assert!(!with(seen::paths(&room, |_| ())));
    assert!(!with(seen::paths(&[0xe7; 8], |b| b[0] = 1)));
    assert!(!with(seen::paths(&[0xe7; 8], |b| b.push(0))));
    // An owner right in the list of paths, not in one of them.
    let own = seen::paths(&[0xe7; 8], |_| ());
    let owner = check::blocks(&own, (0, own.len()))[0].1;
    let path = check::blocks(&own, owner)[0].1;
    let owner = check::blocks(&own, path)[0].1;
    let bare = block(0x1059, 1, &own[owner.0..owner.1]);
    assert!(!with(block(0x1022, 1, &bare)));
    let old = aged(&document(&tables(&[]), 0xc5));
    assert!(Stale::of(&old).markers);
    assert_eq!(Stale::of(&odd_markers(&old)), Stale::default());
    assert_eq!(Stale::of(&parted_markers(&old)), Stale::default());
    // With too few in any marker it cannot be said that there is one for each track.
    let plain = document(&tables(&[]), 0xc5);
    assert_eq!(Stale::of(&sized(&plain, |_| false)), Stale::default());
    let mixed = Stale::of(&sized(&plain, |n| n > 0));
    assert_eq!(mixed, left(true, false, false));
    // Without markers there are none that could be wrong.
    let mut blocks = tables(&[]);
    blocks.retain(|b| b[7..9] != [0x30, 0x20]);
    assert_eq!(told(&blocks), Stale::default());
    // Nor is anything in a file that has no mixer.
    let mut blocks = tables(&[]);
    blocks.retain(|b| b[7..9] != [0x24, 0x26]);
    blocks.push(orphans());
    assert_eq!(told(&blocks), Stale::default());
}
/// The track that each path with an owner names, read on its own.
fn owned_paths(plain: &[u8], all: &[(u16, (usize, usize))]) -> Vec<[u8; 8]> {
    let of = |spans: Vec<(usize, usize)>, kind: u16| {
        let inner = spans.into_iter().flat_map(|s| check::blocks(plain, s));
        let inner = inner.filter(|b| b.0 == kind).map(|b| b.1);
        inner.collect::<Vec<_>>()
    };
    let lists = all.iter().filter(|b| b.0 == 0x1022).map(|b| b.1).collect();
    let owners = of(of(lists, 0x1021), 0x1059);
    let id = |(at, _): (usize, usize)| plain[at + 8..at + 16].try_into().unwrap();
    owners.into_iter().map(id).collect()
}
/// Real sessions have nothing of this, and it is found once they are made like that.
pub(super) fn is_told_only_if_it_is_there(raw: &[u8]) {
    let own = Stale::of(raw);
    assert_eq!((own.markers, own.paths), (false, false));
    // None may go unread, or nothing would ever be told about them.
    let plain = super::super::container::unmask(raw);
    let all = check::blocks(&plain, (20, plain.len()));
    let own_paths = owned_paths(&plain, &all);
    let c = super::super::container::Container::parse(raw).unwrap();
    let found = marks::owners(&c).unwrap();
    assert_eq!(found, own_paths.iter().copied().collect());
    if !own_paths.is_empty() {
        let mut tree = tree::Document::read(raw).unwrap();
        let paths = tree.table(0x1022).unwrap().nodes().flat_map(|p| p.nodes());
        let owner = paths.filter(|n| n.kind == 0x1059).last().unwrap();
        owner.head(16).unwrap()[8..16].copy_from_slice(&[0xe7; 8]);
        let told = Stale::of(&tree.write().unwrap());
        assert_eq!(told, left(false, true, own.marked));
    }
    println!("paths with an owner: {}", own_paths.len());
    let mut lists = all.iter().filter(|b| b.0 == 0x2030);
    let any = lists.any(|b| check::blocks(&plain, b.1).iter().any(|b| b.0 == 0x2077));
    assert_eq!(own.marked, any, "markers that were not read");
    if own.marked {
        assert_eq!(Stale::of(&aged(raw)), left(true, false, true));
    }
    println!("markers: {}", own.marked);
}
/// The window's tests open these. BROTOOLS_WRITE_SAMPLES makes them again.
#[test]
fn the_samples_with_old_markers_are_these_sessions() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ptx/tests");
    let both = aged(&numbers::old_numbers());
    assert_eq!(Stale::of(&both), left(true, false, true));
    let song = Song::new(&both);
    let (now, original) = song.open();
    let strips = original.rewrite(&now).unwrap().strips;
    assert_eq!(strips, Strips::Repairable { tracks: true });
    let out = original.rewrite_repaired(&now).unwrap();
    assert_eq!((out.strips, out.stale.markers), (Strips::Repaired, true));
    for (name, raw) in [("old-markers.dat", old_markers()), ("old-rows.dat", both)] {
        let path = folder.join(name);
        if std::env::var_os("BROTOOLS_WRITE_SAMPLES").is_some() {
            fs::write(&path, &raw).unwrap();
        }
        assert!(fs::read(&path).unwrap() == raw, "{name}");
    }
}
