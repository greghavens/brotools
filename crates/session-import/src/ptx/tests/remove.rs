//! Tracks taken out of a session.
use super::super::{Before, mixer::Kind};
use super::index::{Song, tables_with};
use super::order::{
    GROUPS, HELD, LISTS, MASTER, PATHS, PORTS, bused, folder, group, group_of, held, indexed,
    instruments, into_strips, layout_with, linked, names, numbered, odd_layouts, over_both, put,
    several, strip, tables,
};
use super::seen::{SURFACE, bare};
use super::*;

/// Deletes tracks the way the app does, once nothing plays into them.
pub(super) fn delete(now: &mut Session, gone: &[&str]) {
    let own = |n: &str| gone.contains(&n.trim_end_matches(" inserts"));
    for track in &mut now.tracks {
        if track.routing.output.as_deref().is_some_and(own) {
            track.routing.output = None;
        }
        track.routing.sends.retain(|s| !own(&s.bus));
    }
    let tracks = now.tracks.iter().enumerate().filter(|t| own(&t.1.name));
    let tracks = tracks.map(|t| t.0).collect();
    now.delete_tracks(&tracks, false).unwrap();
}
fn find(blocks: &mut [Vec<u8>], kind: u16) -> &mut Vec<u8> {
    let mut all = blocks.iter_mut();
    all.find(|b| b[7..9] == kind.to_le_bytes()).unwrap()
}
fn with_groups(folders: &[Vec<u8>], groups: &[Vec<u8>]) -> Vec<u8> {
    let mut blocks = tables(folders);
    *find(&mut blocks, 0x202b) = super::order::table(groups);
    document(&blocks, 0xc5)
}

#[test]
fn any_track_can_go() {
    let raw = document(&tables(&[]), 0xc5);
    let sets: [(&[&str], &[&str]); 7] = [
        (&["Hall"], &["Hall"]),
        (&["Mono"], &["Mono"]),
        (&["Wide"], &["Wide"]),
        (&["Room"], &["Room"]),
        (&["Master Fader"], &["Master"]),
        (&["Mono", "Wide"], &["Mono", "Wide"]),
        (
            &["Hall", "Wide", "Master Fader"],
            &["Hall", "Wide", "Master"],
        ),
    ];
    for (gone, listed) in sets {
        let song = Song::new(&raw);
        let (mut now, mut original) = song.open();
        let first = now.clone();
        delete(&mut now, gone);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new(), "{gone:?}");
        assert_eq!(check::order::shortened(&raw, &out.bytes), listed);
        assert!(indexed(&out.bytes) == out.bytes, "{gone:?}");
        assert!(out.reopened == now);
        let again = Song::new(&out.bytes);
        assert_eq!(names(&again.open().0), names(&now));
        // Every save starts from the first file, so they can all come back.
        original.replace(out).unwrap();
        let out = original.rewrite(&first).unwrap();
        assert!(out.bytes == raw && out.missing.is_empty());
    }
}
#[test]
fn a_stereo_track_goes_with_all_that_shows_it() {
    let mut blocks = tables(&[]);
    // Its sides differ, so that they are tracks of their own next to it.
    let side = |n, beat| At(n, MUSICAL | (ORIGIN + beat * BEAT), PLAIN);
    let lists = [
        ("Mono", At(0, 0, PLAIN)),
        ("Wide", side(2, 2)),
        ("Wide", side(3, 3)),
    ];
    let lists = lists.map(|(name, at)| playlist(0x1052, 0x1050, name, &[at]));
    *find(&mut blocks, 0x1054) = list(0x1054, &lists);
    let raw = document(&blocks, 0xc5);
    for (gone, listed, missing) in [
        (&["Wide · L"][..], &[][..], &["Wide · L: removed track"][..]),
        (&["Wide · R"], &[], &["Wide · R: removed track"]),
        (
            &["Wide · L", "Wide · R"],
            &[],
            &["Wide · L: removed track", "Wide · R: removed track"],
        ),
        // Nothing leads the sides into it any more.
        (
            &["Wide"],
            &[],
            &[
                "Wide · L: output and sends",
                "Wide · R: output and sends",
                "Wide: removed track",
            ],
        ),
        (&["Wide", "Wide · L", "Wide · R"], &["Wide"], &[]),
    ] {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        let before = now.tracks.len();
        delete(&mut now, gone);
        assert_eq!(now.tracks.len(), before - gone.len());
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, missing);
        assert_eq!(check::order::shortened(&raw, &out.bytes), listed);
    }
}
#[test]
fn a_shared_playlist_stays_with_the_other_track() {
    let mut blocks = tables(&[]);
    let audio = [track("Mono", &[1, 2]), track("Wide", &[1, 2])];
    *find(&mut blocks, 0x1015) = list(0x1015, &audio);
    let raw = document(&blocks, 0xc5);
    for gone in ["Mono", "Wide"] {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, &[gone]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::shortened(&raw, &out.bytes), [gone]);
        assert!(indexed(&out.bytes) == out.bytes);
    }
}
#[test]
fn tracks_go_with_other_edits() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Mono"]);
    put(&mut now, &["Keys", "Wide", "Room", "Master Fader"]);
    let wide = now.tracks.iter_mut().find(|t| t.name == "Wide").unwrap();
    wide.gain = 0.5;
    wide.name = "Something longer".into();
    wide.clips.iter_mut().for_each(|c| c.start += 48_000);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert!(out.reopened == now);
    let shown = Song::new(&out.bytes).open().0;
    let left = ["Keys", "Something longer", "Room", "Master Fader"];
    assert_eq!(names(&shown)[..4], left);
}
#[test]
fn a_lost_edit_does_not_bring_tracks_back() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    now.tracks[0].gain = 0.5;
    let out = original.rewrite(&now).unwrap();
    original.replace(out).unwrap();
    delete(&mut now, &["Mono"]);
    // No fader goes this far, so this save has to fall back.
    let hall = now.tracks.iter_mut().find(|t| t.name == "Hall").unwrap();
    hall.gain = 100.;
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Hall: fader"]);
    let shown = Song::new(&out.bytes).open().0;
    assert!(shown.tracks.iter().all(|t| t.name != "Mono"));
    let hall = shown.tracks.iter().find(|t| t.name == "Hall").unwrap();
    assert!((hall.gain - 0.5).abs() < 0.01);
}
#[test]
fn a_track_that_has_to_stay_keeps_no_other() {
    // Room would leave its group empty.
    let all = [group("All", &[0, 1, 2, 3, 4, 5]), group("One", &[3])];
    let raw = with_groups(&[], &all);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Room", "Hall", "Wide"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Room: removed track"]);
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Hall", "Wide"]);
}
#[test]
fn folders_go_with_their_tracks() {
    // Hall holds Mono and Wide, and Room holds Keys.
    let raw = document(&tables(&[folder(1, &[2, 3]), folder(4, &[5])]), 0xc5);
    let cases: [(&[&str], &[&str], &[&str]); 4] = [
        (&["Mono"], &["Mono"], &[]),
        (&["Hall", "Mono", "Wide"], &["Hall", "Mono", "Wide"], &[]),
        // The folder would be empty, or its tracks in none.
        (&["Mono", "Wide"], &["Mono"], &["Wide"]),
        (&["Hall"], &[], &["Hall"]),
    ];
    for (gone, listed, stay) in cases {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, gone);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(check::order::shortened(&raw, &out.bytes), listed);
        let named = |l: &String| {
            let left = stay.iter().any(|s| l.starts_with(s)) && l.ends_with(": removed track");
            // The file has them in the folder that it keeps.
            left || gone == ["Hall"] && l.ends_with(": place in a folder")
        };
        assert_eq!(out.missing.is_empty(), stay.is_empty());
        assert!(out.missing.iter().all(named), "{:?}", out.missing);
    }
}
#[test]
fn the_instrument_with_the_tempo_stays() {
    let raw = document(&instruments(0), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Bass"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Bass"]);
    let (mut now, _) = song.open();
    now.tracks.retain(|t| t.name != "Keys");
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Keys: removed track"]);
    assert!(out.bytes == raw);
}

/// None of these can go, and all else is saved.
fn keeps_its_tracks(what: &str, blocks: &[Vec<u8>], gone: &[&str]) {
    let raw = document(blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    let last = now.tracks.last_mut().unwrap();
    assert!(!gone.contains(&last.name.as_str()));
    let mono = now.tracks.iter_mut().find(|t| t.name == "Wide").unwrap();
    mono.gain = 0.5;
    delete(&mut now, gone);
    let out = original.rewrite(&now).unwrap();
    let named = gone.iter().map(|n| format!("{n}: removed track"));
    let why = what.contains("group").then(|| GROUPS.to_owned());
    assert_eq!(out.missing, named.chain(why).collect::<Vec<_>>(), "{what}");
    assert!(out.bytes != raw && out.bytes.len() == raw.len());
}
#[test]
fn an_unknown_layout_keeps_its_tracks() {
    for (what, kind, edit) in odd_layouts() {
        let mut blocks = tables(&[]);
        edit(find(&mut blocks, kind));
        keeps_its_tracks(what, &blocks, &["Hall", "Room"]);
        // Not even a track that has nothing to do with it.
        keeps_its_tracks(what, &blocks, &["Mono"]);
    }
    // Numbers in a window layout that are there twice, or beyond the tracks.
    for numbers in [[3, 0, 5, 1, 4, 3], [3, 0, 6, 1, 4, 2]] {
        let mut blocks = tables(&[]);
        *find(&mut blocks, 0x2587) = layout_with(&numbers);
        keeps_its_tracks("windows", &blocks, &["Mono"]);
    }
    // Numbers that count in another way.
    let mut blocks = tables(&[]);
    numbered(&mut blocks, [1, 3, 2, 4, 5, 6]);
    keeps_its_tracks("numbers", &blocks, &["Hall", "Room"]);
    // Ends of audio tracks with a number more, one less, and a flag of their own.
    let wide = track("Wide", &[1, 2]);
    let more = [
        &wide[9..wide.len() - 5],
        &[1, 0, 0, 0],
        &wide[wide.len() - 5..],
    ]
    .concat();
    let less = wide[9..wide.len() - 9].to_vec();
    let mut other = wide[9..].to_vec();
    *other.last_mut().unwrap() = 1;
    // One of the flags between the identifier and the second numbers.
    let mut flags = wide[9..].to_vec();
    let at = flags.len() - 5 - 8 - 6;
    flags[at] = 1;
    for (what, end) in [
        ("more", more),
        ("less", less),
        ("other", other),
        ("flags", flags),
    ] {
        let audio = [track("Mono", &[0]), block(0x1014, 6, &end)];
        *find(&mut blocks, 0x1015) = list(0x1015, &audio);
        numbered(&mut blocks, [1, 2, 3, 4, 5, 6]);
        keeps_its_tracks(what, &blocks, &["Mono"]);
    }
}
#[test]
fn both_ends_of_audio_tracks_are_known() {
    let mut blocks = tables(&[]);
    let wide = track("Wide", &[1, 2]);
    let old = &wide[9..wide.len() - 13];
    let new = [&wide[9..], &[0]].concat();
    for end in [old, &new] {
        let audio = [track("Mono", &[0]), block(0x1014, 6, end)];
        *find(&mut blocks, 0x1015) = list(0x1015, &audio);
        let raw = document(&blocks, 0xc5);
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, &["Mono"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert_eq!(check::order::shortened(&raw, &out.bytes), ["Mono"]);
    }
}
#[test]
fn tracks_close_ranks_in_window_layouts() {
    let raw = document(&tables(&[]), 0xc5);
    assert_eq!(check::order::tracks(&raw).layouts, [[3, 0, 5, 1, 4, 2]]);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Mono", "Room"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(check::order::tracks(&out.bytes).layouts, [[1, 3, 2, 0]]);
}
#[test]
fn hidden_tracks_stay_without_a_number() {
    let mut blocks = tables(&[]);
    numbered(&mut blocks, [1, 0, 0, 2, 3, 4]);
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Mono", "Room"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert_eq!(check::order::tracks(&out.bytes).numbers, [1, 0, 2, 3]);
}
#[test]
fn a_folder_goes_beside_a_track_that_stays() {
    let groups = [group("All", &[0, 1, 2, 3, 4, 5]), group("One", &[3])];
    let raw = with_groups(&[folder(1, &[2, 3])], &groups);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Mono", "Wide", "Room"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Room: removed track"]);
    let gone = check::order::shortened(&raw, &out.bytes);
    assert_eq!(gone, ["Hall", "Mono", "Wide"]);
}
#[test]
fn a_folder_goes_between_tracks_that_stay() {
    // Hall and Room are all of a group each, and Mono holds Wide.
    let groups = [group("One", &[0]), group("Two", &[3])];
    let raw = with_groups(&[folder(2, &[3])], &groups);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Mono", "Wide", "Room"]);
    let out = original.rewrite(&now).unwrap();
    let named = ["Hall: removed track", "Room: removed track"];
    assert_eq!(out.missing, named);
    let gone = check::order::shortened(&raw, &out.bytes);
    assert_eq!(gone, ["Mono", "Wide"]);
}
#[test]
fn folders_in_folders_go_as_far_as_they_can() {
    // Hall holds Mono, Wide and Room, and Room holds Keys, which nobody deletes.
    let nested = [folder(1, &[2, 3, 4]), folder(4, &[5])];
    let groups = [group("One", &[1]), group("All", &[0, 1, 2, 3, 4, 5])];
    let raw = with_groups(&nested, &groups);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Mono", "Wide", "Room"]);
    let out = original.rewrite(&now).unwrap();
    let named = ["Hall", "Mono", "Room"].map(|n| format!("{n}: removed track"));
    assert_eq!(out.missing[0], "Keys: place in a folder");
    assert_eq!(out.missing[1..], named);
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Wide"]);
    assert!(indexed(&out.bytes) == out.bytes);
}
#[test]
fn a_group_keeps_one_of_two() {
    let groups = [group("Two", &[0, 3]), group("All", &[0, 1, 2, 3, 4, 5])];
    let raw = with_groups(&[], &groups);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Room"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Room: removed track"]);
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Hall"]);
}
#[test]
fn odd_audio_and_the_tempo_hold_no_other_track_back() {
    let mut blocks = tables(&[]);
    let mut wide = track("Wide", &[1, 2]);
    *wide.last_mut().unwrap() = 1;
    *find(&mut blocks, 0x1015) = list(0x1015, &[track("Mono", &[0]), wide]);
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Mono"]);
    now.tracks.retain(|t| t.name != "Keys");
    let out = original.rewrite(&now).unwrap();
    let named = ["Mono: removed track", "Keys: removed track"];
    assert_eq!(out.missing, named);
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Hall"]);
}
#[test]
fn a_folder_that_stays_keeps_one_track() {
    let groups = [group("One", &[0]), group("All", &[0, 1, 2, 3, 4, 5])];
    let raw = with_groups(&[folder(1, &[2, 3])], &groups);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall", "Mono", "Wide"]);
    let out = original.rewrite(&now).unwrap();
    // A stereo track that stays is named with its sides.
    let named = ["Hall", "Wide", "Wide · L", "Wide · R"].map(|n| format!("{n}: removed track"));
    assert_eq!(out.missing, named);
    assert_eq!(check::order::shortened(&raw, &out.bytes), ["Mono"]);
}
#[test]
fn unclear_inputs_hold_all_tracks_back() {
    let raw = document(&instruments(3), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Bass", "Mono"]);
    let out = original.rewrite(&now).unwrap();
    let named = ["Mono: removed track", "Bass: removed track", LISTS];
    assert_eq!(out.missing, named);
    assert!(out.bytes == raw);
}
#[test]
fn tracks_stay_in_rows_that_may_be_named() {
    // The second number is a height. Rows ahead have to stay as well.
    let none = u16::MAX;
    for (one, two, last) in [(0, none, 0), (1, 43, 1), (2, 61, 2), (3, 23, 3)] {
        let mut blocks = tables(&[]);
        into_strips(&mut blocks, |n| match n {
            4 => super::held(one, two),
            _ => super::held(u16::MAX, u16::MAX),
        });
        let raw = document(&blocks, 0xc5);
        let song = Song::new(&raw);
        let (first, original) = song.open();
        for (row, gone) in names(&first)[..4].iter().enumerate() {
            let mut now = first.clone();
            delete(&mut now, &[gone]);
            let out = original.rewrite(&now).unwrap();
            let why = [format!("{gone}: removed track"), HELD.to_owned()];
            let named = if row <= last { &why[..] } else { &[] };
            // A stereo track is named with its sides.
            let sides = |l: &&String| !l.contains(" · ");
            let shown = out.missing.iter().filter(sides).collect::<Vec<_>>();
            assert_eq!(
                shown,
                named.iter().collect::<Vec<_>>(),
                "{one} {two} {gone}"
            );
            assert_eq!(out.bytes == raw, row <= last);
        }
        // Others can move around them.
        let mut order = names(&first);
        order.truncate(6);
        let mut order = order.into_iter().map(String::from).collect::<Vec<_>>();
        order.swap(4, 5);
        let mut now = first.clone();
        put(
            &mut now,
            &order.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        order.swap(last, 5);
        let mut now = first.clone();
        put(
            &mut now,
            &order.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order", HELD]);
    }
}
#[test]
fn unknown_numbers_in_strips_keep_all_tracks() {
    let good = super::held(u16::MAX, u16::MAX);
    let at = |n: usize| 9 + 1 + 9 + 4 + n;
    let bad = [2, 6, 8, 9, 10, 13].map(|n| {
        let mut one = good.clone();
        one[at(n)] ^= 1;
        one
    });
    let mut longer = bad.to_vec();
    longer.push(block(0x2580, 1, &[&good[9..], &[0, 0]].concat()));
    longer.push(block(0x2580, 1, &good[9..23]));
    longer.push(block(0x2580, 1, &[0; 4]));
    longer.push(super::held(u16::MAX, 2));
    // Rows that no track has.
    longer.extend([6, 7, 1000, u16::MAX - 1].map(|row| super::held(row, 43)));
    for (n, odd) in longer.iter().enumerate() {
        let mut blocks = tables(&[]);
        into_strips(
            &mut blocks,
            |n| if n == 4 { odd.clone() } else { good.clone() },
        );
        let raw = document(&blocks, 0xc5);
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, &["Room"]);
        let out = original.rewrite(&now).unwrap();
        let why = "Tracks cannot be moved or removed in this Pro Tools file, because its tracks \
                   have an unknown layout";
        assert_eq!(out.missing, ["Room: removed track", why], "{n}");
        assert!(out.bytes == raw);
        let (mut now, original) = song.open();
        let order = ["Mono", "Hall", "Wide", "Room", "Keys", "Master Fader"];
        put(&mut now, &order);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order", why], "{n}");
        assert!(out.bytes == raw);
    }
    // Plug-ins can have anything in their settings.
    let mut blocks = tables(&[]);
    into_strips(&mut blocks, |_| {
        super::seen::settings(&block(0x2580, 1, &[0; 4]))
    });
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Room"]);
    assert_eq!(
        original.rewrite(&now).unwrap().missing,
        Vec::<String>::new()
    );
}
#[test]
fn a_row_is_held_although_the_track_that_says_so_goes() {
    // Room is the only one to name the row of Mono.
    let mut blocks = tables(&[]);
    into_strips(&mut blocks, |n| match n {
        3 => super::held(1, 43),
        _ => super::held(u16::MAX, u16::MAX),
    });
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    for (order, held) in [
        (["Hall", "Wide", "Mono", "Keys", "Master Fader"], true),
        (["Hall", "Mono", "Keys", "Wide", "Master Fader"], false),
    ] {
        let (mut now, original) = song.open();
        delete(&mut now, &["Room"]);
        put(&mut now, &order);
        let out = original.rewrite(&now).unwrap();
        let lost: &[&str] = if held { &["Track order", HELD] } else { &[] };
        assert_eq!(out.missing, lost);
        let again = Song::new(&out.bytes);
        let (saved, _) = again.open();
        let old = ["Hall", "Mono", "Wide", "Keys", "Master Fader"];
        assert_eq!(names(&saved)[..5], if held { old } else { order });
    }
}
#[test]
fn a_kept_track_can_push_another_out_of_a_held_row() {
    // Keys is all of a group, which keeps it. Since the save before it is behind the
    // master, and follows that ahead of the row of Wide.
    let mut blocks = tables(&[]);
    *find(&mut blocks, 0x202b) = super::order::table(&[group("One", &[4])]);
    into_strips(&mut blocks, |_| super::held(2, u16::MAX));
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let first = ["Hall", "Mono", "Wide", "Room", "Master Fader", "Keys"];
    let change = |now: &mut Session| {
        now.tracks.retain(|t| t.name != "Keys");
        put(now, &["Master Fader", "Mono", "Wide", "Room", "Hall"]);
    };
    let left = over_both(&song, &raw, &first, |_| (), change);
    assert_eq!(left[..6], first);
    assert_eq!(left[6..], ["Track order", "Keys: removed track", HELD]);
}
#[test]
fn a_held_row_is_no_reason_for_tracks_behind_it() {
    // Room is all of a group, which keeps it.
    let mut blocks = tables(&[]);
    *find(&mut blocks, 0x202b) = super::order::table(&[group("One", &[3])]);
    into_strips(&mut blocks, |_| super::held(0, u16::MAX));
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Room"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Room: removed track"]);
    assert!(out.bytes == raw);
}
#[test]
fn many_tracks_go_beside_one_that_stays() {
    let buses = (0..100).map(|n| format!("Bus {n:02}")).collect::<Vec<_>>();
    let all = ["Mono", "Wide", "Keys"].into_iter();
    let all = all.chain(buses.iter().map(String::as_str)).zip(1..);
    let mut blocks = tables_with(mixer::names::with(&all.collect::<Vec<_>>()));
    let one = [&1u32.to_le_bytes()[..], &group("One", &[53])].concat();
    blocks.push(block(0x202b, 1, &[&one[..], &one, &[0, 0]].concat()));
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    let half = buses.iter().step_by(2).map(String::as_str);
    let half = half.collect::<Vec<_>>();
    delete(&mut now, &half);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Bus 50: removed track"]);
    let gone = check::order::shortened(&raw, &out.bytes);
    assert!(gone.len() == 49 && !gone.contains(&"Bus 50".to_owned()));
    assert!(indexed(&out.bytes) == out.bytes);
}
#[test]
fn a_bus_made_up_on_opening_is_no_removed_track() {
    let raw = document(&bused(), 0xc5);
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    assert!(!names(&now).contains(&"No output"));
    delete(&mut now, &["Hall", "Room"]);
    // Mono still plays into their bus in the file, and nobody hears it.
    for _ in 0..2 {
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Mono: output and sends"]);
        assert_eq!(check::order::shortened(&raw, &out.bytes), ["Hall", "Room"]);
        assert!(names(&out.reopened).contains(&"No output"));
        original.replace(out).unwrap();
    }
    // Opened with that bus, the session has it to lose.
    let bytes = original.rewrite(&now).unwrap().bytes;
    let song = Song::new(&bytes);
    let (mut now, original) = song.open();
    delete(&mut now, &["No output"]);
    let mut lost = original.rewrite(&now).unwrap().missing;
    lost.sort();
    assert_eq!(lost, ["Mono: output and sends", "No output: removed track"]);
}
#[test]
fn a_new_send_loses_only_the_mute_moves_it_has() {
    let raw = document(&bused(), 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    let mono = now.tracks.iter().position(|t| t.name == "Mono").unwrap();
    now.tracks[mono].routing.sends.push(brotools_engine::Send {
        bus: "Hall".into(),
        gain: 1.,
        ..Default::default()
    });
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Mono: output and sends"]);
    let send = now.tracks[mono].routing.sends.last_mut().unwrap();
    send.mute_points = vec![brotools_engine::MutePoint {
        frame: 0,
        mute: true,
    }]
    .into();
    let mut lost = original.rewrite(&now).unwrap().missing;
    lost.sort();
    let wanted = ["Mono: mute automation of sends", "Mono: output and sends"];
    assert_eq!(lost, wanted);
}
#[test]
fn saving_again_keeps_what_went_and_what_stayed() {
    let groups = [group("All", &[0, 1, 2, 3, 4, 5]), group("One", &[3])];
    let raw = with_groups(&[], &groups);
    let song = Song::new(&raw);
    let (mut now, mut original) = song.open();
    now.tracks[0].gain = 0.5;
    let out = original.rewrite(&now).unwrap();
    original.replace(out).unwrap();
    delete(&mut now, &["Room", "Mono"]);
    // No fader goes this far.
    now.tracks[0].gain = 100.;
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Hall: fader", "Room: removed track"]);
    let bytes = out.bytes.clone();
    assert_eq!(check::order::tracks(&bytes).order.len(), 5);
    original.replace(out).unwrap();
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Hall: fader", "Room: removed track"]);
    assert!(out.bytes == bytes);
}

/// Deletes every third audio track and instrument of a real session, and then
/// every third auxiliary.
pub(super) fn survives_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    if check::order::tracks(raw).surface {
        let kinds = [Kind::Audio, Kind::Auxiliary];
        let (now, names) = thinned(audio, raw, &project, &kinds);
        let (bytes, lost) = saved(raw, audio, &project, &now);
        let stay = lost.iter().filter(|l| l.ends_with(": removed track"));
        assert_eq!(stay.count(), names.iter().map(|n| n.1.len()).sum::<usize>());
        assert!(lost.contains(&SURFACE.into()) && bytes == raw);
        println!("control surface: none of {} deleted", names.len());
        return survives_saving(song, audio, &bare(raw));
    }
    for (what, kinds) in [
        ("sources", [Kind::Audio, Kind::Instrument]),
        ("buses", [Kind::Auxiliary; 2]),
    ] {
        let (now, names) = thinned(audio, raw, &project, &kinds);
        let (bytes, lost) = saved(raw, audio, &project, &now);
        let gone = check::order::shortened(raw, &bytes);
        super::stale::is_told_only_if_it_is_there(&bytes);
        numbers::comes_right(audio, raw, &bytes);
        // Every one that stayed is named, and no other.
        let mut left = gone.clone();
        let mut stay = Vec::new();
        for (name, tracks) in &names {
            match left.iter().position(|g| g == name) {
                Some(n) => drop(left.remove(n)),
                None => {
                    println!("  stays: {name}, {}", why_it_stays(raw, name));
                    stay.extend(tracks.iter().map(|t| format!("{t}: removed track")));
                }
            }
        }
        let mut named = lost.clone();
        named.retain(|l| l.ends_with(": removed track"));
        named.sort();
        stay.sort();
        assert_eq!(named, stay);
        assert!(left.is_empty(), "{left:?}");
        println!(
            "{what}: {} of {} deleted, {} lost",
            gone.len(),
            names.len(),
            lost.len()
        );
        let mut count = std::collections::BTreeMap::new();
        for line in &lost {
            let kind = line.rsplit_once(": ").map_or(line.as_str(), |l| l.1);
            *count.entry(kind).or_insert(0) += 1;
        }
        println!("  lost: {count:?}");
        // The reasons are given if they apply, and only then.
        let held = held_back(raw, &names);
        assert_eq!(lost.iter().any(|l| l == HELD), held);
        assert_eq!(
            lost.iter().any(|l| l == PORTS),
            !held && ported(raw, &names)
        );
        let owned = owning(raw, &names);
        assert_eq!(
            lost.iter().any(|l| l == PATHS),
            !held && !ported(raw, &names) && owned
        );
        for line in &lost {
            let known = [": removed track", ": output and sends"];
            let known = known.iter().any(|k| line.ends_with(k));
            assert!(
                known || ["Track order", PORTS, PATHS, HELD].contains(&line.as_str()),
                "{line}"
            );
        }
        let out = tempfile::tempdir().unwrap();
        let again = out.path().join("Again.ptx");
        fs::write(&again, &bytes).unwrap();
        let folder = out.path().join("New");
        convert(&again, audio, &folder).unwrap();
        check::matches(&bytes, &folder, audio);
    }
}
/// What a strip that stays is all of, or what else could keep it.
fn why_it_stays(raw: &[u8], name: &str) -> String {
    let doc = Document::decode(raw).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let n = strips.iter().position(|s| s.name == name).unwrap();
    let c = super::super::container::Container::parse(raw).unwrap();
    let ids = strips.iter().map(|s| s.id).collect::<Vec<_>>();
    let folders = super::super::order::folders(&c, &ids).unwrap();
    let groups = super::super::order::linked_groups(&c, &doc).unwrap();
    let own = check::order::tracks(raw);
    let of = |f: &&(usize, Vec<usize>)| f.1.contains(&n);
    let parent = folders.iter().find(of).map(|f| f.1.len());
    let sizes = groups.iter().filter(|g| g.tracks.contains(&n));
    let sizes = sizes.map(|g| g.tracks.len()).collect::<Vec<_>>();
    let inside = folders.iter().find(|f| f.0 == n).map(|f| f.1.len());
    let port = own.ported.contains(&strips[n].id);
    let held = own.held.last().is_some_and(|&last| n <= last);
    let paths = own.owners.contains(&strips[n].id);
    format!(
        "row {n}: one of {parent:?} in a folder, groups of {sizes:?}, holds {inside:?}, port {port}, paths {paths}, held {held}"
    )
}
/// Whether any of these strips is in a row that has to stay, or ahead of it.
fn held_back(raw: &[u8], names: &[(String, Vec<String>)]) -> bool {
    let last = check::order::tracks(raw).held.last().copied();
    let doc = Document::decode(raw).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let mut ahead = strips.iter().take(last.map_or(0, |n| n + 1));
    ahead.any(|s| names.iter().any(|n| n.0 == s.name))
}
/// Whether a list of MIDI inputs or outputs names any of these strips.
fn ported(raw: &[u8], names: &[(String, Vec<String>)]) -> bool {
    let named = check::order::tracks(raw).ported;
    let doc = Document::decode(raw).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let mut all = strips.iter().filter(|s| named.contains(&s.id));
    all.any(|s| names.iter().any(|n| n.0 == s.name))
}
/// Whether paths of the session belong to any of these strips.
fn owning(raw: &[u8], names: &[(String, Vec<String>)]) -> bool {
    let owners = check::order::tracks(raw).owners;
    let doc = Document::decode(raw).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let mut all = strips.iter().filter(|s| owners.contains(&s.id));
    all.any(|s| names.iter().any(|n| n.0 == s.name))
}
/// The session without some strips, and their names with those of their tracks.
type Thinned = (Session, Vec<(String, Vec<String>)>);
fn thinned(audio: &Path, raw: &[u8], project: &Path, kinds: &[Kind]) -> Thinned {
    let doc = Document::decode(raw).unwrap();
    let strips = &doc.mixer.as_ref().unwrap().as_ref().unwrap().strips;
    let place = super::super::Place::Keep(project);
    let opened = super::super::assemble(&doc, audio, true, place).unwrap();
    let mut now = opened.session;
    now.bind_media(project).unwrap();
    let first = strips.iter().position(|s| s.kind == Kind::Instrument);
    let own = (0..strips.len()).filter(|n| kinds.contains(&strips[*n].kind));
    let own = own.filter(|n| Some(*n) != first);
    let gone = own.skip(1).step_by(3).collect::<Vec<_>>();
    // Sides go with their track.
    let mut names = std::collections::BTreeSet::new();
    let mut last = (0, String::new());
    let mut of = std::collections::BTreeMap::<usize, Vec<String>>::new();
    now.tracks.retain(|t| {
        if let Some(home) = opened.homes.iter().find(|h| t.origin == Some(h.origin)) {
            last = (home.strip, t.name.trim_start().into());
        }
        let own = t.name.trim_start().strip_prefix(&last.1);
        let own = own.is_some_and(|o| ["", " · L", " · R"].contains(&o));
        let goes = gone.contains(&last.0) && own && t.origin.is_some();
        if goes {
            names.insert(t.name.clone());
            of.entry(last.0).or_default().push(t.name.clone());
        }
        !goes
    });
    for track in &mut now.tracks {
        let routing = &mut track.routing;
        routing.sends.retain(|s| !names.contains(&s.bus));
        routing.output = routing.output.take().filter(|n| !names.contains(n));
        for insert in &mut track.inserts {
            insert.key = insert.key.take().filter(|n| !names.contains(n));
        }
    }
    let tracks = |n: &usize| (strips[*n].name.clone(), of.remove(n).unwrap_or_default());
    (now, gone.iter().map(tracks).collect())
}

/// A track that has to stay keeps its saved name, whoever wants it now.
#[test]
fn a_kept_track_keeps_its_saved_name() {
    // Every track is all of a group here, so none can go.
    let raw = document(&held(&[]), 0xc5);
    let song = Song::new(&raw);
    let name = |now: &mut Session, from: &str, to: &str| {
        let mut tracks = now.tracks.iter_mut();
        tracks.find(|t| t.name == from).unwrap().name = to.into();
    };
    let all = ["Hall", "Mono", "Wide", "Room", "Keys", "Master Fader"];
    let first = |now: &mut Session| name(now, "Hall", "Lead");
    let saved = ["Lead", "Mono", "Wide", "Room", "Keys", "Master Fader"];
    let kept = ["Lead", "Lead · L", "Wide", "Room", "Keys", "Master Fader"];
    let both = ["Lead: name", "Lead: removed track"];
    let sides = [
        "Lead · L: output and sends",
        "Lead · R: output and sends",
        "Lead: name",
        "Lead: removed track",
    ];
    for (wishes, names, named) in [
        (&[("Mono", "Lead")][..], saved, &both[..]),
        // Room wants the name that Mono gets back.
        (
            &[("Mono", "Lead"), ("Room", "Mono")],
            saved,
            &["Lead: name", "Lead: removed track", "Mono: name"],
        ),
        // The sides of a stereo track have no names in the file.
        (&[("Wide", "Lead"), ("Mono", "Lead · L")], kept, &sides),
    ] {
        let mut left = over_both(&song, &raw, &all, first, |now| {
            now.tracks.retain(|t| t.name != "Lead");
            for (from, to) in wishes {
                name(now, from, to);
            }
        });
        assert_eq!(left[..6], names);
        left[6..].sort_unstable();
        assert_eq!(left[6..], *named);
    }
}
/// Nothing says yet how to take the other playlists of a track along.
#[test]
fn a_track_with_several_playlists_stays() {
    let raw = document(&several(&[("Keys", 2), ("Mono", 2)]), 0xc5);
    let song = Song::new(&raw);
    let (first, original) = song.open();
    let mut now = first.clone();
    delete(&mut now, &["Mono", "Wide", "Bass", "Hall"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(
        out.missing,
        ["Mono: removed track", "Old take: removed track"]
    );
    // The others go, and those that are left still have their playlists.
    let gone = check::order::shortened(&raw, &out.bytes);
    assert_eq!(gone, ["Bass", "Wide", "Hall"]);
    let mut now = first.clone();
    delete(&mut now, &["Mono"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(
        out.missing,
        ["Mono: removed track", "Old take: removed track"]
    );
    assert!(out.bytes == raw);
}
/// Makes the strip in this row one of a VCA master, which is no track here.
fn lead(blocks: &mut [Vec<u8>], row: usize) {
    let strips = find(blocks, 0x2624);
    let (a, z) = strip(strips, row);
    strips[a - 2..a].copy_from_slice(&0x261fu16.to_le_bytes());
    let own = check::blocks(strips, (a, z));
    let holder = own.iter().find(|b| b.0 == 0x200d).unwrap().1.0;
    strips[holder - 2..holder].copy_from_slice(&0x2515u16.to_le_bytes());
}
/// Hall, Mono, Wide, Room, Keys and Master Fader, with Room in charge of two.
fn with_master() -> Vec<u8> {
    let groups = [
        group("All", &[0, 1, 2, 3, 4, 5]),
        group_of("VCA", &[1, 4], 3),
    ];
    led_by(&groups)
}
fn led_by(groups: &[Vec<u8>]) -> Vec<u8> {
    let mut blocks = tables(&[]);
    *find(&mut blocks, 0x202b) = super::order::table(groups);
    lead(&mut blocks, 3);
    document(&blocks, 0xc5)
}
#[test]
fn tracks_go_beside_a_vca_master() {
    let raw = with_master();
    // Above the master, its first member, and below all of them.
    for gone in [
        &["Hall"][..],
        &["Mono"],
        &["Wide"],
        &["Master Fader"],
        &["Hall", "Mono", "Wide"],
    ] {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        assert!(now.tracks.iter().all(|t| t.name != "Room"));
        delete(&mut now, gone);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        let left = check::order::shortened(&raw, &out.bytes);
        assert_eq!(left.len(), gone.len());
        assert!(indexed(&out.bytes) == out.bytes);
    }
}
#[test]
fn tracks_move_around_a_vca_master() {
    let raw = with_master();
    for order in [
        ["Mono", "Hall", "Wide", "Keys", "Master Fader"],
        ["Master Fader", "Keys", "Wide", "Mono", "Hall"],
        ["Keys", "Hall", "Mono", "Wide", "Master Fader"],
    ] {
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        put(&mut now, &order);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
        assert!(check::order::reordered(&raw, &out.bytes) > 1);
        assert!(indexed(&out.bytes) == out.bytes);
    }
}
#[test]
fn a_vca_master_that_fits_is_no_reason() {
    // Hall is all of a group, which keeps it.
    let raw = led_by(&[group("One", &[0]), group_of("VCA", &[1, 4], 3)]);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Hall: removed track"]);
    assert!(out.bytes == raw);
}
#[test]
fn a_vca_master_has_to_match_its_groups() {
    // The same group with one of the ten bytes ahead of the row changed.
    let odd = |at: usize, value: u8| {
        let mut one = group_of("VCA", &[1, 4], 3);
        let ahead = one.windows(4).position(|w| w == [0xfe, 0xff, 0x19, 0x80]);
        one[ahead.unwrap() + at] = value;
        one
    };
    for (groups, vca, known) in [
        // Another track in charge, one that is not there, and none.
        (vec![group_of("VCA", &[1, 4], 2)], true, true),
        (vec![group_of("VCA", &[1, 4], 6)], true, true),
        (vec![group("All", &[1, 4])], true, true),
        // One in charge that is no master.
        (vec![group_of("VCA", &[1, 4], 3)], false, true),
        // Other bytes ahead of its row, or those of the other kind.
        (vec![odd(5, 1)], true, false),
        (vec![odd(2, 0x10)], true, false),
    ] {
        let mut blocks = tables(&[]);
        *find(&mut blocks, 0x202b) = super::order::table(&groups);
        if vca {
            lead(&mut blocks, 3);
        }
        let raw = document(&blocks, 0xc5);
        let song = Song::new(&raw);
        let (first, original) = song.open();
        let why = Some(if known { MASTER } else { GROUPS });
        let mut now = first.clone();
        delete(&mut now, &["Hall"]);
        let out = original.rewrite(&now).unwrap();
        let named = ["Hall: removed track"].into_iter().chain(why);
        assert_eq!(out.missing, named.collect::<Vec<_>>());
        assert!(out.bytes == raw);
        let mut now = first.clone();
        put(&mut now, &["Mono", "Hall", "Wide"]);
        let out = original.rewrite(&now).unwrap();
        let named = ["Track order"].into_iter().chain(why);
        assert_eq!(out.missing, named.collect::<Vec<_>>());
        assert!(out.bytes == raw);
    }
}
#[test]
fn unknown_bytes_in_a_plain_group_keep_the_tracks() {
    let mut one = group("Odd", &[1, 4]);
    let at = one.windows(4).position(|w| w == [0xfe, 0xff, 0x10, 0x80]);
    one[at.unwrap() + 2] = 0x19;
    let raw = with_groups(&[], &[one]);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Hall: removed track", GROUPS]);
    assert!(out.bytes == raw);
}
#[test]
fn a_bad_list_of_ports_keeps_what_the_other_names() {
    // Mono is no instrument. The inputs name it, and the outputs cannot be read.
    let mut blocks = linked(0x2004);
    into_strips(&mut blocks, |n| match n {
        1 => super::seen::settings(&[0xb5; 16]),
        _ => super::seen::settings(&[0; 16]),
    });
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Mono"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Mono: removed track", PORTS]);
    blocks.push(block(0x2023, 1, &[1; 8]));
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Mono"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Mono: removed track", LISTS]);
    assert!(out.bytes == raw);
}
#[test]
fn a_track_that_a_port_names_stays() {
    for table in [0x2004, 0x2023] {
        let raw = document(&linked(table), 0xc5);
        let song = Song::new(&raw);
        let (first, original) = song.open();
        let mut now = first.clone();
        delete(&mut now, &["Bass", "Mono"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Bass: removed track", PORTS]);
        assert_eq!(check::order::shortened(&raw, &out.bytes), ["Mono"]);
        // Others are no reason to speak of ports.
        let mut now = first.clone();
        delete(&mut now, &["Mono"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, Vec::<String>::new());
    }
}
#[test]
fn a_vca_master_holds_no_other_edit_back() {
    let raw = with_master();
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    let wide = now.tracks.iter_mut().find(|t| t.name == "Wide").unwrap();
    wide.gain = 0.5;
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, Vec::<String>::new());
    assert!(out.bytes != raw);
}
#[test]
fn a_vca_master_without_a_group_keeps_the_tracks() {
    // Nor do groups that cannot be read hide the reason.
    for odd in [false, true] {
        let mut blocks = tables(&[]);
        if odd {
            *find(&mut blocks, 0x202b) = super::order::table(&[group("Odd", &[3, 1])]);
        }
        let strips = find(&mut blocks, 0x2624);
        let kind = 0x261du16.to_le_bytes();
        let at = (7..strips.len()).find(|&n| strips[n - 7] == 0x5a && strips[n..n + 2] == kind);
        let at = at.unwrap();
        strips[at..at + 2].copy_from_slice(&0x261fu16.to_le_bytes());
        let raw = document(&blocks, 0xc5);
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, &["Mono"]);
        let out = original.rewrite(&now).unwrap();
        let why = if odd { GROUPS } else { MASTER };
        assert_eq!(out.missing, ["Mono: removed track", why]);
        assert!(out.bytes == raw);
    }
}
#[test]
fn inputs_are_no_reason_for_other_tracks() {
    // Mono is all of a group, which keeps it.
    let mut blocks = instruments(0);
    let one = [&1u32.to_le_bytes()[..], &group("One", &[1])].concat();
    blocks.push(block(0x202b, 1, &[&one[..], &one, &[0, 0]].concat()));
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Mono"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Mono: removed track"]);
    assert!(out.bytes == raw);
}
#[test]
fn two_lists_of_inputs_stop_no_other_edit() {
    let mut blocks = instruments(2);
    let again = find(&mut blocks, 0x2004).clone();
    blocks.push(again);
    let raw = document(&blocks, 0xc5);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    let wide = now.tracks.iter_mut().find(|t| t.name == "Wide").unwrap();
    wide.gain = 0.5;
    delete(&mut now, &["Bass"]);
    let out = original.rewrite(&now).unwrap();
    assert_eq!(out.missing, ["Bass: removed track", LISTS]);
    assert!(out.bytes != raw);
}
#[test]
fn a_group_with_more_behind_it_keeps_the_tracks() {
    // What looks like no master has a row behind it, ahead of the last block or not.
    let plain = group("Long", &[1, 4])[9..].to_vec();
    let last = plain.len() - 71;
    for at in [last, plain.len()] {
        let mut long = plain.clone();
        long.splice(at..at, 3u16.to_le_bytes());
        let raw = with_groups(&[], &[block(0x202a, 1, &long)]);
        let song = Song::new(&raw);
        let (mut now, original) = song.open();
        delete(&mut now, &["Hall"]);
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Hall: removed track", GROUPS]);
        assert!(out.bytes == raw);
        let (mut now, original) = song.open();
        put(
            &mut now,
            &["Mono", "Hall", "Wide", "Room", "Keys", "Master Fader"],
        );
        let out = original.rewrite(&now).unwrap();
        assert_eq!(out.missing, ["Track order", GROUPS]);
        assert!(out.bytes == raw);
    }
    // Nor is one known without that block.
    let raw = with_groups(&[], &[block(0x202a, 1, &plain[..last])]);
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    delete(&mut now, &["Hall"]);
    assert!(original.rewrite(&now).unwrap().bytes == raw);
}
#[test]
fn a_name_is_no_reason() {
    let raw = with_master();
    let song = Song::new(&raw);
    let (mut now, original) = song.open();
    for name in ["Track order notes", "My removed track"] {
        now.tracks
            .push(brotools_engine::Track::auxiliary(name.into()));
    }
    let out = original.rewrite(&now).unwrap();
    let lines = [
        "Track order notes: new track",
        "My removed track: new track",
    ];
    assert_eq!(out.missing, lines);
}

const STAY: &str = "Tracks cannot be moved or removed yet in a Pro Tools file";
/// A build neither moves nor deletes tracks of a file, and says so.
#[test]
fn no_track_moves_or_goes_in_a_build() {
    let folders = [folder(1, &[2]), folder(4, &[5])];
    for (what, blocks) in [
        ("plain", tables(&[])),
        ("folders", tables(&folders)),
        ("instruments", instruments(3)),
        ("playlists", several(&[])),
    ] {
        let raw = document(&blocks, 0xc5);
        let song = Song::new(&raw);
        let (first, mut original) = song.open();
        let all = names(&first).into_iter().map(String::from);
        let all = all.collect::<Vec<_>>();
        let mut other = first.clone();
        other.tracks[0].gain = 0.5;
        let faded = as_built(|| original.rewrite(&other).unwrap());
        assert_eq!(faded.missing, Vec::<String>::new(), "{what}");
        assert!(faded.bytes != raw);
        for base in [&first, &other] {
            let bytes = as_built(|| original.rewrite(base).unwrap()).bytes;
            let mut turned = base.clone();
            turned.tracks.reverse();
            let out = as_built(|| original.rewrite(&turned).unwrap());
            assert_eq!(out.missing, ["Track order", STAY], "{what}");
            assert!(out.bytes == bytes, "{what}");
            for gone in &all[1..] {
                let mut now = base.clone();
                now.tracks.retain(|t| t.name != *gone);
                let named = format!("{gone}: removed track");
                let out = as_built(|| original.rewrite(&now).unwrap());
                assert!(out.missing.contains(&named), "{what}: {:?}", out.missing);
                assert_eq!(out.missing.last().unwrap(), STAY);
                assert!(out.bytes == bytes, "{what} without {gone}");
                now.tracks.reverse();
                let out = as_built(|| original.rewrite(&now).unwrap());
                assert!(out.missing.contains(&named));
                assert_eq!(out.missing.iter().filter(|l| *l == STAY).count(), 1);
                assert!(out.bytes == bytes, "{what} turned without {gone}");
            }
        }
        // Nor over a save, and nothing is said once they are back.
        original.replace(faded).unwrap();
        let mut now = other.clone();
        now.tracks.reverse();
        now.tracks.pop();
        let out = as_built(|| original.rewrite(&now).unwrap());
        assert_eq!(out.missing.last().unwrap(), STAY);
        original.replace(out).unwrap();
        let out = as_built(|| original.rewrite(&other).unwrap());
        assert_eq!(out.missing, Vec::<String>::new());
    }
}
/// The same with the tracks of a real session, with and without another edit.
pub(super) fn rows_stay(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let save = |now: &Session| as_built(|| saved(raw, audio, &project, now));
    let turned = super::order::turned(song, audio, raw, false, None);
    let kinds = [
        [Kind::Audio, Kind::Instrument],
        [Kind::Auxiliary, Kind::Master],
    ];
    let thin = kinds.map(|kinds| thinned(audio, raw, &project, &kinds));
    let mut edited = super::super::open(raw, audio, true, &project).unwrap().0;
    edited.locations.clear();
    let (cleared, lost) = save(&edited);
    assert_eq!(lost, Vec::<String>::new());
    // Without markers their entries for each track are gone as well.
    let order = |raw: &[u8]| check::order::tracks(raw).order;
    assert!(order(&cleared) == order(raw));
    let mut tried = 0;
    for clear in [false, true] {
        let bytes = if clear { &cleared[..] } else { raw };
        let ready = |now: &Session| {
            let mut now = now.clone();
            if clear {
                now.locations.clear();
            }
            now
        };
        let (out, lost) = save(&ready(&turned));
        assert_eq!(lost, ["Track order", STAY]);
        assert!(out == bytes);
        for (now, names) in &thin {
            let (out, lost) = save(&ready(now));
            let mut named = lost.clone();
            named.retain(|l| l.ends_with(": removed track"));
            named.sort();
            let gone = names.iter().flat_map(|n| &n.1);
            let gone = gone.map(|t| format!("{t}: removed track"));
            let mut gone = gone.collect::<Vec<_>>();
            gone.sort();
            assert_eq!(named, gone);
            assert_eq!(lost.iter().any(|l| l == STAY), !gone.is_empty());
            assert!(out == bytes);
            tried += gone.len();
        }
    }
    assert!(tried > 0);
    let edited = cleared != raw;
    println!(
        "as built: no track moved, none of {} deleted, other edit: {edited}",
        tried / 2
    );
}
/// A recovered session can belong to a file that an earlier build saved with moved
/// and deleted tracks. The rows go back to those of the opened file, where all that
/// names them is right, and this is said. Other edits are kept.
#[test]
fn rows_that_an_earlier_build_changed_go_back() {
    let raw = document(&tables(&[]), 0xc5);
    let song = Song::new(&raw);
    let (first, original) = song.open();
    let mut other = first.clone();
    other.tracks[0].gain = 0.5;
    let right = as_built(|| original.rewrite(&other).unwrap()).bytes;
    let mut turned = other.clone();
    put(&mut turned, &["Master Fader", "Wide", "Mono"]);
    let mut shorter = other.clone();
    delete(&mut shorter, &["Room"]);
    let project = song.path.with_extension("brotools");
    let back = "and what was saved of it before goes back to how it was opened";
    for (now, what) in [(turned, "Track order"), (shorter, "Room: removed track")] {
        let disk = original.rewrite(&now).unwrap();
        assert!(disk.missing.is_empty() && disk.bytes != right);
        let save = |now: &Session| {
            let last = Before::File(&disk.bytes).into();
            let dir = song.dir.path();
            as_built(|| super::super::save(&raw, dir, false, &project, now, last).unwrap())
        };
        let out = save(&now);
        assert_eq!(out.missing, [format!("{what}, {back}"), STAY.into()]);
        assert_eq!(out.edits, 1);
        assert!(out.bytes == right);
        // With the tracks as they were opened, that is what the user sees.
        let out = save(&other);
        assert_eq!((out.missing.len(), out.edits), (0, 0));
        assert!(out.bytes == right);
    }
}
