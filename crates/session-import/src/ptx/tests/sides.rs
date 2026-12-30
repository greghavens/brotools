//! Opening links the two sides of a track if their clips are at the same places. An
//! edit of clips can change that, which is no loss.
use super::gain::{NONE, PART, Placed, all_of};
use super::recordings::{Song, clip};
use super::*;
use brotools_engine::Take;

const LEFT: &str = "Wide · L";
const RIGHT: &str = "Wide · R";
const NOTHING: [&str; 0] = [];

/// A stereo track whose right side starts here and plays another part, so that the
/// sides open as two tracks, and a mono track.
fn wide(right: u64) -> Song {
    let sides: [[Placed; 1]; 2] = [[(100, PART, NONE)], [(right, (2_000, PART.1), NONE)]];
    let own = [(0, PART, NONE)];
    let tracks: [(&str, &[Placed]); 3] = [("", &sides[0]), ("", &sides[1]), ("", &own)];
    let mut all = all_of(&[], &tracks, &[0; 2]);
    all[5] = list(0x1015, &[track("Wide", &[0, 1]), track("Own", &[2])]);
    Song::new(&all)
}
fn linked(session: &Session) -> [bool; 2] {
    let track = |name| session.tracks.iter().find(|t| t.name == name).unwrap();
    [LEFT, RIGHT].map(|name| track(name).take.is_some())
}
/// Where the clips of the sides start in the file, and whether they open linked.
fn stored(song: &Song, bytes: &[u8]) -> ([u64; 2], [bool; 2]) {
    let folder = song.dir().join("Song");
    let project = folder.join("Song.brotools");
    let session = super::super::open(bytes, &folder, false, &project)
        .unwrap()
        .0;
    let start = |name: &str| {
        let track = session.tracks.iter().find(|t| t.name == name).unwrap();
        track.clips[0].start
    };
    ([LEFT, RIGHT].map(start), linked(&session))
}
/// Both as the app saves and from the file alone.
fn both(song: &Song, disk: &[u8]) -> (Vec<u8>, Vec<String>) {
    let out = song.save();
    assert!(song.save_over(disk) == out);
    out
}

#[test]
fn an_edit_of_one_side_can_end_or_make_a_link() {
    // Level when opened, and not.
    for (opened, moved) in [(100, 900), (900, 100)] {
        let level = opened == 100;
        let mut song = wide(opened);
        assert_eq!(linked(&song.now), [level; 2]);
        song.track(RIGHT).clips[0].start = moved;
        let (first, lost) = song.save();
        assert_eq!(lost, NOTHING);
        assert_eq!(stored(&song, &first), ([100, moved], [!level; 2]));
        // What counts as saved is what the user has.
        assert!(song.reopened() == song.now);
        song.replace();
        let (again, lost) = both(&song, &first);
        assert!(again == first && lost.is_empty(), "{lost:?}");
        // Another edit after it, and back to how it was opened.
        song.track(LEFT).clips[0].start = 300;
        let (second, lost) = both(&song, &first);
        assert_eq!(lost, NOTHING);
        assert_eq!(stored(&song, &second), ([300, moved], [false; 2]));
        song.track(LEFT).clips[0].start = 100;
        song.track(RIGHT).clips[0].start = opened;
        let (back, lost) = both(&song, &first);
        assert_eq!(lost, NOTHING);
        assert_eq!(stored(&song, &back), ([100, opened], [level; 2]));
    }
}

#[test]
fn a_changed_link_is_no_loss_beside_an_edit_that_is_refused() {
    for (opened, moved) in [(100, 900), (900, 100)] {
        for before in [false, true] {
            let mut song = wide(opened);
            song.track(RIGHT).clips[0].start = moved;
            let (first, _) = song.save();
            if before {
                song.replace();
            }
            let gone = clip("Gone.wav", 0x20_0000, 0, 9_000);
            song.track("Own").clips.push(gone);
            let (saved, lost) = song.save();
            assert!(lost.iter().all(|l| !l.contains("Wide")), "{lost:?}");
            assert_eq!(lost.len(), 2, "{lost:?}");
            assert!(saved == first);
            if before {
                assert!(song.save_over(&first) == (saved, lost));
            }
            // The app goes on from this, without a change on the sides.
            let known = song.reopened();
            for name in [LEFT, RIGHT] {
                let find = |s: &Session| s.tracks.iter().find(|t| t.name == name).cloned();
                assert!(find(&known) == find(&song.now));
            }
        }
    }
}

/// Sides that are level open linked. The file cannot hold that the user parted them.
#[test]
fn a_link_that_the_user_ends_is_named() {
    for before in [false, true] {
        let mut song = wide(100);
        if before {
            song.track(LEFT).clips[0].start = 300;
            song.track(RIGHT).clips[0].start = 300;
            song.replace();
        }
        for name in [LEFT, RIGHT] {
            song.track(name).take = None;
        }
        let (_, lost) = song.save();
        assert_eq!(lost.len(), 2, "{lost:?}");
        assert!(lost[0].starts_with("Wide · L: clips") && lost[1].starts_with("Wide · R: clips"));
        // It does hold if they are at different places.
        song.track(LEFT).clips[0].start = 500;
        let (saved, lost) = song.save();
        assert_eq!(lost, NOTHING);
        assert_eq!(stored(&song, &saved).1, [false; 2]);
    }
}

#[test]
fn a_link_that_the_user_makes_is_named() {
    let mut song = wide(100);
    let take = |side| Take {
        group: 9,
        lane: 0,
        side,
    };
    song.track("Own").take = Some(take(1));
    let (saved, lost) = song.save();
    assert_eq!(lost, ["Own: clips"]);
    assert!(saved == song.raw);
}

#[test]
fn clips_of_a_side_that_are_not_written_are_still_named() {
    for (opened, moved) in [(100, 900), (900, 100)] {
        let mut song = wide(opened);
        song.track(RIGHT).clips[0].start = moved;
        let (first, _) = song.save();
        song.replace();
        let gone = clip("Gone.wav", 0x20_0000, 0, 9_000);
        song.track(RIGHT).clips.push(gone);
        for (saved, lost) in [song.save(), song.save_over(&first)] {
            assert!(lost.contains(&"Wide · R: clips".to_string()), "{lost:?}");
            // The earlier move stays.
            assert_eq!(stored(&song, &saved).0, [100, moved]);
        }
    }
}

/// One side is written and makes the sides level, while the other is refused. What
/// counts as saved has whole links only, and nothing is open once the refused clip
/// is gone.
#[test]
fn a_refused_side_leaves_no_half_of_a_link() {
    for (opened, moved, refused) in [(900, LEFT, RIGHT), (900, RIGHT, LEFT)] {
        let mut song = wide(opened);
        let other = song.track(refused).clips[0].start;
        song.track(moved).clips[0].start = other;
        let gone = clip("Gone.wav", 0x20_0000, 0, 9_000);
        song.track(refused).clips.push(gone);
        let (first, lost) = song.save();
        assert!(lost.contains(&format!("{refused}: clips")), "{lost:?}");
        assert!(!lost.contains(&format!("{moved}: clips")), "{lost:?}");
        assert_eq!(stored(&song, &first).1, [true; 2]);
        let known = song.reopened();
        assert_eq!(linked(&known), [false; 2]);
        song.replace();
        song.track(refused).clips.pop();
        assert!(song.now == known);
        let (again, lost) = song.save();
        assert!(again == first && lost.is_empty(), "{lost:?}");
    }
    // Sides that open linked are refused together.
    let mut song = wide(100);
    song.track(LEFT).clips[0].start = 700;
    let gone = clip("Gone.wav", 0x20_0000, 0, 9_000);
    song.track(RIGHT).clips.push(gone);
    let (saved, lost) = song.save();
    assert_eq!(lost[..2], ["Wide · L: clips", "Wide · R: clips"]);
    assert_eq!(stored(&song, &saved), ([100; 2], [true; 2]));
    assert_eq!(linked(&song.reopened()), [true; 2]);
}

/// The last save had no link, so one that is made after it is an edit, even if the
/// file was opened with the same.
#[test]
fn a_link_that_is_made_again_after_a_save_is_named() {
    let mut song = wide(100);
    let takes = [LEFT, RIGHT].map(|name| song.track(name).take.take());
    song.track(RIGHT).clips[0].start = 900;
    let (first, lost) = song.save();
    assert_eq!(lost, NOTHING);
    song.replace();
    for (name, take) in [LEFT, RIGHT].into_iter().zip(takes) {
        song.track(name).take = take;
    }
    let (saved, lost) = song.save();
    assert_eq!(lost.len(), 2, "{lost:?}");
    assert!(lost[0].starts_with("Wide · L: clips") && lost[1].starts_with("Wide · R: clips"));
    assert!(saved == first);
    assert_eq!(linked(&song.reopened()), [false; 2]);
    // The file has it as soon as the sides are level, whatever its number is.
    song.track(RIGHT).clips[0].start = 100;
    for name in [LEFT, RIGHT] {
        song.track(name).take.as_mut().unwrap().group = 9;
    }
    let (saved, lost) = song.save();
    assert_eq!(lost, NOTHING);
    assert_eq!(stored(&song, &saved), ([100, 100], [true; 2]));
    assert!(song.reopened() == song.now);
}
