//! Files that were saved when strips did not follow the order of the tracks.
use super::super::container::unmask;
use super::index::Song;
use super::order::{all_stay, names, put, several, tables};
use super::remove::delete;
use super::*;
use crate::Strips;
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
/// Saves a session as it was opened.
fn kept(raw: &[u8]) -> (Vec<u8>, Vec<String>, Strips) {
    let song = Song::new(raw);
    let (now, original) = song.open();
    let out = original.rewrite(&now).unwrap();
    (out.bytes, out.missing, out.strips)
}
/// The same after the user chose a repair.
fn mended(raw: &[u8]) -> (Vec<u8>, Vec<String>, Strips) {
    let song = Song::new(raw);
    let (now, original) = song.open();
    let out = original.rewrite_repaired(&now).unwrap();
    (out.bytes, out.missing, out.strips)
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
    for (repair, bytes, strips) in [
        (false, &bad[..], Strips::Repairable { tracks: true }),
        (true, good, Strips::Repaired),
    ] {
        let earlier = super::super::Earlier {
            repair,
            ..super::super::Before::Nothing.into()
        };
        let out = super::super::save(&bad, audio, true, &project, &now, earlier).unwrap();
        assert_eq!((out.missing, out.strips), (vec![], strips));
        assert!(out.bytes == bytes);
    }
}

/// A session, its tracks in a new order, and those that go.
type Edit = (
    Vec<Vec<u8>>,
    &'static [&'static str],
    &'static [&'static str],
);
#[test]
fn only_a_chosen_repair_puts_old_numbers_right() {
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
        // An order that differs in a consistent way stays without the answer.
        let (bytes, lost, named) = kept(&bad);
        assert_eq!((lost, named), (vec![], Strips::Repairable { tracks: true }));
        assert!(bytes == bad);
        let (bytes, lost, named) = mended(&bad);
        assert_eq!((lost, named), (vec![], Strips::Repaired));
        assert!(bytes == good, "{order:?} {gone:?}");
        let (bytes, _, named) = kept(&good);
        assert!(bytes == good && named == Strips::Fine);
        // Tracks stay in it without a repair, and with it move like in any other.
        let song = Song::new(&bad);
        let (first, original) = song.open();
        let mut now = first.clone();
        put(&mut now, &["Hall", "Keys"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order"]);
        assert!(out.bytes == bad);
        let out = original.rewrite_repaired(&now).unwrap();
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
        assert_eq!((lost, named), (vec![], Strips::Fine), "{what}");
        assert!(bytes == raw, "{what}");
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        put(&mut now, &["Mono", "Keys"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order"], "{what}");
        assert!(out.bytes == raw && out.strips == Strips::Fine, "{what}");
    }
}
#[test]
fn nothing_is_left_to_repair_after_it() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    put(&mut now, &["Wide", "Keys", "Room", "Mono", "Hall"]);
    let good = original.rewrite(&now).unwrap().bytes;
    let song = Song::new(&stale(&raw, &good));
    let (now, mut original) = song.open();
    let out = original.rewrite_repaired(&now).unwrap();
    assert_eq!(out.strips, Strips::Repaired);
    original.replace(out).unwrap();
    // The next saves keep it without being told.
    for out in [original.rewrite(&now), original.rewrite_repaired(&now)] {
        let out = out.unwrap();
        assert!(out.bytes == good && out.strips == Strips::Fine);
    }
}
#[test]
fn other_edits_leave_old_numbers_alone() {
    let bad = old_numbers();
    let song = Song::new(&bad);
    let (mut now, mut original) = song.open();
    // Their places come from the same document with right numbers.
    let numbers = |raw: &[u8], right: &[u8]| {
        let (data, mut other) = (unmask(raw), unmask(right));
        let mut out = std::collections::BTreeMap::new();
        for (id, spots) in check::order::tracks(right).spots {
            for at in spots {
                let own = &data[at..at + 4];
                other[at..at + 4].copy_from_slice(own);
                out.entry(id).or_insert(vec![]).push(own.to_vec());
            }
        }
        assert!(other == data, "more than the numbers differs");
        out
    };
    let before = numbers(&bad, &mended(&bad).0);
    for name in ["A longer name", "B"] {
        let mono = now.tracks.iter_mut().find(|t| t.origin.is_some());
        mono.unwrap().name = name.into();
        let out = original.rewrite(&now).unwrap();
        assert_eq!(
            (out.missing.len(), out.strips),
            (0, Strips::Repairable { tracks: true })
        );
        let right = original.rewrite_repaired(&now).unwrap().bytes;
        assert!(out.bytes != bad && right != out.bytes);
        assert_eq!(numbers(&out.bytes, &right), before);
        original.replace(out).unwrap();
    }
}
#[test]
fn an_old_number_of_a_playlist_alone_is_told_apart() {
    // The last track was an audio track, and went.
    let raw = document(&several(&[("Mono", 3)]), 0xc5);
    let (bytes, lost, strips) = kept(&raw);
    assert_eq!(
        (lost, strips),
        (vec![], Strips::Repairable { tracks: false })
    );
    assert!(bytes == raw);
    let right = document(&several(&[("Mono", 2)]), 0xc5);
    assert!(mended(&raw).0 == right);
}
/// A session whose tracks moved without their numbers.
pub(super) fn old_numbers() -> Vec<u8> {
    let raw = document(&several(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    put(&mut now, &["Bass", "Wide", "Hall", "Keys", "Mono"]);
    stale(&raw, &original.rewrite(&now).unwrap().bytes)
}
/// The tests of the window open these files. To make them again, run this with
/// BROTOOLS_WRITE_SAMPLES set.
#[test]
fn the_samples_of_the_app_are_these_sessions() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ptx/tests");
    for (name, raw) in [
        ("old-numbers.dat", old_numbers()),
        ("lost-numbers.dat", document(&nobody(9), 0xc5)),
        ("old-playlist.dat", document(&several(&[("Mono", 3)]), 0xc5)),
    ] {
        let path = folder.join(name);
        if std::env::var_os("BROTOOLS_WRITE_SAMPLES").is_some() {
            fs::write(&path, &raw).unwrap();
        }
        assert!(fs::read(&path).unwrap() == raw, "{name}");
    }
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
    assert_eq!((lost, named), (vec![], Strips::Wrong));
    assert!(bytes == raw);
    // Other edits are saved, and the next save names it again.
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    for name in ["One", "Two"] {
        let mono = now.tracks.iter_mut().find(|t| t.origin.is_some());
        mono.unwrap().name = name.into();
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert!(out.strips == Strips::Wrong && out.bytes != raw);
        original.replace(out).unwrap();
    }
}
#[test]
fn a_playlist_of_nobody_alone_is_no_fault() {
    let blocks = nobody(5);
    all_stay("nobody", &blocks);
    let raw = document(&blocks, 0xc5);
    let (bytes, lost, named) = kept(&raw);
    assert_eq!((lost, named), (vec![], Strips::Fine));
    assert!(bytes == raw);
}
#[test]
fn other_playlists_have_to_fit_their_rows() {
    let several = |more: &[_], rows| resized(several(more), rows);
    for (what, blocks, wrong) in [
        (
            "a gap",
            several(&[("Mono", 2), ("Wide", 4)], 4),
            Strips::Fine,
        ),
        (
            "too few rows",
            several(&[("Mono", 2), ("Wide", 3)], 3),
            Strips::Fine,
        ),
        ("one of nobody", several(&[("Mono", 3)], 4), Strips::Fine),
        // The last track went, and the row of the other playlist went down.
        (
            "behind the last row",
            several(&[("Mono", 4)], 4),
            Strips::Wrong,
        ),
    ] {
        all_stay(what, &blocks);
        let raw = document(&blocks, 0xc5);
        let (bytes, lost, named) = kept(&raw);
        assert_eq!((lost, named), (vec![], wrong), "{what}");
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
    assert_eq!((lost, named), (vec![], Strips::Fine));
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

#[test]
fn clips_without_a_track_are_named() {
    let song = Song::new(&document(&sample(), 0xc5));
    let (first, original) = song.open();
    let mut now = first.clone();
    // The first one was drawn out by the crossfade behind it. The file has none
    // as long as that.
    let clips = first.tracks.iter().flat_map(|t| &t.clips);
    now.loose = clips.take(1).map(|c| c.off_track()).collect();
    assert_eq!((now.loose[0].offset, now.loose[0].frames), (1_000, 24_200));
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Clips without a track"]);
    assert!(out.bytes == original.rewrite(&first).unwrap().bytes);
}
#[test]
fn a_clip_taken_off_its_track_stays_in_the_list_of_the_file() {
    let raw = document(&sample(), 0xc5);
    let song = Song::new(&raw);
    let (first, original) = song.open();
    let mut now = first.clone();
    for track in &mut now.tracks {
        if track.clips.iter().any(|c| c.media.ends_with("Wide.wav")) {
            track.clips.clear();
        }
    }
    now.keep_listed(&first);
    let [wide] = &now.loose[..] else {
        panic!("{:?}", now.loose)
    };
    assert!(wide.media.ends_with("Wide.wav") && wide.props.channel.is_none());
    let out = original.rewrite(&now).unwrap();
    assert!(out.missing.is_empty(), "{:?}", out.missing);
    let count = |bytes: &[u8]| Document::decode(bytes).unwrap().clips.len();
    assert!(count(&out.bytes) >= count(&raw));
}

#[test]
fn only_clips_that_the_file_really_lists_are_not_named() {
    use brotools_engine::{Clip, GainPoint, Side};
    // The list has parts a and b of Mono.wav, and w.L and w.R of Wide.wav.
    let song = Song::new(&document(&sample(), 0xc5));
    let (first, original) = song.open();
    let clip = |file: &str| {
        let clips = first.tracks.iter().flat_map(|t| &t.clips);
        let clip = clips.clone().find(|c| c.media.ends_with(file)).unwrap();
        let mut clip = clip.off_track();
        if file == "Mono.wav" {
            // On its track it reaches into the crossfade.
            (clip.offset, clip.frames) = (1_000, 24_000);
        }
        clip
    };
    let told = |clip: Clip| {
        let mut now = first.clone();
        now.loose = vec![clip];
        let missing = original.rewrite(&now).unwrap().missing;
        assert!(missing.iter().all(|m| m == "Clips without a track"));
        !missing.is_empty()
    };
    type Change = fn(&mut Clip);
    let of = |file: &str, change: Change| {
        let mut clip = clip(file);
        change(&mut clip);
        told(clip)
    };
    // Whole stereo, one side of it, and a mono part.
    for (file, change) in [
        ("Wide.wav", (|_| {}) as Change),
        ("Wide.wav", |c| c.props.channel = Some(0)),
        ("Wide.wav", |c| c.props.channel = Some(1)),
        ("Mono.wav", |_| {}),
        // This is what the part is called there.
        ("Mono.wav", |c| c.props.name = Some("a".into())),
        ("Wide.wav", |c| c.props.name = Some("w".into())),
    ] {
        assert!(!of(file, change), "{file}");
    }
    for (file, change) in [
        ("Mono.wav", (|c| c.frames -= 1) as Change),
        ("Mono.wav", |c| c.offset += 1),
        ("Mono.wav", |c| c.gain = 0.5),
        ("Mono.wav", |c| c.props.name = Some("b".into())),
        ("Mono.wav", |c| c.props.color = Some([1, 2, 3])),
        // Flat at one, with a line on top.
        ("Mono.wav", |c| {
            let point = |frame, gain| GainPoint {
                frame,
                gain,
                step: false,
            };
            c.props.line = [point(1_000, 1.), point(20_000, 0.25)].into();
        }),
        // Two files that nobody called the sides of one sound.
        ("Mono.wav", |c| {
            c.right = Some(Side {
                media: c.media.clone(),
                sha256: c.sha256.clone(),
            });
        }),
        ("Mono.wav", |c| c.media = "Elsewhere.wav".into()),
    ] {
        assert!(of(file, change), "{file}");
    }
}

#[test]
fn two_mono_clips_of_the_file_are_no_stereo_clip() {
    use brotools_engine::Side;
    // Left and right of one sound by their names, and one that is of neither.
    let names = [("One.L.wav", "x.L"), ("One.R.wav", "x.R"), ("Two.wav", "y")];
    let mut parts = sample();
    let mut files = vec![("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)];
    files.extend(names.iter().map(|n| (n.0, 1, 9_000)));
    parts[0] = media(&files);
    let mut clips = vec![
        clip("a", 1000, 24_000, 0, 0),
        clip("b", 40_000, 10_000, 0, 0),
        clip("w.L", 0, 48_000, 1, 0),
        clip("w.R", 0, 48_000, 1, 1),
    ];
    clips.extend(
        (2..)
            .zip(&names)
            .map(|(n, name)| clip(name.1, 0, 9_000, n, 0)),
    );
    parts[1] = list(0x262a, &clips);
    let lane = |clip| playlist(0x1052, 0x1050, "Mono", &[At(clip, 24_000, PLAIN)]);
    parts[3] = list(0x1054, &[lane(4), lane(5), lane(6)]);
    parts[4] = list(
        0x1015,
        &[track("P", &[0]), track("Q", &[1]), track("S", &[2])],
    );
    let raw = document(&parts, 0xc5);
    let song = Song::new_with(&raw, |audio| {
        for (name, _) in names {
            wav(&audio.join(name), 1, 9_000);
        }
    });
    let (first, original) = song.open();
    let find = |file: &str| {
        let mut clips = first.tracks.iter().flat_map(|t| &t.clips);
        clips.find(|c| c.media.ends_with(file)).unwrap().off_track()
    };
    for (left, right, told) in [
        ("One.L.wav", "One.R.wav", false),
        ("One.R.wav", "One.L.wav", true),
        ("One.L.wav", "Two.wav", true),
        ("Two.wav", "One.R.wav", true),
    ] {
        let (mut clip, other) = (find(left), find(right));
        clip.right = Some(Side {
            media: other.media,
            sha256: other.sha256,
        });
        let mut now = first.clone();
        now.loose = vec![clip];
        let missing = original.rewrite(&now).unwrap().missing;
        assert_eq!(!missing.is_empty(), told, "{left} {right} {missing:?}");
    }
}

#[test]
fn two_takes_of_one_name_are_told_even_if_a_side_of_each_would_fit() {
    use brotools_engine::Side;
    let files = [
        "A.L.wav",
        "A.R.wav",
        "B.L.wav",
        "B.R.wav",
        "Left.wav",
        "Right.wav",
    ];
    let mut parts = sample();
    let mut all = vec![("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)];
    all.extend(files.iter().map(|n| (*n, 1, 9_000)));
    parts[0] = media(&all);
    let mut clips = vec![
        clip("a", 1000, 24_000, 0, 0),
        clip("b", 40_000, 10_000, 0, 0),
        clip("w.L", 0, 48_000, 1, 0),
        clip("w.R", 0, 48_000, 1, 1),
    ];
    // Both takes and the last pair are called the same, but only the last is long.
    for (n, name) in ["Room.L", "Room.R", "Room.L", "Room.R"].iter().enumerate() {
        clips.push(clip(name, 0, 8_000, n as u32 + 2, 0));
    }
    clips.push(clip("Room.L", 0, 9_000, 6, 0));
    clips.push(clip("Room.R", 0, 9_000, 7, 0));
    parts[1] = list(0x262a, &clips);
    let lane = |clip| playlist(0x1052, 0x1050, "Mono", &[At(clip, 24_000, PLAIN)]);
    parts[3] = list(0x1054, &(4..10).map(lane).collect::<Vec<_>>());
    let rows = (0..6).map(|n| track(&format!("T{n}"), &[n]));
    parts[4] = list(0x1015, &rows.collect::<Vec<_>>());
    let song = Song::new_with(&document(&parts, 0xc5), |audio| {
        for name in files {
            wav(&audio.join(name), 1, 9_000);
        }
    });
    let (first, original) = song.open();
    let find = |file: &str| {
        let mut clips = first.tracks.iter().flat_map(|t| &t.clips);
        clips.find(|c| c.media.ends_with(file)).unwrap().off_track()
    };
    for (left, right, told) in [
        // Nothing in the file says which two of the four belong together.
        ("A.L.wav", "B.R.wav", true),
        ("A.L.wav", "A.R.wav", true),
        ("Left.wav", "Right.wav", false),
    ] {
        let (mut clip, other) = (find(left), find(right));
        clip.right = Some(Side {
            media: other.media,
            sha256: other.sha256,
        });
        let mut now = first.clone();
        now.loose = vec![clip];
        let missing = original.rewrite(&now).unwrap().missing;
        assert_eq!(!missing.is_empty(), told, "{left} {right} {missing:?}");
    }
}
