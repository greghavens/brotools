//! Mutes that move while a session plays.
use brotools_engine::plugins::Insert;
use brotools_engine::timecode::Timecode;
use brotools_engine::{
    Along, AutomationMode, Bounce, Clip, Commit, CommitSource, Depth, Duplicate, GainPoint, Group,
    MediaPool, Moves, MutePoint, Reserved, Result, Send, Session, Take, Track, Watch,
};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

const LONG: u64 = 10_000;

fn mutes(points: &[(u64, bool)]) -> Arc<[MutePoint]> {
    let point = |&(frame, mute)| MutePoint { frame, mute };
    points.iter().map(point).collect()
}
struct Bench {
    dir: tempfile::TempDir,
    doc: Session,
}
/// Two tracks with a steady level of a half and a quarter, and a bus.
fn bench() -> Result<Bench> {
    let dir = tempfile::tempdir()?;
    let mut doc: Session = serde_json::from_str(
        r#"{"version":1,"sample_rate":48000,"minimum_frames":10000,"tracks":[]}"#,
    )?;
    for (name, level) in [("A", 0.5f32), ("B", 0.25)] {
        let media = PathBuf::from(format!("{name}.wav"));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(dir.path().join(&media), spec)?;
        for _ in 0..LONG {
            writer.write_sample(level)?;
        }
        writer.finalize()?;
        let mut track = Track::auxiliary(name.into());
        track.routing.auxiliary = false;
        track.clips = vec![Clip {
            muted: false,
            sha256: None,
            media,
            right: None,
            start: 0,
            offset: 0,
            frames: LONG,
            gain: 1.,
            fades: None,
            props: Default::default(),
        }];
        doc.tracks.push(track);
    }
    doc.tracks.push(Track::auxiliary("Bus".into()));
    Ok(Bench { dir, doc })
}
impl Bench {
    fn play(&self, doc: &Session) -> Result<Vec<f32>> {
        let path = self.dir.path().join("song.brotools");
        let mut player = doc.audition(&path, &mut MediaPool::default())?;
        let mut out = vec![[0.; 2]; LONG as usize];
        player.play();
        for part in out.chunks_mut(97) {
            player.render(part);
        }
        assert!(out.iter().all(|f| f[0] == f[1]));
        Ok(out.into_iter().map(|f| f[0]).collect())
    }
    fn heard(&self) -> Result<Vec<f32>> {
        self.play(&self.doc)
    }
}
#[track_caller]
fn same(a: &[f32], b: &[f32]) {
    for (n, (a, b)) in a.iter().zip(b).enumerate() {
        assert!((a - b).abs() < 1e-6, "frame {n}: {a} {b}");
    }
}
#[track_caller]
fn at(heard: &[f32], wanted: &[(usize, f32)]) {
    for &(n, level) in wanted {
        assert!((heard[n] - level).abs() < 1e-6, "frame {n}: {}", heard[n]);
    }
}
fn send(pre_fader: bool, gain: f32) -> Send {
    Send {
        bus: "Bus".into(),
        gain,
        pre_fader,
        ..Default::default()
    }
}

#[test]
fn a_mute_that_moves_takes_the_place_of_the_button() -> Result<()> {
    let mut b = bench()?;
    b.doc.tracks.remove(1);
    b.doc.tracks[0].mute = true;
    b.doc.tracks[0].mute_points = mutes(&[(1_000, false), (3_000, true), (6_000, false)]);
    let heard = b.heard()?;
    // Open ahead of the first point, and it does not click.
    at(
        &heard,
        &[
            (0, 0.5),
            (3_000, 0.5),
            (3_240, 0.),
            (6_000, 0.),
            (6_240, 0.5),
        ],
    );
    let steps = heard.windows(2).map(|w| (w[1] - w[0]).abs());
    assert!(steps.fold(0., f32::max) < 0.5 / 200.);
    // It goes with the moves of the fader.
    let line = [(0, 1.), (LONG, 0.)].map(|(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    });
    b.doc.tracks[0].gain_points = line.to_vec().into();
    let faded = b.heard()?;
    for (n, (f, h)) in faded.iter().zip(&heard).enumerate() {
        assert!((f - h * (1. - n as f32 / LONG as f32)).abs() < 1e-4, "{n}");
    }
    // Two changes closer together than the fade still end where they should.
    b.doc.tracks[0].gain_points = Default::default();
    b.doc.tracks[0].mute_points = mutes(&[(0, false), (500, true), (501, false), (502, true)]);
    at(
        &b.heard()?,
        &[(499, 0.5), (501, 0.), (502, 0.5), (742, 0.), (9_999, 0.)],
    );
    Ok(())
}
#[test]
fn only_sends_behind_the_fader_follow_the_track() -> Result<()> {
    let mut b = bench()?;
    b.doc.tracks.remove(1);
    b.doc.tracks[0].mute_points = mutes(&[(0, false), (3_000, true)]);
    b.doc.tracks[0].routing.sends = vec![send(true, 0.5)];
    at(&b.heard()?, &[(2_000, 0.75), (5_000, 0.25)]);
    b.doc.tracks[0].routing.sends[0].pre_fader = false;
    at(&b.heard()?, &[(2_000, 0.75), (5_000, 0.)]);
    // A send has moves of its own, in place of its button.
    let own = &mut b.doc.tracks[0];
    own.mute_points = Default::default();
    own.routing.sends[0].mute = true;
    own.routing.sends[0].mute_points = mutes(&[(0, true), (3_000, false)]);
    for pre_fader in [false, true] {
        b.doc.tracks[0].routing.sends[0].pre_fader = pre_fader;
        at(&b.heard()?, &[(2_000, 0.5), (5_000, 0.75)]);
    }
    Ok(())
}
#[test]
fn with_automation_off_the_button_counts() -> Result<()> {
    let mut b = bench()?;
    b.doc.tracks.remove(1);
    let own = &mut b.doc.tracks[0];
    own.mute_points = mutes(&[(0, false), (3_000, true)]);
    own.routing.sends = vec![send(true, 0.5)];
    own.routing.sends[0].mute_points = mutes(&[(0, true), (3_000, false)]);
    let read = b.heard()?;
    let own = &b.doc.tracks[0];
    assert!(own.is_switched() && !own.mute_at(2_999) && own.mute_at(3_000));
    for (frame, level) in [(1_000, 0.5), (4_000, 0.25)] {
        let mut doc = b.doc.clone();
        // It stays as it is at that moment.
        doc.set_automation(0, AutomationMode::Off, frame)?;
        at(&b.play(&doc)?, &[(1_000, level), (5_000, level)]);
        doc.set_automation(0, AutomationMode::Read, frame)?;
        same(&b.play(&doc)?, &read);
    }
    Ok(())
}
#[test]
fn masters_and_folders_pass_their_moves_on() -> Result<()> {
    let mut b = bench()?;
    let vca = b.doc.add_vca("VCA", 3)?;
    let kit = Group::new(1, "Kit");
    b.doc
        .put_group(kit, &BTreeSet::from([0, 1]), Some(vca), false)?;
    b.doc.tracks[vca].mute_points = mutes(&[(0, false), (2_000, true), (6_000, false)]);
    b.doc.tracks[0].mute_points = mutes(&[(0, false), (4_000, true), (8_000, false)]);
    let led = b.heard()?;
    let wanted = [
        (1_000, 0.75),
        (3_000, 0.),
        (5_000, 0.),
        (7_000, 0.25),
        (9_000, 0.75),
    ];
    at(&led, &wanted);
    // It is not muted all the time, so the button of a track still says so.
    assert!(!b.doc.is_muted(0));

    // Whoever leaves the master keeps what it did.
    let led_doc = b.doc.clone();
    for way in 0..4 {
        let mut doc = led_doc.clone();
        match way {
            0 => doc.coalesce_vca(vca)?,
            1 => doc.delete_tracks(&BTreeSet::from([vca]), false)?,
            2 => doc.delete_groups(&BTreeSet::from([1]), true)?,
            _ => doc.assign_vca(vca, None, true)?,
        }
        assert!(doc.tracks[1].is_switched(), "{way}");
        same(&b.play(&doc)?, &led);
    }
    // A master that is simply muted wins over all moves, and stays so.
    let mut doc = led_doc.clone();
    doc.tracks[vca].mute_points = Default::default();
    doc.tracks[vca].mute = true;
    assert!(b.play(&doc)?.iter().all(|s| *s == 0.));
    // A track cannot have both, so nothing is thrown away, also not what is off.
    for mode in [AutomationMode::Read, AutomationMode::Off] {
        doc.set_automation(0, mode, 0)?;
        let before = doc.clone();
        assert!(doc.coalesce_vca(vca).is_err());
        assert_eq!(doc, before);
    }
    doc.set_automation(0, AutomationMode::Read, 0)?;
    doc.tracks[0].mute_points = Default::default();
    doc.coalesce_vca(vca)?;
    assert!(b.play(&doc)?.iter().all(|s| *s == 0.));
    // The same for a track that is muted by hand and mutes that move.
    let mut doc = led_doc.clone();
    doc.set_mute(1, true)?;
    let before = doc.clone();
    assert!(doc.coalesce_vca(vca).is_err());
    assert_eq!(doc, before);
    // A track without automation cannot follow, so that is refused.
    let mut doc = led_doc.clone();
    doc.set_automation(1, AutomationMode::Off, 0)?;
    let before = doc.clone();
    assert!(doc.coalesce_vca(vca).is_err());
    assert_eq!(doc, before);

    // The same moves on a folder.
    let mut b = bench()?;
    let folder = b
        .doc
        .move_to_new_folder(&BTreeSet::from([0, 1]), "Folder", false, false)?;
    b.doc.tracks[folder].mute_points = mutes(&[(0, false), (2_000, true)]);
    at(&b.heard()?, &[(1_000, 0.75), (5_000, 0.)]);
    Ok(())
}
#[test]
fn copies_keep_what_their_master_did() -> Result<()> {
    let mut b = bench()?;
    let vca = b.doc.add_vca("VCA", 3)?;
    let kit = Group::new(1, "Kit");
    b.doc
        .put_group(kit, &BTreeSet::from([0, 1]), Some(vca), false)?;
    b.doc.tracks[vca].mute_points = mutes(&[(0, false), (2_000, true)]);
    let what = Duplicate {
        groups: false,
        ..Default::default()
    };
    let mut doc = b.doc.clone();
    let new = doc.duplicate_tracks(&BTreeSet::from([0]), &what)?;
    let new = *new.iter().next().ok_or("no copy")?;
    assert_eq!(doc.tracks[new].mute_points, b.doc.tracks[vca].mute_points);
    let without = Duplicate {
        automation: false,
        ..what
    };
    b.doc.tracks[0].mute_points = mutes(&[(0, true)]);
    let new = b.doc.duplicate_tracks(&BTreeSet::from([0]), &without)?;
    let new = *new.iter().next().ok_or("no copy")?;
    assert!(b.doc.tracks[new].mute_points.is_empty());
    Ok(())
}
#[test]
fn a_take_that_is_not_chosen_stays_silent() -> Result<()> {
    let mut b = bench()?;
    for (i, lane) in [(0, 0), (1, 1)] {
        b.doc.tracks[i].take = Some(Take {
            group: 1,
            lane,
            side: 0,
        });
        b.doc.tracks[i].mute_points = mutes(&[(0, false), (3_000, true)]);
        b.doc.tracks[i].routing.sends = vec![send(true, 1.)];
    }
    b.doc.select_take(0)?;
    // The strip that the live mixer gets says so too.
    let strips = b.doc.heard()?;
    assert!(!strips.tracks[0].mute && strips.tracks[1].mute);
    assert!(strips.tracks[1].gain_points.is_empty());
    at(&b.heard()?, &[(1_000, 1.), (5_000, 0.5)]);
    b.doc.select_take(1)?;
    at(&b.heard()?, &[(1_000, 0.5), (5_000, 0.25)]);
    Ok(())
}
#[test]
fn committed_tracks_sound_the_same() -> Result<()> {
    for (volume, groups) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut b = bench()?;
        let vca = b.doc.add_vca("VCA", 3)?;
        let kit = Group::new(1, "Kit");
        b.doc
            .put_group(kit, &BTreeSet::from([0, 1]), Some(vca), false)?;
        b.doc.tracks[vca].mute_points = mutes(&[(0, false), (6_000, true)]);
        b.doc.tracks[0].mute_points = mutes(&[(0, false), (2_000, true), (4_000, false)]);
        let before = b.heard()?;
        at(
            &before,
            &[(1_000, 0.75), (3_000, 0.25), (5_000, 0.75), (8_000, 0.)],
        );
        let options = Commit {
            tracks: BTreeSet::from([0]),
            up_to: None,
            range: None,
            consolidate: false,
            volume,
            pan: false,
            sends: true,
            groups,
            after_last: false,
            source: CommitSource::Mute,
        };
        let path = b.dir.path().join("song.brotools");
        let mut pool = MediaPool::default();
        let (reserved, watch) = (Reserved::default(), Watch::default());
        b.doc
            .commit_tracks(&path, &mut pool, &options, &reserved, &watch)?;
        let after = b.heard()?;
        for (n, (x, y)) in before.iter().zip(&after).enumerate() {
            assert!((x - y).abs() < 1e-5, "{volume} {groups} frame {n}: {x} {y}");
        }
    }
    Ok(())
}
#[test]
fn time_edits_move_mutes_with_everything_else() -> Result<()> {
    let mut b = bench()?;
    let all = [(0, false), (2_000, true), (4_000, false)];
    b.doc.tracks[0].mute_points = mutes(&all);
    b.doc.tracks[0].routing.sends = vec![send(true, 1.)];
    b.doc.tracks[0].routing.sends[0].mute_points = mutes(&all);
    let one = BTreeSet::from([0]);
    let muted = |doc: &Session, frames: [u64; 4]| {
        let own = &doc.tracks[0];
        let send = &own.routing.sends[0];
        assert_eq!(
            frames.map(|n| own.mute_at(n)),
            frames.map(|n| send.mute_at(n))
        );
        frames.map(|n| own.mute_at(n))
    };
    let mut doc = b.doc.clone();
    assert!(doc.open_automation(&one, 1_000, 500)?);
    assert_eq!(
        muted(&doc, [2_499, 2_500, 4_499, 4_500]),
        [false, true, true, false]
    );
    let mut doc = b.doc.clone();
    assert!(doc.close_automation(&one, 1_000..1_500)?);
    assert_eq!(
        muted(&doc, [1_499, 1_500, 3_499, 3_500]),
        [false, true, true, false]
    );
    let mut doc = b.doc.clone();
    let piece = doc.copy_automation(0, 1_500..2_500, Moves::All)?;
    assert!(!piece.is_empty());
    assert!(doc.paste_automation(&[(0, &piece)], 7_000..8_000)?);
    assert_eq!(
        muted(&doc, [7_000, 7_499, 7_500, 7_999]),
        [false, false, true, true]
    );
    assert_eq!(
        muted(&doc, [2_000, 3_999, 4_000, 8_001]),
        [true, true, false, false]
    );
    // Edits of the volume alone leave mutes as they are.
    let mut doc = b.doc.clone();
    doc.clear_automation(&one, 0..LONG, Moves::Volume)?;
    assert_eq!(doc, b.doc);
    assert!(doc.clear_automation(&one, 0..LONG, Moves::All)?);
    assert_eq!(muted(&doc, [0, 2_500, 5_000, 9_000]), [false; 4]);
    Ok(())
}
#[test]
fn moves_are_kept_in_order_and_only_written_when_there_are_any() -> Result<()> {
    let mut b = bench()?;
    b.doc.tracks[0].routing.sends = vec![send(true, 1.)];
    assert!(!serde_json::to_string(&b.doc)?.contains("mute_points"));
    b.doc.tracks[0].mute_points = mutes(&[(0, false), (10, true)]);
    b.doc.tracks[0].routing.sends[0].mute_points = mutes(&[(5, true)]);
    let again: Session = serde_json::from_str(&serde_json::to_string(&b.doc)?)?;
    assert_eq!(again, b.doc);
    for wrong in [[(10, false), (10, true)], [(10, false), (9, true)]] {
        let mut doc = b.doc.clone();
        doc.tracks[0].mute_points = mutes(&wrong);
        assert!(b.play(&doc).is_err());
        let mut doc = b.doc.clone();
        doc.tracks[0].routing.sends[0].mute_points = mutes(&wrong);
        assert!(b.play(&doc).is_err());
    }
    Ok(())
}
#[test]
fn a_start_that_moves_takes_mutes_along() -> Result<()> {
    let mut b = bench()?;
    // A volume at the same places shows where they belong.
    let line = [(0, 1.), (4_000, 0.5), (9_000, 1.)].map(|(frame, gain)| GainPoint {
        frame,
        gain,
        step: true,
    });
    let own = &mut b.doc.tracks[0];
    own.gain_points = line.to_vec().into();
    own.mute_points = mutes(&[(0, false), (4_000, true), (9_000, false)]);
    own.routing.sends = vec![send(true, 1.)];
    own.routing.sends[0].mute_points = own.mute_points.clone();
    b.doc.timecode.start = 500;
    let follow = |doc: &Session| {
        let own = &doc.tracks[0];
        let at = |points: &[MutePoint]| points.iter().map(|p| p.frame).collect::<Vec<_>>();
        let volume = own.gain_points.iter().map(|p| p.frame).collect::<Vec<_>>();
        assert_eq!(at(&own.mute_points), volume);
        assert_eq!(at(&own.routing.sends[0].mute_points), volume);
        volume[1]
    };
    let mut doc = b.doc.clone();
    let to = Timecode {
        start: 400,
        ..doc.timecode
    };
    let by = doc.set_timecode(to, true)?;
    assert!(by > 0);
    assert_eq!(follow(&doc), 4_000 + by);
    let mut doc = b.doc.clone();
    doc.move_song_start(3_000, Along::Bars { samples: true }, None)?;
    assert_eq!(follow(&doc), 7_000);
    // Going back would drop these, whether they are of the track or a send.
    let own = &mut doc.tracks[0];
    own.gain_points = Default::default();
    own.clips.clear();
    own.mute_points = mutes(&[(0, false), (1_000, true)]);
    own.routing.sends[0].mute_points = Default::default();
    for of_send in [false, true] {
        if of_send {
            let own = &mut doc.tracks[0];
            own.routing.sends[0].mute_points = std::mem::take(&mut own.mute_points);
        }
        doc.tracks[1].clips.clear();
        let back = Along::Bars { samples: true };
        let refused = doc.clone().move_song_start(0, back, None);
        let text = refused.err().ok_or("went back over a mute")?.to_string();
        assert!(text.contains("automation"), "{text}");
    }
    Ok(())
}

/// Two takes on one lane each, of which the main one is chosen.
fn takes() -> Result<Bench> {
    let mut b = bench()?;
    for (i, lane) in [(0, 0), (1, 1)] {
        let (group, side) = (1, 0);
        b.doc.tracks[i].take = Some(Take { group, lane, side });
    }
    b.doc.select_take(0)?;
    Ok(b)
}
fn commit(b: &mut Bench, i: usize, volume: bool, source: CommitSource) -> Result<usize> {
    let options = Commit {
        tracks: BTreeSet::from([i]),
        up_to: None,
        range: None,
        consolidate: false,
        volume,
        pan: false,
        sends: true,
        groups: true,
        after_last: false,
        source,
    };
    let path = b.dir.path().join("song.brotools");
    let mut pool = MediaPool::default();
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let made = b
        .doc
        .commit_tracks(&path, &mut pool, &options, &reserved, &watch)?;
    Ok(*made.tracks.iter().next().ok_or("no track")?)
}
#[test]
fn switching_automation_off_does_not_choose_a_take() -> Result<()> {
    let mut b = takes()?;
    b.doc.tracks[1].mute_points = mutes(&[(0, false), (9_000, true)]);
    b.doc.tracks[1].routing.sends = vec![send(true, 1.)];
    let before = b.heard()?;
    for mode in [AutomationMode::Off, AutomationMode::Read] {
        b.doc.set_automation(1, mode, 0)?;
        assert_eq!(b.doc.chosen()[..2], [true, false]);
        same(&b.heard()?, &before);
    }
    // One that is chosen and muted right there stays the choice.
    b.doc.select_take(1)?;
    b.doc.set_automation(1, AutomationMode::Off, 9_500)?;
    assert!(b.doc.tracks[1].mute);
    assert_eq!(b.doc.chosen()[..2], [false, true]);
    Ok(())
}
#[test]
fn a_take_that_is_not_chosen_stays_silent_when_committed() -> Result<()> {
    for volume in [false, true] {
        let mut b = takes()?;
        b.doc.tracks[1].mute_points = mutes(&[(0, false), (9_000, true)]);
        let before = b.heard()?;
        commit(&mut b, 1, volume, CommitSource::Keep)?;
        same(&b.heard()?, &before);
    }
    Ok(())
}
#[test]
fn a_committed_source_keeps_its_moves() -> Result<()> {
    let mut b = bench()?;
    let moves = mutes(&[(0, false), (2_000, true), (4_000, false)]);
    b.doc.tracks[0].mute_points = moves.clone();
    let before = b.heard()?;
    commit(&mut b, 0, true, CommitSource::Mute)?;
    same(&b.heard()?, &before);
    assert!(b.doc.is_muted(0));
    assert_eq!(b.doc.tracks[0].mute_points, moves);
    b.doc.set_automation(0, AutomationMode::Read, 0)?;
    assert!(!b.doc.is_muted(0) && b.doc.tracks[0].is_switched());
    Ok(())
}
#[test]
fn a_take_that_is_not_chosen_keeps_what_its_master_did() -> Result<()> {
    let mut b = takes()?;
    let vca = b.doc.add_vca("VCA", 3)?;
    let kit = Group::new(1, "Kit");
    b.doc
        .put_group(kit, &BTreeSet::from([0, 1]), Some(vca), false)?;
    b.doc.tracks[vca].mute_points = mutes(&[(0, false), (5_000, true)]);
    b.doc.coalesce_vca(vca)?;
    at(&b.heard()?, &[(1_000, 0.5), (8_000, 0.)]);
    b.doc.select_take(1)?;
    at(&b.heard()?, &[(1_000, 0.25), (8_000, 0.)]);
    Ok(())
}
#[test]
fn a_bounced_track_has_the_mutes_that_move() -> Result<()> {
    let mut b = bench()?;
    let vca = b.doc.add_vca("VCA", 3)?;
    let kit = Group::new(1, "Kit");
    b.doc
        .put_group(kit, &BTreeSet::from([0]), Some(vca), false)?;
    let moves = mutes(&[(0, false), (4_000, true), (6_000, false)]);
    let gap = [(1_000, 0.5), (5_000, 0.), (9_000, 0.5)];
    let full = [(1_000, 0.5), (5_000, 0.5), (9_000, 0.5)];
    // The track itself, its master, a button, and without the volume.
    for (n, (on, button, volume, wanted)) in [
        (0, false, true, gap),
        (vca, false, true, gap),
        (vca, true, true, gap),
        (0, false, false, full),
    ]
    .into_iter()
    .enumerate()
    {
        let mut doc = b.doc.clone();
        doc.tracks[on].mute_points = moves.clone();
        // A mute by hand does not empty the file.
        doc.tracks[0].mute = button;
        let options = Bounce {
            tracks: BTreeSet::from([0]),
            range: None,
            volume,
            pan: false,
            name: format!("Out {n}"),
            folder: b.dir.path().join("out"),
            format: Default::default(),
            depth: Depth::Float,
            flac: false,
        };
        let path = b.dir.path().join("song.brotools");
        let mut pool = MediaPool::default();
        let (reserved, watch) = (Reserved::default(), Watch::default());
        let files = doc.bounce_tracks(&path, &mut pool, &options, &reserved, &watch)?;
        let file = hound::WavReader::open(&files[0])?;
        let step = usize::from(file.spec().channels);
        let all = file.into_samples::<f32>().step_by(step);
        at(&all.collect::<std::result::Result<Vec<_>, _>>()?, &wanted);
    }
    Ok(())
}
#[test]
fn a_bounced_track_has_the_moves_of_all_its_masters() -> Result<()> {
    let mut b = bench()?;
    let outer = b.doc.add_vca("Outer", 3)?;
    let inner = b.doc.add_vca("Inner", 4)?;
    let whole = Group::new(1, "Whole");
    b.doc
        .put_group(whole, &BTreeSet::from([inner]), Some(outer), false)?;
    let kit = Group::new(2, "Kit");
    b.doc
        .put_group(kit, &BTreeSet::from([0]), Some(inner), false)?;
    b.doc.tracks[inner].mute_points = mutes(&[(0, false), (4_000, true), (6_000, false)]);
    b.doc.tracks[outer].mute = true;
    let gap = [(1_000, 0.5), (5_000, 0.), (9_000, 0.5)];
    // The button above does not empty the file, and hides no moves either.
    let mut last = vec![];
    for (n, mode) in [AutomationMode::Read, AutomationMode::Off]
        .iter()
        .enumerate()
    {
        b.doc.set_automation(0, *mode, 0)?;
        let options = Bounce {
            tracks: BTreeSet::from([0]),
            range: None,
            volume: true,
            pan: false,
            name: format!("Masters {n}"),
            folder: b.dir.path().join("out"),
            format: Default::default(),
            depth: Depth::Float,
            flac: false,
        };
        let path = b.dir.path().join("song.brotools");
        let mut pool = MediaPool::default();
        let (reserved, watch) = (Reserved::default(), Watch::default());
        let files = b
            .doc
            .bounce_tracks(&path, &mut pool, &options, &reserved, &watch)?;
        let file = hound::WavReader::open(&files[0])?;
        let step = usize::from(file.spec().channels);
        let all = file.into_samples::<f32>().step_by(step);
        last = all.collect::<std::result::Result<Vec<_>, _>>()?;
        at(&last, &gap);
    }
    assert_eq!(last.len(), LONG as usize);
    Ok(())
}
#[test]
fn a_committed_source_never_stops_a_send_that_goes_on() -> Result<()> {
    let mut b = bench()?;
    b.doc.tracks[0].mute_points = mutes(&[(0, false), (9_000, true)]);
    let mut early = send(true, 1.);
    early.mute_points = mutes(&[(0, false), (5_000, true)]);
    b.doc.tracks[0].routing.sends = vec![early];
    let before = b.doc.clone();
    let failed = commit(&mut b, 0, true, CommitSource::Mute).unwrap_err();
    assert!(failed.to_string().contains("pre-fader send"), "{failed}");
    assert_eq!(b.doc, before);
    // Refused ahead of the render, so there is no file either.
    assert!(!b.dir.path().join("Rendered Files").exists());
    // Another choice, or a send that stands still, is fine.
    let sound = b.heard()?;
    commit(&mut b, 0, false, CommitSource::Inactive)?;
    same(&b.heard()?, &sound);
    b.doc = before;
    b.doc.tracks[0].routing.sends[0].mute_points = Default::default();
    let sound = b.heard()?;
    commit(&mut b, 0, true, CommitSource::Mute)?;
    same(&b.heard()?, &sound);
    Ok(())
}
#[test]
fn inputs_are_heard_by_keys_whatever_the_moves_say() -> Result<()> {
    let mut b = bench()?;
    let mut comp = Insert::new("comp");
    comp.key = Some("A".into());
    b.doc.tracks[1].inserts = vec![comp];
    b.doc.tracks[0].mute_points = mutes(&[(0, true)]);
    assert!(!b.doc.heard()?.tracks[0].key_gate().is_empty());
    let (live, _) = b.doc.stripped(&BTreeSet::from([0, 1]));
    assert!(live.tracks[0].key_gate().is_empty() && !live.tracks[0].mute);
    Ok(())
}
#[test]
fn inputs_follow_the_buttons_and_not_the_moves() -> Result<()> {
    let mut b = bench()?;
    b.doc.tracks[0].mute = true;
    b.doc.tracks[0].mute_points = mutes(&[(0, true), (5_000, false)]);
    let mut out = send(true, 0.5);
    (out.mute, out.mute_points) = (true, mutes(&[(0, true), (5_000, false)]));
    let open = Send {
        mute: false,
        ..out.clone()
    };
    b.doc.tracks[1].routing.sends = vec![out, open];
    let (strips, _) = b.doc.stripped(&BTreeSet::from([0, 1]));
    assert!(strips.tracks[0].mute && !strips.tracks[1].mute);
    let sends = &strips.tracks[1].routing.sends;
    assert!(sends[0].mute && !sends[1].mute);
    assert_eq!((sends[1].gain, sends[1].gain_points.len()), (0.5, 0));
    // The levels that the window sends to them later are the same ones.
    let heard = b.doc.heard()?;
    let live = b.doc.live(1, &heard.tracks[1]);
    assert!(live.routing.sends[0].mute && !live.routing.sends[1].mute);
    assert!(b.doc.live(0, &heard.tracks[0]).mute);
    // So does the button of a master.
    let vca = b.doc.add_vca("VCA", 3)?;
    let kit = Group::new(1, "Kit");
    b.doc
        .put_group(kit, &BTreeSet::from([1]), Some(vca), false)?;
    b.doc.tracks[vca].mute = true;
    b.doc.tracks[vca].mute_points = mutes(&[(0, false), (5_000, true)]);
    assert!(b.doc.stripped(&BTreeSet::from([1])).0.tracks[1].mute);
    Ok(())
}
#[test]
fn moves_out_of_order_are_refused_wherever_they_are_heard() -> Result<()> {
    let wrong = mutes(&[(0, false), (20, true), (10, false)]);
    for on_send in [false, true] {
        let mut b = bench()?;
        b.doc.tracks[0].routing.sends = vec![send(true, 1.)];
        match on_send {
            true => b.doc.tracks[0].routing.sends[0].mute_points = wrong.clone(),
            false => b.doc.tracks[0].mute_points = wrong.clone(),
        }
        assert!(b.doc.heard().is_err(), "{on_send}");
        b.doc.stripped(&BTreeSet::from([0]));
    }
    Ok(())
}
#[test]
fn key_inputs_follow_the_moves_but_not_the_fader() -> Result<()> {
    let mut b = bench()?;
    let mut comp: Insert = serde_json::from_str(r#"{"plugin":"comp"}"#)?;
    for (name, value) in [
        ("threshold", -30.),
        ("ratio", 100.),
        ("attack", 0.1),
        ("release", 5.),
    ] {
        comp.params.insert(name.into(), value);
    }
    comp.key = Some("A".into());
    b.doc.tracks[1].inserts = vec![comp];
    // What is listened to is not heard itself.
    b.doc.tracks[0].gain = 0.;
    let pressed = b.heard()?;
    assert!(pressed[9_000] < 0.05, "{}", pressed[9_000]);
    b.doc.tracks[0].mute_points = mutes(&[(0, false), (4_000, true)]);
    let let_go = b.heard()?;
    same(&let_go[..3_900], &pressed[..3_900]);
    assert!(let_go[9_000] > 0.2, "{}", let_go[9_000]);
    // Behind a plug-in that looks ahead, the mute is as late as the audio.
    let gate = r#"{"plugin":"gate","params":{"look_ahead":1.0,"threshold":-80.0}}"#;
    let path = b.dir.path().join("song.brotools");
    let moves = std::mem::take(&mut b.doc.tracks[0].mute_points);
    b.doc.tracks[0].inserts = vec![serde_json::from_str(gate)?];
    let late = b.doc.prepare(&path)?.latency();
    assert!(late > 0);
    let pressed = b.heard()?;
    b.doc.tracks[0].mute_points = moves;
    let to = 4_000 + late - 2;
    assert_eq!(b.heard()?[..to], pressed[..to]);
    b.doc.tracks[0].inserts.clear();
    // Closed from the start is the same as its button.
    b.doc.tracks[0].mute_points = mutes(&[(0, true)]);
    let closed = b.heard()?;
    b.doc.tracks[0].mute_points = Default::default();
    b.doc.tracks[0].mute = true;
    same(&closed, &b.heard()?);
    Ok(())
}
