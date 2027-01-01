//! Clip gain stays with the clips it was on when they are saved.
use super::super::tree::{Document as Tree, Part};
use super::recordings::{MONO, Song, blocks, clip as piece, take};
use super::*;
use brotools_engine::{Clip, FadeShape, Fades, GainPoint, Track};
use std::collections::BTreeSet;

pub(super) const NONE: u32 = u32::MAX;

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
pub(super) type Placed = (u64, (u32, u32), u32);
/// Two mono tracks, One and Two, that play the same recording.
fn song(levels: &[Vec<u8>], tracks: [&[Placed]; 2], last: &[u8]) -> Song {
    Song::new(&all(levels, tracks, last))
}
/// The blocks of such a session. The second one is the list of gains.
fn all(levels: &[Vec<u8>], [one, two]: [&[Placed]; 2], last: &[u8]) -> Vec<Vec<u8>> {
    all_of(levels, &[("One", one), ("Two", two)], last)
}
pub(super) fn all_of(
    levels: &[Vec<u8>],
    tracks: &[(&str, &[Placed])],
    last: &[u8],
) -> Vec<Vec<u8>> {
    let mut all = blocks(0);
    let mut rows = Vec::new();
    let mut lists = Vec::new();
    for (_, clips) in tracks {
        let mut events = Vec::new();
        for (start, part, gain) in *clips {
            events.push(At(rows.len() as u32, *start, PLAIN));
            rows.push(row(&format!("c{}", rows.len()), *part, *gain, last));
        }
        lists.push(playlist(0x1052, 0x1050, "", &events));
    }
    all[1] = list(0x262a, &rows);
    all[2] = list(0x2630, &[]);
    all[3] = list(0x1054, &lists);
    let tracks = tracks.iter().zip(0..).map(|(t, n)| track(t.0, &[n]));
    all[4] = list(0x1015, &tracks.collect::<Vec<_>>());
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
pub(super) const PART: (u32, u32) = (1_000, 24_000);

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
/// The gain of each clip in a playlist, in order.
fn heard(raw: &[u8], list: usize) -> Vec<Option<Vec<u8>>> {
    let (names, rows) = read_back(raw);
    let doc = Document::decode(raw).unwrap();
    let clips = doc.playlists[list].events.iter().filter(|e| !e.fade);
    let gain = |n: usize| names[n].map(|g| rows[g as usize].clone());
    clips.map(|e| gain(e.index)).collect()
}
/// A gain that the real sessions do not have.
pub(super) const NEW: f32 = 0.7;
/// Every clip of a playlist still has the gain it had, and a copy of the first one on
/// the track, at the end, has the gain of that one. A second copy has the new one.
pub(super) fn is_kept(raw: &[u8], saved: &[u8], list: usize, like: usize, copies: usize) {
    let (names, rows) = read_back(raw);
    let mut want = heard(raw, list);
    let gain = names[like].map(|g| rows[g as usize].clone());
    let mut has = heard(saved, list);
    if copies == 2 {
        let new = has.pop().unwrap().expect("a gain of its own");
        let db = f32::from_le_bytes(*new.last_chunk().unwrap());
        assert!((db + 3.098_04).abs() < 1e-4, "{db}");
        assert!(!rows.contains(&new));
    }
    want.extend(vec![gain; copies.min(1)]);
    assert!(has == want, "gains of playlist {list}");
}
/// The writer reads every clip of a real session, and as this reading does.
pub(super) fn is_read(raw: &[u8]) {
    use super::super::gain::Named;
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
    assert_eq!(doc.gains, !rows.is_empty());
    let named = names.iter().flatten().count();
    println!(
        "{} gains, {named} of {} clips name one",
        rows.len(),
        names.len()
    );
}

#[test]
fn edits_leave_each_clip_its_gain() {
    let one = [(0, (1_000, 9_000), 0), (100_000, (40_000, 9_000), NONE)];
    let two = [(0, (10_000, 5_000), NONE)];
    // What the clips on One and Two name afterwards. The tracks are refused if
    // the gain cannot be read.
    type Names = [&'static [u32]; 2];
    type Edit = (&'static str, fn(&mut Song), &'static [&'static str], Names);
    const SAME: Names = [&[0, NONE], &[NONE]];
    let edits: [Edit; 10] = [
        (
            "moved",
            |s| s.track("One").clips[0].start += 1,
            &["One"],
            SAME,
        ),
        (
            "plain one",
            |s| s.track("Two").clips[0].start += 1,
            &["Two"],
            SAME,
        ),
        (
            "cut",
            |s| s.track("One").clips[0].frames -= 1,
            &["One"],
            SAME,
        ),
        (
            "grown",
            |s| s.track("One").clips[0].frames += 1,
            &["One"],
            SAME,
        ),
        (
            "gone",
            |s| s.track("Two").clips.clear(),
            &["Two"],
            [&[0, NONE], &[]],
        ),
        (
            "copied",
            |s| {
                let mut c = s.track("One").clips[0].clone();
                c.start = 200_000;
                s.track("Two").clips.push(c);
            },
            &["Two"],
            [&[0, NONE], &[NONE, 0]],
        ),
        // It has no gain, unlike a copy.
        (
            "imported again",
            |s| {
                let mut c = piece("Mono.wav", 200_000, 60_000, 9_000);
                c.sha256 = None;
                s.track("Two").clips.push(c);
            },
            &["Two"],
            [&[0, NONE], &[NONE, NONE]],
        ),
        (
            "swapped",
            |s| {
                let c = s.track("One").clips.remove(0);
                let c = std::mem::replace(&mut s.track("Two").clips[0], c);
                s.track("One").clips.insert(0, c);
            },
            &["One", "Two"],
            [&[NONE, NONE], &[0]],
        ),
        (
            "crossfaded",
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
            [&[0, NONE], &[NONE, 0]],
        ),
        // Consolidate and AudioSuite put a plain clip of a new file in its
        // place. The gain is not in there.
        (
            "processed",
            |s| {
                take(&s.file("Vox_01.wav"), MONO, 48_000, 9_000);
                s.track("One").clips[0] = piece("Vox_01.wav", 0, 0, 9_000);
            },
            &["One"],
            [&[NONE, NONE], &[NONE]],
        ),
    ];
    for (name, edit, tracks, names) in edits {
        for (gain, read) in [(0, true), (0, false), (NONE, true)] {
            let one = [(one[0].0, one[0].1, gain), one[1]];
            let levels = [level(1_000, 3.)];
            let mut song = song(if read { &levels } else { &[] }, [&one, &two], &[0; 2]);
            edit(&mut song);
            let (saved, mut lost) = song.save();
            if gain == 0 && read {
                assert_eq!(lost, Vec::<String>::new(), "{name}");
                assert_eq!([0, 1].map(|n| named(&saved, n)), names, "{name}");
            } else if gain == NONE {
                assert_eq!(lost, Vec::<String>::new(), "{name}");
                let rows = [named(&saved, 0), named(&saved, 1)].concat();
                assert!(rows.iter().all(|r| *r == NONE), "{name}: {rows:?}");
            } else {
                lost.retain(|l| !l.starts_with("Vox_01.wav: "));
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
fn a_clip_that_cannot_be_read_may_have_a_gain() {
    // One byte too many ahead of the end, so no clip says what it names. A list
    // with bytes left over, or too few, is not surely empty.
    let mut odd = list(0x2637, &[]);
    odd = block(0x2637, 1, &[&odd[9..], &[0]].concat());
    let lists = [
        (Some(list(0x2637, &[level(1_000, 3.)])), false),
        (Some(odd), false),
        (Some(block(0x2637, 1, &[0; 2])), false),
        (Some(list(0x2637, &[])), true),
        (None, true),
    ];
    for (gains, clear) in lists {
        let mut all = all(&[], [&[(0, PART, NONE)], &[]], &[0; 5]);
        all.remove(1);
        if let Some(gains) = gains {
            all.insert(1, gains);
        }
        let mut song = Song::new(&all);
        song.track("One").clips[0].frames = 9_000;
        let (saved, lost) = song.save();
        let want = if clear { vec![] } else { vec!["One: clips"] };
        assert_eq!(
            (lost, saved == song.raw),
            (want.iter().map(|w| w.to_string()).collect(), !clear)
        );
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
fn long_playlists_are_cut_in_little_more_time_than_they_move() {
    const MANY: u32 = 20_000;
    let mut times = Vec::new();
    // Parts that differ, and one loop over and over.
    // At last short parts, and one that shows all of them.
    let cases = [
        (1, 1, 0, 20_000),
        (1, 0, 1, 20_000),
        (0, 0, 1, 20_000),
        (1, 0, 1, 2),
    ];
    for (step, start, frames, long) in cases {
        let clips = (0..MANY).map(|n| (u64::from(n) * 30_000, (n * step, long), NONE));
        let mut clips = clips.collect::<Vec<_>>();
        if long == 2 {
            clips[0].1 = (0, MANY + 1);
            clips[0].0 = u64::from(MANY) * 30_000;
            clips.rotate_left(1);
        }
        let mut song = song(&[], [&clips, &[]], &[0; 2]);
        for clip in &mut song.track("One").clips {
            clip.start += start;
            clip.frames -= frames;
        }
        let clock = std::time::Instant::now();
        let (saved, lost) = song.save();
        times.push(clock.elapsed());
        assert_eq!(lost, Vec::<String>::new());
        assert_eq!(named(&saved, 0).len(), MANY as usize);
    }
    println!("{times:?}");
    // Comparing all clips with each other took twelve times as long.
    assert!(times[1..].iter().all(|t| *t < times[0] * 6), "{times:?}");
}

/// A stretched clip, which no part can be cut out of.
fn bent((offset, frames): (u32, u32)) -> Vec<u8> {
    let mut core = text("bent");
    core.extend([1, 0x40, 0x40, 0x44, 8]);
    [offset, frames, offset, offset]
        .iter()
        .for_each(|n| core.extend(n.to_le_bytes()));
    core.extend(block(0x2636, 1, &[0; 80]));
    core.extend([0; 29]);
    core.extend(NONE.to_le_bytes());
    core.extend([0; 2]);
    let mut body = block(0x2628, 3, &core);
    body.extend([0; 48]);
    block(0x2629, 7, &body)
}
#[test]
fn a_clip_is_cut_from_one_that_can_be_cut() {
    // The first record is stretched, on no track or on the one that gets the
    // clip. Neither can a clip with a gain that is on no track stand in.
    let cases = [
        (bent(PART), None),
        (bent((0, 500)), Some(At(0, 500_000, PLAIN))),
        (bent((50_000, 9_000)), Some(At(0, 500_000, PLAIN))),
        (row("c0", PART, 0, &[0; 2]), None),
    ];
    for (first, there) in cases {
        let mut all = all(&[level(1_000, 3.)], [&[(0, PART, NONE)], &[]], &[0; 2]);
        all[2] = list(0x262a, &[first, row("c1", PART, NONE, &[0; 2])]);
        let place = playlist(0x1052, 0x1050, "", &[At(1, 0, PLAIN)]);
        let there = there.into_iter().collect::<Vec<_>>();
        all[4] = list(0x1054, &[place, playlist(0x1052, 0x1050, "", &there)]);
        let mut song = Song::new(&all);
        let mut half = song.track("One").clips[0].clone();
        half.frames = 9_000;
        song.track("Two").clips.insert(0, half);
        assert_eq!(named(&song.kept(), 1)[0], NONE);
    }
}

#[test]
fn an_older_end_is_not_taken_for_an_identity() {
    // Read from the back it could be a random one, up to the gain and beyond.
    for last in [&[0u8; 1][..], &[0; 2]] {
        let mut all = all(&[], [&[(0, PART, NONE)], &[]], last);
        let mut record = row("c0", PART, NONE, last);
        let gain = record.len() - GAIN_BACK - last.len();
        let id = gain + 4 + last.len() - 16;
        (record[id + 6], record[id + 8]) = (0x40, 0x80);
        all[2] = list(0x262a, &[record]);
        let mut song = Song::new(&all);
        song.track("One").clips[0].frames = 9_000;
        let saved = song.kept();
        let doc = Document::decode(&saved).unwrap();
        let clip = doc.playlists[0].events[0].index;
        assert_eq!(doc.clips[clip].gain, super::super::gain::Named::None);
        assert_ne!(clip, 0);
    }
}
/// From the gain of a clip, but for its last bytes, to the end of the row.
const GAIN_BACK: usize = 4 + 48;

#[test]
fn a_clip_is_named_after_the_one_it_shows_most_of() {
    // The first is the closest. Others start later or earlier and have more.
    let one = [
        (0, (20_000, 2_000), NONE),
        (100_000, (5_000, 20_000), NONE),
        (200_000, (4_000, 9_000), NONE),
        (300_000, (1_000, 10_000), NONE),
        (500_000, (11_000, 1_500), NONE),
    ];
    for (offset, frames, want) in [
        (12_000, 9_500, "c1-01"),
        (3_500, 9_000, "c2-01"),
        (2_000, 6_000, "c3-01"),
        (4_500, 8_400, "c2-01"),
        (500, 300, "c0-01"),
        (500, 39_500, "c1-01"),
        // One that shows nothing of it lies between the closest and the longest.
        (21_000, 3_000, "c1-01"),
        // The closest ends ahead of it.
        (22_500, 2_000, "c1-01"),
    ] {
        let mut song = song(&[], [&one, &[]], &[0; 2]);
        let mut new = song.track("One").clips[0].clone();
        (new.start, new.offset, new.frames) = (30_000, offset, frames);
        song.track("One").clips.push(new);
        let doc = Document::decode(&song.kept()).unwrap();
        assert_eq!(doc.clips.last().unwrap().name, want);
    }
}

#[test]
fn a_part_brings_its_gain_over_one_that_sounds_the_same() {
    // A part of the clip on One goes over the one on Two that shows just that.
    let (long, part) = ((1_000, 9_000), (3_000, 5_000));
    for gains in [[NONE, 0], [0, NONE], [NONE, NONE]] {
        let (one, two) = ([(0, long, gains[0])], [(2_000, part, gains[1])]);
        let mut song = song(&[level(1_000, 3.)], [&one, &two], &[0; 2]);
        let mut part = song.track("One").clips[0].clone();
        // What a cut leaves of a fade in lies ahead of the part.
        part.fades = Some(whole(&part, 100, 0));
        (part.start, part.offset, part.frames) = (2_000, 3_000, 5_000);
        song.track("Two").clips = vec![part];
        let (saved, lost) = song.save();
        assert_eq!(lost, Vec::<String>::new(), "{gains:?}");
        assert_eq!(named(&saved, 1), [gains[0]]);
        // The same beside another edit.
        take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
        let new = piece("Vox_01.wav", 0x20_0000, 0, 9_000);
        song.track("One").clips.push(new);
        let (saved, lost) = song.save();
        assert_eq!(lost, Vec::<String>::new(), "{gains:?}");
        assert_eq!(named(&saved, 0), [gains[0], NONE]);
        assert_eq!(named(&saved, 1), [gains[0]]);
    }
}

/// The points of an entry count from its start, wherever the clip begins.
#[test]
fn a_clip_plays_its_part_of_a_line() {
    let line = super::levels::raw(
        2_000,
        &[(0, 0.), (6_000, -12.), (8_000, -12.), (40_000, 6.)],
    );
    // A jump at the very start of the recording.
    let jump = super::levels::raw(0, &[(0, -12.), (0, 6.), (3_000, 0.)]);
    let lists = [level(0, 3.), line, jump];
    // Two parts of one line, one that starts ahead of it, and a clip without one.
    let one = [
        (0, PART, 1),
        (100_000, (9_000, 500), 1),
        (200_000, (0, 5_000), 1),
        (300_000, PART, NONE),
    ];
    let two = [(0, PART, 0), (100_000, (0, 5_000), 2)];
    let mut song = song(&lists, [&one, &two], &[0; 2]);
    let clips = &song.track("One").clips;
    let points = &clips[0].props.line;
    assert!(
        points.len() > 20
            && clips[..3]
                .iter()
                .all(|c| c.gain == 1. && c.props.line == *points)
    );
    assert_eq!(
        (points[0].frame, points[points.len() - 1].frame),
        (2_000, 42_000)
    );
    assert!(clips[3].props.line.is_empty());
    let flat = &song.track("Two").clips[0];
    assert!((flat.gain - 1.412_537_5).abs() < 1e-6 && flat.props.line.is_empty());
    // The separate reader hears the same in what a save leaves.
    take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
    let new = piece("Vox_01.wav", 0x20_0000, 0, 9_000);
    song.track("Two").clips.push(new);
    assert_eq!(named(&song.kept(), 0), [1, 1, 1, NONE]);
}

/// A list can ask for far more points than it has bytes.
#[test]
fn all_lines_together_have_a_limit() {
    // Each one takes 136 points for every eight bytes, 680,000 in all.
    let steps = (0..5_000).map(|n| (n * 1_000, if n % 2 == 0 { 36. } else { -100. }));
    let line = super::levels::raw(0, &steps.collect::<Vec<_>>());
    let one = [0, 1, 2].map(|n| (u64::from(n) * 100_000, PART, n));
    let lines = told(&song(
        &[line.clone(), line, level(0, 3.)],
        [&one, &[]],
        &[0; 2],
    ));
    assert!(lines[0].ends_with("not applied: c1"), "{lines:?}");
    // Two clips take one line twice, as a session holds a clip for each.
    let steps = (0..5_000).map(|n| (n * 1_000, if n % 2 == 0 { 36. } else { -100. }));
    let line = super::levels::raw(0, &steps.collect::<Vec<_>>());
    let two = [(0, PART, 0), (100_000, PART, 0)];
    let lines = told(&song(std::slice::from_ref(&line), [&two, &[]], &[0; 2]));
    assert!(lines[0].ends_with("not applied: c0, c1"), "{lines:?}");
    // So do two tracks that play one list.
    let mut both = all(&[line], [&two[..1], &[]], &[0; 2]);
    both[5] = list(0x1015, &[track("One", &[0]), track("Two", &[0])]);
    let lines = told(&Song::new(&both));
    assert!(lines[0].ends_with("not applied: c0"), "{lines:?}");
    // A clip without a length is not there, so it takes nothing from others.
    let steps = (0..2_950).map(|n| (n * 1_000, if n % 2 == 0 { 36. } else { -100. }));
    let line = super::levels::raw(0, &steps.collect::<Vec<_>>());
    let lists = [line.clone(), line];
    for (frames, lost) in [(0, false), (PART.1, true)] {
        let mut shared = all(&lists, [&[(0, (0, frames), 0)], &[(0, PART, 1)]], &[0; 2]);
        shared[5] = list(
            0x1015,
            &["One", "Two", "Three"].map(|name| track(name, &[u16::from(name == "Three")])),
        );
        let lines = told(&Song::new(&shared));
        let named = lines.iter().any(|l| l.ends_with("not applied: c1"));
        assert_eq!(named, lost, "{lines:?}");
    }
}
/// Many lines that start alike are told apart in no more time than others.
#[test]
fn many_lines_are_numbered_quickly() {
    use super::super::gain::Texts;
    let clips = (0..60_000_u32).map(|n| {
        let mut clip = piece("Mono.wav", 0, 0, 9);
        let point = |frame, gain| GainPoint {
            frame,
            gain,
            step: false,
        };
        clip.props.line = vec![point(0, 1.), point(9, n as f32)].into();
        clip
    });
    let clips = clips.collect::<Vec<_>>();
    let start = std::time::Instant::now();
    let mut texts = Texts::default();
    let all = clips.iter().map(|c| texts.of(c)).collect::<BTreeSet<_>>();
    assert_eq!(all.len(), clips.len());
    assert!(start.elapsed().as_secs() < 8, "{:?}", start.elapsed());
}

/// Entries that no clip names cost nothing, whatever they hold.
#[test]
fn only_entries_that_clips_name_are_read() {
    let mut levels = vec![vec![0; 8]; 5_000];
    // This one could be read.
    levels[9] = level(0, 1.);
    levels.push(level(0, 6.));
    let one = [(0, PART, 5_000), (100_000, PART, 7)];
    let mut song = song(&levels, [&one, &[]], &[0; 2]);
    assert!((song.track("One").clips[0].gain - 1.995_262_3).abs() < 1e-6);
    let doc = Document::decode(&song.raw).unwrap();
    assert_eq!(doc.levels.heard.keys().collect::<Vec<_>>(), [&5_000]);
    assert!(told(&song)[0].ends_with("not applied: c1"));
}

/// The separate reader goes through a shared entry once, and through each one.
#[test]
fn shared_entries_are_compared_once() {
    let flat = (0..2_000).map(|n| (n * 10, 3.)).collect::<Vec<_>>();
    let lists = [super::levels::raw(0, &flat), super::levels::raw(0, &flat)];
    let one = [0, 1, 2, 3].map(|n| (n * 100_000, PART, 0));
    let counts = song(&lists, [&one, &[(0, PART, 1)]], &[0; 2]).compared().1;
    assert_eq!((counts["clip gains"], counts["gain points"]), (5, 4_000));
    // Those far behind the recording give it their first value.
    let most = i64::MAX as u64;
    let far = |from| super::levels::raw(from, &[(0, 3.), (1, -6.)]);
    let lists = [
        far(most),
        far(u64::MAX - 1),
        level(most, 3.),
        level(u64::MAX, 3.),
        // Whole numbers are no longer exact as `f64` from here on.
        far(1 << 53),
    ];
    let one = [0, 1, 2, 3, 4].map(|n| (u64::from(n) * 100_000, PART, n));
    let mut song = song(&lists, [&one, &[]], &[0; 2]);
    assert_eq!(told(&song), Vec::<String>::new());
    assert_eq!(song.compared().1["clip gains"], 5);
    let clips = &song.track("One").clips;
    let first = |c: &Clip| c.gain * c.props.line.first().map_or(1., |p| p.gain);
    assert!(clips.iter().all(|c| (first(c) - 1.412_537_5).abs() < 1e-6));
}
/// Damaged counts are refused ahead of any work.
#[test]
fn the_separate_reader_trusts_no_count_of_gains() {
    let read = |levels: &[Vec<u8>], count: Option<u32>| {
        let mut all = all(levels, [&[(0, PART, NONE)], &[]], &[0; 2]);
        if let Some(count) = count {
            all[1][9..13].copy_from_slice(&count.to_le_bytes());
        }
        super::check::gains(&document(&all, 0xc5))
    };
    let two = [level(0, 3.), super::levels::raw(0, &[(0, 0.), (9, 6.)])];
    assert_eq!(read(&two, None), Ok(2));
    assert_eq!(read(&two, Some(u32::MAX)), Err("more gains than fit"));
    assert_eq!(read(&two, Some(1)), Err("more behind the gains"));
    for points in [0, 2, u32::MAX] {
        let mut bad = two.clone();
        bad[0][10..14].copy_from_slice(&points.to_le_bytes());
        assert_eq!(read(&bad, None), Err("a gain of another length"));
    }
    // Places are as large as their field allows.
    let far = |from, later| super::levels::raw(from, &[(0, 3.), (later, -6.)]);
    let most = i64::MAX as u64;
    let ends = [far(most, 1), level(most, 3.), level(u64::MAX, 3.)];
    assert_eq!(read(&ends, None), Ok(3));
    let beyond = [far(u64::MAX, 1)];
    assert_eq!(read(&beyond, None), Err("a gain behind all places"));
    // One that would go on behind the list.
    let mut long = two.clone();
    long[1][4..8].copy_from_slice(&38_u32.to_le_bytes());
    long[1][10..14].copy_from_slice(&3_u32.to_le_bytes());
    assert_eq!(read(&long, None), Err("a gain of another length"));
}
/// Lines are compared by what they say, wherever they are in memory.
#[test]
fn clips_with_equal_lines_are_the_same() {
    use super::super::gain::Texts;
    let line = super::levels::raw(0, &[(0, 0.), (9_000, 6.)]);
    let other = super::levels::raw(0, &[(0, 0.), (9_000, 5.5)]);
    let one = [(0, PART, 0), (100_000, PART, 1)];
    let mut song = song(&[line, other], [&one, &[]], &[0; 2]);
    let clips = song.track("One").clips.clone();
    let mut again = clips[0].clone();
    again.props.line = again.props.line.to_vec().into();
    let mut changed = clips[0].clone();
    changed.props.line = clips[1].props.line.clone();
    assert_eq!(changed.props.line.len(), again.props.line.len());
    let plain = piece("Mono.wav", 0, 0, 9);
    let mut texts = Texts::default();
    let of = [&clips[0], &again, &changed, &plain].map(|c| texts.of(c));
    assert!(of[0] == of[1] && of[0] != of[2] && of[3].starts_with("0 "));
    // Even if their digests were the same.
    let mut texts = Texts::default();
    let of = [&clips[0], &again, &changed].map(|c| texts.number(&c.props.line, |_| 7));
    assert!(of[0] == of[1] && of[0] != of[2]);
}

/// The first thing that clips with a gain of their own have to do.
#[test]
fn a_clip_that_differs_only_in_its_gain_is_saved() {
    let levels = [level(1_000, 3.), level(1_000, -6.)];
    // One track, in both directions, and from one gain to another.
    for gains in [[0, NONE], [NONE, 0], [0, 1], [1, 1], [NONE, NONE]] {
        let (one, two) = ([(0, PART, gains[0])], [(0, PART, gains[1])]);
        let mut song = song(&levels, [&one, &two], &[0; 2]);
        let copy = song.track("One").clips[0].clone();
        song.track("Two").clips = vec![copy];
        let (saved, lost) = song.save();
        assert_eq!(lost, Vec::<String>::new(), "{gains:?}");
        assert_eq!(named(&saved, 1), [gains[0]]);
        assert_eq!(saved == song.raw, gains[0] == gains[1]);
    }
    // One range goes over two mono tracks. Only the second one shows another part.
    let far = (100_000, (40_000, 10_000), NONE);
    let place = [(0, PART, 0), far];
    let mut song = song(&levels, [&place, &[(0, PART, NONE), far]], &[0; 2]);
    let mut from = song.track("One").clips[0].clone();
    song.track("Two").clips[0] = from.clone();
    from.gain = 1.;
    from.frames -= 5;
    song.track("One").clips[0] = from;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!([0, 1].map(|n| named(&saved, n)), [[NONE, NONE], [0, NONE]]);
}

#[test]
fn a_marked_clip_can_have_had_another_gain() {
    // The clip on One goes over the one on Two that shows the same. Its gain is
    // not in the list, so no clip shows it.
    const GAIN: &str = "Two: clip gain of colored or quantized clips";
    type Mark = fn(&mut Clip);
    let marks: [(Mark, &str); 2] = [
        (|c| c.props.color = Some([4, 5, 6]), "Two: clip colors"),
        (|c| c.props.moved = 10, "Two: performance to restore"),
    ];
    for (mark, what) in marks {
        for gains in [[NONE, 0], [0, NONE], [NONE, NONE]] {
            let (one, two) = ([(0, PART, gains[0])], [(0, PART, gains[1])]);
            let mut song = song(&[], [&one, &two], &[0; 2]);
            let mut copy = song.track("One").clips[0].clone();
            mark(&mut copy);
            song.track("Two").clips = vec![copy];
            let clear = gains == [NONE; 2];
            let want = if clear { vec![what] } else { vec![what, GAIN] };
            let (saved, lost) = song.save();
            assert_eq!(
                (&saved, &lost[..]),
                (
                    &song.raw,
                    &want.iter().map(|w| w.to_string()).collect::<Vec<_>>()[..]
                )
            );
            // It stays named, and holds no other edit of the track back.
            take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
            let new = piece("Vox_01.wav", 0x20_0000, 0, 9_000);
            song.track("Two").clips.push(new);
            let (saved, lost) = song.save();
            assert_eq!(lost, want);
            assert_eq!(named(&saved, 1), [gains[1], NONE]);
            // Neither does it take back what is new since an earlier save.
            song.replace();
            let new = piece("Vox_01.wav", 0x30_0000, 0, 8_000);
            song.track("Two").clips.push(new);
            let (saved, lost) = song.save();
            assert_eq!(lost, want);
            assert_eq!(named(&saved, 1), [gains[1], NONE, NONE]);
        }
    }
}

#[test]
fn the_same_recording_put_in_again_has_no_gain() {
    // It comes without an identity, and to the very place of the clip.
    for (gain, read) in [(NONE, true), (0, true), (0, false)] {
        let one = [(0, (0, 96_000), gain)];
        let two = [(0, PART, NONE)];
        let levels = [level(0, 3.)];
        let mut song = song(if read { &levels } else { &[] }, [&one, &two], &[0; 2]);
        let old = &song.track("One").clips[0];
        assert!(old.sha256.is_some());
        let new = Clip {
            sha256: None,
            gain: 1.,
            ..old.clone()
        };
        song.track("One").clips = vec![new];
        let want = if read { &[][..] } else { &["One: clips"] };
        assert_eq!(song.save().1, want);
        // The clip that was refused does not count as saved.
        let there = &song.reopened().tracks[0].clips[0].sha256;
        assert_eq!(there.is_some(), !read);
        // Also beside an edit that is written, and after a save.
        take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
        for (start, count) in [(0x20_0000, 2), (0x30_0000, 3)] {
            let new = piece("Vox_01.wav", start, 0, 9_000);
            song.track("Two").clips.push(new);
            let (saved, lost) = song.save();
            assert_eq!(lost, want);
            assert_eq!(named(&saved, 0), [if read { NONE } else { gain }]);
            assert_eq!(named(&saved, 1).len(), count);
            song.replace();
        }
    }
}

#[test]
fn a_refused_clip_takes_back_nothing_that_was_saved() {
    // The new recording is made after a clip without a gain.
    let two = [(0, (40_000, 10_000), NONE)];
    let mut song = song(&[], [&[(0, PART, 0)], &two], &[0; 2]);
    take(&song.file("Vox_01.wav"), MONO, 48_000, 9_000);
    let new = piece("Vox_01.wav", 0x20_0000, 0, 9_000);
    song.track("One").clips.push(new);
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!(named(&saved, 0), [0, NONE]);
    song.replace();
    song.track("One").clips[0].start = 500;
    let (saved, lost) = song.save();
    assert_eq!(lost, ["One: clips"]);
    assert_eq!(named(&saved, 0), [0, NONE]);
}

#[test]
fn a_track_that_shares_one_channel_is_not_the_same() {
    // Two clips on Wide have one recording in common. The channels can open as
    // one track, or apart: with another offset, other ends, or a third channel.
    let files = [("A.wav", 90_000), ("B.wav", 80_000), ("C.wav", 70_000)];
    let ways: [((u32, u32), usize); 4] = [
        (PART, 2),
        ((PART.0 + 1, PART.1), 2),
        ((PART.0, PART.1 - 9), 2),
        (PART, 3),
    ];
    // A gain that cannot be read does not set the sides apart.
    let gains = [
        (0, 0, true),
        (1, 0, true),
        (0, NONE, true),
        (0, 0, false),
        (1, 0, false),
    ];
    for ((part, width), (side, gain, read)) in ways.into_iter().flat_map(|w| gains.map(|c| (w, c)))
    {
        let whole = part == PART && width == 2 && (gain == NONE || !read);
        let mut all = sample();
        all[0] = media(&files.map(|(name, frames)| (name, 1, frames.into())));
        // In order: A, B, A again with the gain, C, and one on a track of its own.
        let uses = [(0, NONE), (1, NONE), (0, gain), (2, NONE), (1, NONE)];
        let rows = uses.map(|(file, gain): (u32, u32)| {
            // With other ends the sides must not line up after the paste either:
            // they would be linked then, and count as changed.
            let odd = file == 2 || file == 1 && part.1 != PART.1;
            let part = if odd { part } else { PART };
            let mut row = row("c", part, gain, &[0; 2]);
            // The recording is the first of 48 last bytes.
            let at = row.len() - 48;
            row[at..at + 4].copy_from_slice(&file.to_le_bytes());
            row
        });
        all[1] = list(0x262a, &rows);
        all[2] = list(0x2630, &[]);
        let common = [At(0, 0, PLAIN), At(2, 100_000, PLAIN)];
        let other = [At(1, 0, PLAIN), At(3, 100_000, PLAIN)];
        let mut lists = vec![&other[..]; width];
        lists[side] = &common;
        let mut lists = lists
            .iter()
            .map(|s| playlist(0x1052, 0x1050, "", s))
            .collect::<Vec<_>>();
        lists.push(playlist(0x1052, 0x1050, "", &[At(4, 0, PLAIN)]));
        all[3] = list(0x1054, &lists);
        let channels = [0, 1, 2];
        let own = track("Own", &[width as u16]);
        all[4] = list(0x1015, &[track("Wide", &channels[..width]), own]);
        let levels = [level(0, 3.)];
        all.insert(1, list(0x2637, if read { &levels } else { &[] }));
        let mut song = Song::with(&all, &files.map(|(name, frames)| (name, 1, frames)));
        let sides = match width {
            2 => vec!["Wide · L", "Wide · R"],
            _ => vec!["Wide · 1", "Wide · 2", "Wide · 3"],
        };
        for name in if whole { &["Wide"][..] } else { &sides } {
            let clips = &mut song.track(name).clips;
            assert!(clips.len() == 2 && clips.iter().all(|c| c.right.is_some() == whole));
            clips[1] = Clip {
                start: clips[1].start,
                ..clips[0].clone()
            };
        }
        let want = sides.iter().map(|s| format!("{s}: clips"));
        let want = want.filter(|_| !read).collect::<Vec<_>>();
        let save = |song: &Song| {
            let (saved, mut lost) = song.save();
            lost.sort();
            assert_eq!(lost, want);
            saved
        };
        save(&song);
        // A mark on one channel alone also shows that the clip was replaced, if its
        // gain does not.
        if !whole {
            let mut song = Song::with(&all, &files.map(|(name, frames)| (name, 1, frames)));
            let other = sides[usize::from(side == 0)];
            song.track(other).clips[1].props.color = Some([4, 5, 6]);
            let line = format!("{other}: clip gain of colored or quantized clips");
            assert_eq!(song.save().1.contains(&line), !read);
        }
        // No channel is written with another edit, nor after a save.
        let mut last_saved = song.raw.clone();
        for start in [50_000, 60_000] {
            song.track("Own").clips[0].start = start;
            let saved = save(&song);
            assert_eq!(named(&saved, side), [NONE, if read { NONE } else { gain }]);
            let doc = Document::decode(&saved).unwrap();
            for list in (0..width).filter(|l| *l != side) {
                let last = doc.playlists[list].events.last().unwrap();
                let file = doc.clips[last.index].media;
                assert_eq!(file, if read { 1 } else { 2 });
            }
            assert_ne!(saved, last_saved);
            last_saved = saved;
            song.replace();
        }
    }
}

#[test]
fn channels_can_be_edited_where_no_gain_plays() {
    // The sides stay apart, since one starts later in its recording.
    let mut all = sample();
    let files = [("A.wav", 90_000), ("B.wav", 80_000)];
    all[0] = media(&files.map(|(name, frames)| (name, 1, frames.into())));
    let late = (PART.0 + 1, PART.1);
    let mut rows = [
        row("a", PART, 0, &[0; 2]),
        row("b", PART, NONE, &[0; 2]),
        row("c", late, NONE, &[0; 2]),
    ];
    for row in &mut rows[1..] {
        let at = row.len() - 48;
        row[at] = 1;
    }
    all[1] = list(0x262a, &rows);
    all[2] = list(0x2630, &[]);
    let lists = [[0, 1], [2, 2]].map(|[one, two]| {
        let events = [At(one, 0, PLAIN), At(two, 100_000, PLAIN)];
        playlist(0x1052, 0x1050, "", &events)
    });
    all[3] = list(0x1054, &lists);
    all[4] = list(0x1015, &[track("Wide", &[0, 1])]);
    all.insert(1, list(0x2637, &[level(0, 3.)]));
    let mut song = Song::with(&all, &files.map(|(name, frames)| (name, 1, frames)));
    for name in ["Wide · L", "Wide · R"] {
        song.track(name).clips[1].start = 120_000;
    }
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert!(saved != song.raw);
    assert_eq!(named(&saved, 0), [0, NONE]);
    song.track("Wide · R").clips[1].props.color = Some([4, 5, 6]);
    assert_eq!(song.save().1, ["Wide · R: clip colors"]);
}

#[test]
fn time_with_a_gain_is_joined() {
    let at = |start, frames| Clip {
        start,
        frames,
        ..piece("A.wav", 0, 0, 1)
    };
    // The second one ends within the first, and the third only touches it.
    let clips = [at(900, 50), at(100, 100), at(120, 10), at(0, 100)];
    let spans = super::super::gain::spans(clips.iter());
    assert_eq!(spans, [(0, 100), (100, 200), (900, 950)]);
}

#[test]
fn of_clips_that_show_as_much_the_closest_is_cut() {
    // A stretched one far away shows more, though not more of what is left.
    let cases = [((0, 20_000), 900_000), ((1_500, 20_000), 900_000)];
    for (far, at) in cases {
        let mut all = all(&[], [&[], &[]], &[0; 2]);
        all[1] = list(0x2637, &[]);
        let near = (1_000, 10_000);
        all[2] = list(0x262a, &[bent(far), row("near", near, NONE, &[0; 2])]);
        let events = [At(1, 0, PLAIN), At(0, at, PLAIN)];
        let place = playlist(0x1052, 0x1050, "", &events);
        all[4] = list(0x1054, &[place, playlist(0x1052, 0x1050, "", &[])]);
        let mut song = Song::new(&all);
        let clip = &mut song.track("One").clips[0];
        (clip.start, clip.offset, clip.frames) = (500, 1_500, 9_000);
        let doc = Document::decode(&song.kept()).unwrap();
        assert_eq!(doc.clips.last().unwrap().name, "near-01");
    }
}

/// What opening says, as far as it is about gain.
fn told(song: &Song) -> Vec<String> {
    let file = song.file("Song.brotools");
    let opened = super::super::open(&song.raw, file.parent().unwrap(), true, &file).unwrap();
    let mut lines = opened.1;
    lines.retain(|l| l.contains("gain"));
    lines
}

#[test]
fn opening_names_the_clips_whose_gain_cannot_be_read() {
    const UNREAD: &str = "The clip gain of these clips could not be read and is not applied: ";
    const HELD: &str = "Because of unread clip gain, changes to clips of these recordings cannot be saved in the Pro Tools session yet: Mono.wav";
    let other = (40_000, 10_000);
    let one = [(0, PART, 0), (100_000, other, NONE), (200_000, other, 0)];
    let levels = [level(1_000, 3.)];
    let unread = |names: &str| vec![format!("{UNREAD}{names}"), HELD.into()];
    assert_eq!(told(&song(&levels, [&one, &[]], &[0; 2])), [""; 0]);
    // Nobody on a track has a gain, or there is no list.
    let none = [(0, PART, NONE), (100_000, PART, NONE)];
    for levels in [&levels[..], &[]] {
        assert_eq!(told(&song(levels, [&none, &[]], &[0; 2])), [""; 0]);
    }
    let mut spare = all(&levels, [&[(0, PART, NONE)], &[]], &[0; 2]);
    let rows = [("c0", NONE), ("spare", 0)].map(|(name, gain)| row(name, PART, gain, &[0; 2]));
    spare[2] = list(0x262a, &rows);
    assert_eq!(told(&Song::new(&spare)), [""; 0]);
    // Without the gain it names, nothing says that a clip has one.
    assert_eq!(told(&song(&[], [&one, &[]], &[0; 2])), unread("c0, c2"));
    let mut absent = all(&levels, [&one, &[]], &[0; 2]);
    absent.remove(1);
    assert_eq!(told(&Song::new(&absent)), unread("c0, c2"));
    let short = [(0, PART, 0), (100_000, other, 1)];
    assert_eq!(told(&song(&levels, [&short, &[]], &[0; 2])), unread("c1"));
    // Nor can a list be read that goes on behind its end.
    let mut longer = levels.to_vec();
    longer[0].push(0);
    assert_eq!(told(&song(&longer, [&one, &[]], &[0; 2])), unread("c0, c2"));
    // The end of the clips is not known. Without a list there is no gain.
    assert_eq!(
        told(&song(&levels, [&none, &[]], &[0; 5])),
        unread("c0, c1")
    );
    assert_eq!(told(&song(&[], [&none, &[]], &[0; 5])), [""; 0]);
    // The line stays short.
    for (count, end) in [(12, "c9"), (14, ", c7 and 2 more")] {
        let many = (0..count).map(|n| (n * 50_000, (n as u32 * 100, 100), 0));
        let many = many.collect::<Vec<_>>();
        let lines = told(&song(&[], [&many, &[]], &[0; 2]));
        assert!(lines[0].ends_with(end), "{lines:?}");
    }
}

#[test]
fn both_sides_of_a_stereo_clip_are_named_once() {
    // Clips at one place with the names of two sides, on a track of its own too.
    // A quarter is 24,000 samples of 40 ticks.
    let tick = |n: u64| MUSICAL | (ORIGIN + n);
    let sides = [
        [("Low.L", 24_000, 0), ("Low.R", tick(960_000), 0)],
        [("Mid.L", 48_000, 0), ("Mid.R", tick(1_920_040), 0)],
        [("Top.L", tick(2_880_000), 0), ("Top.R", tick(2_880_010), 0)],
        [("Vox.L", 0, 0), ("Vox.R", 0, 0)],
        [("Air.L", 50_000, 0), ("Air.R", 50_000, NONE)],
        [("Tom.L", 100_000, 0), ("Tom.R", 100_009, 0)],
        [("Pad.R", 150_000, 0), ("Pad.L", 150_000, 0)],
        [("Hat.L", 200_000, 0), ("Bell.R", 200_000, 0)],
    ];
    let own = [
        ("Vox.R", 0, 0),
        ("Kick.L", 50_000, 0),
        ("Kick", 90_000, NONE),
    ];
    let lanes = [
        sides.map(|s| s[0]).to_vec(),
        sides.map(|s| s[1]).to_vec(),
        own.to_vec(),
    ];
    let (mut rows, mut lists) = (Vec::new(), Vec::new());
    for lane in &lanes {
        let mut events = Vec::new();
        for &(name, start, gain) in lane {
            events.push(At(rows.len() as u32, start, PLAIN));
            rows.push(row(name, PART, gain, &[0; 2]));
        }
        lists.push(playlist(0x1052, 0x1050, "", &events));
    }
    // The list has none of these gains.
    let mut all = all(&[], [&[], &[]], &[0; 2]);
    all[2] = list(0x262a, &rows);
    all[4] = list(0x1054, &lists);
    all[5] = list(0x1015, &[track("Wide", &[0, 1]), track("Own", &[2])]);
    let song = Song::new(&all);
    let lines = told(&song);
    let want = "applied: Air.L, Bell.R, Hat.L, Kick.L, Low, Mid.L, Mid.R, Pad.L, Pad.R, Tom.L, Tom.R, Top and 2 more";
    assert_eq!(lines.len(), 2);
    assert!(lines[0].ends_with(want), "{lines:?}");
}

/// Opening a real session names the clips that have a gain and their recordings.
/// Every gain of the real sessions can be read, so nothing is said about any. How
/// many clips on tracks have one comes from a separate reading of the whole way there.
pub(super) fn is_told(song: &Path, audio: &Path, raw: &[u8]) {
    let (gains, _) = read_back(raw);
    let tracks = super::check::shown(raw);
    let clips = tracks.iter().flatten().flatten();
    let count = clips.filter(|c| gains[c.1].is_some()).count();
    println!("{count} clips with gain");
    let project = song.with_extension("brotools");
    let mut lines = super::super::open(raw, audio, true, &project).unwrap().1;
    lines.retain(|l| l.contains("lip gain"));
    assert_eq!(lines, Vec::<String>::new());
}

#[test]
fn channels_that_differ_only_in_gain_are_saved() {
    // Two clips on Wide show the same parts of A and B, one with a gain. The sides
    // open as one track, or apart if one starts later in its recording.
    let files = [("A.wav", 90_000), ("B.wav", 80_000)];
    let late = (PART.0 + 1, PART.1);
    let ways = [(PART, true), (late, false)];
    for ((part, whole), read) in ways.into_iter().flat_map(|w| [true, false].map(|r| (w, r))) {
        let mut all = sample();
        all[0] = media(&files.map(|(name, frames)| (name, 1, frames.into())));
        let rows = [(PART, 0, 0), (part, 1, 0), (PART, 0, NONE), (part, 1, NONE)];
        let rows = rows.map(|(part, file, gain): (_, u8, _)| {
            let mut row = row("c", part, gain, &[0; 2]);
            let at = row.len() - 48;
            row[at] = file;
            row
        });
        all[1] = list(0x262a, &rows);
        all[2] = list(0x2630, &[]);
        let lists = [0, 1].map(|side| {
            let events = [At(side, 0, PLAIN), At(side + 2, 100_000, PLAIN)];
            playlist(0x1052, 0x1050, "", &events)
        });
        all[3] = list(0x1054, &lists);
        all[4] = list(0x1015, &[track("Wide", &[0, 1])]);
        let levels = [level(0, 3.)];
        all.insert(1, list(0x2637, if read { &levels } else { &[] }));
        // The first clip has the gain, on both sides.
        let check = |song: &Song, gains: [[u32; 2]; 2]| {
            let (saved, mut lost) = song.save();
            lost.sort();
            if read {
                assert_eq!(lost, Vec::<String>::new());
                assert_eq!([0, 1].map(|n| named(&saved, n)), gains);
            } else {
                assert_eq!(lost, ["Wide · L: clips", "Wide · R: clips"]);
                assert!(saved == song.raw);
            }
        };
        let open = || Song::with(&all, &files.map(|(name, frames)| (name, 1, frames)));
        let names = if whole {
            &["Wide"][..]
        } else {
            &["Wide · L", "Wide · R"]
        };
        // Either clip takes the place of the other, on all channels.
        for (from, to) in [(0, 1), (1, 0)] {
            let mut song = open();
            for name in names {
                let clips = &mut song.track(name).clips;
                assert!(clips.iter().all(|c| c.right.is_some() == whole));
                clips[to] = Clip {
                    start: clips[to].start,
                    ..clips[from].clone()
                };
            }
            if read {
                check(&song, [[[0; 2]; 2], [[NONE; 2]; 2]][from]);
            } else {
                // A known limit: unread gains leave the session as it was. Opening
                // names such clips.
                let (saved, lost) = song.save();
                assert_eq!(lost, Vec::<String>::new());
                assert!(saved == song.raw);
                assert!(!told(&song).is_empty());
            }
        }
        if whole {
            continue;
        }
        // On one channel only, with a change on the other one at another time.
        for (side, other) in [(0, 1), (1, 0)] {
            let mut song = open();
            let clips = &mut song.track(names[side]).clips;
            clips[0] = Clip {
                start: 0,
                ..clips[1].clone()
            };
            // The pair stays linked only with the same edges on both sides.
            song.track(names[other]).clips[1].offset += 5;
            let mut gains = [[0, NONE]; 2];
            gains[side] = [NONE; 2];
            check(&song, gains);
        }
    }
}

/// The entries of the list, each as the place it starts at and its decibels.
fn entries(raw: &[u8]) -> Vec<(u64, f32)> {
    let c = Container::parse(raw).unwrap();
    let mut r = c.read(c.top(0x2637).unwrap().unwrap());
    let count = r.u32().unwrap();
    let all = (0..count).map(|_| {
        let row = r.take(30).unwrap();
        assert_eq!(row[..4], [1, 0x46, 1, 0]);
        let from = u64::from_le_bytes(row[18..26].try_into().unwrap());
        (from, f32::from_le_bytes(row[26..].try_into().unwrap()))
    });
    let all = all.collect();
    assert!(r.rest().is_empty());
    all
}
/// A gain that the list lacks gets an entry of its own, which clips share.
#[test]
fn a_new_gain_gets_an_entry() {
    let one = [(0, PART, 0), (100_000, PART, NONE)];
    let two = [(0, PART, NONE)];
    let open = || song(&[level(0, 3.)], [&one, &two], &[0; 2]);
    let three = open().track("One").clips[0].gain;
    let mut song = open();
    song.track("One").clips[1].gain = 0.5;
    song.track("Two").clips[0].gain = 0.5;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!([0, 1].map(|n| named(&saved, n)), [vec![0, 1], vec![1]]);
    let all = entries(&saved);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0], (0, 3.));
    assert_eq!(all[1].0, u64::from(PART.0));
    assert!((all[1].1 + 6.020_6).abs() < 1e-4, "{all:?}");
    // Back to one that is there, or to none at all.
    let mut song = open();
    song.track("One").clips[0].gain = 1.;
    song.track("Two").clips[0].gain = three;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!([0, 1].map(|n| named(&saved, n)), [vec![NONE; 2], vec![0]]);
    assert_eq!(entries(&saved), [(0, 3.)]);
}
/// No clip names an entry that starts behind its own beginning.
#[test]
fn a_clip_ahead_of_its_entry_gets_one_that_starts_there() {
    let from = u64::from(PART.0);
    let two = [(0, PART, NONE)];
    let mut song = song(&[level(from, 3.)], [&[(0, PART, 0)], &two], &[0; 2]);
    let clip = &mut song.track("One").clips[0];
    clip.offset -= 100;
    clip.frames += 100;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!(named(&saved, 0), [1]);
    let all = entries(&saved);
    assert_eq!((all.len(), all[0], all[1].0), (2, (from, 3.), from - 100));
    assert!((all[1].1 - 3.).abs() < 1e-5, "{all:?}");
}
/// What has no entry and cannot get one is named, and leaves none behind.
#[test]
fn a_gain_that_cannot_be_written_is_named() {
    let bend = |c: &mut Clip| {
        let point = |frame, gain| GainPoint {
            frame,
            gain,
            step: false,
        };
        c.props.line = vec![point(0, 1.), point(90_000, 0.5)].into();
    };
    type Edit<'a> = (&'a str, &'a dyn Fn(&mut Clip));
    let edits: [Edit; 4] = [
        ("silent", &|c| c.gain = 0.),
        ("too quiet", &|c| c.gain = 1e-6),
        ("just too quiet", &|c| c.gain = 1e-5_f32.next_down()),
        ("line", &bend),
    ];
    for (name, edit) in edits {
        let one = [0, 100_000, 200_000].map(|at| (at, PART, NONE));
        let two = [(0, PART, NONE)];
        let mut song = song(&[level(0, 3.)], [&one, &two], &[0; 2]);
        // The first clips get new entries before the last is refused. Two needs
        // one of them after that.
        song.track("One").clips[0].gain = 0.25;
        song.track("One").clips[1].gain = 0.5;
        edit(&mut song.track("One").clips[2]);
        song.track("Two").clips[0].gain = 0.5;
        let (saved, lost) = song.save();
        assert_eq!(lost, ["One: clips"], "{name}");
        assert_eq!(named(&saved, 0), [NONE; 3], "{name}");
        assert_eq!(named(&saved, 1), [1], "{name}");
        let all = entries(&saved);
        assert_eq!(all.len(), 2, "{name}");
        assert!((all[1].1 + 6.020_6).abs() < 1e-4, "{name} {all:?}");
    }
    // Without a list there is no place for a gain.
    let mut without = all(&[], [&[(0, PART, NONE)], &[]], &[0; 2]);
    without.retain(|b| b != &list(0x2637, &[]));
    let mut song = Song::new(&without);
    song.track("One").clips[0].gain = 0.5;
    let (saved, lost) = song.save();
    assert_eq!(lost, ["One: clips"]);
    assert!(saved == song.raw);
}
/// Of entries that sound the same a clip keeps its own, and another one gets that
/// which starts first.
#[test]
fn equal_entries_are_told_apart() {
    let levels = [2_000, 0, 500].map(|from| level(from, 3.));
    let two = [(0, PART, NONE)];
    let mut song = song(&levels, [&[(0, PART, 2)], &two], &[0; 2]);
    let clip = &mut song.track("One").clips[0];
    clip.start += 5;
    let gain = clip.gain;
    song.track("Two").clips[0].gain = gain;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    // No clip names the others, so they are not known.
    assert_eq!([0, 1].map(|n| named(&saved, n)), [[2], [2]]);
    let one = [
        (0, PART, 2),
        (50_000, PART, 1),
        (100_000, (3_000, 9_000), 0),
    ];
    let mut song = super::gain::song(&levels, [&one, &two], &[0; 2]);
    for clip in &mut song.track("One").clips {
        clip.start += 5;
    }
    song.track("Two").clips[0].gain = gain;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!([0, 1].map(|n| named(&saved, n)), [vec![2, 1, 0], vec![1]]);
    assert_eq!(entries(&saved).len(), 3);
}
#[test]
fn several_new_gains_get_an_entry_each() {
    let one = [(0, PART, NONE), (100_000, PART, NONE)];
    let mut song = song(&[level(0, 3.)], [&one, &[(0, PART, NONE)]], &[0; 2]);
    song.track("One").clips[0].gain = 0.5;
    song.track("One").clips[1].gain = 0.25;
    song.track("Two").clips[0].gain = 2.;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!([0, 1].map(|n| named(&saved, n)), [vec![1, 2], vec![3]]);
    let want = [3., -6.020_6, -12.041_2, 6.020_6];
    let all = entries(&saved);
    assert_eq!(all.len(), 4);
    assert!(
        all.iter().zip(want).all(|(a, b)| (a.1 - b).abs() < 1e-4),
        "{all:?}"
    );
}
/// A clip with an unknown end may name the first entry, which must not come to be.
#[test]
fn an_empty_list_stays_empty_beside_an_unread_clip() {
    let tracks = || -> [&[Placed]; 2] { [&[(0, PART, NONE)], &[(0, PART, 0)]] };
    for odd in [false, true] {
        let mut all = all(&[], tracks(), &[0; 2]);
        let last: &[u8] = if odd { &[0; 3] } else { &[0; 2] };
        let other = if odd { 0 } else { NONE };
        let rows = [row("c0", PART, NONE, &[0; 2]), row("c1", PART, other, last)];
        all[2] = list(0x262a, &rows);
        let mut song = Song::new(&all);
        song.track("One").clips[0].gain = 0.5;
        let (saved, lost) = song.save();
        if odd {
            assert_eq!(lost, ["One: clips"]);
            assert!(saved == song.raw);
        } else {
            assert_eq!(lost, Vec::<String>::new());
            assert_eq!(entries(&saved).len(), 1);
        }
    }
}
/// A line goes along when its clip is moved, cut or copied. There is no place for
/// another gain on top of it.
#[test]
fn a_line_stays_with_its_clip() {
    let line = super::levels::raw(500, &[(0, 0.), (6_000, -12.), (8_000, -12.)]);
    let open = || {
        let one = [(0, PART, 1)];
        song(
            &[level(0, 3.), line.clone()],
            [&one, &[(0, PART, 0)]],
            &[0; 2],
        )
    };
    let mut song = open();
    let clip = &mut song.track("One").clips[0];
    clip.start += 5;
    let mut part = clip.clone();
    (part.start, part.offset, part.frames) = (0, part.offset + 7_000, 900);
    song.track("Two").clips = vec![part];
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!([0, 1].map(|n| named(&saved, n)), [[1], [1]]);
    for away in [0, 5] {
        let mut song = open();
        let clip = &mut song.track("One").clips[0];
        (clip.gain, clip.start) = (0.5, away);
        let (saved, lost) = song.save();
        assert_eq!(lost, ["One: clips"]);
        assert!(saved == song.raw);
    }
}
/// Entries of one track stay when another track takes its own back.
#[test]
fn a_refused_track_takes_back_only_its_own_entries() {
    let two = [(0, PART, NONE), (100_000, PART, NONE)];
    let mut song = song(&[level(0, 3.)], [&[(0, PART, NONE)], &two], &[0; 2]);
    song.track("One").clips[0].gain = 0.25;
    song.track("Two").clips[0].gain = 0.5;
    song.track("Two").clips[1].gain = 0.;
    let (saved, lost) = song.save();
    assert_eq!(lost, ["Two: clips"]);
    assert_eq!([0, 1].map(|n| named(&saved, n)), [vec![1], vec![NONE; 2]]);
    let all = entries(&saved);
    assert!(
        all.len() == 2 && (all[1].1 + 12.041_2).abs() < 1e-4,
        "{all:?}"
    );
}
/// An earlier build could move a clip whose gain cannot be read. Going back to that
/// file must not write the clip anew, which would take its gain away.
#[test]
fn an_unread_gain_is_not_lost_to_an_earlier_save() {
    let two = [(0, PART, NONE)];
    let at = |start| song(&[], [&[(start, PART, 0)], &two], &[0; 2]);
    let (disk, mut song) = (at(500).raw, at(0));
    song.track("One").clips[0].start = 500;
    let (saved, lost) = song.save_over(&disk);
    assert!(lost[0].starts_with("One: clips"), "{lost:?}");
    assert_eq!(named(&saved, 0), [0]);
}
/// The file has decibels, which few gains go through unchanged. What a user set is
/// still what the session has after saving.
#[test]
fn a_gain_can_be_rounded_in_the_file() {
    use super::super::{container::Cursor, levels};
    let back = |gain: f32| {
        let row = levels::flat(0, gain).unwrap();
        levels::entry(&mut Cursor::new(&row)).unwrap().heard().0
    };
    let gains = (0..60_000).map(|n| 1.1e-5 * 1.000_25_f32.powi(n));
    let gains = gains.filter(|g| *g < 60.).collect::<Vec<_>>();
    assert!(*gains.last().unwrap() > 30.);
    let far = |g: f32| (back(g) - g).abs() / g;
    // Of a clip with a line that is the only gain the file can say.
    assert!(back(1.) == 1. && back(1_f32.next_up()) != 1. && back(1_f32.next_down()) != 1.);
    assert!(gains.iter().all(|&g| far(g) < 9e-7));
    let most = gains
        .iter()
        .copied()
        .max_by(|a, b| far(*a).total_cmp(&far(*b)));
    let most = most.unwrap();
    assert!(far(most) > 0.);
    let two = [(0, PART, NONE)];
    let mut song = song(&[level(0, 3.)], [&[(0, PART, NONE)], &two], &[0; 2]);
    song.track("One").clips[0].gain = most;
    let (_, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    let opened = song.reopened();
    let one = opened.tracks.iter().find(|t| t.name == "One").unwrap();
    assert_eq!(one.clips[0].gain, most);
}
/// A clip can name an entry that is not in the list. One more entry would be there
/// for it, so none is added, whether or not a track plays the clip.
#[test]
fn an_added_entry_goes_to_no_clip_that_names_a_missing_one() {
    let two = [(0, PART, NONE)];
    // A clip that is not placed, one without a length, and none.
    for (spare, frames, refused) in [(true, PART.1, true), (false, 0, true), (true, 0, true)] {
        for (names, refused) in [(1, refused), (9, refused), (0, false), (NONE, false)] {
            let mut one = vec![(0, PART, NONE)];
            if !spare {
                one.push((100_000, (PART.0, frames), names));
            }
            let mut all = all(&[level(0, 3.)], [&one, &two], &[0; 2]);
            if spare {
                let clips = [
                    row("c0", PART, NONE, &[0; 2]),
                    row("c1", PART, NONE, &[0; 2]),
                    row("spare", (PART.0, frames), names, &[0; 2]),
                ];
                all[2] = list(0x262a, &clips);
            }
            let mut song = Song::new(&all);
            song.track("One").clips[0].gain = 0.5;
            let (saved, lost) = song.save();
            if refused {
                assert_eq!(lost, ["One: clips"], "{spare} {frames} {names}");
                assert!(saved == song.raw);
            } else {
                assert_eq!(lost, Vec::<String>::new(), "{spare} {frames} {names}");
                assert_eq!(entries(&saved).len(), 2);
            }
            // Without a new entry there is nothing to refuse.
            song.track("One").clips[0].gain = 1.;
            song.track("One").clips[0].start += 5;
            assert_eq!(song.save().1, Vec::<String>::new());
        }
    }
}
/// Nothing is added to a list with an entry that no real one looks like, even if no
/// clip names that.
#[test]
fn a_damaged_list_gets_no_entry() {
    let two = [(0, PART, NONE)];
    let change = |at: usize, byte: u8| {
        let mut row = level(0, 3.);
        row[at] = byte;
        row
    };
    let mut long = level(0, 3.);
    long.extend([0; 8]);
    long[4] = 30;
    let bad = [
        vec![0; 8],
        long,
        change(0, 2),
        change(8, 1),
        change(10, 0),
        change(10, 2),
        change(14, 8),
        change(16, 1),
    ];
    for (n, row) in bad.into_iter().enumerate() {
        for levels in [vec![row.clone(), level(0, 6.)], vec![level(0, 6.), row]] {
            let named = u32::from(levels[0] != level(0, 6.));
            let mut song = song(&levels, [&[(0, PART, named)], &two], &[0; 2]);
            song.track("Two").clips[0].gain = 0.5;
            let (saved, lost) = song.save();
            assert_eq!(lost, ["Two: clips"], "{n}");
            assert!(saved == song.raw);
            // What is there can still be used.
            let gain = song.track("One").clips[0].gain;
            song.track("Two").clips[0].gain = gain;
            let (saved, lost) = song.save();
            assert_eq!(lost, Vec::<String>::new(), "{n}");
            assert_eq!(super::gain::named(&saved, 1), [named]);
        }
    }
}
/// Lines that take about this many points when they are opened, up to 5% more.
fn points(count: u32) -> Vec<u8> {
    let steps = (0..count / 136).map(|n| (n * 1_000, if n % 2 == 0 { 36. } else { -100. }));
    super::levels::raw(0, &steps.collect::<Vec<_>>())
}
/// All lines together have a limit. More copies of one must not cost another track
/// the line it has.
#[test]
fn copies_of_a_line_leave_room_for_the_others() {
    let copy = |song: &mut Song, name: &str, count: u64| {
        let mut clip = song.track(name).clips[0].clone();
        for _ in 0..count {
            clip.start += 100_000;
            song.track(name).clips.push(clip.clone());
        }
    };
    let (one, two) = ([(0, PART, 0)], [(0, PART, 1)]);
    let open = |each: u32| song(&[points(each), points(each)], [&one, &two], &[0; 2]);
    for (each, count, fits) in [(400_000, 1, false), (200_000, 2, true), (200_000, 5, false)] {
        for name in ["One", "Two"] {
            let mut song = open(each);
            copy(&mut song, name, count);
            // A track that is not to blame is still written.
            let other = if name == "One" { "Two" } else { "One" };
            song.track(other).clips[0].start += 5;
            let (saved, lost) = song.save();
            let refused = [format!("{name}: clips")];
            assert_eq!(lost, if fits { &[][..] } else { &refused[..] }, "{each}");
            let both = Document::decode(&saved).unwrap().levels.heard;
            assert_eq!(both.len(), 2);
            song.raw = saved;
            assert_eq!(told(&song), Vec::<String>::new());
        }
    }
    // Two tracks that play one list have it twice.
    let mut both = all(&[points(200_000), points(300_000)], [&one, &two], &[0; 2]);
    both[5] = list(
        0x1015,
        &[track("One", &[0]), track("Again", &[0]), track("Two", &[1])],
    );
    let mut song = Song::new(&both);
    copy(&mut song, "One", 1);
    copy(&mut song, "Again", 1);
    let (saved, lost) = song.save();
    assert!(lost.contains(&"One: clips".into()), "{lost:?}");
    assert!(!lost.iter().any(|l| l.starts_with("Two")), "{lost:?}");
    assert!(saved == song.raw);
    // A line that had no room on opening keeps no other track from being written.
    let mut full = all(&[points(700_000), points(600_000)], [&one, &[]], &[0; 2]);
    let clips = [row("c0", PART, 0, &[0; 2]), row("spare", PART, 1, &[0; 2])];
    full[2] = list(0x262a, &clips);
    let mut song = Song::new(&full);
    assert_eq!(Document::decode(&song.raw).unwrap().levels.heard.len(), 1);
    song.track("One").clips[0].start += 5;
    assert_eq!(song.save().1, Vec::<String>::new());
}
/// A clip finds its line among many of one length without going through them.
#[test]
fn a_line_is_found_quickly_among_many() {
    use super::super::gain::Entries;
    const MANY: u32 = 30_000;
    let levels = (0..MANY).map(|n| super::levels::raw(0, &[(0, 0.), (9, 0.5 + n as f32 / 1e6)]));
    let levels = levels.collect::<Vec<_>>();
    let one = (0..MANY).map(|n| (u64::from(n) * 30_000, PART, n));
    let two = (0..5_000).map(|n| (n * 30_000, PART, NONE));
    let (one, two) = (one.collect::<Vec<_>>(), two.collect::<Vec<_>>());
    let mut song = song(&levels, [&one, &two], &[0; 2]);
    let line = song.track("One").clips[MANY as usize - 1]
        .props
        .line
        .clone();
    let entry = MANY - 1;
    for line in [Default::default(), line] {
        for clip in &mut song.track("Two").clips {
            clip.start += 5;
            clip.props.line = std::sync::Arc::clone(&line);
        }
        let (saved, lost) = song.save();
        assert_eq!(lost, Vec::<String>::new());
        let entry = if line.is_empty() { NONE } else { entry };
        assert!(named(&saved, 1).iter().all(|n| *n == entry));
    }
    // A whole save takes too long, and never the same, to show what this costs.
    let doc = Document::decode(&song.raw).unwrap();
    let all = (0..MANY).map(|n| doc.sounds(n).unwrap());
    let all = all.collect::<Vec<_>>();
    // Going through them from either end takes 450 million steps, and about fifty times as
    // long here. That is measured beside it with every hundredth, as computers differ. A busy
    // one can hold up one try, and not all three.
    let mut took = vec![];
    while took
        .last()
        .is_none_or(|[own, all]: &[std::time::Duration; 2]| *own * 5 > *all * 100)
    {
        assert!(took.len() < 3, "{took:?}");
        let clock = std::time::Instant::now();
        for own in all.iter().step_by(100) {
            let own = (own.0, own.1[..].into());
            assert!(all.contains(&own));
        }
        let each = clock.elapsed();
        let clock = std::time::Instant::now();
        let mut entries = Entries::of(&doc);
        for (gain, line) in &all {
            // Each is a copy, so that it is told by what is in it.
            let own = (*gain, line[..].into());
            let place = (0, u64::from(PART.0));
            let found = entries.find(place, Some(NONE), &own).unwrap();
            // Some next to each other are the same once they are read.
            assert!(all[found as usize] == own);
        }
        took.push([clock.elapsed(), each]);
    }
    println!("{took:?}");
}
/// This clip row on a channel of another recording.
fn on(mut row: Vec<u8>, media: u8, channel: u8) -> Vec<u8> {
    // Both numbers follow the core.
    let core = u32::from_le_bytes(row[12..16].try_into().unwrap()) as usize;
    (row[16 + core], row[20 + core]) = (media, channel);
    row
}
/// A line that had no room on opening stays out. An edit elsewhere must not bring
/// it back, as the track that has it would sound different.
#[test]
fn a_line_without_room_does_not_come_back() {
    let one = [(0, PART, 0), (100_000, PART, 0), (200_000, PART, NONE)];
    let open = |second: u32| {
        let levels = [points(400_000), points(second / 2)];
        let mut all = all(&levels, [&one, &[(0, PART, 1)]], &[0; 2]);
        let mut rows = [0, 0, NONE]
            .map(|gain| row("c", PART, gain, &[0; 2]))
            .to_vec();
        for channel in 0..2 {
            let name = ["other.L", "other.R"][usize::from(channel)];
            rows.push(on(row(name, PART, 1, &[0; 2]), 1, channel));
        }
        all[2] = list(0x262a, &rows);
        let first = [(0, 0), (1, 100_000), (2, 200_000)].map(|(n, at)| At(n, at, PLAIN));
        let lists = [&first[..], &[At(3, 0, PLAIN)], &[At(4, 0, PLAIN)]];
        let lists = lists.map(|events| playlist(0x1052, 0x1050, "", events));
        all[4] = list(0x1054, &lists);
        all[5] = list(0x1015, &[track("One", &[0]), track("Two", &[1, 2])]);
        Song::new(&all)
    };
    type Edit = (&'static str, bool, fn(&mut Track));
    let edits: [Edit; 5] = [
        ("one copy less", false, |t| drop(t.clips.remove(1))),
        ("none", false, |t| drop(t.clips.drain(..2))),
        ("one more", false, |t| {
            let mut clip = t.clips[0].clone();
            clip.start = 300_000;
            t.clips.push(clip);
        }),
        ("moved", true, |t| t.clips[1].start += 5),
        ("plain one gone", true, |t| drop(t.clips.remove(2))),
    ];
    for (what, fine, edit) in edits {
        let mut song = open(500_000);
        let lines = told(&song);
        assert!(lines[0].ends_with("not applied: other"), "{lines:?}");
        edit(song.track("One"));
        let (saved, lost) = song.save();
        if fine {
            assert_eq!(lost, Vec::<String>::new(), "{what}");
            song.raw = saved;
            assert_eq!(told(&song), lines, "{what}");
        } else {
            assert_eq!(lost, ["One: clips"], "{what}");
            assert!(saved == song.raw, "{what}");
        }
        // With room for all of them, copies can come and go.
        let mut song = open(100_000);
        assert_eq!(told(&song), Vec::<String>::new());
        edit(song.track("One"));
        let (_, lost) = song.save();
        let full = what == "one more";
        assert_eq!(lost, if full { &["One: clips"][..] } else { &[] }, "{what}");
    }
    // What one track gives up is there for the next.
    let two = [(0, PART, 1)];
    let levels = [points(400_000), points(100_000)];
    for (less, lost) in [(true, &[][..]), (false, &["Two: clips"])] {
        let mut song = song(&levels, [&one, &two], &[0; 2]);
        if less {
            song.track("One").clips.remove(1);
        }
        let mut clip = song.track("Two").clips[0].clone();
        for start in [100_000, 200_000] {
            clip.start = start;
            song.track("Two").clips.push(clip.clone());
        }
        assert_eq!(song.save().1, lost);
    }
}
/// The same when the whole track goes.
#[test]
fn a_track_stays_if_a_line_would_come_back() {
    for (each, stays) in [(250_000, true), (50_000, false)] {
        let mut blocks = super::order::tables(&[]);
        let put = |blocks: &mut Vec<Vec<u8>>, kind: u16, new: Vec<u8>| {
            let old = blocks.iter_mut().find(|b| b[7..9] == kind.to_le_bytes());
            *old.unwrap() = new;
        };
        let clip = |name, gain| row(name, PART, gain, &[0; 2]);
        let rows = [
            clip("a", 0),
            clip("b", 0),
            on(clip("w.L", 1), 1, 0),
            on(clip("w.R", 1), 1, 1),
        ];
        put(&mut blocks, 0x262a, list(0x262a, &rows));
        let at = |n, beat| At(n, MUSICAL | (ORIGIN + beat * BEAT), PLAIN);
        let lists = [
            ("Mono", vec![at(0, 0), at(1, 8)]),
            ("Wide", vec![at(2, 0)]),
            ("Wide", vec![at(3, 0)]),
        ];
        let lists = lists.map(|(name, events)| playlist(0x1052, 0x1050, name, &events));
        put(&mut blocks, 0x1054, list(0x1054, &lists));
        blocks.insert(1, list(0x2637, &[points(400_000), points(each)]));
        let song = super::index::Song::new(&document(&blocks, 0xc5));
        let (mut now, original) = song.open();
        super::remove::delete(&mut now, &["Mono"]);
        let out = original.rewrite(&now).unwrap();
        if stays {
            assert_eq!(out.missing, ["Mono: removed track"]);
            assert!(out.bytes == document(&blocks, 0xc5));
        } else {
            assert_eq!(out.missing, Vec::<String>::new());
        }
    }
}
/// Each track costs what it changes, however many lines the session has.
#[test]
fn many_tracks_go_beside_many_lines() {
    use super::super::gain::Entries;
    const MANY: u32 = 20_000;
    let levels = (0..MANY).map(|_| super::levels::raw(0, &[(0, 0.), (9, 0.5)]));
    let one = (0..MANY).map(|n| (u64::from(n) * 30_000, PART, n));
    let (levels, one) = (levels.collect::<Vec<_>>(), one.collect::<Vec<_>>());
    let song = song(&levels, [&one, &[(0, PART, NONE)]], &[0; 2]);
    let doc = Document::decode(&song.raw).unwrap();
    let mut entries = Entries::of(&doc);
    let clock = std::time::Instant::now();
    for _ in 0..MANY {
        assert!(entries.play(&[(1, vec![NONE])]));
        assert!(entries.play(&[(1, vec![0])]));
    }
    // The other way takes 800 million steps.
    assert!(clock.elapsed().as_secs() < 5, "{:?}", clock.elapsed());
}
/// The first copy of a line that no track plays is free, as it is read once anyway.
/// The next one is not, even if another track has the first.
#[test]
fn a_line_that_two_tracks_start_to_play_counts_twice() {
    use super::super::gain::Entries;
    for (each, fits) in [(600_000, false), (400_000, true)] {
        let mut all = all(
            &[points(each)],
            [&[(0, PART, NONE)], &[(0, PART, NONE)]],
            &[0; 2],
        );
        let rows = [NONE, NONE, 0].map(|gain| row("c", PART, gain, &[0; 2]));
        all[2] = list(0x262a, &rows);
        let doc = Document::decode(&Song::new(&all).raw).unwrap();
        let mut entries = Entries::of(&doc);
        assert!(entries.play(&[(0, vec![0])]));
        assert_eq!(entries.play(&[(1, vec![0])]), fits);
    }
}
/// Rounding is no loss only where the file has the rounded gain in it.
#[test]
fn a_small_change_that_is_refused_is_named() {
    let line = super::levels::raw(500, &[(0, 0.), (6_000, -12.)]);
    // A clip that names a missing entry keeps new ones out.
    let clips = [
        row("line", PART, 1, &[0; 2]),
        row("flat", PART, 0, &[0; 2]),
        row("none", PART, NONE, &[0; 2]),
        row("spare", PART, 9, &[0; 2]),
    ];
    let one = [(0, PART, 1), (100_000, PART, 0), (200_000, PART, NONE)];
    for n in 0..3 {
        for by in [1. - 5e-7, 1. + 5e-7] {
            let mut all = all(&[level(0, 3.), line.clone()], [&one, &[]], &[0; 2]);
            all[2] = list(0x262a, &clips);
            let mut song = Song::new(&all);
            let clip = &mut song.track("One").clips[n];
            let was = clip.gain;
            clip.gain *= by;
            assert!(clip.gain != was);
            let (saved, lost) = song.save();
            assert_eq!(lost, ["One: clips"], "{n} {by}");
            assert!(saved == song.raw);
            let opened = song.reopened();
            let one = opened.tracks.iter().find(|t| t.name == "One").unwrap();
            assert_eq!(one.clips[n].gain, was);
        }
    }
}
/// Decibels are rounded to -100 on both sides of the lowest gain that is read.
#[test]
fn the_lowest_gain_is_told_from_the_next_one() {
    use super::super::levels::{flat, kept};
    let (lowest, below) = (1e-5_f32, 1e-5_f32.next_down());
    assert_eq!((20. * f64::from(below).log10()) as f32, -100.);
    assert_eq!(kept(lowest), Some(lowest));
    assert!(flat(0, lowest).is_some());
    assert!(kept(below).is_none() && flat(0, below).is_none());
    assert!(kept(f32::NAN).is_none());
    let two = [(0, PART, NONE)];
    let mut song = song(&[level(0, -100.)], [&[(0, PART, 0)], &two], &[0; 2]);
    assert_eq!(song.track("One").clips[0].gain, lowest);
    song.track("One").clips[0].gain = below;
    let (saved, lost) = song.save();
    assert_eq!(lost, ["One: clips"]);
    assert!(saved == song.raw);
    song.track("One").clips[0].gain = lowest;
    song.track("Two").clips[0].gain = lowest;
    let (saved, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!([0, 1].map(|n| named(&saved, n)), [[0], [0]]);
}
/// Names count up from the clip that was cut. The reader takes 4,096 bytes.
#[test]
fn a_refused_track_gives_its_names_back() {
    for (length, fits) in [(1, true), (4_093, true), (4_094, false)] {
        let name = "x".repeat(length);
        let mut all = all(&[level(0, 3.)], [&[], &[]], &[0; 2]);
        all[2] = list(0x262a, &[row(&name, PART, NONE, &[0; 2])]);
        let one = (0..120).map(|n| At(0, n * 100_000, PLAIN));
        let one = one.collect::<Vec<_>>();
        let lists = [&one[..], &[At(0, 0, PLAIN)]];
        all[4] = list(0x1054, &lists.map(|e| playlist(0x1052, 0x1050, "", e)));
        let mut song = Song::new(&all);
        // Each of these gets a name before the last clip is refused.
        let clips = &mut song.track("One").clips;
        for (n, clip) in clips.iter_mut().enumerate() {
            clip.frames -= 1 + n as u64;
        }
        clips.last_mut().unwrap().gain = 0.;
        song.track("Two").clips[0].frames = 12_000;
        let (saved, lost) = song.save();
        let doc = Document::decode(&saved).unwrap();
        let names = doc.clips.iter().map(|c| c.name.clone());
        let names = names.collect::<Vec<_>>();
        if fits {
            assert_eq!(lost, ["One: clips"], "{length}");
            assert!(names == [name.clone(), format!("{name}-01")], "{length}");
        } else {
            assert_eq!(lost, ["One: clips", "Two: clips"], "{length}");
            assert!(saved == song.raw);
        }
    }
}
/// The book of a session with one clip of each of these names.
fn with_book(names: &[String], test: impl FnOnce(&mut super::super::clips::Book)) {
    let mut all = all(&[], [&[], &[]], &[0; 2]);
    let rows = names.iter().map(|n| row(n, PART, NONE, &[0; 2]));
    all[2] = list(0x262a, &rows.collect::<Vec<_>>());
    let doc = Document::decode(&document(&all, 0xc5)).unwrap();
    let held = BTreeSet::new();
    test(&mut super::super::clips::Book::new(
        &doc,
        &held,
        vec![],
        0,
        1_000_000,
    ));
}
/// Only what the last track took is free again, and the lowest number goes first.
#[test]
fn only_a_refused_track_frees_numbers() {
    let names = ["x", "x-02", "x.L"].map(String::from);
    with_book(&names, |book| {
        let get = |book: &mut super::super::clips::Book, count, base| {
            let names = (0..count).map(|_| book.name(base).unwrap());
            names.collect::<Vec<_>>()
        };
        book.mark();
        assert_eq!(get(book, 2, 0), ["x-01", "x-03"]);
        let mark = book.mark();
        assert_eq!(get(book, 3, 0), ["x-04", "x-05", "x-06"]);
        assert_eq!(get(book, 1, 2), ["x-01.L"]);
        book.rewind(mark);
        // One track takes less than was freed, and one of them is refused too.
        book.mark();
        assert_eq!(get(book, 1, 0), ["x-04"]);
        let mark = book.mark();
        assert_eq!(get(book, 3, 0), ["x-05", "x-06", "x-07"]);
        book.rewind(mark);
        book.mark();
        assert_eq!(get(book, 4, 0), ["x-05", "x-06", "x-07", "x-08"]);
        assert_eq!(get(book, 2, 2), ["x-01.L", "x-02.L"]);
        // Names from an added one keep clear of its own.
        assert_eq!(get(book, 1, 1), ["x-02-01"]);
    });
    // Only names in the form of new ones are in the way of them.
    let names = [
        "x", "x-1", "x-002", "x-+3", "x-03", "x-04", "x-04", "x-05.L", "x-06", "x-99", "x-100",
        "x.R", "x-01.R", "x-02.L", "y-01", "-01",
    ];
    with_book(&names.map(String::from), |book| {
        let names = (0..100).map(|_| book.name(0).unwrap()).collect::<Vec<_>>();
        assert_eq!(names[..4], ["x-01", "x-02", "x-05", "x-07"]);
        assert_eq!(names[94..96], ["x-98", "x-101"]);
        assert_eq!(book.name(11).unwrap(), "x-02.R");
    });
}
/// Names that are taken are gone through once, however many tracks are refused.
#[test]
fn many_refused_tracks_go_beside_many_names() {
    let names = std::iter::once("x".into()).chain((2..=50_000).map(|n| format!("x-{n:02}")));
    with_book(&names.collect::<Vec<_>>(), |book| {
        let clock = std::time::Instant::now();
        for _ in 0..2_000 {
            let mark = book.mark();
            assert_eq!(book.name(0).unwrap(), "x-01");
            assert_eq!(book.name(0).unwrap(), "x-50001");
            book.rewind(mark);
        }
        // Going through them each time takes 100 million steps.
        assert!(clock.elapsed().as_secs() < 5, "{:?}", clock.elapsed());
    });
}
/// Refused tracks leave nothing behind in the lookup, however many gains they try.
#[test]
fn refused_gains_are_forgotten() {
    use super::super::gain::Entries;
    let one = [(0, PART, 0), (100_000, PART, NONE)];
    for levels in [&[level(0, 3.)][..], &[]] {
        let mut all = all(levels, [&one, &[]], &[0; 2]);
        if levels.is_empty() {
            all.retain(|b| b != &list(0x2637, &[]));
        }
        let doc = Document::decode(&Song::new(&all).raw).unwrap();
        let mut entries = Entries::of(&doc);
        let came = entries.same.len();
        assert_eq!(came, levels.len());
        let try_out = |entries: &mut Entries, from, gain| {
            let found = entries.find((0, from), Some(NONE), &(gain, [].into()));
            assert_eq!(found.is_some(), !levels.is_empty());
        };
        for n in 0..1_000 {
            let had = entries.added();
            // One goes behind another that sounds the same.
            let gain = 0.1 + n as f32 / 10_000.;
            try_out(&mut entries, 500, gain);
            try_out(&mut entries, 0, gain);
            assert_eq!(entries.added(), had + 2 * levels.len());
            entries.rewind(had);
            assert_eq!(entries.same.len(), came);
        }
        // What was there before is found as ever.
        if let Some(gain) = doc.sounds(0).filter(|_| came > 0) {
            assert_eq!(entries.find((0, 0), None, &gain), Some(0));
        }
    }
}
/// The clip that each new one is named after is what a plain search finds.
#[test]
fn new_clips_come_from_what_a_plain_search_finds() {
    use super::super::document::Position;
    let mut seed = 7_u64;
    let mut random = |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % below
    };
    for round in 0..40 {
        // Few different places, so that many show as much.
        let steps = [4, 12, 60][round % 3];
        let mut part = || {
            let (a, b) = (random(steps), random(steps));
            (100 * a.min(b), 100 * (a.max(b) + 1))
        };
        let old = (0..30).map(|_| part()).collect::<Vec<_>>();
        let new = (0..30).map(|_| part()).collect::<BTreeSet<_>>();
        let place = |n: usize| (n as u64 * 37 % 64) * 10_000;
        let one = old.iter().enumerate();
        let one = one.map(|(n, &(a, b))| (place(n), (a as u32, (b - a) as u32), NONE));
        let one = one.collect::<Vec<_>>();
        let mut song = song(&[], [&one, &[]], &[0; 2]);
        let like = song.track("One").clips[0].clone();
        let mut want = Vec::new();
        for (n, &(a, b)) in new.iter().enumerate() {
            let at = place(30 + n);
            let mut clip = like.clone();
            (clip.start, clip.offset, clip.frames) = (at, a, b - a);
            song.track("One").clips.push(clip);
            let best = (0..old.len()).max_by_key(|&n| {
                let shared = old[n].1.min(b).saturating_sub(old[n].0.max(a));
                let away = std::cmp::Reverse((place(n).abs_diff(at), n));
                (old[n] == (a, b), shared, away)
            });
            let best = best.filter(|&n| old[n].1.min(b) > old[n].0.max(a));
            want.push((at, best));
        }
        let doc = Document::decode(&song.kept()).unwrap();
        for (at, best) in want {
            // Without one it is made after any clip of the recording.
            let Some(best) = best else { continue };
            let events = &doc.playlists[0].events;
            let found = events
                .iter()
                .find(|e| matches!(e.at, Position::Samples(s) if s == at));
            let clip = &doc.clips[found.unwrap().index];
            let from = clip.name.split('-').next().unwrap();
            assert_eq!(from, format!("c{best}"), "round {round} at {at}");
        }
    }
}
/// What a clip came from decides whether it can be cut, so none is left out.
#[test]
fn a_clip_behind_many_stretched_ones_is_found() {
    let mut all = all(&[level(0, 3.)], [&[], &[]], &[0; 2]);
    let rows = (1..=100).map(|n| bent((n, 10)));
    let rows = rows.chain([row("plain", (101, 20_000), NONE, &[0; 2])]);
    all[2] = list(0x262a, &rows.collect::<Vec<_>>());
    let events = (0..=100).map(|n| At(n, u64::from(n) * 100_000, PLAIN));
    let one = playlist(0x1052, 0x1050, "", &events.collect::<Vec<_>>());
    all[4] = list(0x1054, &[one, playlist(0x1052, 0x1050, "", &[])]);
    let mut song = Song::new(&all);
    let clips = &mut song.track("One").clips;
    let mut clip = clips[100].clone();
    (clip.start, clip.offset, clip.frames, clip.gain) = (20_000_000, 0, 24_000, 0.5);
    clips.push(clip);
    let saved = song.kept();
    assert_eq!(named(&saved, 0)[101], 1);
    let doc = Document::decode(&saved).unwrap();
    assert_eq!(doc.clips.last().unwrap().name, "plain-01");
}
/// Many clips that show all of a new one, and many that show a bit of it. Those would
/// all have to be compared with each other, so the track stays as it is. The comparison
/// itself is timed next to its code, as a whole save depends on what else is running.
#[test]
fn many_different_parts_are_cut_or_given_up() {
    const MANY: u32 = 20_000;
    type Part = fn(u32) -> (u32, u32);
    let cases: [(Part, Part); 2] = [
        (|n| (0, 30_000 + n), |n| (0, 5_000 + n)),
        (|n| (20_000 + n, 1), |n| (n / 2, 60_000 + n % 2)),
    ];
    for (n, (old, new)) in cases.into_iter().enumerate() {
        let one = (0..MANY).map(|n| (u64::from(n) * 100_000, old(n), NONE));
        let one = one.collect::<Vec<_>>();
        let mut song = song(&[level(0, 3.)], [&one, &[]], &[0; 2]);
        for (n, clip) in song.track("One").clips.iter_mut().enumerate() {
            let (offset, frames) = new(n as u32);
            (clip.offset, clip.frames) = (offset.into(), frames.into());
            clip.gain = 0.5;
        }
        let (saved, lost) = song.save();
        let (want, gain) = [(&[][..], 1), (&["One: clips"], NONE)][n];
        assert_eq!(lost, want);
        assert_eq!(named(&saved, 0), vec![gain; MANY as usize]);
    }
}
/// Two tracks with this many different cuts take more comparisons than a save has.
const HEAVY: usize = 800;
fn heavy() -> Vec<Placed> {
    let lane = (0..HEAVY as u32).map(|n| (u64::from(n) * 100_000, (20_000 + n, 1), NONE));
    lane.collect()
}
/// Gives this many clips of a track another part and a gain.
fn recut(song: &mut Song, name: &str, count: usize, gain: f32) {
    let clips = song.track(name).clips.iter_mut().zip(0..);
    for (clip, n) in clips.take(count) {
        (clip.offset, clip.frames, clip.gain) = (n / 2, 60_000 + n % 2, gain);
    }
}
/// The gain and the length of every clip in the file.
fn held(raw: &[u8], list: usize) -> (Vec<u32>, Vec<u64>) {
    let doc = Document::decode(raw).unwrap();
    let events = doc.playlists[list].events.iter();
    let frames = events.map(|e| doc.clips[e.index].frames);
    (named(raw, list), frames.collect())
}
/// Everything on these lists is as in the file before. The new edits of the other track
/// are named.
fn stays(out: brotools_engine::Result<crate::Rewritten>, disk: &[u8], lists: &[usize]) {
    let out = out.unwrap();
    for &list in lists {
        assert_eq!(held(&out.bytes, list), held(disk, list));
    }
    let lost = out.missing.iter().filter(|l| l.ends_with(": clips"));
    assert_eq!(lost.count(), 1, "{:?}", out.missing);
    let undone = out.missing.iter().any(|l| l.contains("goes back"));
    assert!(!undone, "{:?}", out.missing);
}
/// All tracks share the limit for comparisons. If a new edit does not fit next to
/// what the file holds, it stays out, whichever of them comes first.
#[test]
fn a_new_edit_takes_no_place_of_a_saved_one() {
    std::thread::scope(|s| {
        for (saved, new) in [("Two", "One"), ("One", "Two")] {
            // The other track is new, or has a small edit in the file as well.
            for before in [0, 100] {
                s.spawn(move || keeps_saved_edit(saved, new, before));
            }
        }
    });
}
fn keeps_saved_edit(saved: &str, new: &str, before: usize) {
    let lane = heavy();
    let mut song = song(&[level(0, 3.)], [&lane, &lane], &[0; 2]);
    recut(&mut song, saved, HEAVY, 0.5);
    recut(&mut song, new, before, 0.5);
    let (first, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    let known = [0, 1].map(|list| held(&first, list));
    let count = |name| known[usize::from(name == "Two")].0.iter();
    let count = |name| count(name).filter(|&&g| g != NONE).count();
    assert_eq!((count(saved), count(new)), (HEAVY, before));
    song.replace();
    let small = song.now.clone();
    recut(&mut song, new, HEAVY, 0.25);
    all_stay(&song, &first);
    // Without the new edit all is as it was.
    song.now = small;
    let (again, lost) = song.save();
    assert!(again == first && lost.is_empty());
}
/// From the file alone, then from the session the app knows.
fn all_stay(song: &Song, disk: &[u8]) {
    let last = super::super::Before::File(disk);
    stays(song.after(last), disk, &[0, 1]);
    stays(song.original.rewrite(&song.now), disk, &[0, 1]);
}
/// The saved track has a recording of its own. It goes from the list once the track
/// does not fit, and the next attempt fails for want of it. The limit still counts.
#[test]
fn a_limit_counts_after_a_recording_is_dropped() {
    let lane = heavy();
    let mut song = song(&[level(0, 3.)], [&lane, &lane], &[0; 2]);
    take(&song.file("Vox.wav"), MONO, 48_000, 9_000);
    recut(&mut song, "Two", HEAVY, 0.5);
    let vox = piece("Vox.wav", 90_000_000, 0, 9_000);
    song.track("Two").clips.push(vox);
    let (first, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    song.replace();
    let small = song.now.clone();
    recut(&mut song, "One", HEAVY, 0.25);
    all_stay(&song, &first);
    song.now = small;
    let (again, lost) = song.save();
    assert!(again == first && lost.is_empty());
}
/// An order that cannot be written takes another way back to the last save.
#[test]
fn a_limit_counts_beside_an_order_that_stays() {
    let lane = heavy();
    let mut song = song(&[level(0, 3.)], [&lane, &lane], &[0; 2]);
    recut(&mut song, "Two", HEAVY, 0.5);
    let (first, _) = song.save();
    song.replace();
    song.now.tracks.swap(0, 1);
    let (_, lost) = song.save();
    assert_eq!(lost[0], "Track order");
    recut(&mut song, "One", HEAVY, 0.25);
    all_stay(&song, &first);
}
/// Without room for all, tracks are taken in by groups. One that is in the file is
/// not to be left out for a new one.
#[test]
fn a_new_edit_takes_no_room_of_a_saved_one() {
    use super::super::{Before, Earlier};
    let mut song = song(&[level(0, 3.)], [&[(0, PART, NONE)][..]; 2], &[0; 2]);
    let cut = |song: &mut Song, name: &str| {
        let clips = &mut song.track(name).clips;
        for n in 1..=100 {
            let mut clip = clips[0].clone();
            (clip.start, clip.frames) = (clip.start + n * 100_000, clip.frames - n);
            clips.push(clip);
        }
    };
    cut(&mut song, "Two");
    let (first, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    let save = |song: &Song, most: usize| {
        let last = Earlier {
            most,
            ..Before::File(&first).into()
        };
        let folder = song.file("");
        super::super::save(
            &song.raw,
            &folder,
            false,
            song.original.project(),
            &song.now,
            last,
        )
    };
    // The least room that these edits need. As many again do not fit then.
    let mut sizes = (first.len()..first.len() + 1_000_000).step_by(2_000);
    let whole = |out: crate::Rewritten| out.bytes == first && out.missing.is_empty();
    let most = sizes
        .find(|&most| save(&song, most).is_ok_and(whole))
        .unwrap();
    for clip in &mut song.track("One").clips {
        clip.frames -= 1;
    }
    cut(&mut song, "One");
    stays(save(&song, most), &first, &[0, 1]);
}
/// A recovered session can have a track back that the last save had without it. Its
/// clips have no saved state to go back to, and still must not cost another track its.
#[test]
fn a_track_that_the_last_save_lacks_costs_no_saved_edit() {
    let lane = heavy();
    let mut song = song(&[level(0, 3.)], [&lane, &lane], &[0; 2]);
    recut(&mut song, "Two", HEAVY, 0.5);
    let first = song.save().0;
    let mut last = song.original.rewrite(&song.now).unwrap().parted;
    last.tracks.retain(|t| t.name != "One");
    let names = last.tracks.iter().map(|t| t.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["Two", "Keys"]);
    recut(&mut song, "One", HEAVY, 0.25);
    let out = song.after(super::super::Before::Known(&last));
    stays(out, &first, &[1]);
}
/// A recording of an earlier save that is gone sets its track back, which is named.
/// That is no reason to refuse the rest, and no reason to lose what can be written.
#[test]
fn a_missing_recording_is_told_from_a_limit() {
    let lane = heavy();
    let short = [(0, PART, NONE)];
    let tracks: [(&str, &[Placed]); 3] = [("One", &short), ("Two", &lane), ("Three", &lane)];
    let mut song = Song::new(&all_of(&[level(0, 3.)], &tracks, &[0; 2]));
    take(&song.file("Vox.wav"), MONO, 48_000, 9_000);
    song.track("One").clips[0].frames -= 100;
    let vox = piece("Vox.wav", 0x20_0000, 0, 9_000);
    song.track("One").clips.push(vox.clone());
    recut(&mut song, "Three", HEAVY, 0.5);
    let (first, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    song.replace();
    fs::rename(song.file("Vox.wav"), song.dir().join("Vox.wav")).unwrap();
    // Only the recording goes. The trim next to it stays.
    song.track("One").clips.pop();
    let trimmed = song.now.clone();
    let (second, lost) = song.save();
    assert_eq!(lost, Vec::<String>::new());
    assert_eq!(held(&second, 0).1, [u64::from(PART.1) - 100]);
    assert_eq!(held(&second, 2), held(&first, 2));
    // A new edit that does not fit next to the others stays out.
    recut(&mut song, "Two", HEAVY, 0.25);
    stays(song.original.rewrite(&song.now), &second, &[0, 1, 2]);
    // Without it, a track that still needs the recording goes back and is named.
    song.now = trimmed;
    song.track("One").clips.push(vox);
    song.track("One").clips[0].frames -= 100;
    let (third, lost) = song.save();
    assert_eq!(
        lost,
        [
            "One: clips, and what was saved of it before goes back to how it was opened",
            "Vox.wav: new recording, not in the folder with the recordings of the session",
        ]
    );
    assert_eq!(held(&third, 2), held(&first, 2));
}
/// Without room for all, tracks are taken in up to a number of attempts. All that are
/// not written are named, also the ones that were not reached.
#[test]
fn refused_tracks_go_beside_many_names_without_room() {
    const NAMES: usize = 5_000;
    const REFUSED: usize = 200;
    let mut all = all(&[], [&[], &[]], &[0; 2]);
    let names = std::iter::once("Take".into()).chain((2..=NAMES).map(|n| format!("Take-{n:02}")));
    let rows = names.map(|n: String| row(&n, PART, NONE, &[0; 2]));
    all[2] = list(0x262a, &rows.collect::<Vec<_>>());
    let events = [At(0, 0, PLAIN)];
    let lists = vec![playlist(0x1052, 0x1050, "", &events); REFUSED + 2];
    all[4] = list(0x1054, &lists);
    let title = |n| match n {
        0 => "Good".into(),
        REFUSED => "Long".into(),
        n if n > REFUSED => "Late".into(),
        n => format!("T{n}"),
    };
    let tracks = (0..REFUSED + 2).map(|n| track(&title(n), &[n as u16]));
    all[5] = list(0x1015, &tracks.collect::<Vec<_>>());
    let mut song = Song::new(&all);
    for n in 0..REFUSED + 2 {
        let clips = &mut song.track(&title(n)).clips;
        let cuts = if n == REFUSED { 400 } else { 2 };
        for cut in 1..=cuts {
            let mut clip = clips[0].clone();
            clip.start += cut * 100_000;
            clip.frames -= cut + 1_000 * u64::from(n == 0);
            clips.push(clip);
        }
        if (1..REFUSED).contains(&n) {
            clips.last_mut().unwrap().gain = 0.;
        }
    }
    let folder = song.file("");
    let project = song.original.project();
    let earlier = super::super::Earlier {
        most: song.raw.len() + 20_000,
        ..super::super::Before::Nothing.into()
    };
    let clock = std::time::Instant::now();
    let out = super::super::save(&song.raw, &folder, false, project, &song.now, earlier).unwrap();
    println!("{:?}", clock.elapsed());
    let lost = out.missing.iter().map(|l| l.as_str().to_string());
    let mut want = (1..REFUSED + 2)
        .map(|n| format!("{}: clips", title(n)))
        .collect::<Vec<_>>();
    let mut lost = lost.collect::<Vec<_>>();
    want.sort();
    lost.sort();
    assert_eq!(lost, want);
    let doc = Document::decode(&out.bytes).unwrap();
    let new = doc.clips[NAMES..].iter().map(|c| c.name.as_str());
    let last = format!("Take-{}", NAMES + 1);
    assert_eq!(new.collect::<Vec<_>>(), ["Take-01", last.as_str()]);
}
