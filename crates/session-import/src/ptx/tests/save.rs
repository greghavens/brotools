//! Edits that go back into the session they were made in.
use super::super::{
    clips::Heard,
    tree::{Node, Part},
};
use super::*;
use brotools_engine::{Clip, FadeShape, Fades, Location, Track};
use std::{collections::BTreeSet, path::PathBuf};

struct Desk {
    raw: Vec<u8>,
    dir: tempfile::TempDir,
    now: Session,
}
impl Desk {
    fn new(blocks: &[Vec<u8>]) -> Self {
        let raw = document(blocks, 0xc5);
        let dir = tempfile::tempdir().unwrap();
        wav(&dir.path().join("Mono.wav"), 1, 96_000);
        wav(&dir.path().join("Wide.wav"), 2, 48_000);
        let (now, _) = super::super::open(&raw, dir.path(), true, &Self::at(&dir)).unwrap();
        Self { raw, dir, now }
    }
    fn at(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("Song.brotools")
    }
    fn track(&mut self, name: &str) -> &mut Track {
        let mut tracks = self.now.tracks.iter_mut();
        tracks.find(|t| t.name == name).unwrap()
    }
    fn save(&self) -> (Vec<u8>, Vec<String>) {
        let project = Self::at(&self.dir);
        saved(&self.raw, self.dir.path(), &project, &self.now)
    }
    /// Saves everything, has the separate reading confirm it, and opens it.
    fn kept(&self) -> Vec<u8> {
        let (saved, lost) = self.save();
        assert_eq!(lost, Vec::<String>::new());
        let song = self.dir.path().join("Again.ptx");
        fs::write(&song, &saved).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("New");
        convert(&song, self.dir.path(), &folder).unwrap();
        check::matches(&saved, &folder, self.dir.path());
        saved
    }
}
fn faded(clip: &mut Clip, fade_in: u64, fade_out: u64) {
    clip.fades = Some(Fades {
        in_shape: FadeShape::Linear,
        out_shape: FadeShape::Linear,
        first: clip.offset,
        end: clip.offset + clip.frames,
        fade_in,
        fade_out,
    });
}
fn clips(raw: &[u8]) -> usize {
    Document::decode(raw).unwrap().clips.len()
}

#[test]
fn moved_clips_keep_their_records() {
    let mut desk = Desk::new(&sample());
    // A crossfade moves with both of its clips.
    let joined = &mut desk.track("Mono").clips[..2];
    joined.iter_mut().for_each(|c| c.start += 5);
    // Musical tracks take the position that lands on the same sample.
    for side in ["Wide · L", "Wide · R"] {
        desk.track(side).clips[0].start = 72_001;
    }
    let saved = desk.kept();
    assert_eq!(clips(&saved), clips(&desk.raw));
    // Snapped to a beat, the beat itself is written.
    for side in ["Wide · L", "Wide · R"] {
        desk.track(side).clips[0].start = 72_000;
    }
    let doc = Document::decode(&desk.kept()).unwrap();
    let at = doc.playlists[1].events[0].at;
    let beat = super::super::document::Position::Ticks(3 * BEAT as i64);
    assert_eq!(at, beat);
}

#[test]
fn trims_splits_mutes_copies_and_deletions_are_saved() {
    let mut desk = Desk::new(&sample());
    let track = desk.track("Mono");
    let last = track.clips.len() - 1;
    let mut copy = track.clips[last].clone();
    copy.start += 20_000;
    let split = &mut track.clips[last];
    split.muted = false;
    split.frames = 4_000;
    let mut rest = copy.clone();
    rest.start = split.start + 4_000;
    rest.offset += 4_000;
    rest.frames -= 4_000;
    track.clips.extend([rest, copy]);
    let saved = desk.kept();
    assert_eq!(clips(&saved), clips(&desk.raw) + 2);
    // Names stay unique, and so do identities.
    let doc = Document::decode(&saved).unwrap();
    let names = doc.clips.iter().map(|c| &c.name).collect::<Vec<_>>();
    assert!(names.contains(&&"b-01".to_string()) && names.contains(&&"b-02".to_string()));

    desk.track("Mono").clips.clear();
    desk.kept();
}

#[test]
fn new_fades_and_crossfades_are_saved() {
    let mut desk = Desk::new(&sample());
    let track = desk.track("Mono");
    let mut one = track.clips[0].clone();
    (one.start, one.offset, one.frames) = (0, 0, 20_000);
    let mut two = one.clone();
    (two.start, two.offset) = (18_999, 40_000);
    let mut three = one.clone();
    (three.start, three.offset) = (50_000, 1_000);
    faded(&mut one, 300, 1_001);
    faded(&mut two, 1_001, 70);
    track.clips = vec![three, two, one];
    let saved = desk.kept();
    let fades = Document::decode(&saved).unwrap().fades.len();
    assert_eq!(fades, 3 + 4);

    // Only the clips that were joined to a removed one change with it.
    let track = desk.track("Mono");
    track.clips.remove(1);
    track.clips[1].fades = None;
    desk.kept();
}

#[test]
fn a_split_leaves_the_fades_at_the_outer_ends() {
    let mut desk = Desk::new(&sample());
    let track = desk.track("Mono");
    track.clips.truncate(1);
    let clip = &mut track.clips[0];
    faded(clip, 480, 600);
    let half = clip.frames / 2;
    let mut rest = clip.clone();
    clip.frames = half;
    rest.start += half;
    rest.offset += half;
    rest.frames -= half;
    track.clips.push(rest);
    desk.kept();
}

#[test]
fn clips_the_format_cannot_express_leave_their_track_alone() {
    let edits: [fn(&mut Vec<Clip>); 8] = [
        |c| c[0].gain = 0.5,
        |c| c[0].props.name = Some("Verse".into()),
        |c| c[0].props.lock.time = true,
        |c| c[0].props.layer = 1,
        |c| c[0].fades.as_mut().unwrap().in_shape = FadeShape::EqualPower,
        // Neither clip would be heard the way it sounds here.
        |c| c[0].start = c[1].start + 100,
        // Halfway into a ramp.
        |c| {
            c[0].start += 100;
            c[0].offset += 100;
            c[0].frames -= 100;
        },
        |c| c[0].media = "Elsewhere.wav".into(),
    ];
    for edit in edits {
        let mut desk = Desk::new(&sample());
        edit(&mut desk.track("Mono").clips);
        desk.track("Wide · L").clips[0].start += 10;
        desk.track("Wide · R").clips[0].start += 10;
        let (saved, lost) = desk.save();
        assert_eq!(lost[0], "Mono: clips");
        assert!(
            lost[1..]
                .iter()
                .all(|l| l.starts_with("Elsewhere.wav: new recording, not in"))
        );
        let (a, b) = (Document::decode(&desk.raw), Document::decode(&saved));
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(
            (a.clips.len(), a.fades.len()),
            (b.clips.len(), b.fades.len())
        );
        assert!(a.playlists[1].events[0].at != b.playlists[1].events[0].at);
    }
}

#[test]
fn stereo_clips_on_a_mono_track_are_reported() {
    let split = |clip: &mut Clip| {
        clip.media = "Mono.wav".into();
        clip.right = Some(brotools_engine::Side {
            media: "Wide.wav".into(),
            sha256: None,
        });
        clip.sha256 = None;
    };
    let edits: [fn(&mut Clip); 2] = [split, |_| {}];
    for edit in edits {
        let mut desk = Desk::new(&sample());
        desk.now.join_sides();
        assert!(!desk.now.tracks.iter().any(|t| t.name == "Wide · L"));
        let mut clip = desk.track("Wide").clips[0].clone();
        clip.start = 900_000;
        edit(&mut clip);
        desk.track("Mono").clips.push(clip);
        // An edit elsewhere is still saved.
        desk.track("Wide").clips[0].start += 10;
        let (saved, lost) = desk.save();
        assert_eq!(lost, ["Mono: clips"]);
        let [a, b] = [&desk.raw, &saved].map(|raw| Document::decode(raw).unwrap());
        assert_eq!(a.clips.len(), b.clips.len());
        assert!(a.playlists[1].events[0].at != b.playlists[1].events[0].at);
    }
}

#[test]
fn a_stereo_edit_is_saved_on_both_sides_or_neither() {
    let mut desk = Desk::new(&sample());
    desk.now.join_sides();
    let clip = &mut desk.track("Wide").clips[0];
    clip.start += 10;
    clip.right = Some(brotools_engine::Side {
        media: "Elsewhere.wav".into(),
        sha256: None,
    });
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost[..2], ["Wide · L: clips", "Wide · R: clips"]);
    assert!(lost[2].starts_with("Elsewhere.wav: new recording, not in"));
}

#[test]
fn one_side_is_not_saved_without_the_other() {
    // The right side is there twice, or gone.
    let edits: [fn(&mut Desk); 2] = [
        |d| {
            let mut twin = d.track("Wide · R").clone();
            (twin.name, twin.take) = ("Twin".into(), None);
            d.now.tracks.push(twin);
        },
        |d| d.now.tracks.retain(|t| t.name != "Wide · R"),
    ];
    for edit in edits {
        let mut desk = Desk::new(&sample());
        desk.track("Wide · L").clips[0].start += 10;
        edit(&mut desk);
        let (saved, lost) = desk.save();
        assert_eq!(saved, desk.raw);
        assert!(lost.contains(&"Wide · L: clips".to_string()), "{lost:?}");
    }
    // Another track plays the list of the right side.
    let mut blocks = sample();
    let one = |clip| {
        let row = [At(clip, MUSICAL | (ORIGIN + 2 * BEAT), PLAIN)];
        playlist(0x1052, 0x1050, "Wide", &row)
    };
    blocks[3] = list(0x1054, &[one(2), one(3), one(2)]);
    blocks[4] = list(0x1015, &[track("Wide", &[0, 1]), track("Also", &[2, 1])]);
    let mut desk = Desk::new(&blocks);
    desk.track("Wide · L").clips[0].start += 10;
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost, ["Wide · L: clips"]);
}

#[test]
fn tracks_are_recognized_after_renaming_removing_and_copying() {
    let mut desk = Desk::new(&sample());
    // The next track takes over both the place and the name of a removed one.
    desk.now.tracks.remove(0);
    desk.now.tracks[0].name = "Mono".into();
    desk.now.tracks[0].clips[0].start += 10;
    let (_, lost) = desk.save();
    assert!(lost.contains(&"Mono: name".to_string()), "{lost:?}");
    assert!(
        lost.contains(&"Mono: removed track".to_string()),
        "{lost:?}"
    );
    // Both copies claim to be the original, so neither gets its place.
    let mut desk = Desk::new(&sample());
    let mut twin = desk.track("Mono").clone();
    twin.name = "Twin".into();
    twin.clips.clear();
    desk.now.tracks.push(twin);
    desk.track("Mono").clips.pop();
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost, ["Mono: clips", "Twin: new track"]);
    // A new track does not hide what else is missing.
    desk.now.sample_rate = 44_100;
    let (_, lost) = desk.save();
    assert_eq!(lost, ["Sample rate", "Mono: clips", "Twin: new track"]);
}

/// Whether a clip record has more than the one straight line of plain clips.
fn warped(node: &Node) -> bool {
    node.parts.iter().any(|p| match p {
        Part::Node(n) => warped(n),
        Part::Bytes(b) => node.kind == 0x2636 && b.len() != 62,
    })
}
/// Moves a clip on every track of a real session, and cuts another in two.
pub(super) fn clips_survive_saving(song: &Path, audio: &Path, raw: &[u8]) {
    let project = song.with_extension("brotools");
    let doc = Document::decode(raw).unwrap();
    let opened = super::super::assemble(&doc, audio, true, super::super::Place::Keep(&project));
    let opened = opened.unwrap();
    let mut now = opened.session;
    let mut tree = super::super::tree::Document::read(raw).unwrap();
    let records = tree.table(0x262a).unwrap().clone();
    let lists = tree.table(0x1054).unwrap().clone();
    let stretched = |origin: Option<u64>| {
        let lane = opened.lanes.iter().find(|l| Some(l.origin) == origin);
        let lane = lane.unwrap();
        let event = lane.events[0];
        let index = doc.playlists[lane.list].events[event].index;
        let list = lists.of(0x1052).nth(lane.list).unwrap();
        let row = list.of(0x1050).nth(event).unwrap();
        row.of(0x104f).any(|c| c.parts.len() > 1) || warped(records.of(0x2629).nth(index).unwrap())
    };
    now.bind_media(&project).unwrap();
    let (mut moved, mut cut) = (0, 0);
    let mut beyond = Vec::new();
    let mut placed = Vec::new();
    for track in now.tracks.iter_mut().filter(|t| !t.clips.is_empty()) {
        let end = track
            .clips
            .iter()
            .map(|c| c.start + c.frames)
            .max()
            .unwrap();
        let mut again = track.clips[0].clone();
        again.fades = None;
        // No part can be cut out of a stretched clip, and there is no place yet
        // for the effects of one.
        let bent = again.frames > 1_000 && stretched(track.origin);
        let copies = if bent || Heard::of(&again).is_none() {
            beyond.push(format!("{}: clips", track.name));
            0
        } else {
            1 + usize::from(again.frames > 1_000)
        };
        let lane = opened.lanes.iter().find(|l| Some(l.origin) == track.origin);
        let lane = lane.unwrap();
        let like = doc.playlists[lane.list].events[lane.events[0]].index;
        placed.push((lane.list, like, copies));
        again.start = end + 48_000;
        track.clips.push(again.clone());
        moved += 1;
        if again.frames > 1_000 {
            again.start = end + 96_000 + again.frames;
            again.frames = 500;
            again.offset += 250;
            faded(&mut again, 100, 50);
            // No session has this one yet.
            again.gain = gain::NEW;
            again.props.line = Default::default();
            track.clips.push(again);
            cut += 1;
        }
    }
    let (bytes, lost) = saved(raw, audio, &project, &now);
    println!(
        "{moved} clips copied, {cut} cut with another gain, {} differences",
        lost.len()
    );
    lost.iter().take(12).for_each(|l| println!("  {l}"));
    assert_eq!(lost, beyond);
    gain::is_read(&bytes);
    for (list, like, copies) in placed {
        gain::is_kept(raw, &bytes, list, like, copies);
    }
    let [had, had_second] = identities(raw);
    let [has, second] = identities(&bytes);
    assert!(has.starts_with(&had) && has.len() >= had.len() + cut - 2 * lost.len());
    // Only the newest format has the second one, and there every clip does.
    if had_second.len() == had.len() {
        assert!(second.starts_with(&had_second) && second.len() == has.len());
    }
    let out = tempfile::tempdir().unwrap();
    let again = out.path().join("Again.ptx");
    fs::write(&again, &bytes).unwrap();
    let folder = out.path().join("New");
    convert(&again, audio, &folder).unwrap();
    check::matches(&bytes, &folder, audio);
}
/// The identities behind all clips, each marked as random and followed by a
/// zero, and those that end the clips themselves. None is there twice. The
/// places are written down apart from the code that writes them.
fn identities(raw: &[u8]) -> [Vec<Vec<u8>>; 2] {
    let marked = |id: &[u8]| id[6] & 0xf0 == 0x40 && id[8] & 0xc0 == 0x80;
    let mut out = [vec![], vec![]];
    let mut tree = super::super::tree::Document::read(raw).unwrap();
    for row in tree.table(0x262a).unwrap().nodes() {
        let place = row.parts.iter().position(|p| p.is(0x2628)).unwrap();
        let (Part::Node(core), Part::Bytes(tail)) = (&row.parts[place], &row.parts[place + 1])
        else {
            panic!("a clip without an end");
        };
        assert!(
            marked(&tail[23..39]) && tail[39] == 0,
            "{:02x?}",
            &tail[23..40]
        );
        out[0].push(tail[23..39].to_vec());
        if let Some(Part::Bytes(end)) = core.parts.last()
            && let Some(id) = end.last_chunk::<16>().filter(|id| marked(*id))
        {
            out[1].push(id.to_vec());
        }
    }
    let all = out[0].iter().collect::<BTreeSet<_>>();
    assert_eq!(all.len(), out[0].len());
    if out[1].len() == out[0].len() {
        let all = out[1].iter().collect::<BTreeSet<_>>();
        assert_eq!(all.len(), out[1].len());
    }
    out
}

#[test]
fn tracks_that_share_a_playlist_stay_apart() {
    let mut blocks = sample();
    blocks[4] = list(0x1015, &[track("One", &[0]), track("Two", &[0])]);
    let mut desk = Desk::new(&blocks);
    assert_ne!(desk.now.tracks[0].origin, desk.now.tracks[1].origin);
    // The playlist has two users, so an edit for one of them cannot go in.
    desk.track("Two").clips.pop();
    let (saved, lost) = desk.save();
    assert_eq!((saved, lost), (desk.raw.clone(), vec!["Two: clips".into()]));
    desk.now.tracks.remove(0);
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost, ["Two: clips", "One: removed track"]);
}

#[test]
fn another_recording_under_the_same_name_is_noticed() {
    let mut desk = Desk::new(&sample());
    let path = desk.dir.path().join("Mono.wav");
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, bytes).unwrap();
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost, ["Mono: clips"]);
    desk.track("Mono").clips[0].start += 7;
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost, ["Mono: clips"]);
}

#[test]
fn a_session_without_a_fade_list_still_takes_the_other_edits() {
    let mut blocks = sample();
    blocks[3] = list(
        0x1054,
        &[
            playlist(0x1052, 0x1050, "Mono", &[At(0, 0, PLAIN)]),
            playlist(0x1052, 0x1050, "Wide", &[At(2, 0, PLAIN)]),
            playlist(0x1052, 0x1050, "Wide", &[At(3, 0, PLAIN)]),
        ],
    );
    blocks.remove(2);
    let mut desk = Desk::new(&blocks);
    faded(&mut desk.track("Mono").clips[0], 100, 100);
    for side in ["Wide · L", "Wide · R"] {
        desk.track(side).clips[0].start = 500;
    }
    let (saved, lost) = desk.save();
    assert_eq!(lost, ["Mono: clips"]);
    let doc = Document::decode(&saved).unwrap();
    let at = doc.playlists[1].events[0].at;
    assert_eq!(at, super::super::document::Position::Samples(500));
}

#[test]
fn a_fade_without_a_clip_does_not_take_hold_of_a_moved_one() {
    let mut blocks = sample();
    blocks[3] = list(
        0x1054,
        &[
            playlist(
                0x1052,
                0x1050,
                "Mono",
                &[At(0, 0, PLAIN), At(0, 48_000, FADE)],
            ),
            playlist(0x1052, 0x1050, "Wide", &[At(2, 0, PLAIN)]),
            playlist(0x1052, 0x1050, "Wide", &[At(3, 0, PLAIN)]),
        ],
    );
    let mut desk = Desk::new(&blocks);
    assert!(desk.track("Mono").clips[0].fades.is_none());
    for start in [48_000, 48_002] {
        desk.track("Mono").clips[0].start = start;
        let (saved, lost) = desk.save();
        assert_eq!(saved, desk.raw);
        assert_eq!(lost, ["Mono: clips"]);
    }
    desk.track("Mono").clips[0].start = 48_003;
    let (saved, lost) = desk.save();
    assert_ne!(saved, desk.raw);
    assert_eq!(lost, Vec::<String>::new());
}

#[test]
fn long_playlists_are_saved_quickly() {
    const CLIPS: u32 = 60_000;
    let events = (0..CLIPS)
        .map(|n| At(n % 2, u64::from(n) * 30_000, PLAIN))
        .collect::<Vec<_>>();
    let mut blocks = sample();
    blocks[3] = list(0x1054, &[playlist(0x1052, 0x1050, "Mono", &events)]);
    blocks[4] = list(0x1015, &[track("Mono", &[0])]);
    let mut desk = Desk::new(&blocks);
    let began = std::time::Instant::now();
    desk.track("Mono").clips.last_mut().unwrap().muted = true;
    assert_eq!(desk.save().1, Vec::<String>::new());
    // Shuffling the first clip moves all the others.
    let track = desk.track("Mono");
    track.clips.iter_mut().for_each(|c| c.start += 10);
    assert_eq!(desk.save().1, Vec::<String>::new());
    let spent = began.elapsed();
    assert!(spent.as_secs() < 60, "{spent:?}");
}

#[test]
fn track_state_the_format_does_not_get_is_reported() {
    let mut desk = Desk::new(&sample());
    desk.now.grouping.saturation.enabled = true;
    desk.now.grouping.saturation.drive = 75;
    desk.track("Mono").props.saturation.bypass = true;
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(
        lost,
        [
            "Mixer Saturation placement and bypass on Mono",
            "Mixer Saturation master settings and processing (bounce the mix to include the sound)",
        ]
    );
    assert!(desk.track("Mono").props.saturation.bypass);
    assert_eq!(desk.now.grouping.saturation.drive, 75);
    let mut desk = Desk::new(&sample());
    desk.track("Mono").props.hidden = true;
    let group = brotools_engine::Group::new(1, "Kit");
    desk.now.grouping.groups.push(group);
    let (_, lost) = desk.save();
    assert_eq!(lost, ["Groups", "Mono: shown or hidden"]);
    // Each loss has its own line, also beside an edit that can be written.
    let mut desk = Desk::new(&sample());
    desk.now.join_sides();
    for name in ["Mono", "Wide"] {
        let track = desk.track(name);
        track.clips.iter_mut().for_each(|c| c.start += 10);
        track.props.comments = "Sing louder".into();
        track.props.hidden = true;
        track.props.inactive = true;
        track.props.groups.insert(1);
        track.props.within = Some(1);
        track.props.listen.channel = Some(2);
        track.input = Some(brotools_engine::Input {
            first: 1,
            stereo: false,
        });
    }
    let states = [
        "input",
        "place in a folder",
        "groups",
        "active or inactive",
        "shown or hidden",
        "comments",
        "MIDI input",
    ];
    let (saved, lost) = desk.save();
    let all = ["Mono", "Wide"].map(|n| states.map(|s| format!("{n}: {s}")));
    assert_eq!(lost, all.concat());
    assert!(saved != desk.raw, "the clips have moved");
}

#[test]
fn colors_are_reported_and_hold_nothing_else_back() {
    let mut desk = Desk::new(&sample());
    let plain = desk.now.clone();
    desk.track("Mono").props.color = Some([1, 2, 3]);
    desk.track("Mono").clips.last_mut().unwrap().props.color = Some([4, 5, 6]);
    let lost = ["Mono: clip colors", "Mono: color"];
    assert_eq!(
        desk.save(),
        (desk.raw.clone(), lost.map(String::from).into())
    );
    // A trim of the colored clip is written all the same.
    let trim = |track: &mut Track| track.clips.last_mut().unwrap().frames -= 10;
    trim(desk.track("Mono"));
    let (colored, missing) = desk.save();
    assert_eq!(missing, lost);
    desk.now = plain;
    trim(desk.track("Mono"));
    assert_eq!(desk.save(), (colored, vec![]));
}

#[test]
fn what_restore_performance_needs_is_reported_and_holds_nothing_back() {
    let mut desk = Desk::new(&sample());
    let plain = desk.now.clone();
    let shift = |track: &mut Track| track.clips.iter_mut().for_each(|c| c.start += 10);
    shift(desk.track("Mono"));
    let moved = desk.save();
    assert_eq!(moved.1, Vec::<String>::new());
    for clip in &mut desk.track("Mono").clips {
        clip.props.moved = 10;
    }
    let lost = vec!["Mono: performance to restore".to_string()];
    assert_eq!(desk.save(), (moved.0, lost.clone()));
    desk.now = plain;
    desk.track("Mono").clips[0].props.moved = 10;
    assert_eq!(desk.save(), (desk.raw.clone(), lost));
}

/// A marker with all that real sessions have ahead of the unknown part.
fn full_marker(number: u16, name: &str, position: u64, last: &[u8]) -> Vec<u8> {
    let mut body = number.to_le_bytes().to_vec();
    body.extend([if position & MUSICAL == 0 { 3 } else { 1 }, 9, 0, 0]);
    body.extend(text(name));
    body.extend(position.to_le_bytes());
    body.extend(position.to_le_bytes());
    body.extend((-1f64).to_le_bytes());
    body.extend(last);
    block(0x2077, 18, &body)
}
/// `copy` is what the ruler repeats of the list.
fn marked(rows: &[Vec<u8>], copy: &[Vec<u8>]) -> Desk {
    let mut blocks = sample();
    blocks.pop();
    let ruler = [block(0x2619, 1, &[0; 8]), list(0x2030, copy)].concat();
    blocks.extend([block(0x271a, 1, &ruler), list(0x2030, rows)]);
    Desk::new(&blocks)
}
pub(super) fn some_markers() -> Vec<Vec<u8>> {
    vec![
        full_marker(1, "Intro", 0, &[1, 2, 3]),
        full_marker(4, "Verse", 96_000, &[4, 5, 6]),
        full_marker(7, "Hook", MUSICAL | (ORIGIN + 5 * BEAT), &[7, 8, 9]),
        marker(100, "Layout", 0, 8),
    ]
}
fn location(number: u32, name: &str, start: u64) -> Location {
    Location {
        number,
        name: name.into(),
        start,
        end: None,
        comments: String::new(),
        general: Default::default(),
    }
}

#[test]
fn markers_are_moved_renamed_added_and_removed() {
    for copy in [some_markers(), vec![]] {
        let mut desk = marked(&some_markers(), &copy);
        let places = &mut desk.now.locations;
        assert_eq!(places.len(), 3);
        places.remove(0);
        places[0].name = "Verse, longer".into();
        places[1].start = 100_001;
        places.push(location(5, "New", 77));
        places.push(location(101, "Last", 200_000));
        let saved = desk.kept();
        let doc = Document::decode(&saved).unwrap();
        let all = doc.markers.iter().map(|m| (m.number, m.name.as_str()));
        assert_eq!(
            all.collect::<Vec<_>>(),
            [(4, "Verse, longer"), (5, "New"), (7, "Hook"), (101, "Last")]
        );
        // The musical one stays musical, and the layout is still there.
        use super::super::document::Position;
        assert!(matches!(doc.markers[2].at, Position::Ticks(_)));
        let mut tree = super::super::tree::Document::read(&saved).unwrap();
        let list = tree.table(0x2030).unwrap().clone();
        assert_eq!(list.of(0x2077).count(), 5);
        let ruler = tree.table(0x271a).unwrap().child(0x2030).unwrap();
        assert_eq!(
            ruler.of(0x2077).count(),
            if copy.is_empty() { 0 } else { 5 }
        );
        assert!(copy.is_empty() || *ruler == list);
    }
}

#[test]
fn markers_without_a_place_are_named() {
    let long = location(9, "Range", 5);
    let refused: [fn(&mut Vec<Location>); 3] = [
        |l| l[0].comments = "Louder".into(),
        |l| l[0].end = Some(90),
        // Taken by a window layout.
        |l| l.push(location(100, "Clash", 5)),
    ];
    for edit in refused {
        let mut desk = marked(&some_markers(), &[]);
        edit(&mut desk.now.locations);
        assert_eq!(desk.save(), (desk.raw.clone(), vec!["Markers".into()]));
    }
    // Nothing to copy a row from, a ruler with another list, unknown rows.
    let other = [full_marker(1, "Other", 0, &[])];
    for mut desk in [
        marked(&[], &[]),
        marked(&some_markers(), &other),
        marked(&[marker(1, "Short", 0, 9)], &[]),
    ] {
        desk.now.locations.push(long.clone());
        assert_eq!(desk.save(), (desk.raw.clone(), vec!["Markers".into()]));
    }
}

#[test]
fn a_marker_is_told_from_others_with_its_number() {
    // Opening skips the first row, which has no name.
    let rows = [
        full_marker(7, " ", 48_000, &[1]),
        full_marker(7, "Verse", 96_000, &[2]),
        full_marker(8, "Hook", 144_000, &[3]),
    ];
    let mut desk = marked(&rows, &[]);
    assert_eq!(desk.now.locations.len(), 2);
    desk.now.locations[0].name = "Bridge".into();
    let (saved, lost) = desk.save();
    assert_eq!(lost, Vec::<String>::new());
    let doc = Document::decode(&saved).unwrap();
    let all = doc.markers.iter().map(|m| m.name.as_str());
    assert_eq!(all.collect::<Vec<_>>(), [" ", "Bridge", "Hook"]);
}

#[test]
fn a_marker_beyond_the_timeline_stops_all_markers_and_nothing_else() {
    let mut desk = marked(&some_markers(), &[]);
    desk.now.locations[0].name = "Start".into();
    desk.now.locations[1].start = (1 << 53) + 1;
    desk.track("Mono").clips[2].start += 5;
    let (saved, lost) = desk.save();
    assert_eq!(lost, ["Markers"]);
    assert!(saved != desk.raw);
    let doc = Document::decode(&saved).unwrap();
    let all = doc.markers.iter().map(|m| m.name.as_str());
    assert_eq!(all.collect::<Vec<_>>(), ["Intro", "Verse", "Hook"]);
}

#[test]
fn small_moves_without_a_mixer_are_not_taken_for_saved() {
    use brotools_engine::GainPoint;
    let mut desk = Desk::new(&sample());
    let up = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    desk.track("Mono").gain_points = vec![up(0, 1.), up(48_000, 0.99)].into();
    let (saved, lost) = desk.save();
    assert!(saved == desk.raw);
    assert_eq!(lost, ["Mono: volume automation"]);
    desk.track("Mono").gain_points = vec![].into();
    desk.track("Mono").gain = 0.999;
    assert_eq!(desk.save().1, ["Mono: fader"]);
}

#[test]
fn small_moves_on_a_generated_track_are_not_taken_for_saved() {
    use brotools_engine::GainPoint;
    let mut parts = sample();
    parts.truncate(6);
    let mut desk = Desk::new(&parts);
    assert_eq!(desk.save(), (desk.raw.clone(), vec![]));
    assert_eq!(desk.track("Tempo").origin, None);
    let up = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    desk.track("Tempo").gain_points = vec![up(0, 1.), up(48_000, 0.99)].into();
    desk.track("Tempo").gain = 0.999;
    let project = Desk::at(&desk.dir);
    let nothing = super::super::Before::Nothing;
    let folder = desk.dir.path();
    let out =
        super::super::save(&desk.raw, folder, true, &project, &desk.now, nothing.into()).unwrap();
    assert!(out.bytes == desk.raw);
    assert_eq!(out.missing, ["Tempo: fader", "Tempo: volume automation"]);
    // What counts as saved is what the file has.
    let mut kept = out.reopened.tracks.iter();
    let kept = kept.find(|t| t.name == "Tempo").unwrap();
    assert!(kept.gain == 1. && kept.gain_points.is_empty());
}

#[test]
fn a_color_does_not_hold_back_other_clips() {
    let mut desk = Desk::new(&sample());
    let last = |desk: &mut Desk| desk.track("Mono").clips.last_mut().unwrap().start += 100;
    last(&mut desk);
    let (plain, lost) = desk.save();
    assert_eq!(lost, Vec::<String>::new());
    // The colored clips touch fades, which stay as they are.
    for clip in &mut desk.track("Mono").clips[..2] {
        clip.props.color = Some([4, 5, 6]);
    }
    assert_eq!(desk.save(), (plain, vec!["Mono: clip colors".into()]));
}

#[test]
fn colors_are_named_beside_edits_that_cannot_be_written() {
    let mut desk = Desk::new(&sample());
    // Refused, as it cuts into a crossfade.
    let track = desk.track("Mono");
    track.clips[1].fades = None;
    track.clips[1].frames -= 10;
    track.clips[0].props.color = Some([4, 5, 6]);
    track.clips.pop();
    assert_eq!(desk.save().1, ["Mono: clips", "Mono: clip colors"]);
}

#[test]
fn a_color_on_a_stereo_track_is_one_loss() {
    let mut desk = Desk::new(&sample());
    desk.now.join_sides();
    let wide = desk.track("Wide");
    wide.props.color = Some([1, 2, 3]);
    wide.clips[0].props.color = Some([4, 5, 6]);
    assert_eq!(desk.save().1, ["Wide: clip colors", "Wide: color"]);
}

/// The generated session with a change to the core and the end of every clip.
fn with_clips(edit: impl Fn(u8, &mut Vec<u8>, &mut Vec<u8>)) -> Desk {
    let mut desk = Desk::new(&sample());
    let mut tree = super::super::tree::Document::read(&desk.raw).unwrap();
    for (n, row) in (0..).zip(tree.table(0x262a).unwrap().nodes()) {
        let [Part::Node(core), Part::Bytes(tail)] = &mut *row.parts else {
            panic!("a clip with an unknown layout");
        };
        edit(n, core.head(0).unwrap(), tail);
    }
    desk.raw = tree.write().unwrap();
    desk
}
/// The core and the end of every clip.
fn clip_bytes(raw: &[u8]) -> Vec<[Vec<u8>; 2]> {
    let mut tree = super::super::tree::Document::read(raw).unwrap();
    let rows = tree.table(0x262a).unwrap().nodes().map(|row| {
        let core = row.child(0x2628).unwrap().head(0).unwrap().clone();
        let Some(Part::Bytes(tail)) = row.parts.last() else {
            panic!("a clip without an end");
        };
        [core, tail.clone()]
    });
    rows.collect()
}

#[test]
fn cut_clips_get_identities_of_their_own() {
    // Both places as real sessions have them, written down apart from the code.
    let id = |n: u8, m: u8| [n, m, 3, 4, 5, 6, 0x47, 8, 0x89, 10, 11, 12, 13, 14, 15, 16];
    let mut desk = with_clips(|n, core, tail| {
        core.extend([0xff, 0xff, 0xff, 0xff, 0, 0]);
        core.extend(id(n, 1));
        tail[23..39].copy_from_slice(&id(n, 2));
    });
    let old = clip_bytes(&desk.raw);
    for (by, less) in [(200_000, 7), (400_000, 9)] {
        let mut part = desk.track("Mono").clips[2].clone();
        part.start += by;
        part.frames -= less;
        desk.track("Mono").clips.push(part);
    }
    let saved = desk.kept();
    let new = clip_bytes(&saved);
    assert!(new.len() == old.len() + 2 && new[..old.len()] == old);
    let mut seen = BTreeSet::new();
    for [core, tail] in &new {
        for id in [&core[core.len() - 16..], &tail[23..39]] {
            assert!(id[6] & 0xf0 == 0x40 && id[8] & 0xc0 == 0x80, "{id:02x?}");
            assert!(seen.insert(id.to_vec()));
        }
        // Nothing around them moves.
        assert_eq!(
            core[core.len() - 22..core.len() - 16],
            [0xff, 0xff, 0xff, 0xff, 0, 0]
        );
        assert!(tail[8..23].iter().chain(&tail[39..]).all(|b| *b == 0));
    }
    // The same edits give the same file.
    assert!(desk.save().0 == saved);
}

#[test]
fn numbers_of_a_cut_clip_are_not_taken_for_an_identity() {
    let time = 0x0100_4080u64;
    let mut desk = with_clips(|_, core, _| {
        let widths = core.len() - 21;
        assert_eq!(core[widths..widths + 5], [0, 0x80, 0x80, 0, 0]);
        core[widths + 3] = 0x44;
        // So that a cut at 0x4000 was recorded right at that time.
        let first = u64::from_le_bytes(core[widths + 5..widths + 13].try_into().unwrap());
        let recorded = (time - 0x4000 + first) as u32;
        core.extend([recorded.to_le_bytes(); 2].concat());
    });
    let mut part = desk.track("Mono").clips[2].clone();
    (part.start, part.offset, part.frames) = (400_000, 0x4000, 0x8040);
    desk.track("Mono").clips.push(part);
    let new = clip_bytes(&desk.kept());
    let core = &new.last().unwrap()[0];
    let end = &core[core.len() - 16..];
    // The end does look like one.
    assert!(end[6] & 0xf0 == 0x40 && end[8] & 0xc0 == 0x80, "{end:02x?}");
    let time = (time as u32).to_le_bytes();
    assert_eq!(
        end[4..],
        [&[0, 0x40, 0x40, 0x80], &time[..], &time].concat()
    );
}
