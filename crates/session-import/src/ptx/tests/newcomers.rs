//! Tracks that the opened file does not have.
use super::add::{grouped, sending, strips};
use super::recordings::{Song, blocks, clip};
use super::*;
use brotools_engine::{FadeShape, Fades, Pan, Track};

const NOTHING: [&str; 0] = [];

fn new(name: &str, stereo: bool, start: u64) -> Track {
    let mut track = super::super::track(name.into(), 0., vec![]);
    let (file, frames) = if stereo {
        ("Wide.wav", 20_000)
    } else {
        ("Mono.wav", 9_000)
    };
    track.clips = vec![clip(file, start, 500, frames)];
    track.pan = Some(Pan {
        left: if stereo { -1. } else { 0. },
        right: stereo.then_some(1.),
        center: brotools_engine::PanDepth::default().decibels(),
    });
    track
}
fn document_with(change: impl Fn(&mut Vec<Vec<u8>>)) -> Vec<u8> {
    let mut all = grouped(&[]);
    // Recordings with all that a new one is modelled on.
    for own in &blocks(0)[..2] {
        let kind = own[7..9].to_vec();
        *all.iter_mut().find(|b| b[7..9] == kind).unwrap() = own.clone();
    }
    change(&mut all);
    viewed(&one_sided(&sending(&document(&all, 0xc5), false)))
}
/// Views that begin with no comments and no color, like those of real sessions.
fn viewed(raw: &[u8]) -> Vec<u8> {
    use super::super::tree::{Document, Node, Part};
    fn all(node: &mut Node) {
        if node.kind == 0x2015 {
            let head = [&[0; 23][..], &[0xfe, 0xff]].concat();
            let first = Part::Node(Node::new(0x2037, 1, vec![]));
            node.parts.splice(0..0, [first, Part::Bytes(head)]);
        }
        node.nodes().for_each(all);
    }
    let mut tree = Document::read(raw).unwrap();
    tree.table(0x2624).unwrap().nodes().for_each(all);
    tree.write().unwrap()
}
/// Mono strips have no panner for a right side.
pub(super) fn one_sided(raw: &[u8]) -> Vec<u8> {
    let mut tree = super::super::tree::Document::read(raw).unwrap();
    let rows = tree.table(0x2624).unwrap().nodes();
    for (row, _) in rows.zip(strips(raw)).filter(|(_, s)| s.mono) {
        let main = row.child(0x261b).unwrap().child(0x260d).unwrap();
        main.nodes()
            .filter(|n| n.kind == 0x260c)
            .nth(1)
            .unwrap()
            .parts
            .clear();
    }
    tree.write().unwrap()
}
fn song() -> Song {
    song_of(document_with(|_| {}))
}
fn song_of(raw: Vec<u8>) -> Song {
    Song::of(raw, &[("Mono.wav", 1, 96_000), ("Wide.wav", 2, 48_000)])
}
/// Adds one that leads where the model of its width does.
fn put(song: &mut Song, mut track: Track) {
    let stereo = track.pan.unwrap().right.is_some();
    let model = if stereo { "Wide" } else { "Mono" };
    track.routing.output = song.track(model).routing.output.clone();
    song.now.tracks.push(track);
}
fn opened(song: &Song, bytes: &[u8]) -> Session {
    let folder = song.dir().join("Song");
    let mut session = super::super::open(bytes, &folder, false, &folder.join("Song.brotools"))
        .unwrap()
        .0;
    session.join_sides();
    session
}
fn of<'a>(session: &'a Session, name: &str) -> &'a Track {
    session.tracks.iter().find(|t| t.name == name).unwrap()
}
fn starts(track: &Track) -> Vec<(u64, u64, u64)> {
    let clips = track.clips.iter();
    clips.map(|c| (c.start, c.offset, c.frames)).collect()
}

#[test]
fn new_tracks_go_into_the_file_unless_a_marker_may_lead_to_them() {
    let mut song = song();
    let (plain, _) = song.save();
    let mut one = new("Solo", false, 3_000);
    (one.gain, one.mute) = (0.5011872, true);
    one.pan.as_mut().unwrap().left = -0.5;
    let faded = Fades {
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: 500,
        end: 9_500,
        fade_in: 300,
        fade_out: 70,
    };
    one.clips[0].fades = Some(faded);
    put(&mut song, one.clone());
    put(&mut song, new("Both", true, 7_000));
    // A recording as it was dropped into the session.
    song.now.tracks.last_mut().unwrap().pan = None;
    let out = song.original.rewrite(&song.now).unwrap();
    assert_eq!(out.missing, NOTHING);
    check::indexed(&out.bytes).unwrap();
    let there = opened(&song, &out.bytes);
    let solo = of(&there, "Solo");
    assert_eq!(starts(solo), [(3_000, 500, 9_000)]);
    assert_eq!(solo.clips[0].fades, Some(faded));
    assert!(solo.mute && (solo.gain - 0.5011872).abs() < 1e-4);
    assert!((solo.pan.unwrap().left + 0.5).abs() < 0.006);
    assert_eq!(starts(of(&there, "Both")), [(7_000, 500, 20_000)]);
    // All others are as they were.
    for old in &opened(&song, &plain).tracks {
        let now = of(&there, &old.name);
        assert_eq!((&now.clips, now.origin), (&old.clips, old.origin));
    }
    // The next save finds them in their places.
    let numbers = out.numbers.clone();
    song.original.replace(out).unwrap();
    for (at, origin) in numbers {
        song.now.tracks[at].origin = Some(origin);
    }
    song.track("Solo").clips[0].start = 5_000;
    let (bytes, lost) = song.save();
    assert_eq!(lost, NOTHING);
    let there = opened(&song, &bytes);
    assert_eq!(starts(of(&there, "Solo"))[0].0, 5_000);
    assert_eq!(strips(&bytes).len(), strips(&plain).len() + 2);

    // The number near the end of a marker is that of the row it would get.
    let marked = document_with(|all| {
        let own = all.iter_mut().find(|b| b[7..9] == [0x30, 0x20]).unwrap();
        super::order::in_a_marker(own, |row, at| {
            let second = at + 4 + 6 + super::index::to_second(row[at + 4 + 6]);
            row[second - 2..second].copy_from_slice(&[6, 0]);
        });
    });
    let mut song = song_of(marked);
    song.track("Mono").gain = 0.5011872;
    let (want, _) = song.save();
    put(&mut song, one);
    let (bytes, lost) = song.save();
    assert!(
        bytes == want,
        "another edit is saved, and nothing of the track"
    );
    let why = super::super::add::MARKER;
    assert_eq!(lost[1], format!("Solo is not added, because {why}"));
}
