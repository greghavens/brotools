//! Clip gain stays with the clips it was on when they are saved.
use super::super::tree::{Document as Tree, Part};
use super::recordings::{MONO, Song, blocks, clip as piece, take};
use super::*;
use brotools_engine::{Clip, FadeShape, Fades};

const NONE: u32 = u32::MAX;

/// A clip of the first recording, with the end that all 911 clips of five real
/// sessions have. It names a row in the list of gains. Written down apart from
/// the code.
fn row(name: &str, (offset, frames): (u32, u32), gain: u32, last: &[u8]) -> Vec<u8> {
    let mut core = text(name);
    core.extend([1, 0x40, 0x40, 0x44, 8]);
    [offset, frames, offset, offset]
        .iter()
        .for_each(|n| core.extend(n.to_le_bytes()));
    core.extend([0xff; 8]);
    core.extend([0xfe, 0xff, 0, 0]);
    core.extend([0, 0, 0xff, 0xff, 4, 0, 4, 0]);
    core.extend([0; 21]);
    core.extend(gain.to_le_bytes());
    core.extend(last);
    let mut body = block(0x2628, 3, &core);
    body.extend([0; 8]);
    body.extend([0, 0, 0x80, 0x3f, 0, 0, 0x80, 0x3f, 0, 0, 0, 0, 0, 0, 0]);
    body.extend([1, 1, 1, 1, 1, 1, 0x41, 1, 0x81]);
    body.extend([1; 7]);
    body.extend([0; 9]);
    block(0x2629, 7, &body)
}
/// One gain, from a place in the recording on.
fn level(from: u64, db: f32) -> Vec<u8> {
    let mut row = vec![1, 0x46, 1, 0, 22, 0, 0, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0];
    row.extend(from.to_le_bytes());
    row.extend(db.to_le_bytes());
    row
}
/// Where a clip starts, its part of the recording and its gain.
type Placed = (u64, (u32, u32), u32);
/// Two mono tracks, One and Two, that play the same recording.
fn song(levels: &[Vec<u8>], tracks: [&[Placed]; 2], last: &[u8]) -> Song {
    Song::new(&all(levels, tracks, last))
}
/// The blocks of such a session. The second one is the list of gains.
fn all(levels: &[Vec<u8>], tracks: [&[Placed]; 2], last: &[u8]) -> Vec<Vec<u8>> {
    let mut all = blocks(0);
    let mut rows = Vec::new();
    let mut lists = Vec::new();
    for clips in tracks {
        let mut events = Vec::new();
        for (start, part, gain) in clips {
            events.push(At(rows.len() as u32, *start, PLAIN));
            rows.push(row(&format!("c{}", rows.len()), *part, *gain, last));
        }
        lists.push(playlist(0x1052, 0x1050, "", &events));
    }
    all[1] = list(0x262a, &rows);
    all[2] = list(0x2630, &[]);
    all[3] = list(0x1054, &lists);
    all[4] = list(0x1015, &[track("One", &[0]), track("Two", &[1])]);
    all.insert(1, list(0x2637, levels));
    all
}
/// What the clips of a playlist name, in order.
fn named(raw: &[u8], list: usize) -> Vec<u32> {
    let mut tree = Tree::read(raw).unwrap();
    let ends = tree.table(0x262a).unwrap().nodes().map(|row| {
        let core = row.child(0x2628).unwrap().head(0).unwrap();
        // Ahead of two last bytes.
        let at = core.len() - 6;
        u32::from_le_bytes(core[at..at + 4].try_into().unwrap())
    });
    let ends = ends.collect::<Vec<_>>();
    let doc = Document::decode(raw).unwrap();
    let clips = doc.playlists[list].events.iter().filter(|e| !e.fade);
    clips.map(|e| ends[e.index]).collect()
}
const PART: (u32, u32) = (1_000, 24_000);

#[test]
fn a_clip_takes_its_gain_to_another_track() {
    let one = [(0, PART, 1)];
    let two = [(0, (40_000, 10_000), 0)];
    let levels = [level(1_000, 3.), level(1_000, 3.)];
    let mut song = song(&levels, [&one, &two], &[0; 2]);
    let mut clip = song.track("Two").clips.remove(0);
    clip.start = 100_000;
    song.track("One").clips.push(clip.clone());
    let mut half = clip;
    (half.start, half.frames) = (150_000, 5_000);
    song.track("One").clips.push(half);
    let saved = song.kept();
    // Which of the two rows does not matter, as they say the same.
    let rows = named(&saved, 0);
    assert_eq!((rows.len(), rows[0], rows.contains(&NONE)), (3, 1, false));
}

#[test]
fn a_part_of_a_clip_keeps_its_gain() {
    let one = [(0, PART, 0), (50_000, (40_000, 10_000), 0)];
    let mut song = song(&[level(1_000, 3.)], [&one, &[]], &[0; 2]);
    let clips = &mut song.track("One").clips;
    let mut rest = clips[0].clone();
    clips[0].frames = 9_000;
    (rest.start, rest.offset, rest.frames) = (100_000, 13_000, 12_000);
    clips.push(rest);
    clips[1].frames -= 1;
    let saved = song.kept();
    assert_eq!(named(&saved, 0), [0, 0, 0]);
    let table = |raw: &[u8]| {
        let mut tree = Tree::read(raw).unwrap();
        let Part::Bytes(b) = &tree.table(0x2637).unwrap().parts[0] else {
            panic!("no list of gains");
        };
        b.clone()
    };
    assert_eq!(table(&saved), table(&song.raw));
}

#[test]
fn no_gain_is_guessed_for_a_moved_clip() {
    // Two clips show the same part. The one with the gain goes up to the other.
    let one = [(0, PART, 0), (100_000, PART, NONE)];
    let mut song = song(&[level(1_000, 3.)], [&one, &[]], &[0; 2]);
    song.track("One").clips[0].start = 130_000;
    let (saved, lost) = song.save();
    assert_eq!(lost, ["One: clips"]);
    assert_eq!(named(&saved, 0), [0, NONE]);
}

#[test]
fn clips_that_are_cut_alike_do_not_share_a_gain() {
    let (one, two) = ([(0, PART, 0)], [(0, PART, NONE)]);
    let mut song = song(&[level(1_000, 3.)], [&one, &two], &[0; 2]);
    for name in ["One", "Two"] {
        song.track(name).clips[0].frames = 9_000;
    }
    let (saved, lost) = song.save();
    assert_eq!(lost, ["One: clips", "Two: clips"]);
    assert_eq!((named(&saved, 0), named(&saved, 1)), (vec![0], vec![NONE]));
}

#[test]
fn a_new_recording_gets_no_gain() {
    for gain in [NONE, 0] {
        let one = [(0, PART, 0), (100_000, (40_000, 10_000), gain)];
        let mut song = song(&[level(0, 3.)], [&one, &[]], &[0; 2]);
        take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
        let new = piece("Vox_01.wav", 0x20_0000, 0, 9_000);
        song.track("One").clips.push(new);
        let (saved, lost) = song.save();
        if gain == NONE {
            assert_eq!(lost, Vec::<String>::new());
            assert_eq!(named(&saved, 0), [0, NONE, NONE]);
        } else {
            let why = "new recording, every clip it could be made after has clip gain";
            assert_eq!(lost, ["One: clips".into(), format!("Vox_01.wav: {why}")]);
            assert_eq!(named(&saved, 0), [0, 0]);
        }
    }
}

/// What every clip of a real session names, read from the back. The field lies
/// ahead of one byte, of two, or of an identity and two, and a session has one
/// form throughout. It has to fit the list in just one of them, with clips that
/// name no gain, as a stretch of zeros would name the first for all.
pub(super) fn read_back(raw: &[u8]) -> (Vec<Option<u32>>, Vec<Vec<u8>>) {
    let mut tree = Tree::read(raw).unwrap();
    let mut rows = Vec::new();
    if tree.tables.iter().any(|t| t.kind == 0x2637) {
        let [Part::Bytes(b)] = &*tree.table(0x2637).unwrap().parts else {
            panic!("a list of gains with blocks");
        };
        let word = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let mut at = 4;
        for _ in 0..word(0) {
            let end = at + 8 + word(at + 4);
            rows.push(b[at..end].to_vec());
            at = end;
        }
        assert_eq!(at, b.len());
    }
    let ends = tree.table(0x262a).unwrap().nodes().map(|row| {
        let core = row.child(0x2628).unwrap();
        let Some(Part::Bytes(end)) = core.parts.last() else {
            panic!("a clip without an end");
        };
        end.clone()
    });
    let ends = ends.collect::<Vec<_>>();
    let form = |back: usize| {
        let read = |end: &Vec<u8>| {
            let at = end.len().checked_sub(back + 4)?;
            match u32::from_le_bytes(end[at..at + 4].try_into().unwrap()) {
                u32::MAX => Some(None),
                n => ((n as usize) < rows.len()).then_some(Some(n)),
            }
        };
        ends.iter().map(read).collect::<Option<Vec<_>>>()
    };
    let mut fits = [1, 2, 18].into_iter().filter_map(form).collect::<Vec<_>>();
    fits.retain(|f| f.contains(&None));
    assert_eq!(fits.len(), 1, "forms that fit {} clips", ends.len());
    (fits.remove(0), rows)
}
/// Whether all clips on the tracks that play this recording have one gain.
pub(super) fn is_clear(
    raw: &[u8],
    doc: &Document,
    lanes: &[super::super::Placed],
    like: usize,
) -> bool {
    let (names, rows) = read_back(raw);
    let mut seen = Vec::new();
    for lane in lanes {
        for &event in &lane.events {
            let n = doc.playlists[lane.list].events[event].index;
            if doc.clips[n].media == doc.clips[like].media {
                seen.push(names[n].map(|g| &rows[g as usize]));
            }
        }
    }
    seen.iter().all(|g| *g == seen[0])
}
/// The gain of each clip in a playlist, in order.
fn heard(raw: &[u8], list: usize) -> Vec<Option<Vec<u8>>> {
    let (names, rows) = read_back(raw);
    let doc = Document::decode(raw).unwrap();
    let clips = doc.playlists[list].events.iter().filter(|e| !e.fade);
    let gain = |n: usize| names[n].map(|g| rows[g as usize].clone());
    clips.map(|e| gain(e.index)).collect()
}
/// Every clip of a playlist still has the gain it had, and so many copies of the
/// first one on the track, at the end, have the gain of that one.
pub(super) fn is_kept(raw: &[u8], saved: &[u8], list: usize, like: usize, copies: usize) {
    let (names, rows) = read_back(raw);
    let mut want = heard(raw, list);
    let gain = names[like].map(|g| rows[g as usize].clone());
    want.extend(vec![gain; copies]);
    assert!(heard(saved, list) == want, "gains of playlist {list}");
}
/// The writer reads every clip of a real session, and as this reading does.
pub(super) fn is_read(raw: &[u8]) {
    use super::super::gain::{Gains, Named};
    let doc = Document::decode(raw).unwrap();
    let (names, rows) = read_back(raw);
    for (clip, name) in doc.clips.iter().zip(&names) {
        assert_eq!(
            clip.gain,
            name.map_or(Named::None, Named::Row),
            "{}",
            clip.name
        );
    }
    match &doc.gains {
        Gains::None => assert!(rows.is_empty()),
        Gains::Rows(read) => {
            let same = |n: u32| {
                let mut named = names.iter().flatten().copied().collect::<Vec<_>>();
                named.sort_unstable();
                let alike = |m: &u32| rows[*m as usize] == rows[n as usize];
                named.into_iter().find(alike).unwrap()
            };
            let want = names.iter().flatten().map(|&n| (n, same(n)));
            assert_eq!(read, &want.collect());
        }
        Gains::Unread => panic!("the list of gains was not read"),
    }
    let named = names.iter().flatten().count();
    println!(
        "{} gains, {named} of {} clips name one",
        rows.len(),
        names.len()
    );
}

#[test]
fn a_processed_clip_gets_no_gain_from_the_one_it_replaced() {
    // Consolidate and AudioSuite put a plain clip of a new file in its place.
    let mut all = all(&[level(0, 3.)], [&[(0, PART, 0)], &[]], &[0; 2]);
    // The only clip without a gain is on no track.
    let rows = [("c0", 0), ("spare", NONE)].map(|(name, gain)| row(name, PART, gain, &[0; 2]));
    all[2] = list(0x262a, &rows);
    let mut song = Song::new(&all);
    take(&song.file("Vox_01.wav"), MONO, 48_000, PART.1);
    let clips = &mut song.track("One").clips;
    clips[0] = piece("Vox_01.wav", 0, 0, PART.1.into());
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!(named(&saved, 0), [NONE]);
}

#[test]
fn a_crossfade_leaves_each_clip_its_gain() {
    // The clips meet, and each has the gain of its own part.
    let (left, right) = ((1_000, 20_000), (21_000, 20_000));
    let one = [(0, left, 0), (20_000, right, 1)];
    let levels = [level(1_000, 3.), level(21_000, -6.)];
    for gain in [1, 0] {
        let one = [one[0], (one[1].0, one[1].1, gain)];
        let mut song = song(&levels, [&one, &[]], &[0; 2]);
        let clips = &mut song.track("One").clips;
        // Each reaches 100 frames into the part of the other.
        clips[0].frames += 100;
        (clips[1].start, clips[1].offset) = (19_900, 20_900);
        clips[1].frames += 100;
        let fades = |c: &Clip, fade_in, fade_out| Fades {
            fade_in,
            fade_out,
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::Linear,
            first: c.offset,
            end: c.offset + c.frames,
        };
        clips[0].fades = Some(fades(&clips[0], 0, 200));
        clips[1].fades = Some(fades(&clips[1], 200, 0));
        let (saved, lost) = song.save();
        if gain == 1 {
            assert_eq!((lost, saved == song.raw), (vec!["One: clips".into()], true));
            continue;
        }
        // They still meet in the middle of the crossfade.
        assert_eq!(lost, Vec::<String>::new());
        assert_eq!(named(&saved, 0), [0, gain]);
    }
}

#[test]
fn an_unknown_form_keeps_clips_that_could_be_mixed_up() {
    // One byte too many ahead of the end, so no clip says what it names.
    let one = [(0, PART, 0), (100_000, (40_000, 10_000), NONE)];
    let two = [(0, PART, NONE)];
    let mut song = song(&[level(1_000, 3.)], [&one, &two], &[0; 5]);
    song.track("One").clips[0].frames = 9_000;
    let (saved, lost) = song.save();
    assert_eq!((lost, saved == song.raw), (vec!["One: clips".into()], true));
    // It is the only clip of the recording, so it can only have its own.
    let mut song = self::song(&[level(1_000, 3.)], [&[], &two], &[0; 5]);
    song.track("Two").clips[0].frames = 9_000;
    assert_eq!(song.save().1, Vec::<String>::new());
}

#[test]
fn gains_are_only_the_same_if_the_list_says_so() {
    let one = [(0, PART, 0)];
    let two = [(0, PART, 1)];
    let mut odd = level(1_000, 3.);
    odd.push(0);
    let same = [level(1_000, 3.), level(1_000, 3.)];
    let other = [level(1_000, 3.), level(1_000, 4.)];
    // A byte is left over behind the last one, so nothing in there is known.
    let unread = [level(1_000, 3.), odd];
    // The last one says it is longer than the list.
    let mut long = level(1_000, 3.);
    long[4] += 1;
    let short = [level(1_000, 3.), long];
    let all = [
        (same, true),
        (other, false),
        (unread, false),
        (short, false),
    ];
    for (levels, clear) in all {
        let mut song = song(&levels, [&one, &two], &[0; 2]);
        song.track("Two").clips[0].frames = 9_000;
        let (saved, lost) = song.save();
        if clear {
            assert_eq!((lost, named(&saved, 1)), (vec![], vec![1]));
        } else {
            assert_eq!((lost, saved == song.raw), (vec!["Two: clips".into()], true));
        }
    }
}

#[test]
fn a_recording_with_two_gains_keeps_its_clips() {
    let one = [(0, (1_000, 5_000), 0), (100_000, (40_000, 1_000), 0)];
    let two = [(0, (6_000, 5_000), NONE)];
    type Edit = (&'static str, fn(&mut Song), &'static [&'static str]);
    let edits: [Edit; 5] = [
        ("moved", |s| s.track("One").clips[1].start += 1, &["One"]),
        ("gone", |s| s.track("Two").clips.clear(), &["Two"]),
        // Extended to 10,000 and then cut off up to 7,000. Only the plain clip
        // shows what is left.
        (
            "grown, then trimmed",
            |s| {
                let c = &mut s.track("One").clips[0];
                (c.offset, c.frames) = (7_000, 3_000);
            },
            &["One"],
        ),
        // The same with a copy, so that no clip went.
        (
            "copied, grown, then trimmed",
            |s| {
                let mut c = s.track("One").clips[0].clone();
                (c.start, c.offset, c.frames) = (200_000, 7_000, 3_000);
                s.track("Two").clips.push(c);
            },
            &["Two"],
        ),
        // The crossfade hides all but the part that only the plain clip shows.
        (
            "below a crossfade",
            |s| {
                let mut c = s.track("One").clips[0].clone();
                (c.start, c.offset, c.frames) = (4_900, 5_900, 600);
                c.fades = Some(whole(&c, 200, 0));
                let left = &mut s.track("Two").clips[0];
                left.frames = 5_100;
                left.fades = Some(whole(left, 0, 200));
                s.track("Two").clips.push(c);
            },
            &["Two"],
        ),
    ];
    for (name, edit, tracks) in edits {
        for clear in [false, true] {
            let two = [(two[0].0, two[0].1, if clear { 0 } else { NONE })];
            let mut song = song(&[level(1_000, 3.)], [&one, &two], &[0; 2]);
            edit(&mut song);
            let (saved, lost) = song.save();
            if clear {
                assert_eq!(lost, Vec::<String>::new(), "{name}");
                let rows = [named(&saved, 0), named(&saved, 1)].concat();
                assert!(rows.iter().all(|r| *r == 0), "{name}: {rows:?}");
            } else {
                let want = tracks.iter().map(|t| format!("{t}: clips"));
                assert_eq!(lost, want.collect::<Vec<_>>(), "{name}");
                assert!(saved == song.raw, "{name}");
            }
        }
    }
}

/// Linear fades over all of a clip.
fn whole(c: &Clip, fade_in: u64, fade_out: u64) -> Fades {
    Fades {
        fade_in,
        fade_out,
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: c.offset,
        end: c.offset + c.frames,
    }
}

#[test]
fn a_clip_that_takes_the_place_of_a_shorter_one_is_noticed() {
    let short = (PART.0, 5_000);
    for (gain, clear) in [(0, false), (NONE, true)] {
        let (one, two) = ([(0, short, NONE)], [(0, PART, gain)]);
        let mut song = song(&[level(1_000, 3.)], [&one, &two], &[0; 2]);
        // The plain clip goes, and a part of the other one takes its place.
        let mut clip = song.track("Two").clips.remove(0);
        clip.frames = short.1.into();
        song.track("One").clips = vec![clip];
        let (saved, lost) = song.save();
        if clear {
            assert_eq!((lost, named(&saved, 1)), (vec![], vec![]));
        } else {
            // The one on the first track looks as it did.
            let gone = vec!["Two: clips".into()];
            assert_eq!((lost, saved == song.raw), (gone, true));
        }
    }
}

#[test]
fn a_gain_that_is_not_in_the_list_goes_to_no_other_clip() {
    let one = [(0, PART, 1), (100_000, (40_000, 10_000), NONE)];
    let two = [(0, PART, NONE)];
    // Without a list, with an empty one, and with one that is too short.
    for (levels, listed) in [(vec![], false), (vec![], true), (vec![level(0, 3.)], true)] {
        let mut all = all(&levels, [&one, &two], &[0; 2]);
        if !listed {
            all.remove(1);
        }
        let mut song = Song::new(&all);
        song.track("One").clips[0].frames = 9_000;
        let (saved, lost) = song.save();
        assert_eq!((lost, saved == song.raw), (vec!["One: clips".into()], true));
        song.track("One").clips[0].frames = PART.1.into();
        take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
        let new = piece("Vox_01.wav", 0x20_0000, 0, 9_000);
        song.track("One").clips.push(new);
        assert_eq!(named(&song.kept(), 0), [1, NONE, NONE]);
    }
}

#[test]
fn a_long_playlist_moves_with_its_gains() {
    const MANY: u32 = 20_000;
    let clips = (0..MANY).map(|n| (u64::from(n) * 30_000, (n, 20_000), 0));
    let clips = clips.collect::<Vec<_>>();
    let mut times = Vec::new();
    for (name, start, frames) in [("moved", 1, 0), ("trimmed", 0, 1)] {
        let mut song = song(&[level(0, 3.)], [&clips, &[]], &[0; 2]);
        for clip in &mut song.track("One").clips {
            clip.start += start;
            clip.frames -= frames;
        }
        let clock = std::time::Instant::now();
        let (saved, lost) = song.save();
        let took = clock.elapsed();
        println!("{name}: {took:?}");
        assert_eq!(lost, Vec::<String>::new());
        assert_eq!(named(&saved, 0), vec![0; MANY as usize]);
        times.push(took);
    }
    // Comparing all clips with each other took twelve times as long.
    assert!(times[1] < times[0] * 6, "{times:?}");
}

#[test]
fn a_clip_does_not_grow_over_a_part_with_another_gain() {
    let one = [(0, (1_000, 5_000), 0), (100_000, (6_000, 5_000), 1)];
    for (db, clear) in [(4., false), (3., true)] {
        let levels = [level(1_000, 3.), level(1_000, db)];
        let mut song = song(&levels, [&one, &[]], &[0; 2]);
        song.track("One").clips[0].frames = 9_000;
        let (saved, lost) = song.save();
        if clear {
            assert_eq!((lost, named(&saved, 0)), (vec![], vec![0, 1]));
        } else {
            assert_eq!((lost, saved == song.raw), (vec!["One: clips".into()], true));
        }
    }
}

#[test]
fn a_part_that_no_clip_showed_gets_the_only_gain_there_is() {
    let one = [(0, (1_000, 5_000), 0)];
    for (gain, clear) in [(0, true), (NONE, false)] {
        let two = [(0, (1_000, 5_000), gain)];
        let mut song = song(&[level(1_000, 3.)], [&one, &two], &[0; 2]);
        song.track("One").clips[0].offset = 20_000;
        let (saved, lost) = song.save();
        if clear {
            assert_eq!((lost, named(&saved, 0)), (vec![], vec![0]));
        } else {
            assert_eq!((lost, saved == song.raw), (vec!["One: clips".into()], true));
        }
    }
}

#[test]
fn a_clip_is_cut_from_one_that_can_be_cut() {
    // The first record of the recording is stretched, and on no track.
    let mut all = all(&[level(1_000, 3.)], [&[(0, PART, 0)], &[]], &[0; 2]);
    let mut core = text("bent");
    core.extend([1, 0x40, 0x40, 0x44, 8]);
    [1_000u32, 9_000, 1_000, 1_000]
        .iter()
        .for_each(|n| core.extend(n.to_le_bytes()));
    core.extend(block(0x2636, 1, &[0; 80]));
    core.extend([0; 29]);
    core.extend(0u32.to_le_bytes());
    core.extend([0; 2]);
    let mut bent = block(0x2628, 3, &core);
    bent.extend([0; 48]);
    let place = playlist(0x1052, 0x1050, "", &[At(1, 0, PLAIN)]);
    all[4] = list(0x1054, &[place, playlist(0x1052, 0x1050, "", &[])]);
    // Neither can a clip with another gain stand in for it.
    for first in [block(0x2629, 7, &bent), row("c0", PART, NONE, &[0; 2])] {
        all[2] = list(0x262a, &[first, row("c1", PART, 0, &[0; 2])]);
        let mut song = Song::new(&all);
        let mut half = song.track("One").clips[0].clone();
        half.frames = 9_000;
        song.track("Two").clips.push(half);
        assert_eq!(named(&song.kept(), 1), [0]);
    }
}

#[test]
fn an_older_end_is_not_taken_for_an_identity() {
    // Read from the back it could be a random one, with the gain in it.
    for last in [&[0u8; 1][..], &[0; 2]] {
        let mut all = all(&[level(1_000, 3.)], [&[(0, PART, 0)], &[]], last);
        let mut record = row("c0", PART, 0, last);
        let gain = record.len() - GAIN_BACK - last.len();
        let id = gain + 4 + last.len() - 16;
        (record[id + 6], record[id + 8]) = (0x40, 0x80);
        all[2] = list(0x262a, &[record]);
        let mut song = Song::new(&all);
        song.track("One").clips[0].frames = 9_000;
        let saved = song.kept();
        let doc = Document::decode(&saved).unwrap();
        let clip = doc.playlists[0].events[0].index;
        assert_eq!(doc.clips[clip].gain, super::super::gain::Named::Row(0));
        assert_ne!(clip, 0);
    }
}
/// From the gain of a clip, but for its last bytes, to the end of the row.
const GAIN_BACK: usize = 4 + 48;

#[test]
fn a_clip_is_named_after_the_one_it_shows_most_of() {
    // The first is the closest. Others start later or earlier and have more.
    let one = [
        (0, (20_000, 2_000), 0),
        (100_000, (5_000, 20_000), 0),
        (200_000, (4_000, 9_000), 0),
        (300_000, (1_000, 10_000), 0),
        (500_000, (11_000, 1_500), 0),
    ];
    for (offset, frames, want) in [
        (12_000, 9_500, "c1-01"),
        (3_500, 9_000, "c2-01"),
        (2_000, 6_000, "c3-01"),
        (4_500, 8_400, "c2-01"),
        (500, 300, "c0-01"),
    ] {
        let mut song = song(&[level(1_000, 3.)], [&one, &[]], &[0; 2]);
        let mut new = song.track("One").clips[0].clone();
        (new.start, new.offset, new.frames) = (30_000, offset, frames);
        song.track("One").clips.push(new);
        let doc = Document::decode(&song.kept()).unwrap();
        assert_eq!(doc.clips.last().unwrap().name, want);
    }
}
