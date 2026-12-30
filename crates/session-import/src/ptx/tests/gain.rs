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
    let one = [(0, PART, NONE)];
    let two = [(0, (40_000, 10_000), 0)];
    let mut song = song(&[level(40_000, 3.)], [&one, &two], &[0; 2]);
    let mut clip = song.track("Two").clips.remove(0);
    clip.start = 100_000;
    song.track("One").clips.push(clip.clone());
    let mut half = clip;
    (half.start, half.frames) = (150_000, 5_000);
    song.track("One").clips.push(half);
    let saved = song.kept();
    assert_eq!(named(&saved, 0), [NONE, 0, 0]);
}

#[test]
fn a_part_of_a_clip_keeps_its_gain() {
    let one = [(0, PART, 0), (50_000, (40_000, 10_000), NONE)];
    let mut song = song(&[level(1_000, 3.)], [&one, &[]], &[0; 2]);
    let clips = &mut song.track("One").clips;
    let mut rest = clips[0].clone();
    clips[0].frames = 9_000;
    (rest.start, rest.offset, rest.frames) = (100_000, 13_000, 12_000);
    clips.push(rest);
    clips[1].frames -= 1;
    let saved = song.kept();
    assert_eq!(named(&saved, 0), [0, NONE, 0]);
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
/// Whether all clips on the tracks that show this part have one gain.
pub(super) fn is_clear(
    raw: &[u8],
    doc: &Document,
    lanes: &[super::super::Placed],
    like: usize,
    (offset, frames): (u64, u64),
) -> bool {
    let (names, rows) = read_back(raw);
    let from = |n: usize| (doc.clips[n].media, doc.clips[n].channel);
    let mut seen = Vec::new();
    for lane in lanes {
        for &event in &lane.events {
            let n = doc.playlists[lane.list].events[event].index;
            let c = &doc.clips[n];
            if from(n) == from(like) && c.offset < offset + frames && offset < c.offset + c.frames {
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
        Gains::Rows(read) => assert_eq!(read, &rows),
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
    let one = [(0, PART, 0), (100_000, (40_000, 10_000), NONE)];
    let mut song = song(&[level(0, 3.)], [&one, &[]], &[0; 2]);
    take(&song.file("Vox_01.wav"), MONO, 48_000, PART.1);
    let clips = &mut song.track("One").clips;
    clips[0] = piece("Vox_01.wav", 0, 0, PART.1.into());
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!(named(&saved, 0), [NONE, NONE]);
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
    // This part is on one clip only, so its record can only be its own.
    let mut song = self::song(&[level(1_000, 3.)], [&one, &two], &[0; 5]);
    song.track("One").clips[1].frames = 9_000;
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
fn a_part_under_a_crossfade_belongs_to_both_clips() {
    let one = [(0, (1_000, 20_000), 0), (20_000, (21_000, 20_000), 1)];
    let levels = [level(1_000, 3.), level(21_000, -6.)];
    let mut song = song(&levels, [&one, &[]], &[0; 2]);
    let clips = &mut song.track("One").clips;
    clips[0].frames += 100;
    (clips[1].start, clips[1].offset) = (19_900, 20_900);
    clips[1].frames += 100;
    let whole = |c: &Clip, fade_in, fade_out| Fades {
        fade_in,
        fade_out,
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: c.offset,
        end: c.offset + c.frames,
    };
    clips[0].fades = Some(whole(&clips[0], 0, 200));
    clips[1].fades = Some(whole(&clips[1], 200, 0));
    song.reopen(song.save().0);
    // Only the left clip showed this, below the fade. Its record ends ahead.
    let left = song.track("One").clips[0].clone();
    assert_eq!(left.offset + left.frames, 21_100);
    let part = |offset, frames| Clip {
        fades: None,
        offset,
        frames,
        start: 0,
        ..left.clone()
    };
    song.track("Two").clips.push(part(21_000, 100));
    let (saved, lost) = song.save();
    assert_eq!((lost, saved == song.raw), (vec!["Two: clips".into()], true));
    song.track("Two").clips[0] = part(1_000, 10_000);
    assert_eq!(named(&song.kept(), 1), [0]);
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
            assert_eq!((lost, saved == song.raw), (vec!["Two: clips".into()], true));
        }
    }
}

#[test]
fn a_gain_that_is_not_in_the_list_goes_to_no_other_clip() {
    let one = [(0, PART, 0), (100_000, (40_000, 10_000), NONE)];
    let two = [(0, PART, NONE)];
    // Without a list, and with an empty one.
    for empty in [false, true] {
        let mut all = all(&[], [&one, &two], &[0; 2]);
        if !empty {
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
        assert_eq!(named(&song.kept(), 0), [0, NONE, NONE]);
    }
}

#[test]
fn a_long_playlist_moves_with_its_gains() {
    const MANY: u32 = 20_000;
    let clips = (0..MANY).map(|n| {
        let gain = if n == MANY / 2 { 0 } else { NONE };
        (u64::from(n) * 10, (n, 1), gain)
    });
    let clips = clips.collect::<Vec<_>>();
    let mut song = song(&[level(0, 3.)], [&clips, &[]], &[0; 2]);
    let start = std::time::Instant::now();
    let moved = &mut song.track("One").clips;
    moved.iter_mut().for_each(|c| c.start += 7);
    let (saved, lost) = song.save();
    println!("{:?}", start.elapsed());
    assert_eq!(lost, Vec::<String>::new());
    assert!(named(&saved, 0).iter().eq(clips.iter().map(|c| &c.2)));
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
fn a_clip_that_goes_is_compared_with_all_that_stay() {
    let one = [(0, (1_000, 5_000), NONE), (100_000, (6_000, 5_000), 0)];
    let two = [(0, (1_000, 10_000), 0)];
    let mut song = song(&[level(1_000, 3.)], [&one, &two], &[0; 2]);
    // The first clip that stays has another gain, and the second the same.
    song.track("Two").clips.clear();
    let (saved, lost) = song.save();
    assert_eq!((lost, saved == song.raw), (vec!["Two: clips".into()], true));
    // Once they all go, nothing is left to mix it up with.
    song.track("One").clips.clear();
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!(
        [named(&saved, 0), named(&saved, 1)],
        [[]; 2] as [[u32; 0]; 2]
    );
}

#[test]
fn a_recording_on_no_track_is_only_copied_without_a_gain() {
    use super::super::gain::Levels;
    let one = [(0, PART, 0), (100_000, (40_000, 10_000), NONE)];
    let song = song(&[level(1_000, 3.)], [&one, &[]], &[0; 2]);
    let doc = Document::decode(&song.raw).unwrap();
    let levels = Levels::new(&doc, std::iter::empty());
    let base = |clip| levels.base(&doc, clip, 0, 10);
    assert_eq!([base(0), base(1), base(9)], [None, Some(1), None]);
}
