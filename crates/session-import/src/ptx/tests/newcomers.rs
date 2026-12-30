//! Tracks that the opened file does not have.
use super::super::newcomers;
use super::add::{grouped, sending, strips};
use super::recordings::{Song, blocks, clip};
use super::*;
use brotools_engine::{GainPoint, Pan, PanPoint, Send, Track, plugins::Insert};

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
    one_sided(&sending(&document(&all, 0xc5), false))
}
/// Mono strips have no panner for a right side.
fn one_sided(raw: &[u8]) -> Vec<u8> {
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
/// Saves like the app, which gives the tracks their numbers.
fn replace(song: &mut Song) -> (Vec<u8>, Vec<String>) {
    let out = song.original.rewrite(&song.now).unwrap();
    let (numbers, saved) = (
        out.numbers.clone(),
        (out.bytes.clone(), out.missing.clone()),
    );
    song.original.replace(out).unwrap();
    for (at, origin) in numbers {
        song.now.tracks[at].origin = Some(origin);
    }
    saved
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
fn origins(song: &Song, name: &str) -> u64 {
    of(&song.now, name).origin.unwrap()
}

#[test]
fn new_tracks_go_into_the_file() {
    let mut song = song();
    let (plain, lost) = song.save();
    assert_eq!(lost, NOTHING);
    let mut one = new("Solo", false, 3_000);
    (one.gain, one.mute) = (0.5011872, true);
    one.pan.as_mut().unwrap().left = -0.5;
    put(&mut song, one);
    put(&mut song, new("Both", true, 7_000));
    let (bytes, lost) = song.save();
    assert_eq!(lost, NOTHING);
    check::indexed(&bytes).unwrap();
    let there = opened(&song, &bytes);
    let solo = of(&there, "Solo");
    assert_eq!(starts(solo), [(3_000, 500, 9_000)]);
    assert!(solo.mute && (solo.gain - 0.5011872).abs() < 1e-4);
    assert!((solo.pan.unwrap().left + 0.5).abs() < 0.006 && solo.pan.unwrap().right.is_none());
    let both = of(&there, "Both");
    assert_eq!(starts(both), [(7_000, 500, 20_000)]);
    assert!(both.gain == 1. && !both.mute && both.inserts.is_empty());
    // All others are as they were, and a separate reading agrees with ours.
    let old = opened(&song, &plain);
    for track in &old.tracks {
        let now = of(&there, &track.name);
        assert_eq!(
            (&now.clips, now.gain),
            (&track.clips, track.gain),
            "{}",
            track.name
        );
        assert_eq!((now.origin, &now.routing), (track.origin, &track.routing));
    }
    assert_eq!(strips(&bytes).len(), strips(&plain).len() + 2);
    song.kept();
}

#[test]
fn numbers_come_with_a_written_file_and_change_nothing_else() {
    let mut song = song();
    put(&mut song, new("Solo", false, 3_000));
    let before = song.now.clone();
    let out = song.original.rewrite(&song.now).unwrap();
    // A save that is not carried out leaves everything as it was.
    assert!(song.now == before && out.numbers.len() == 1);
    let again = song.original.rewrite(&song.now).unwrap();
    assert!(again.bytes == out.bytes && again.numbers == out.numbers);
    let (first, _) = replace(&mut song);
    let mut same = song.now.clone();
    same.tracks.last_mut().unwrap().origin = None;
    assert!(same == before);
    let out = song.original.rewrite(&song.now).unwrap();
    assert!(out.missing.is_empty() && out.bytes == first);
    assert!(
        out.reopened == song.now,
        "what counts as saved is what the user has"
    );
}

#[test]
fn a_track_whose_clips_cannot_be_written_stays_out_as_a_whole() {
    for stereo in [false, true] {
        let mut song = song();
        // Another edit, and another new track.
        song.track("Mono").gain = 0.5011872;
        put(&mut song, new("Good", false, 3_000));
        let (want, lost) = song.save();
        assert_eq!(lost, NOTHING);
        let mut bad = new("Bad", stereo, 100);
        bad.clips[0].media = "Audio Files/Gone.wav".into();
        put(&mut song, bad);
        let out = song.original.rewrite(&song.now).unwrap();
        // Not a byte of it is left.
        assert!(out.bytes == want);
        assert_eq!(out.missing[..out.edits], ["Bad: new track"]);
        let why = "Bad is not added, because its name or its clips cannot be written";
        assert_eq!(out.missing[out.edits..], [why]);
        assert_eq!(out.numbers.len(), 1);
        assert!(out.reopened.tracks.iter().all(|t| t.name != "Bad"));
    }
}

#[test]
fn another_track_in_the_same_place_does_not_get_what_was_saved_there() {
    let mut song = song();
    put(&mut song, new("A", false, 3_000));
    put(&mut song, new("B", false, 8_000));
    replace(&mut song);
    let (a, b) = (origins(&song, "A"), origins(&song, "B"));
    song.now.tracks.retain(|t| t.name != "A");
    song.track("B").clips[0].media = "Audio Files/Gone.wav".into();
    let (bytes, lost) = song.save();
    assert!(lost.contains(&"B: clips".to_owned()), "{lost:?}");
    let there = opened(&song, &bytes);
    assert!(there.tracks.iter().all(|t| t.name != "A"));
    // B still has what was saved of it.
    assert_eq!(starts(of(&there, "B")), [(8_000, 500, 9_000)]);
    // A number is not used again, whatever became of its track.
    put(&mut song, new("C", false, 1_000));
    song.track("B").clips = vec![clip("Mono.wav", 8_000, 500, 9_000)];
    replace(&mut song);
    let c = origins(&song, "C");
    assert!(c > b && b > a && origins(&song, "B") == b);
    song.now.tracks.retain(|t| t.name != "C" && t.name != "B");
    replace(&mut song);
    put(&mut song, new("D", false, 1_000));
    replace(&mut song);
    assert!(origins(&song, "D") > c);
}

#[test]
fn an_undone_save_makes_a_new_track() {
    let mut song = song();
    put(&mut song, new("A", false, 3_000));
    let before = song.now.clone();
    let (first, _) = replace(&mut song);
    let own = origins(&song, "A");
    song.now = before;
    let (again, lost) = replace(&mut song);
    assert_eq!(lost, NOTHING);
    assert_ne!(origins(&song, "A"), own);
    assert_eq!(strips(&again).len(), strips(&first).len());
    assert_eq!(
        starts(of(&opened(&song, &again), "A")),
        [(3_000, 500, 9_000)]
    );
}

#[test]
fn what_is_left_out_is_named() {
    let mut song = song();
    let mut track = new("Full", false, 3_000);
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    track.gain_points = vec![point(0, 1.), point(9_000, 0.5)].into();
    let place = |frame, left| PanPoint {
        frame,
        left,
        right: None,
        step: false,
    };
    track.pan_points = vec![place(0, 0.), place(9_000, 1.)].into();
    track.inserts.push(Insert::new("click"));
    let bus = song
        .now
        .tracks
        .iter()
        .find(|t| t.routing.auxiliary)
        .unwrap();
    track.routing.sends.push(Send {
        bus: bus.name.clone(),
        ..Default::default()
    });
    track.props.comments = "Loud".into();
    put(&mut song, track);
    let (bytes, mut lost) = song.save();
    lost.sort();
    let mut all = [
        "comments",
        "pan automation",
        "plug-ins",
        "sends",
        "volume automation",
    ]
    .map(|what| format!("Full: {what}"));
    all.sort();
    assert_eq!(lost, all);
    let there = opened(&song, &bytes);
    let own = of(&there, "Full");
    assert!(own.inserts.is_empty() && own.routing.sends.is_empty() && own.gain_points.is_empty());
    assert_eq!(starts(own), [(3_000, 500, 9_000)]);
}

fn refused(song: &mut Song, track: Track, why: &str) {
    song.track("Wide").gain = 0.5011872;
    let (want, lost) = song.save();
    assert_eq!(lost, NOTHING);
    let name = track.name.clone();
    song.now.tracks.push(track);
    let (bytes, lost) = song.save();
    assert_eq!(
        lost,
        [
            format!("{name}: new track"),
            format!("{name} is not added, because {why}")
        ]
    );
    assert!(bytes == want, "{why}");
}
#[test]
fn a_track_is_refused_with_the_reason_and_nothing_else_is_lost() {
    let mut own = song();
    let mut plain = new("Odd", false, 0);
    plain.pan = None;
    refused(
        &mut own,
        plain,
        "it does not say whether it is mono or stereo",
    );
    let mut own = song();
    let mut away = new("Odd", false, 0);
    away.routing.output = own.track("Mono").routing.output.clone();
    away.routing.output = match away.routing.output {
        None => own
            .now
            .tracks
            .iter()
            .find(|t| t.routing.auxiliary)
            .map(|t| t.name.clone()),
        Some(_) => None,
    };
    let why = "no track in the file with the same width and output can be its model";
    refused(&mut own, away, why);
    // One more playlist than the tracks have.
    let more = document_with(|all| {
        let own = all.iter_mut().find(|b| b[7..9] == [0x15, 0x10]).unwrap();
        *own = list(
            0x1015,
            &[
                track("Mono", &[0]),
                track("Wide", &[1, 2]),
                track("Mono", &[0]),
            ],
        );
    });
    let mut own = song_of(more);
    refused(
        &mut own,
        new("Odd", false, 0),
        "the file has alternate playlists",
    );
}

#[test]
fn an_autosave_keeps_the_numbers_and_what_was_saved() {
    let mut song = song();
    put(&mut song, new("A", false, 3_000));
    put(&mut song, new("B", true, 8_000));
    let (first, _) = replace(&mut song);
    song.now.tracks.retain(|t| t.name != "B");
    let snapshot = song.dir().join("Autosave.brotools");
    song.original.keep_beside(&snapshot).unwrap();
    let again = crate::Original::of_snapshot(&snapshot).unwrap().unwrap();
    let text = serde_json::to_string(&song.now).unwrap();
    song.now = serde_json::from_str(&text).unwrap();
    let highest = origins(&song, "A");
    song.original = again;
    put(&mut song, new("C", false, 1_000));
    let (second, lost) = replace(&mut song);
    assert_eq!(lost, NOTHING);
    assert_eq!(strips(&second).len(), strips(&first).len());
    // That of B was given as well.
    assert!(origins(&song, "C") > highest + 4);
}

#[test]
fn an_autosave_of_an_earlier_version_opens_and_saves() {
    let mut song = song();
    song.track("Mono").gain = 0.5011872;
    let (want, _) = replace(&mut song);
    let snapshot = song.dir().join("Autosave.brotools");
    let kept = song.original.keep_beside(&snapshot).unwrap();
    let note = kept
        .iter()
        .find(|p| p.extension().unwrap() == "json")
        .unwrap();
    let text = fs::read_to_string(note).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(value.as_object_mut().unwrap().remove("next").is_some());
    fs::write(note, value.to_string()).unwrap();
    song.original = crate::Original::of_snapshot(&snapshot).unwrap().unwrap();
    assert_eq!(song.save(), (want, vec![]));
}

#[test]
fn numbers_lead_to_places_once_the_file_is_read_again() {
    let mut song = song();
    put(&mut song, new("A", false, 3_000));
    put(&mut song, new("B", true, 8_000));
    let (bytes, _) = replace(&mut song);
    let path = song.dir().join("Song/Song.ptx");
    let read = open(&path, &Choices::default()).unwrap();
    let mut saved = song.now.clone();
    read.original
        .unwrap()
        .adopt(&mut saved, &song.original)
        .unwrap();
    for name in ["A", "B", "Mono"] {
        assert_eq!(
            of(&saved, name).origin,
            of(&read.session, name).origin,
            "{name}"
        );
    }
    assert!(
        !newcomers::places(&song.raw, &song.now, &Document::decode(&bytes).unwrap()).is_empty()
    );
}

#[test]
fn a_file_without_knowledge_of_the_last_save_keeps_the_track() {
    let mut song = song();
    put(&mut song, new("A", true, 3_000));
    let (first, _) = replace(&mut song);
    assert_eq!(song.save_over(&first), (first.clone(), vec![]));
    song.track("A").clips[0].media = "Audio Files/Gone.wav".into();
    let (bytes, lost) = song.save_over(&first);
    assert!(lost.contains(&"A · L: clips".to_owned()), "{lost:?}");
    assert_eq!(
        starts(of(&opened(&song, &bytes), "A")),
        [(3_000, 500, 20_000)]
    );
}

/// Adds a track of each width that has a model to a real session, and gives what the
/// file cannot take. Nothing is written beside copies.
pub(super) fn tracks_come(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let (now, _) = super::super::open(raw, audio, true, &project).unwrap();
    let mut now = now;
    now.join_sides();
    let (plain, first) = saved(raw, audio, &project, &now);
    let is_audio = |t: &&Track| !t.routing.auxiliary && t.midi.is_none() && t.pan.is_some();
    let mut done = [0; 2];
    for (n, stereo) in [(0, false), (1, true)] {
        let models = now.tracks.iter().filter(is_audio);
        let models = models.filter(|t| t.pan.unwrap().right.is_some() == stereo);
        for model in models.cloned().collect::<Vec<_>>() {
            let Some(own) = model.clips.iter().find(|c| c.fades.is_none()) else {
                continue;
            };
            let mut track = super::super::track("Bro Tools new".into(), 0., vec![own.clone()]);
            track.pan = model.pan;
            track.routing.output = model.routing.output.clone();
            let mut user = now.clone();
            user.tracks.push(track);
            let (bytes, lost) = saved(raw, audio, &project, &user);
            let extra = lost
                .iter()
                .filter(|l| !first.contains(l))
                .collect::<Vec<_>>();
            if extra.is_empty() {
                assert_eq!(strips(&bytes).len(), strips(&plain).len() + 1);
                done[n] += 1;
                break;
            }
            let reasons = extra.iter().filter(|l| l.contains("is not added, because"));
            assert_eq!(reasons.count(), 1, "{extra:?}");
            assert!(bytes == plain, "a refused track left something");
            println!("  new track refused: {}", extra.last().unwrap());
            break;
        }
    }
    println!("new tracks: {} mono, {} stereo", done[0], done[1]);
}
