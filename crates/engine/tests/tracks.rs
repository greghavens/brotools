//! Track commands: copies, folders, groups and VCA masters.
use brotools_engine::{
    Attribute, Clip, Clips, Control, Duplicate, Edge, GainPoint, Group, History, Kind, MediaPool,
    Pan, Result, Send, Session, Side, Take, Track, midi,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const LONG: u64 = 2_000;
const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

fn write(path: &Path, rate: u32, channels: u16, at: impl Fn(u64, u16) -> f32) -> Result<()> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for n in 0..LONG {
        for ch in 0..channels {
            writer.write_sample(at(n, ch))?;
        }
    }
    Ok(writer.finalize()?)
}
fn clip(media: &str, start: u64, offset: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: media.into(),
        right: None,
        start,
        offset,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
fn track(name: &str, clips: Vec<Clip>) -> Track {
    let mut track = Track::auxiliary(name.into());
    track.routing.auxiliary = false;
    track.clips = clips;
    track
}
struct Bench {
    _dir: tempfile::TempDir,
    path: PathBuf,
    pool: MediaPool,
    doc: Session,
}
/// Kick, Snare, Wide (one stereo file), Two (a file per side), and a Bus.
fn bench(rate: u32) -> Result<Bench> {
    let dir = tempfile::tempdir()?;
    let mark = |n: u64| (n + 1) as f32 / 65_536.;
    let file = |name: &str| dir.path().join(name);
    write(&file("K.wav"), rate, 1, |n, _| mark(n))?;
    write(&file("S.wav"), rate, 1, |n, _| -mark(n) / 2.)?;
    write(&file("W.wav"), rate, 2, |n, ch| {
        mark(n) * [1., -0.5][usize::from(ch)]
    })?;
    let mut two = clip("K.wav", 50, 0, 500);
    two.right = Some(Side {
        media: "S.wav".into(),
        sha256: None,
    });
    let tracks = vec![
        track("Kick", vec![clip("K.wav", 0, 0, 600)]),
        track("Snare", vec![clip("S.wav", 100, 10, 600)]),
        track("Wide", vec![clip("W.wav", 200, 20, 600)]),
        track("Two", vec![two]),
        Track::auxiliary("Bus".into()),
    ];
    let doc = Session {
        version: 1,
        locations: vec![],
        minimum_frames: Some(1_000),
        sample_rate: rate,
        tracks,
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
    };
    Ok(Bench {
        path: dir.path().join("song.brotools"),
        _dir: dir,
        pool: MediaPool::default(),
        doc,
    })
}
impl Bench {
    fn render(&mut self) -> Result<Vec<[f32; 2]>> {
        render(&self.doc, &self.path, &mut self.pool)
    }
}
fn render(doc: &Session, path: &Path, pool: &mut MediaPool) -> Result<Vec<[f32; 2]>> {
    let mut player = doc.audition(path, pool)?;
    let mut out = vec![[0.; 2]; player.end() as usize];
    player.play();
    for part in out.chunks_mut(97) {
        player.render(part);
    }
    Ok(out)
}
fn close(a: &[[f32; 2]], b: &[[f32; 2]], most: f32) {
    assert_eq!(a.len(), b.len());
    for (n, (a, b)) in a.iter().zip(b).enumerate() {
        let far = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
        assert!(far <= most, "frame {n}: {a:?} {b:?}");
    }
}
fn set<const N: usize>(all: [usize; N]) -> BTreeSet<usize> {
    all.into()
}
fn names(doc: &Session) -> Vec<&str> {
    doc.tracks.iter().map(|t| t.name.as_str()).collect()
}
fn named(doc: &Session, name: &str) -> usize {
    doc.tracks.iter().position(|t| t.name == name).unwrap()
}
fn again(doc: &Session) -> Session {
    serde_json::from_str(&serde_json::to_string(doc).unwrap()).unwrap()
}
fn line(points: &[(u64, f32, bool)]) -> std::sync::Arc<[GainPoint]> {
    let point = |&(frame, gain, step): &(u64, f32, bool)| GainPoint { frame, gain, step };
    points.iter().map(point).collect()
}

#[test]
fn plain_sessions_are_written_as_before() -> Result<()> {
    let b = bench(48_000)?;
    let text = serde_json::to_string(&b.doc)?;
    for word in ["props", "grouping", "channel"] {
        assert!(!text.contains(word), "{word}");
    }
    assert_eq!(again(&b.doc), b.doc);
    Ok(())
}
#[test]
fn duplicates_play_what_their_source_plays() -> Result<()> {
    for rate in RATES {
        let mut b = bench(rate)?;
        let before = b.doc.clone();
        let once = b.render()?;
        let new = b
            .doc
            .duplicate_tracks(&set([0, 1, 2, 3]), &Duplicate::default())?;
        assert_eq!(new, set([4, 5, 6, 7]));
        assert_eq!(b.doc.tracks[4].name, "Kick.dup1");
        assert_eq!(b.doc.tracks[4].clips, before.tracks[0].clips);
        let twice = b.render()?;
        close(
            &twice,
            &once.iter().map(|x| x.map(|x| x * 2.)).collect::<Vec<_>>(),
            1e-6,
        );
        // One step back restores everything.
        let mut history = History::default();
        history.record(before.clone());
        assert!(history.undo(&mut b.doc));
        assert_eq!(b.doc, before);
        assert_eq!(b.render()?, once);
    }
    Ok(())
}
#[test]
fn duplicates_leave_out_what_was_not_asked_for() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[0].gain_points = line(&[(0, 0.5, false)]);
    b.doc.tracks[0].routing.sends.push(Send {
        bus: "Bus".into(),
        gain: 1.,
        ..Default::default()
    });
    let what = Duplicate {
        copies: 2,
        automation: false,
        sends: false,
        after_last: false,
        ..Default::default()
    };
    b.doc.duplicate_tracks(&set([0, 1]), &what)?;
    let expected = [
        "Kick",
        "Kick.dup1",
        "Kick.dup2",
        "Snare",
        "Snare.dup1",
        "Snare.dup2",
        "Wide",
        "Two",
        "Bus",
    ];
    assert_eq!(names(&b.doc), expected);
    assert!(b.doc.tracks[1].gain_points.is_empty());
    assert!(b.doc.tracks[1].routing.sends.is_empty());
    // A copy of a copy counts on.
    b.doc.duplicate_tracks(&set([1]), &Duplicate::default())?;
    assert_eq!(b.doc.tracks[2].name, "Kick.dup3");
    let before = b.doc.clone();
    let none = Duplicate {
        copies: 0,
        ..Default::default()
    };
    assert!(b.doc.duplicate_tracks(&set([0]), &none).is_err());
    assert!(
        b.doc
            .duplicate_tracks(&set([99]), &Duplicate::default())
            .is_err()
    );
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn takes_are_copied_and_removed_with_their_track() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.duplicate_take(0)?;
    let lane = b.doc.tracks.len() - 1;
    b.doc.duplicate_tracks(&set([0]), &Duplicate::default())?;
    b.render()?;
    let groups = b.doc.tracks.iter().filter_map(|t| t.take.map(|t| t.group));
    assert_eq!(groups.collect::<BTreeSet<_>>().len(), 2);
    let mut alone = b.doc.clone();
    let what = Duplicate {
        alternates: false,
        ..Default::default()
    };
    let new = alone.duplicate_tracks(&set([0]), &what)?;
    assert_eq!(new.len(), 1);
    assert!(new.iter().all(|&i| alone.tracks[i].take.is_none()));
    // An alternate take alone becomes a track that is heard.
    let source = b
        .doc
        .tracks
        .iter()
        .position(|t| t.take.is_some_and(|t| t.lane == 1));
    let new = alone.duplicate_tracks(&set([source.unwrap()]), &what)?;
    assert!(new.iter().all(|&i| !alone.tracks[i].mute));
    let count = b.doc.tracks.len();
    b.doc.delete_tracks(&set([0]), false)?;
    assert_eq!(b.doc.tracks.len(), count - 2);
    assert!(lane > 0);
    b.render()?;
    Ok(())
}
#[test]
fn deleting_refuses_a_bus_in_use() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[0].routing.output = Some("Bus".into());
    let before = b.doc.clone();
    let error = b.doc.delete_tracks(&set([4]), false).unwrap_err();
    assert!(error.to_string().contains("Kick still uses Bus"));
    assert_eq!(b.doc, before);
    b.doc.delete_tracks(&set([0, 4]), false)?;
    assert_eq!(names(&b.doc), ["Snare", "Wide", "Two"]);
    Ok(())
}
#[test]
fn the_tempo_outlives_the_track_that_held_it() -> Result<()> {
    let mut b = bench(48_000)?;
    for name in ["Keys", "Pad"] {
        let mut t = track(name, vec![]);
        t.midi = Some(midi::MidiTrack::empty(480, name));
        b.doc.tracks.push(t);
    }
    b.doc.set_tempo(0, Some(400_000))?;
    b.doc.set_tempo(960, Some(300_000))?;
    let tempos = midi::Score::compile(&b.doc)?.tempos();
    b.doc.delete_tracks(&set([5]), false)?;
    assert_eq!(midi::Score::compile(&b.doc)?.tempos(), tempos);
    let before = b.doc.clone();
    assert!(b.doc.delete_tracks(&set([5]), false).is_err());
    assert_eq!(b.doc, before);
    // A copy must not change the tempo either.
    b.doc.duplicate_tracks(&set([5]), &Duplicate::default())?;
    assert_eq!(midi::Score::compile(&b.doc)?.tempos(), tempos);
    Ok(())
}
#[test]
fn mono_halves_add_up_to_the_stereo_track() -> Result<()> {
    for rate in RATES {
        let mut b = bench(rate)?;
        for (source, turn) in [(2, 0.), (3, 0.25), (2, -0.5)] {
            let mut doc = b.doc.clone();
            doc.tracks[source].balance = turn;
            doc.tracks[source].gain = 0.5;
            doc.tracks[source].routing.sends.push(Send {
                bus: "Bus".into(),
                gain: 0.5,
                pre_fader: true,
                ..Default::default()
            });
            doc.tracks = vec![doc.tracks[source].clone(), doc.tracks[4].clone()];
            let whole = render(&doc, &b.path, &mut b.pool)?;
            doc.mark_tracks();
            let source = doc.clone();
            let new = doc.split_to_mono(&b.path, &mut b.pool, &set([0]))?;
            let marked = |i: &usize| doc.tracks[*i].props.mark.id().is_some();
            assert!(!new.iter().any(marked) && source.tracks[0].props.mark.id().is_some());
            assert_eq!(new, set([1, 2]));
            let name = doc.tracks[0].name.clone();
            assert_eq!(doc.tracks[1].name, format!("{name}.L"));
            doc.delete_tracks(&set([0]), false)?;
            assert_eq!(again(&doc), doc);
            close(&render(&doc, &b.path, &mut b.pool)?, &whole, 1e-7);
            // Each half is mono, in its picture as well.
            let half = &doc.tracks[1].clips[0];
            assert_eq!(b.pool.peak_tiles(&b.path, rate, half, 8)?.len(), 1);
            assert!(doc.split_to_mono(&b.path, &mut b.pool, &set([0])).is_err());
        }
        let before = b.doc.clone();
        assert!(
            b.doc
                .split_to_mono(&b.path, &mut b.pool, &set([0]))
                .is_err()
        );
        assert!(
            b.doc
                .split_to_mono(&b.path, &mut b.pool, &set([4]))
                .is_err()
        );
        assert_eq!(b.doc, before);
    }
    Ok(())
}
#[test]
fn split_pans_and_linked_pairs() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[2].pan = Some(Pan {
        left: -0.5,
        right: Some(0.75),
        center: -3.,
    });
    b.doc.tracks = vec![b.doc.tracks[2].clone()];
    let whole = b.render()?;
    b.doc.split_to_mono(&b.path, &mut b.pool, &set([0]))?;
    b.doc.delete_tracks(&set([0]), false)?;
    close(&b.render()?, &whole, 1e-7);

    let mut b = bench(48_000)?;
    b.doc.tracks.truncate(2);
    for (i, track) in b.doc.tracks.iter_mut().enumerate() {
        track.name = ["Room · L", "Room · R"][i].into();
        track.clips = vec![clip(["K.wav", "S.wav"][i], 0, 0, 100)];
        track.balance = [-1., 1.][i];
        track.take = Some(Take {
            group: 1,
            lane: 0,
            side: i as u8 + 1,
        });
    }
    let whole = b.render()?;
    b.doc.split_to_mono(&b.path, &mut b.pool, &set([1]))?;
    assert_eq!(names(&b.doc), ["Room · L", "Room · R", "Room.L", "Room.R"]);
    b.doc.delete_tracks(&set([0]), false)?;
    assert_eq!(b.render()?, whole);
    Ok(())
}
#[test]
fn inactive_tracks_are_silent_and_come_back() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[0].routing.output = Some("Bus".into());
    let whole = b.render()?;
    b.doc.set_active(&set([0]), false)?;
    let mut without = b.doc.clone();
    without.tracks[0] = track("Kick", vec![]);
    let quiet = render(&without, &b.path, &mut b.pool)?;
    assert_eq!(b.render()?, quiet);
    // Its clips can still be drawn by a pool that never played it.
    let mut fresh = MediaPool::default();
    b.doc.audition(&b.path, &mut fresh)?;
    fresh.peak_tile(&b.path, 48_000, &b.doc.tracks[0].clips[0], 8)?;
    // A missing file is no reason to refuse the session.
    let mut lost = b.doc.clone();
    lost.tracks[0].clips[0].media = "gone.wav".into();
    assert_eq!(render(&lost, &b.path, &mut b.pool)?, quiet);
    b.doc.set_active(&set([4]), false)?;
    b.doc.set_active(&set([0]), true)?;
    // The bus is off, and what feeds it with it.
    assert_eq!(b.render()?, quiet);
    b.doc.set_active(&set([4]), true)?;
    assert_eq!(b.render()?, whole);
    Ok(())
}
#[test]
fn folders_hold_order_state_and_mutes() -> Result<()> {
    let mut b = bench(48_000)?;
    let whole = b.render()?;
    let folder = b
        .doc
        .move_to_new_folder(&set([0, 2]), "Drums", false, false)?;
    assert_eq!(
        names(&b.doc),
        ["Drums", "Kick", "Wide", "Snare", "Two", "Bus"]
    );
    assert_eq!((folder, b.doc.tracks[0].kind()), (0, Kind::Folder));
    close(&b.render()?, &whole, 1e-7);
    let inner = b.doc.move_to_new_folder(&set([2]), "Inner", false, false)?;
    assert_eq!((inner, b.doc.depth(3)), (2, 2));
    assert_eq!(b.doc.members(0), set([1, 2, 3]));
    // A folder cannot swallow itself, at any depth.
    let before = b.doc.clone();
    assert!(b.doc.move_tracks(&set([0]), 9, Some(2)).is_err());
    assert_eq!(b.doc, before);

    b.doc.tracks[0].mute = true;
    assert!(b.doc.is_muted(3) && !b.doc.tracks[3].mute && !b.doc.is_muted(4));
    let mut without = b.doc.clone();
    for i in [1, 3] {
        without.tracks[i].clips.clear();
    }
    assert_eq!(b.render()?, render(&without, &b.path, &mut b.pool)?);
    b.doc.tracks[0].mute = false;
    b.doc.set_active(&set([3]), false)?;
    b.doc.set_active(&set([0]), false)?;
    assert!(!b.doc.is_active(1));
    b.doc.set_active(&set([0]), true)?;
    assert!(b.doc.is_active(1) && !b.doc.is_active(3));
    b.doc.set_active(&set([3]), true)?;
    b.doc.set_hidden(&set([0]), true)?;
    assert!(!b.doc.is_shown(3) && !b.doc.tracks[3].props.hidden);
    b.doc.set_hidden(&set([0]), false)?;
    b.doc.open_folders(&set([0]), false)?;
    assert!(b.doc.is_folded(3) && !b.doc.is_folded(0));
    assert_eq!(b.doc.solo_reach(0), set([0, 1, 2, 3]));
    assert_eq!(b.doc.edit_tracks(&set([0])), set([0, 1, 2, 3]));
    assert_eq!(again(&b.doc), b.doc);

    // Marker lines follow a rename and return to the ruler when the folder goes.
    let mut scoped = b.doc.clone();
    scoped.locations.push(brotools_engine::Location {
        number: 1,
        name: "Entry".into(),
        start: 1,
        end: None,
        comments: String::new(),
        general: Box::new(brotools_engine::General {
            marker_folder: Some("Drums".into()),
            ..Default::default()
        }),
    });
    scoped.rename_tracks(&[(0, "Kit".into())].into())?;
    assert_eq!(
        scoped.locations[0].general.marker_folder.as_deref(),
        Some("Kit")
    );
    assert_eq!(again(&scoped), scoped);
    scoped.delete_tracks(&set([0]), false)?;
    assert_eq!(scoped.locations[0].general.marker_folder, None);

    // The folder alone goes, and its members move up.
    let mut open = b.doc.clone();
    open.delete_tracks(&set([0]), false)?;
    assert_eq!(
        names(&open),
        ["Kick", "Inner", "Wide", "Snare", "Two", "Bus"]
    );
    assert_eq!(open.depth(2), 1);
    let new = b.doc.duplicate_tracks(&set([0]), &Duplicate::default())?;
    assert_eq!(new, set([4, 5, 6, 7]));
    assert_eq!(b.doc.members(4), set([5, 6, 7]));
    b.doc.delete_tracks(&set([0]), true)?;
    assert_eq!(b.doc.tracks[0].name, "Drums.dup1");
    assert_eq!(b.doc.move_tracks(&set([3]), 0, None)?, set([0]));
    assert_eq!(b.doc.depth(0), 0);
    Ok(())
}
#[test]
fn routing_folders_carry_their_members() -> Result<()> {
    let mut b = bench(48_000)?;
    let whole = b.render()?;
    let folder = b
        .doc
        .move_to_new_folder(&set([0, 1]), "Drums", true, true)?;
    assert_eq!(b.doc.tracks[folder].kind(), Kind::RoutingFolder);
    assert_eq!(b.doc.tracks[1].routing.output.as_deref(), Some("Drums"));
    close(&b.render()?, &whole, 1e-6);
    // Copies feed the copied folder, not the first one.
    let new = b
        .doc
        .duplicate_tracks(&set([folder]), &Duplicate::default())?;
    assert_eq!(new.len(), 3);
    let copy = named(&b.doc, "Kick.dup1");
    assert_eq!(
        b.doc.tracks[copy].routing.output.as_deref(),
        Some("Drums.dup1")
    );
    // Its mute stops what runs through it, unlike that of a basic folder.
    b.doc.tracks[folder].mute = true;
    assert!(!b.doc.is_muted(1));
    assert!(b.doc.delete_tracks(&set([folder]), false).is_err());
    assert!(b.doc.add_folder("Drums", 0, true).is_err());
    assert!(b.doc.add_folder("Master", 0, true).is_err());
    b.doc.convert_to_folder(named(&b.doc, "Bus"))?;
    assert!(b.doc.convert_to_folder(1).is_err());
    b.render()?;
    Ok(())
}
#[test]
fn grouped_faders_keep_their_distance() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc
        .put_group(Group::new(1, "Kit"), &set([0, 1, 2]), None, false)?;
    for (i, gain) in [1., 2., 0.5].into_iter().enumerate() {
        b.doc.tracks[i].gain = gain;
    }
    let gains = |d: &Session| [0, 1, 2].map(|i| d.tracks[i].gain);
    b.doc.turn(0, Control::Volume, 0.5, false)?;
    assert_eq!(gains(&b.doc), [0.5, 1., 0.25]);
    // Past the top and back, and past the bottom and back.
    b.doc.turn(0, Control::Volume, 4., false)?;
    assert_eq!(gains(&b.doc), [4., 4., 2.]);
    assert_eq!(again(&b.doc), b.doc);
    b.doc.turn(0, Control::Volume, 0., false)?;
    assert_eq!(gains(&b.doc), [0.; 3]);
    b.doc.turn(0, Control::Volume, 1., false)?;
    for (is, was) in gains(&b.doc).into_iter().zip([1., 2., 0.5]) {
        assert!((is - was).abs() < 1e-5, "{is} {was}");
    }
    // Moved by hand, a fader forgets where it would have been.
    b.doc.turn(0, Control::Volume, 4., false)?;
    b.doc.tracks[1].gain = 1.;
    b.doc.turn(0, Control::Volume, 2., false)?;
    assert_eq!(gains(&b.doc)[1], 0.5);
    b.doc.switch_group(1, None, Some(false))?;
    b.doc.turn(0, Control::Volume, 1., false)?;
    assert_eq!(gains(&b.doc)[1], 0.5);
    Ok(())
}
#[test]
fn a_group_leaves_a_pan_to_its_automation() -> Result<()> {
    use brotools_engine::{AutomationMode, Pan, PanPoint, Send};
    let pan = |left| {
        Some(Pan {
            left,
            right: Some(0.5),
            center: -3.,
        })
    };
    let points = vec![PanPoint {
        frame: 0,
        left: -1.,
        right: Some(1.),
        step: false,
    }];
    for balance in [false, true] {
        let mut b = bench(48_000)?;
        b.doc.tracks.push(Track::auxiliary("Verb".into()));
        for i in [0, 1, 2] {
            let track = &mut b.doc.tracks[i];
            track.pan = pan(0.).filter(|_| i > 0 || !balance);
            track.pan_points = points.clone().into();
            track.routing.sends = vec![Send {
                bus: "Verb".into(),
                gain: 1.,
                pan: pan(0.),
                pan_points: points.clone().into(),
                ..Default::default()
            }];
            track.props.over.clear();
        }
        if balance {
            b.doc.tracks[0].pan_points = Default::default();
        }
        // The first two can be moved. The third one is still in Read.
        for i in [0, 1] {
            b.doc.set_automation(i, AutomationMode::Off, 0)?;
        }
        let mut group = Group::new(3, "Pans");
        group.attributes = Some(BTreeSet::from([Attribute::Pan, Attribute::SendPan(0)]));
        b.doc.put_group(group, &set([0, 1, 2]), None, false)?;
        let kept = b.doc.tracks[2].clone();
        for (absolute, to) in [(false, 0.25), (true, -0.25), (false, 1.)] {
            b.doc.turn(0, Control::Left, to, absolute)?;
            if !balance {
                b.doc.turn(0, Control::Right, to, absolute)?;
            }
            b.doc.turn(0, Control::SendLeft(0), to, absolute)?;
            b.doc.turn(0, Control::SendRight(0), to, absolute)?;
            let (is, was) = (&b.doc.tracks[2], &kept);
            assert_eq!((is.pan, &is.routing), (was.pan, &was.routing));
            assert_eq!(is.props.over, was.props.over);
        }
        let moved = b.doc.tracks[1].props.automation.still.unwrap();
        assert!(moved.pan.unwrap().left > -1.);
    }
    Ok(())
}
#[test]
fn groups_share_only_their_attributes() -> Result<()> {
    let mut b = bench(48_000)?;
    let mut group = Group::new(3, "Pans");
    group.attributes = Some(BTreeSet::from([Attribute::Pan]));
    b.doc.put_group(group, &set([0, 1]), None, false)?;
    b.doc.tracks[1].balance = 0.75;
    b.doc.turn(0, Control::Left, 0.5, false)?;
    assert_eq!(b.doc.tracks[1].balance, 1.);
    b.doc.turn(0, Control::Left, 0., false)?;
    assert_eq!(b.doc.tracks[1].balance, 0.75);
    b.doc.turn(0, Control::Left, -0.5, true)?;
    assert_eq!(b.doc.tracks[1].balance, -0.5);
    b.doc.turn(0, Control::Volume, 0.5, false)?;
    b.doc.set_mute(0, true)?;
    assert!(b.doc.tracks[1].gain == 1. && !b.doc.tracks[1].mute);
    // The largest group decides, and All reaches tracks of one kind.
    b.doc.switch_group(0, None, Some(true))?;
    assert_eq!(b.doc.followers(0, Attribute::Mute), set([0, 1, 2, 3]));
    b.doc.set_mute(0, false)?;
    b.doc.grouping.suspended = true;
    assert_eq!(b.doc.followers(0, Attribute::Mute), set([0]));
    assert_eq!(b.doc.edit_tracks(&set([0])), set([0]));
    b.doc.grouping.suspended = false;
    assert_eq!(b.doc.edit_tracks(&set([0])), set([0, 1]));
    b.doc.set_hidden(&set([1]), true)?;
    assert_eq!(b.doc.edit_tracks(&set([0])), set([0]));
    assert_eq!(b.doc.group(3).unwrap().letter(), "c");
    assert_eq!(Group::new(27, "x").letter(), "2a");
    assert!(b.doc.delete_groups(&BTreeSet::from([0]), false).is_err());
    b.doc.delete_groups(&BTreeSet::from([3]), false)?;
    assert!(b.doc.tracks[1].props.groups.is_empty());
    assert_eq!(b.doc.free_group(), Some(1));
    Ok(())
}
#[test]
fn the_all_group_mutes_sends_of_each_chosen_kind_of_track() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks.push(Track::auxiliary("Other".into()));
    for track in &mut b.doc.tracks {
        track.routing.sends = vec![Send {
            bus: "Far".into(),
            ..Default::default()
        }];
    }
    b.doc.tracks.push(Track::auxiliary("Far".into()));
    let mut all = b.doc.group(0).ok_or("no All group")?;
    (all.mix, all.mix_on) = (true, true);
    all.attributes = Some(BTreeSet::from([Attribute::SendMute(0)]));
    let none = BTreeSet::new();
    b.doc.put_group(all, &none, None, false)?;
    // Four tracks of audio, then two auxiliaries.
    for (chosen, wanted) in [
        (set([0]), [true, true, true, true, false, false]),
        (set([5]), [false, false, false, false, true, true]),
        (set([0, 4]), [true; 6]),
    ] {
        let mut doc = b.doc.clone();
        doc.mute_sends(&chosen, 0..1, true)?;
        let mutes = doc.tracks[..6].iter().map(|t| t.routing.sends[0].mute);
        assert_eq!(mutes.collect::<Vec<_>>(), wanted, "{chosen:?}");
    }
    Ok(())
}
#[test]
fn sends_of_very_many_tracks_are_muted_with_their_groups_and_pairs() -> Result<()> {
    const PAIRS: u32 = 1_500;
    let mut b = bench(48_000)?;
    b.doc.tracks.truncate(1);
    let mut one = b.doc.tracks.remove(0);
    let send = Send {
        bus: "Far".into(),
        ..Default::default()
    };
    one.routing.sends = vec![send; 10];
    // First all left sides and then all right ones.
    for side in [1, 2] {
        for group in 1..=PAIRS {
            let mut track = one.clone();
            track.name = format!("{group}.{side}");
            track.take = Some(Take {
                group,
                lane: 0,
                side,
            });
            b.doc.tracks.push(track);
        }
    }
    b.doc.tracks.push(Track::auxiliary("Far".into()));
    let n = PAIRS as usize;
    // Of the first track the larger group counts, of the second the last of two
    // equal ones. The third and the last have none.
    let mut group = Group::new(1, "Small");
    group.attributes = Some((0..10).map(Attribute::SendMute).collect());
    b.doc
        .put_group(group.clone(), &set([0, 1, 5]), None, false)?;
    (group.id, group.name) = (2, "Large".into());
    b.doc
        .put_group(group.clone(), &(9..n).chain([0]).collect(), None, false)?;
    (group.id, group.name) = (3, "Equal".into());
    b.doc.put_group(group, &set([1, 6, 7]), None, false)?;
    b.doc.tracks[1].props.groups = BTreeSet::from([1, 3]);
    let chosen = set([0, 1, 2]);
    let start = std::time::Instant::now();
    b.doc.mute_sends(&chosen, 0..usize::MAX, true)?;
    let left = [0, 1, 2, 6, 7].into_iter().chain(9..n);
    let wanted = left.flat_map(|i| [i, i + n]).collect::<BTreeSet<_>>();
    let muted = |doc: &Session, slot: usize| {
        let all = 0..2 * n;
        all.filter(|&i| doc.tracks[i].routing.sends[slot].mute)
            .collect::<BTreeSet<_>>()
    };
    for slot in [0, 9] {
        assert_eq!(muted(&b.doc, slot), wanted);
    }
    let all = (0..2 * n).collect();
    b.doc.mute_sends(&all, 0..usize::MAX, true)?;
    assert_eq!(muted(&b.doc, 9), all);
    // Looking each pair and group up for every track takes minutes.
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    Ok(())
}
#[test]
fn send_mutes_reach_their_slot_in_the_group() -> Result<()> {
    let mut b = bench(48_000)?;
    let send = || Send {
        bus: "Bus".into(),
        gain: 0.5,
        ..Default::default()
    };
    b.doc.tracks[0].routing.sends = vec![send(), send(), send()];
    b.doc.tracks[1].routing.sends = vec![send(), send()];
    b.doc.tracks[2].routing.sends = vec![send()];
    let mutes = |doc: &Session| {
        [0, 1, 2].map(|i| {
            let sends = doc.tracks[i].routing.sends.iter();
            sends.map(|s| s.mute).collect::<Vec<_>>()
        })
    };
    // By itself a send mute is not one of the things a group shares.
    let mut group = Group::new(3, "Sends");
    b.doc.put_group(group.clone(), &set([0, 1]), None, false)?;
    b.doc.mute_sends(&set([0]), 1..2, true)?;
    let one = [vec![false, true, false], vec![false; 2], vec![false]];
    assert_eq!(mutes(&b.doc), one);
    let shared = [0, 2].map(Attribute::SendMute);
    group.attributes = Some(BTreeSet::from(shared));
    b.doc.put_group(group, &set([0, 1]), None, false)?;
    // The second slot is not shared, and the other track has no third send.
    b.doc.mute_sends(&set([0]), 0..usize::MAX, true)?;
    assert_eq!(
        mutes(&b.doc),
        [vec![true; 3], vec![true, false], vec![false]]
    );
    b.doc.mute_sends(&set([1, 2]), 0..1, false)?;
    let back = [vec![false, true, true], vec![false; 2], vec![false]];
    assert_eq!(mutes(&b.doc), back);
    assert!(b.doc.tracks[0].routing.sends.iter().all(|s| s.gain == 0.5));
    // Nothing is muted when one of the tracks does not exist.
    assert!(b.doc.mute_sends(&set([0, 99]), 0..1, true).is_err());
    assert_eq!(mutes(&b.doc), back);
    let saved = again(&b.doc);
    assert_eq!(saved.tracks[0].routing, b.doc.tracks[0].routing);
    assert_eq!(saved.grouping, b.doc.grouping);
    Ok(())
}
#[test]
fn a_vca_moves_its_members_and_leaves_them_as_they_sounded() -> Result<()> {
    for rate in RATES {
        let mut b = bench(rate)?;
        b.doc.tracks[0].gain_points = line(&[(0, 1., false), (400, 0.25, false), (401, 2., true)]);
        b.doc.tracks[1].gain_points = line(&[(100, 0.5, true), (300, 1., false)]);
        let vca = b.doc.add_vca("VCA", 5)?;
        b.doc
            .put_group(Group::new(1, "Kit"), &set([0, 1]), Some(vca), false)?;
        b.doc.tracks[vca].gain = 0.5;
        b.doc.tracks[vca].gain_points =
            line(&[(50, 0.1, false), (350, 1.5, true), (450, 1., false)]);
        let led = b.render()?;
        // Against the same moves worked out frame by frame.
        let mut one = b.doc.clone();
        one.tracks = vec![b.doc.tracks[0].clone(), b.doc.tracks[vca].clone()];
        let mixed = render(&one, &b.path, &mut b.pool)?;
        for n in 0..600u64 {
            let own = match n {
                0..=400 => 1. - 0.75 * n as f64 / 400.,
                _ => 2.,
            };
            let master = match n {
                0..=50 => 0.1,
                51..=349 => 0.1 + 1.4 * (n - 50) as f64 / 300.,
                350..=449 => 1.5,
                _ => 1.,
            };
            let expected = (n + 1) as f64 / 65_536. * own * master * 0.5;
            let far = (f64::from(mixed[n as usize][0]) - expected).abs();
            assert!(far < 2e-7, "frame {n} at {rate}: {far}");
        }
        assert_eq!(b.doc.fader(0), 0.5);
        // The standard: members of a master do not follow their group.
        b.doc.turn(0, Control::Volume, 0.25, false)?;
        assert_eq!((b.doc.tracks[0].gain, b.doc.tracks[1].gain), (0.5, 1.));
        b.doc.turn(0, Control::Volume, 0.5, false)?;
        assert_eq!(b.doc.solo_reach(vca), set([0, 1, vca]));
        assert_eq!(again(&b.doc), b.doc);

        let copy = b.doc.clone();
        b.doc.coalesce_vca(vca)?;
        assert_eq!(b.doc.tracks[vca].gain, 1.);
        close(&b.render()?, &led, 1e-7);
        for step in 0..3 {
            b.doc = copy.clone();
            match step {
                0 => b.doc.delete_tracks(&set([vca]), false)?,
                1 => b.doc.delete_groups(&BTreeSet::from([1]), true)?,
                _ => b.doc.assign_vca(vca, None, true)?,
            }
            close(&b.render()?, &led, 1e-7);
        }
        b.doc = copy;
        b.doc.tracks[vca].mute = true;
        assert!(b.doc.is_muted(0) && !b.doc.tracks[0].mute && !b.doc.is_muted(2));
        b.doc.set_active(&set([vca]), false)?;
        assert!(!b.doc.is_muted(0) && b.doc.fader(0) == 1.);
    }
    Ok(())
}
#[test]
fn masters_nest_once_and_never_in_a_ring() -> Result<()> {
    let mut b = bench(48_000)?;
    let inner = b.doc.add_vca("Inner", 5)?;
    let outer = b.doc.add_vca("Outer", 6)?;
    b.doc
        .put_group(Group::new(1, "Kit"), &set([0, 1]), Some(inner), false)?;
    b.doc
        .put_group(Group::new(2, "All"), &set([inner, 2]), Some(outer), false)?;
    b.doc.tracks[inner].gain = 0.5;
    b.doc.tracks[outer].gain = 0.5;
    assert_eq!([0, 2, inner].map(|i| b.doc.fader(i)), [0.25, 0.5, 0.25]);
    let led = b.render()?;
    let before = b.doc.clone();
    b.doc.coalesce_vca(outer)?;
    // The inner master passes it on, so its members do not get it twice.
    assert_eq!(b.doc.tracks[0].gain, 1.);
    assert_eq!(b.doc.tracks[inner].gain, 0.25);
    assert_eq!(b.render()?, led);
    b.doc = before.clone();
    b.doc.delete_tracks(&set([inner, outer]), false)?;
    assert_eq!([0, 1, 2].map(|i| b.doc.tracks[i].gain), [0.25, 0.25, 0.5]);
    assert_eq!(b.render()?, led);
    b.doc = before.clone();
    let ring = b
        .doc
        .put_group(Group::new(1, "Kit"), &set([0, outer]), Some(inner), false);
    assert!(ring.is_err());
    assert!(b.doc.assign_vca(outer, Some(1), false).is_err());
    assert!(b.doc.assign_vca(0, Some(1), false).is_err());
    assert_eq!(b.doc, before);
    // A copy without its groups keeps the level they gave it.
    let what = Duplicate {
        groups: false,
        ..Default::default()
    };
    let new = b.doc.duplicate_tracks(&set([0]), &what)?;
    assert!(new.iter().all(|&i| b.doc.tracks[i].gain == 0.25));
    Ok(())
}
#[test]
fn stems_leave_out_what_has_no_sound() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks.pop();
    b.doc.add_folder("Folder", 0, false)?;
    let vca = b.doc.add_vca("VCA", 1)?;
    b.doc
        .put_group(Group::new(1, "Kit"), &set([2]), Some(vca), false)?;
    b.doc.tracks[vca].gain = 0.5;
    b.doc.set_active(&set([5]), false)?;
    let whole = b.render()?;
    let out = b.path.with_file_name("Stems");
    let made = b
        .doc
        .print_stems(&b.path, &out, Some(0..1_000), &mut b.pool)?;
    let stems = Session::load(&made)?;
    assert_eq!(names(&stems), ["Kick", "Snare", "Wide"]);
    close(
        &render(&stems, &made, &mut MediaPool::default())?,
        &whole,
        1e-7,
    );
    Ok(())
}
#[test]
fn clips_grow_into_gaps_and_to_the_ends_of_their_files() -> Result<()> {
    for rate in RATES {
        let mut b = bench(rate)?;
        b.doc.tracks[0].clips = vec![clip("K.wav", 100, 30, 100), clip("K.wav", 300, 1_000, 100)];
        let spans = |d: &Session| {
            let row = d.tracks[0].clips.iter();
            row.map(|c| (c.start, c.offset, c.frames))
                .collect::<Vec<_>>()
        };
        let before = b.doc.clone();
        let one = set([0]);
        let mut fill =
            |doc: &mut Session, edge| doc.fill_selection(&b.path, &mut b.pool, &one, 50..500, edge);
        assert!(fill(&mut b.doc, Edge::Start)?);
        assert_eq!(spans(&b.doc), [(70, 0, 130), (200, 900, 200)]);
        b.doc = before.clone();
        assert!(fill(&mut b.doc, Edge::End)?);
        assert_eq!(spans(&b.doc), [(100, 30, 200), (300, 1_000, 200)]);
        assert!(!fill(&mut b.doc, Edge::End)?);
        b.doc = before.clone();
        assert!(
            b.doc
                .fill_file(&b.path, &mut b.pool, &Clips::from([(0, 1)]), Edge::Both)?
        );
        assert_eq!(spans(&b.doc), [(100, 30, 100), (200, 900, 1_100)]);
        b.doc = before.clone();
        b.doc.tracks[0].clips[0].props.lock.edit = true;
        let locked = b.doc.clone();
        assert!(
            b.doc
                .fill_file(&b.path, &mut b.pool, &Clips::from([(0, 0)]), Edge::Both)
                .is_err()
        );
        assert_eq!(b.doc, locked);
    }
    Ok(())
}

struct Dice(u64);
impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}
#[test]
fn any_sequence_of_track_commands_keeps_the_session_whole() -> Result<()> {
    let seeds = std::env::var("SEEDS").map_or(60, |n| n.parse().unwrap());
    let mut done = 0;
    for seed in 1..=seeds {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        let mut b = bench(48_000)?;
        for step in 0..14 {
            if b.doc.tracks.is_empty() {
                b = bench(48_000)?;
            }
            let count = b.doc.tracks.len();
            let some = (0..1 + dice.roll(3))
                .map(|_| dice.roll(count))
                .collect::<BTreeSet<_>>();
            let one = *some.first().unwrap();
            let (at, id, on) = (
                dice.roll(count + 1),
                1 + dice.roll(3) as u8,
                dice.roll(2) == 0,
            );
            let into = dice.roll(count);
            let into = b.doc.tracks[into].props.folder.map(|_| into);
            let vcas = (0..count).filter(|&i| b.doc.tracks[i].kind() == Kind::Vca);
            let vcas = vcas.collect::<Vec<_>>();
            let vca = (!vcas.is_empty() && on).then(|| vcas[dice.roll(vcas.len())]);
            let before = b.doc.clone();
            let kind = dice.roll(15);
            // These must not change what is heard.
            let same = matches!(kind, 3 | 4 | 6 | 8 | 9 | 13);
            let d = &mut b.doc;
            let what = Duplicate {
                copies: 1 + dice.roll(2),
                groups: dice.roll(2) == 0,
                members: dice.roll(2) == 0,
                alternates: dice.roll(2) == 0,
                after_last: on,
                ..Default::default()
            };
            let name = format!("New {step}");
            let result = match kind {
                0 => d.duplicate_tracks(&some, &what).map(drop),
                1 => d.delete_tracks(&some, on),
                2 => d.set_active(&some, on),
                3 => d
                    .move_tracks(&some, at, into.filter(|&f| !d.tracks[f].mute))
                    .map(drop),
                4 => d.move_to_new_folder(&some, &name, on, false).map(drop),
                5 => d.move_to_new_folder(&some, &name, true, true).map(drop),
                6 => d.add_vca(&name, at).map(drop),
                7 => d.put_group(Group::new(id, "G"), &some, vca, on),
                8 => d.delete_groups(&BTreeSet::from([id]), true),
                9 => match vca {
                    Some(v) => d.coalesce_vca(v),
                    None => d.set_hidden(&some, on),
                },
                10 => d.turn(
                    one,
                    Control::Volume,
                    [0.25, 0.5, 1., 2.][dice.roll(4)],
                    false,
                ),
                11 => d.set_mute(one, on),
                12 => d.duplicate_take(one),
                13 => match vca {
                    Some(v) => d.assign_vca(v, None, true),
                    None => d.open_folders(&some, on),
                },
                _ => d.split_to_mono(&b.path, &mut b.pool, &some).map(drop),
            };
            let place = format!("seed {seed} step {step} kind {kind}");
            if result.is_err() {
                assert_eq!(b.doc, before, "{place}");
                continue;
            }
            done += 1;
            assert_eq!(again(&b.doc), b.doc, "{place}");
            // Members follow their folder without a gap.
            for f in 0..b.doc.tracks.len() {
                let inside = b.doc.members(f);
                assert!(
                    inside.iter().copied().eq(f + 1..f + 1 + inside.len()),
                    "{place}"
                );
            }
            let after = b.render().map_err(|e| format!("{place}: {e}"))?;
            if same {
                // Moving out of a muted or inactive folder may be heard.
                let quiet = |t: &Track| t.kind() == Kind::Folder && (t.mute || t.props.inactive);
                let quiet = before.tracks.iter().any(quiet);
                let off = before
                    .tracks
                    .iter()
                    .any(|t| t.props.folder.is_some() && t.props.inactive);
                if !(matches!(kind, 3 | 4) && (quiet || off)) {
                    let was = render(&before, &b.path, &mut b.pool)?;
                    let most = was.iter().flatten().fold(1f32, |m, x| m.max(x.abs()));
                    let far = was.iter().flatten().zip(after.iter().flatten());
                    let far = far.map(|(a, b)| (a - b).abs()).fold(0., f32::max);
                    assert!(
                        was.len() == after.len() && far <= most * 1e-5,
                        "{place}: {far}"
                    );
                }
            }
        }
    }
    assert!(done as u64 > seeds * 5, "{done}");
    Ok(())
}

#[test]
fn inactive_tracks_still_vouch_for_their_files() -> Result<()> {
    let mut b = bench(48_000)?;
    let project = b.path.clone();
    let mut held = b.doc.tracks[0].clone();
    held.name = "Held".into();
    held.props.inactive = true;
    held.clips[0].sha256 = Some("0".repeat(64));
    b.doc.tracks.push(held);
    // The file is not the one the inactive clip knows.
    let fresh = |doc: &Session| doc.compile(&project, &mut MediaPool::default()).is_ok();
    assert!(!fresh(&b.doc));
    b.doc.tracks[5].clips[0].sha256 = None;
    assert!(fresh(&b.doc));
    for (channel, right) in [(2, false), (0, true)] {
        let mut doc = b.doc.clone();
        let clip = &mut doc.tracks[5].clips[0];
        clip.props.channel = Some(channel);
        clip.right = right.then(|| Side {
            media: "S.wav".into(),
            sha256: None,
        });
        assert!(!fresh(&doc));
        let clip = &doc.tracks[5].clips[0];
        if !right {
            assert!(b.pool.peaks(&b.path, 48_000, clip, 8).is_err());
        }
    }
    Ok(())
}
#[test]
fn mutes_of_folders_reach_through_and_outlast_a_vca() -> Result<()> {
    let mut b = bench(48_000)?;
    let outer = b.doc.add_folder("Outer", 5, false)?;
    let inner = b.doc.add_folder("Inner", 6, true)?;
    let vca = b.doc.add_vca("VCA", 7)?;
    b.doc.move_tracks(&set([inner, vca]), 8, Some(outer))?;
    let inner = named(&b.doc, "Inner");
    b.doc.move_tracks(&set([1]), 8, Some(inner))?;
    let at = |doc: &Session, name| named(doc, name);
    let (kick, vca) = (at(&b.doc, "Kick"), at(&b.doc, "VCA"));
    b.doc
        .put_group(Group::new(1, "Kit"), &set([kick]), Some(vca), false)?;
    let inner = at(&b.doc, "Inner");
    b.doc.tracks[inner].mute = true;
    // It plays to the master, not through the folder.
    assert!(!b.doc.is_muted(at(&b.doc, "Snare")));
    b.doc.tracks[inner].mute = false;
    let outer = at(&b.doc, "Outer");
    b.doc.tracks[outer].mute = true;
    let silent = |doc: &Session, name| doc.is_muted(at(doc, name));
    assert!(silent(&b.doc, "Snare") && silent(&b.doc, "Kick"));

    let before = b.doc.clone();
    b.doc.delete_tracks(&set([vca]), false)?;
    assert!(silent(&b.doc, "Kick"));
    b.doc = before.clone();
    b.doc.assign_vca(vca, None, true)?;
    assert!(silent(&b.doc, "Kick"));
    b.doc = before.clone();
    let what = Duplicate {
        groups: false,
        ..Default::default()
    };
    let new = b.doc.duplicate_tracks(&set([kick]), &what)?;
    assert!(new.iter().all(|&i| b.doc.is_muted(i)));
    // The folder still mutes the master, so its members need nothing.
    b.doc = before;
    b.doc.coalesce_vca(vca)?;
    assert!(silent(&b.doc, "Kick") && !b.doc.tracks[kick].mute);
    Ok(())
}
#[test]
fn split_sends_keep_their_level_or_are_refused() -> Result<()> {
    let mut b = bench(48_000)?;
    let pan = |left, right| Pan {
        left,
        right,
        center: -3.,
    };
    let wide = b.doc.tracks[2].clone();
    let bus = b.doc.tracks[4].clone();
    for pre_fader in [false, true] {
        let mut track = wide.clone();
        track.gain = 0.5;
        for spot in [pan(0.25, None), pan(-0.5, Some(0.5))] {
            track.routing.sends.push(Send {
                bus: "Bus".into(),
                gain: 0.5,
                pan: Some(spot),
                pre_fader,
                ..Default::default()
            });
        }
        b.doc.tracks = vec![track, bus.clone()];
        let whole = b.render()?;
        b.doc.split_to_mono(&b.path, &mut b.pool, &set([0]))?;
        b.doc.delete_tracks(&set([0]), false)?;
        assert_eq!(b.doc.tracks[1].routing.sends.len(), 2);
        close(&b.render()?, &whole, 1e-7);
    }
    let mut track = wide.clone();
    track.balance = 1.;
    track.routing.sends.push(Send {
        bus: "Bus".into(),
        gain: 1.,
        pan: Some(pan(-1., Some(1.))),
        ..Default::default()
    });
    b.doc.tracks = vec![track, bus];
    let before = b.doc.clone();
    let mut split = |doc: &mut Session| doc.split_to_mono(&b.path, &mut b.pool, &set([0]));
    assert!(split(&mut b.doc).is_err());
    assert_eq!(b.doc, before);
    // A mono strip has one side, whatever its files hold.
    b.doc.tracks[0] = wide;
    b.doc.tracks[0].pan = Some(pan(0., None));
    assert!(split(&mut b.doc).is_err());
    b.doc.tracks[0].clips[0].right = Some(Side {
        media: "S.wav".into(),
        sha256: None,
    });
    assert!(split(&mut b.doc).is_err());
    Ok(())
}
#[test]
fn commands_refuse_what_a_session_cannot_hold() -> Result<()> {
    let mut b = bench(48_000)?;
    let vca = b.doc.add_vca("VCA", 5)?;
    let mut group = Group::new(1, "Kit");
    group.attributes = Some(BTreeSet::from([Attribute::Pan, Attribute::Plugin(0)]));
    b.doc.put_group(group, &set([0, 1, vca]), None, false)?;
    b.doc.turn(0, Control::Left, -0.5, false)?;
    assert_eq!(
        [0, 1, vca].map(|i| b.doc.tracks[i].balance),
        [-0.5, -0.5, 0.]
    );
    assert!(b.doc.turn(vca, Control::Left, 0.5, false).is_err());
    b.render()?;

    for track in &mut b.doc.tracks[..2] {
        track.inserts.push(brotools_engine::plugins::Insert {
            suspended: Default::default(),
            plugin: "strip".into(),
            bypass: false,
            params: Default::default(),
            moves: Default::default(),
            key: None,
            compatibility: None,
            original_state: None,
            safe: false,
            foreign: None,
            hardware: None,
            impulse: None,
            outside: None,
            sequence: None,
        });
    }
    b.doc.set_param(0, 0, "trim", 6.)?;
    assert_eq!(b.doc.tracks[1].inserts[0].params["trim"], 6.);
    let before = b.doc.clone();
    assert!(b.doc.set_param(0, 0, "nothing", 1.).is_err());
    assert!(b.doc.set_param(0, 0, "trim", 99.).is_err());
    assert_eq!(b.doc, before);

    assert!(b.doc.add_vca("Bus", 0).is_err());
    assert!(b.doc.add_folder("Snare", 0, false).is_err());
    let folder = b.doc.add_folder("Folder", 0, false)?;
    let before = b.doc.clone();
    assert!(b.doc.open_folders(&set([folder, 99]), false).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn midi_copies_and_removals_stay_writable() -> Result<()> {
    let mut b = bench(48_000)?;
    let mut keys = track("Keys", vec![]);
    let mut score = midi::MidiTrack::empty(480, "Keys");
    let event = |tick, status, meta, data: &[u8]| midi::Event {
        tick,
        status,
        meta,
        data: data.to_vec(),
        was: None,
    };
    let far = 300_000_000;
    score.events = std::sync::Arc::new(vec![
        event(0, 0x90, None, &[60, 100]),
        event(1, 0x80, None, &[60, 0]),
        event(far / 2, 0xff, Some(0x51), &[6, 0, 0]),
        event(far, 0x90, None, &[60, 100]),
        event(far + 1, 0x80, None, &[60, 0]),
        event(far + 1, 0xff, Some(0x2f), &[]),
    ]);
    keys.midi = Some(score);
    b.doc.tracks.push(keys);
    midi::Score::compile(&b.doc)?;
    let before = b.doc.clone();
    let copied = b.doc.duplicate_tracks(&set([5]), &Duplicate::default());
    assert!(copied.is_err());
    assert_eq!(b.doc, before);
    let keys = b.doc.tracks[5].midi.as_mut().ok_or("no MIDI")?;
    let events = std::sync::Arc::make_mut(&mut keys.events);
    events.insert(0, event(0, 0xff, Some(0x58), &[]));
    // Damaged, but no reason to crash.
    assert!(b.doc.delete_tracks(&set([5]), false).is_err());
    Ok(())
}
#[test]
fn copies_inherit_only_the_mutes_and_levels_they_lose() -> Result<()> {
    let alone = Duplicate {
        groups: false,
        ..Default::default()
    };
    let mut b = bench(48_000)?;
    let vca = b.doc.add_vca("VCA", 5)?;
    b.doc
        .put_group(Group::new(1, "Kit"), &set([0]), Some(vca), false)?;
    b.doc
        .move_to_new_folder(&set([0, vca]), "Folder", false, false)?;
    let (kick, vca) = (named(&b.doc, "Kick"), named(&b.doc, "VCA"));
    let folder = named(&b.doc, "Folder");
    b.doc.tracks[folder].mute = true;
    let before = b.doc.clone();
    let new = b.doc.duplicate_tracks(&set([kick]), &alone)?;
    let new = *new.first().ok_or("no copy")?;
    assert!(b.doc.is_muted(new) && !b.doc.tracks[new].mute);
    // Muted by the master as well, it stays silent when the folder opens.
    b.doc = before.clone();
    b.doc.tracks[vca].mute = true;
    let new = b.doc.duplicate_tracks(&set([kick]), &alone)?;
    assert!(new.iter().all(|&i| b.doc.tracks[i].mute));
    // Copied with its folder, it follows the copy of that.
    b.doc = before.clone();
    b.doc.duplicate_tracks(&set([folder]), &alone)?;
    let copy = named(&b.doc, "Kick.dup1");
    assert!(b.doc.is_muted(copy) && !b.doc.tracks[copy].mute);

    // Levels without automation are the faders alone.
    b.doc = before;
    let loud = line(&[(0, 4., false)]);
    b.doc.tracks[kick].gain_points = loud.clone();
    b.doc.tracks[vca].gain_points = loud;
    b.doc.tracks[vca].gain = 0.5;
    let plain = Duplicate {
        automation: false,
        ..alone
    };
    b.doc.duplicate_tracks(&set([kick]), &plain)?;
    let copy = &b.doc.tracks[named(&b.doc, "Kick.dup1")];
    assert_eq!((copy.gain, copy.gain_points.len()), (0.5, 0));
    Ok(())
}
#[test]
fn automation_that_fits_still_fits_after_reopening() -> Result<()> {
    let mut b = bench(48_000)?;
    let zigzag = |n: u64| {
        let points = (0..n).map(|i| (i * 1_000, if i % 2 == 0 { 0. } else { 4. }, false));
        line(&points.collect::<Vec<_>>())
    };
    let vca = b.doc.add_vca("VCA", 5)?;
    b.doc.tracks[0].gain_points = zigzag(1_500);
    b.doc.tracks[vca].gain_points = zigzag(1_500);
    b.doc
        .put_group(Group::new(1, "Kit"), &set([0]), Some(vca), false)?;
    let what = Duplicate {
        copies: 2,
        ..Default::default()
    };
    b.doc.duplicate_tracks(&set([0]), &what)?;
    b.doc.compile(&b.path, &mut b.pool)?;
    again(&b.doc).compile(&b.path, &mut b.pool)?;

    let mut b = bench(48_000)?;
    let vca = b.doc.add_vca("VCA", 5)?;
    b.doc.tracks[0].gain_points = zigzag(6_400);
    b.doc.tracks[vca].gain_points = zigzag(6_400);
    b.doc
        .put_group(Group::new(1, "Kit"), &set([0]), None, false)?;
    b.doc.compile(&b.path, &mut b.pool)?;
    let before = b.doc.clone();
    assert!(b.doc.assign_vca(vca, Some(1), false).is_err());
    let group = Group::new(1, "Kit");
    assert!(b.doc.put_group(group, &set([0]), Some(vca), false).is_err());
    assert_eq!(b.doc, before);
    // An inactive master may be there, but not come back.
    b.doc.set_active(&set([vca]), false)?;
    b.doc.assign_vca(vca, Some(1), false)?;
    let before = b.doc.clone();
    assert!(b.doc.set_active(&set([vca]), true).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn copies_keep_the_sound_files_of_their_plug_ins() -> Result<()> {
    let mut b = bench(48_000)?;
    let plugin = brotools_engine::plugins::CATALOG
        .iter()
        .find(|p| p.impulse)
        .ok_or("no convolution")?;
    let hash = brotools_engine::file_sha256(&b.path.with_file_name("S.wav"))?;
    b.doc.tracks[0]
        .inserts
        .push(brotools_engine::plugins::Insert {
            suspended: Default::default(),
            plugin: plugin.id.into(),
            bypass: false,
            params: Default::default(),
            moves: Default::default(),
            key: None,
            compatibility: None,
            original_state: None,
            safe: false,
            foreign: None,
            hardware: None,
            impulse: Some(brotools_engine::plugins::Impulse {
                media: "S.wav".into(),
                sha256: Some(hash),
            }),
            outside: None,
            sequence: None,
        });
    let sound = b.doc.tracks[0].inserts.clone();
    b.doc.duplicate_tracks(&set([0]), &Duplicate::default())?;
    assert_eq!(b.doc.tracks[named(&b.doc, "Kick.dup1")].inserts, sound);
    b.doc.delete_tracks(&set([0]), false)?;
    b.doc.compile(&b.path, &mut b.pool)?;
    // Someone else's file under the same name is noticed on inactive tracks.
    let copy = named(&b.doc, "Kick.dup1");
    b.doc.tracks[copy].inserts[0]
        .impulse
        .as_mut()
        .ok_or("no file")?
        .sha256 = Some("0".repeat(64));
    b.doc.set_active(&set([copy]), false)?;
    let fresh = b.doc.compile(&b.path, &mut MediaPool::default());
    assert!(fresh.is_err());
    Ok(())
}
fn insert(plugin: &str) -> brotools_engine::plugins::Insert {
    brotools_engine::plugins::Insert {
        suspended: Default::default(),
        plugin: plugin.into(),
        bypass: false,
        params: Default::default(),
        moves: Default::default(),
        key: None,
        compatibility: None,
        original_state: None,
        safe: false,
        foreign: None,
        hardware: None,
        impulse: None,
        outside: None,
        sequence: None,
    }
}
fn sound(file: &str, hash: Option<String>) -> brotools_engine::plugins::Insert {
    let mut out = insert("space");
    out.impulse = Some(brotools_engine::plugins::Impulse {
        media: file.into(),
        sha256: hash,
    });
    out
}
/// A MIDI track with chords of this many notes and these conductor events.
fn chords(name: &str, notes: u8, signs: &[(u8, &[u8])]) -> Track {
    let mut out = track(name, vec![]);
    let event = |tick, status, meta, data: &[u8]| midi::Event {
        tick,
        status,
        meta,
        data: data.to_vec(),
        was: None,
    };
    let signs = signs.iter().map(|(m, d)| event(0, 0xff, Some(*m), d));
    let mut events = signs.collect::<Vec<_>>();
    for (tick, status) in [(0, 0x90), (480, 0x80)] {
        for n in 0..notes {
            let channel = n / 100;
            events.push(event(tick, status | channel, None, &[n % 100 + 10, 64]));
        }
    }
    events.push(event(480, 0xff, Some(0x2f), &[]));
    let mut score = midi::MidiTrack::empty(480, name);
    score.events = std::sync::Arc::new(events);
    out.midi = Some(score);
    out
}
#[test]
fn files_stay_verified_after_the_track_that_knew_them() -> Result<()> {
    let mut b = bench(48_000)?;
    let file = b.path.with_file_name("K.wav");
    let hash = brotools_engine::file_sha256(&file)?;
    b.doc.tracks[1].inserts = vec![sound("K.wav", Some(hash.clone()))];
    b.doc.delete_tracks(&set([1]), false)?;
    assert_eq!(b.doc.tracks[0].clips[0].sha256, Some(hash));
    write(&file, 48_000, 1, |_, _| 0.5)?;
    assert!(b.doc.compile(&b.path, &mut MediaPool::default()).is_err());
    Ok(())
}
#[test]
fn inactive_tracks_keep_their_time_and_make_no_voices() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.minimum_frames = None;
    // A group that ends in silence, on a file that is gone since.
    b.doc.group_clips(&set([0]), 0..480_000, Some("Long"))?;
    let end = b.doc.audition(&b.path, &mut b.pool)?.end();
    assert_eq!(end, 480_000);
    b.doc.set_active(&set([0]), false)?;
    b.doc.tracks[0].clips[0].media = "gone.wav".into();
    assert_eq!(b.doc.audition(&b.path, &mut b.pool)?.end(), end);

    b.doc.tracks.push(chords("Keys", 4, &[]));
    let keys = b.doc.tracks.len() - 1;
    b.doc.set_active(&set([keys]), false)?;
    let mut player = b.doc.metered(&b.path, &mut b.pool)?;
    let mut out = vec![[0.; 2]; 4_000];
    player.play();
    player.render(&mut out);
    let quiet = render(&b.doc, &b.path, &mut b.pool)?;
    assert_eq!(out, quiet[..4_000]);
    assert_eq!(player.mixer().take_peaks(keys), [[0.; 2]; 2]);
    Ok(())
}
#[test]
fn commands_refuse_more_than_can_play() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[0].inserts = vec![sound("K.wav", None)];
    let many = Duplicate {
        copies: 64,
        ..Default::default()
    };
    let before = b.doc.clone();
    assert!(b.doc.duplicate_tracks(&set([0]), &many).is_err());
    assert_eq!(b.doc, before);

    let mut few = chords("Few", 1, &[]);
    few.inserts = vec![insert("notestack")];
    let mut crowd = chords("Crowd", 250, &[]);
    crowd.inserts = few.inserts.clone();
    b.doc.tracks.extend([few, crowd]);
    let mut group = Group::new(1, "Keys");
    group.attributes = Some(BTreeSet::from([Attribute::Plugin(0), Attribute::Bypass(0)]));
    b.doc.put_group(group, &set([5, 6]), None, false)?;
    let mut error = None;
    for n in 1..=8 {
        let before = b.doc.clone();
        if let Err(e) = b.doc.set_param(5, 0, &format!("note_{n}"), 1.) {
            assert_eq!(b.doc, before);
            error = Some(e.to_string());
            break;
        }
        b.doc.compile(&b.path, &mut b.pool)?;
    }
    assert!(error.is_some_and(|e| e.contains("too many notes")));
    Ok(())
}
#[test]
fn leaving_an_inactive_folder_is_checked_like_becoming_active() -> Result<()> {
    let mut b = bench(48_000)?;
    let points = (0..6_400).map(|i| (i * 1_000, if i % 2 == 0 { 0. } else { 4. }, false));
    let zigzag = line(&points.collect::<Vec<_>>());
    let vca = b.doc.add_vca("VCA", 5)?;
    b.doc.tracks[0].gain_points = zigzag.clone();
    b.doc.tracks[vca].gain_points = zigzag;
    let folder = b.doc.move_to_new_folder(&set([vca]), "Off", false, false)?;
    b.doc.set_active(&set([folder]), false)?;
    let vca = named(&b.doc, "VCA");
    b.doc
        .put_group(Group::new(1, "Kit"), &set([0]), Some(vca), false)?;
    let before = b.doc.clone();
    assert!(b.doc.move_tracks(&set([vca]), 0, None).is_err());
    assert!(b.doc.delete_tracks(&set([folder]), false).is_err());
    assert_eq!(b.doc, before);
    b.doc.compile(&b.path, &mut b.pool)?;
    Ok(())
}
#[test]
fn meters_and_keys_do_not_change_with_the_order() -> Result<()> {
    for (one, two) in [
        ((0x59, &[0u8, 0][..]), (0x59, &[2u8, 0][..])),
        ((0x58, &[3, 2, 24, 8]), (0x58, &[4, 2, 24, 8])),
    ] {
        let mut b = bench(48_000)?;
        b.doc
            .tracks
            .extend([chords("One", 1, &[one]), chords("Two", 1, &[two])]);
        let before = b.doc.clone();
        assert!(b.doc.move_tracks(&set([6]), 5, None).is_err());
        assert_eq!(b.doc, before);
        b.doc.move_tracks(&set([5, 6]), 0, None)?;
        // The later one was in force and stays so without its track.
        let keys = named(&b.doc, "Two");
        b.doc.delete_tracks(&set([keys]), false)?;
        let left = b.doc.tracks[named(&b.doc, "One")].midi.clone();
        let left = left.ok_or("no MIDI")?;
        let mut signs = left.events.iter().filter(|e| e.meta == Some(two.0));
        assert_eq!(signs.next_back().map(|e| &e.data[..]), Some(two.1));
    }
    Ok(())
}
#[test]
fn stereo_responses_stop_a_split() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[2].inserts = vec![sound("W.wav", None)];
    let before = b.doc.clone();
    let split = b.doc.split_to_mono(&b.path, &mut b.pool, &set([2]));
    assert!(split.is_err());
    assert_eq!(b.doc, before);
    b.doc.tracks[2].inserts = vec![sound("K.wav", None)];
    b.doc.split_to_mono(&b.path, &mut b.pool, &set([2]))?;
    Ok(())
}
#[test]
fn buses_and_keys_find_different_tracks_of_one_name() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[0].name = "Bus".into();
    b.doc.tracks[0].routing.output = Some("Bus".into());
    b.doc.tracks[1].routing.output = Some("Bus".into());
    let folder = b
        .doc
        .move_to_new_folder(&set([0]), "Folder", false, false)?;
    b.doc.compile(&b.path, &mut b.pool)?;
    b.doc
        .duplicate_tracks(&set([folder]), &Duplicate::default())?;
    let copy = &b.doc.tracks[named(&b.doc, "Bus.dup1")];
    assert_eq!(copy.routing.output.as_deref(), Some("Bus"));
    b.doc.compile(&b.path, &mut b.pool)?;
    // The first one of that name is not the bus.
    let first = named(&b.doc, "Bus");
    assert!(!b.doc.tracks[first].routing.auxiliary);
    b.doc.delete_tracks(&set([first]), false)?;
    b.doc.compile(&b.path, &mut b.pool)?;
    Ok(())
}
#[test]
fn a_damaged_identity_stops_a_deletion() -> Result<()> {
    let mut b = bench(48_000)?;
    let hash = brotools_engine::file_sha256(&b.path.with_file_name("K.wav"))?;
    b.doc.tracks[1].inserts = vec![sound("K.wav", Some(hash))];
    b.doc.tracks[2].clips[0].sha256 = Some("no".into());
    let before = b.doc.clone();
    assert!(b.doc.delete_tracks(&set([1, 2]), false).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn keys_that_share_a_frame_do_not_depend_on_the_order() -> Result<()> {
    let mut b = bench(48_000)?;
    let mut keys = Vec::new();
    for (name, tick, sharps) in [("One", 1, 0u8), ("Two", 2, 7)] {
        let mut t = chords(name, 1, &[(0x59, &[sharps, 0])]);
        let score = t.midi.as_mut().ok_or("no MIDI")?;
        score.ppq = 32_767;
        let events = std::sync::Arc::make_mut(&mut score.events);
        events[0].tick = tick;
        // The chord starts a little later, so that both keys count.
        events[1].tick = 100;
        events.iter_mut().skip(2).for_each(|e| e.tick = 32_767);
        t.inserts = vec![insert("pitchcontrol")];
        // One step up in the scale.
        for (id, value) in [("mode", 3.), ("steps", 1.)] {
            t.inserts[0].params.insert(id.into(), value);
        }
        keys.push(t);
    }
    b.doc.tracks.extend(keys);
    let whole = b.render()?;
    b.doc.move_tracks(&set([6]), 5, None)?;
    assert_eq!(names(&b.doc)[5..], ["Two", "One"]);
    close(&b.render()?, &whole, 1e-6);
    Ok(())
}
#[test]
fn clicks_that_cannot_be_counted_do_not_become_active() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.minimum_frames = Some(2 * 60 * 60 * 48_000);
    let meter: (u8, &[u8]) = (0x58, &[4, 11, 24, 8]);
    let mut click = chords("Click", 1, &[meter]);
    click.midi.as_mut().ok_or("no MIDI")?.ppq = 960;
    click.inserts = vec![insert("click")];
    b.doc.tracks.push(click);
    let folder = b.doc.add_folder("Off", 0, false)?;
    b.doc.set_active(&set([folder]), false)?;
    b.doc
        .tracks
        .iter_mut()
        .filter(|t| t.name == "Click")
        .for_each(|t| t.props.within = Some(1));
    let before = b.doc.clone();
    b.doc.compile(&b.path, &mut b.pool)?;
    let click = named(&b.doc, "Click");
    assert!(b.doc.move_tracks(&set([click]), 0, None).is_err());
    assert!(b.doc.delete_tracks(&set([folder]), false).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn taking_a_master_away_can_be_too_much() -> Result<()> {
    let mut b = bench(48_000)?;
    let points = (0..6_400).map(|i| (i * 1_000, if i % 2 == 0 { 0. } else { 4. }, false));
    let zigzag = line(&points.collect::<Vec<_>>());
    let first = b.doc.add_vca("First", 5)?;
    let second = b.doc.add_vca("Second", 6)?;
    b.doc.tracks[0].gain_points = zigzag.clone();
    b.doc.tracks[first].gain_points = line(&[(0, 0., false)]);
    b.doc.tracks[second].gain_points = zigzag;
    b.doc
        .put_group(Group::new(1, "One"), &set([0]), Some(first), false)?;
    b.doc
        .put_group(Group::new(2, "Two"), &set([0]), Some(second), false)?;
    let before = b.doc.clone();
    assert!(b.doc.set_active(&set([first]), false).is_err());
    let one = BTreeSet::from([1]);
    assert!(b.doc.delete_groups(&one, false).is_err());
    assert_eq!(b.doc, before);
    // What was too much before can still be taken apart.
    b.doc.tracks[first].gain_points = Default::default();
    assert!(b.doc.audition(&b.path, &mut b.pool).is_err());
    b.doc.set_active(&set([first]), false)?;
    b.doc.set_active(&set([second]), false)?;
    b.doc.audition(&b.path, &mut b.pool)?;
    Ok(())
}
#[test]
fn unreadable_keys_hide_no_conflict() -> Result<()> {
    let mut b = bench(48_000)?;
    let key = |sharps: &'static [u8]| (0x59, sharps);
    b.doc.tracks.extend([
        chords("One", 1, &[key(&[0, 0])]),
        chords("Two", 1, &[key(&[7, 0])]),
        chords("Three", 1, &[key(&[1])]),
    ]);
    let before = b.doc.clone();
    assert!(b.doc.move_tracks(&set([6]), 5, None).is_err());
    assert_eq!(b.doc, before);
    b.doc.move_tracks(&set([7]), 5, None).map(|_| ())
}
#[test]
fn split_pairs_keep_their_stereo_responses() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks.truncate(2);
    // Long enough for the plug-ins to answer.
    b.doc.minimum_frames = Some(20_000);
    for (i, track) in b.doc.tracks.iter_mut().enumerate() {
        track.balance = [-1., 1.][i];
        track.inserts = vec![sound("W.wav", None)];
        track.take = Some(Take {
            group: 1,
            lane: 0,
            side: i as u8 + 1,
        });
    }
    let whole = b.render()?;
    b.doc.split_to_mono(&b.path, &mut b.pool, &set([0]))?;
    b.doc.delete_tracks(&set([0]), false)?;
    assert_eq!(b.doc.tracks.len(), 2);
    assert!(b.doc.tracks.iter().all(|t| t.take.is_none()));
    close(&b.render()?, &whole, 1e-7);
    assert!(whole.iter().any(|x| x[0] != 0. && x[1] != 0.));
    Ok(())
}
#[test]
fn plug_ins_need_room_behind_the_end() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.minimum_frames = Some(u64::MAX);
    b.doc.tracks[0].inserts = vec![insert("space")];
    b.doc.tracks[0].props.inactive = true;
    b.doc.audition(&b.path, &mut b.pool)?;
    let before = b.doc.clone();
    assert!(b.doc.set_active(&set([0]), true).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn coalescing_is_refused_when_the_rest_gets_too_much() -> Result<()> {
    let mut b = bench(48_000)?;
    let points = (0..2_500).map(|i| (i * 1_000, if i % 2 == 0 { 0. } else { 4. }, false));
    let zigzag = line(&points.collect::<Vec<_>>());
    b.doc.tracks[0].gain_points = zigzag.clone();
    let lanes = [line(&[(0, 0., false)]), zigzag, line(&[(0, 1., false)])];
    for (n, points) in lanes.into_iter().enumerate() {
        let vca = b.doc.add_vca(&format!("VCA {n}"), 5 + n)?;
        b.doc.tracks[vca].gain_points = points;
        let group = Group::new(n as u8 + 1, "Kit");
        b.doc.put_group(group, &set([0]), Some(vca), false)?;
    }
    b.doc.audition(&b.path, &mut b.pool)?;
    let before = b.doc.clone();
    assert!(b.doc.coalesce_vca(6).is_err());
    assert_eq!(b.doc, before);
    b.doc.coalesce_vca(7)?;
    Ok(())
}
#[test]
fn damaged_strips_and_clips_stay_inactive() -> Result<()> {
    let damage: [fn(&mut Track); 4] = [
        |t| t.gain_points = line(&[(0, 5., false)]),
        |t| t.balance = 2.,
        |t| t.clips[0].frames = 0,
        |t| {
            t.routing.sends.push(Send {
                bus: "Bus".into(),
                gain: 1.,
                gain_points: line(&[(0, 5., false)]),
                ..Default::default()
            });
        },
    ];
    for damage in damage {
        let mut b = bench(48_000)?;
        b.doc.set_active(&set([0]), false)?;
        damage(&mut b.doc.tracks[0]);
        let before = b.doc.clone();
        assert!(b.doc.set_active(&set([0]), true).is_err());
        assert_eq!(b.doc, before);
    }
    Ok(())
}
#[test]
fn an_overloaded_master_goes_with_its_members() -> Result<()> {
    let points = (0..6_400).map(|i| (i * 1_000, if i % 2 == 0 { 0. } else { 4. }, false));
    let zigzag = line(&points.collect::<Vec<_>>());
    for folder in [false, true] {
        let mut b = bench(48_000)?;
        let vca = b.doc.add_vca("VCA", 5)?;
        b.doc
            .put_group(Group::new(1, "Kit"), &set([0]), Some(vca), false)?;
        let mut gone = set([0, vca]);
        if folder {
            let made = b.doc.move_to_new_folder(&gone, "Both", false, false)?;
            gone = set([made]);
        }
        for t in &mut b.doc.tracks {
            if ["Kick", "VCA"].contains(&t.name.as_str()) {
                t.gain_points = zigzag.clone();
            }
        }
        assert!(b.doc.audition(&b.path, &mut b.pool).is_err());
        b.doc.delete_tracks(&gone, true)?;
        assert_eq!(names(&b.doc), ["Snare", "Wide", "Two", "Bus"]);
        b.doc.audition(&b.path, &mut b.pool)?;
    }
    Ok(())
}

#[test]
fn clip_groups_across_tracks_are_copied_whole() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.group_clips(&set([2, 3]), 0..1_000, None)?;
    let starts = |d: &Session| {
        let one = |t: &Track| (t.name.clone(), t.clips.first().map(|c| c.start));
        d.tracks.iter().map(one).collect::<BTreeMap<_, _>>()
    };
    // Nudging one new clip moves exactly the tracks named here.
    let moves = |doc: &Session, from: &str, all: &[&str]| -> Result<()> {
        let mut moved = doc.clone();
        moved.nudge_clips(&Clips::from([(named(doc, from), 0)]), 7)?;
        for (name, start) in starts(doc) {
            let by = if all.contains(&name.as_str()) { 7 } else { 0 };
            assert_eq!(
                starts(&moved)[&name],
                start.map(|s| s + by),
                "{from}: {name}"
            );
        }
        Ok(())
    };
    let mut copied = b.doc.clone();
    let twice = Duplicate {
        copies: 2,
        ..Default::default()
    };
    copied.duplicate_tracks(&set([2, 3]), &twice)?;
    moves(&copied, "Wide", &["Wide", "Two"])?;
    moves(&copied, "Wide.dup1", &["Wide.dup1", "Two.dup1"])?;
    moves(&copied, "Two.dup2", &["Wide.dup2", "Two.dup2"])?;
    let mut split = b.doc.clone();
    split.split_to_mono(&b.path, &mut b.pool, &set([2, 3]))?;
    let all = ["Wide.L", "Wide.R", "Two.L", "Two.R"];
    moves(&split, "Wide.L", &all)?;
    moves(&split, "Two.R", &all)?;
    moves(&split, "Two", &["Wide", "Two"])
}

#[test]
fn colors_stay_with_their_tracks_and_change_no_sound() -> Result<()> {
    let mut b = bench(48_000)?;
    let (plain, sound) = (b.doc.clone(), b.render()?);
    assert!(!serde_json::to_string(&plain)?.contains("color"));
    b.doc.set_color(&set([0, 2]), Some([200, 30, 7]))?;
    assert_eq!(again(&b.doc), b.doc);
    assert_eq!(b.render()?, sound);
    let red = |d: &Session, name: &str| d.tracks[named(d, name)].props.color == Some([200, 30, 7]);
    b.doc
        .duplicate_tracks(&set([0, 1]), &Duplicate::default())?;
    b.doc.move_tracks(&set([0]), 4, None)?;
    assert!(red(&b.doc, "Kick") && red(&b.doc, "Kick.dup1") && red(&b.doc, "Wide"));
    assert!(!red(&b.doc, "Snare") && !red(&b.doc, "Snare.dup1"));
    b.doc
        .split_to_mono(&b.path, &mut b.pool, &set([named(&b.doc, "Wide")]))?;
    assert!(red(&b.doc, "Wide.L") && red(&b.doc, "Wide.R"));
    let mut doc = plain.clone();
    doc.set_color(&set([1]), Some([0; 3]))?;
    doc.set_color(&set([1]), None)?;
    assert_eq!(doc, plain);
    assert!(doc.set_color(&set([99]), None).is_err());
    Ok(())
}
fn typed<const N: usize>(all: [(usize, &str); N]) -> BTreeMap<usize, String> {
    all.into_iter().map(|(i, n)| (i, n.to_owned())).collect()
}
#[test]
fn renamed_tracks_are_still_found_and_sound_the_same() -> Result<()> {
    let mut b = bench(48_000)?;
    b.doc.tracks[0].routing.output = Some("Bus".into());
    b.doc.tracks[1].routing.sends.push(Send {
        bus: "Bus".into(),
        gain: 0.5,
        ..Default::default()
    });
    let mut gate = insert("gate");
    gate.key = Some("Kick".into());
    b.doc.tracks[2].inserts.push(gate);
    b.doc.tracks[0].props.comments = "D112".into();
    let (before, sound) = (b.doc.clone(), b.render()?);
    // Names can trade places.
    b.doc
        .rename_tracks(&typed([(0, "Bus"), (4, " Kick "), (1, "Clap")]))?;
    assert_eq!(names(&b.doc), ["Bus", "Clap", "Wide", "Two", "Kick"]);
    assert_eq!(b.doc.tracks[0].routing.output.as_deref(), Some("Kick"));
    assert_eq!(b.doc.tracks[1].routing.sends[0].bus, "Kick");
    assert_eq!(b.doc.tracks[2].inserts[0].key.as_deref(), Some("Bus"));
    assert_eq!(b.render()?, sound);
    assert_eq!(again(&b.doc), b.doc);
    b.doc
        .rename_tracks(&typed([(0, "Kick"), (4, "Bus"), (1, "Snare")]))?;
    assert_eq!(b.doc, before);
    for wrong in [
        typed([(0, "Snare")]),
        typed([(0, " ")]),
        typed([(4, "master")]),
        typed([(0, "X"), (1, "X")]),
        typed([(9, "X")]),
    ] {
        assert!(b.doc.rename_tracks(&wrong).is_err(), "{wrong:?}");
        assert_eq!(b.doc, before);
    }
    Ok(())
}
#[test]
fn the_sides_of_a_pair_are_renamed_together() -> Result<()> {
    let mut b = bench(48_000)?;
    for (i, side, name) in [(0, 1, "Room · L"), (1, 2, "Room · R")] {
        b.doc.tracks[i].take = Some(Take {
            group: 1,
            lane: 0,
            side,
        });
        b.doc.tracks[i].name = name.into();
    }
    b.doc.rename_tracks(&typed([(1, "Hall")]))?;
    assert_eq!(names(&b.doc)[..2], ["Hall · L", "Hall · R"]);
    b.doc.rename_tracks(&typed([(0, "Äther · L")]))?;
    assert_eq!(names(&b.doc)[..2], ["Äther · L", "Äther · R"]);
    // Typed for both sides, it has to be the same name.
    b.doc.rename_tracks(&typed([(0, "Den"), (1, "Den · R")]))?;
    assert_eq!(names(&b.doc)[..2], ["Den · L", "Den · R"]);
    let two = typed([(0, "Den"), (1, "Attic")]);
    assert!(b.doc.rename_tracks(&two).is_err());
    b.doc.rename_tracks(&typed([(0, "Äther")]))?;
    // In a batch they take one number.
    let mut how = brotools_engine::BatchRename::default();
    how.numbers.on = true;
    how.numbers.between = Some(' ');
    b.doc.batch_rename_tracks(&set([0, 1, 2]), &how)?;
    assert_eq!(names(&b.doc)[..3], ["Äther 1 · L", "Äther 1 · R", "Wide 2"]);
    Ok(())
}
#[test]
fn sorting_keeps_folders_takes_and_the_sound() -> Result<()> {
    use brotools_engine::SortBy;
    let mut b = bench(48_000)?;
    b.doc.duplicate_take(1)?;
    let folder = b
        .doc
        .move_to_new_folder(&set([0, 1]), "Zoo", false, false)?;
    let lane = b
        .doc
        .tracks
        .iter()
        .position(|t| t.take.is_some_and(|t| t.lane == 1));
    assert!(lane.is_some() && folder == 0);
    let (before, sound) = (b.doc.clone(), b.render()?);
    let places = b.doc.sort_tracks(SortBy::Name)?;
    assert_eq!(names(&b.doc)[..3], ["Bus", "Two", "Wide"]);
    let zoo = named(&b.doc, "Zoo");
    assert_eq!((zoo, b.doc.members(zoo).len()), (3, 3));
    assert_eq!(named(&b.doc, "Kick"), 4);
    assert_eq!(named(&b.doc, "Snare"), 5);
    for (was, &now) in places.iter().enumerate() {
        assert_eq!(before.tracks[was], b.doc.tracks[now]);
    }
    close(&b.render()?, &sound, 1e-6);
    b.doc.sort_tracks(SortBy::Type)?;
    assert_eq!(b.doc.tracks[0].kind(), Kind::Folder);
    assert_eq!(b.doc.tracks.last().unwrap().kind(), Kind::Auxiliary);
    let wide = named(&b.doc, "Wide");
    let mut group = Group::new(1, "G");
    (group.edit, group.edit_on) = (false, false);
    b.doc.put_group(group, &set([wide]), None, true)?;
    let was = b.doc.clone();
    b.doc.sort_tracks(SortBy::EditGroup)?;
    assert_eq!(b.doc, was);
    b.doc.sort_tracks(SortBy::MixGroup)?;
    assert_eq!(b.doc.tracks[0].name, "Wide");
    Ok(())
}
