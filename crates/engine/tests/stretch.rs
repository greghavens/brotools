//! Automation of a stretch of time through the public session API.
use brotools_engine::{
    Automation, Frozen, GainPoint, History, Moves, Pan, PanPoint, Result, Send, Session, Take,
    Thin, Track,
};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

const LENGTH: u64 = 20_000;

fn gains(points: &[(u64, f32)]) -> Arc<[GainPoint]> {
    let point = |&(frame, gain): &(u64, f32)| GainPoint {
        frame,
        gain,
        step: false,
    };
    points.iter().map(point).collect()
}
fn pans(points: &[(u64, f32)]) -> Arc<[PanPoint]> {
    let point = |&(frame, left): &(u64, f32)| PanPoint {
        frame,
        left,
        right: None,
        step: false,
    };
    points.iter().map(point).collect()
}
fn middle() -> Option<Pan> {
    Some(Pan {
        left: 0.,
        right: None,
        center: 0.,
    })
}
/// Two panned tracks that send to a bus.
fn session(rate: u32) -> Result<(tempfile::TempDir, PathBuf, Session)> {
    let dir = tempfile::tempdir()?;
    let mut paths = vec![];
    for (n, name) in ["A", "B"].iter().enumerate() {
        let path = dir.path().join(format!("{name}.wav"));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(&path, spec)?;
        for i in 0..LENGTH {
            w.write_sample(((i * (3 + n as u64)) % 101) as f32 / 202.)?;
        }
        w.finalize()?;
        paths.push(path);
    }
    let project = dir.path().join("song.brotools");
    let mut doc = Session::stems(&project, &paths)?;
    doc.tracks.push(Track::auxiliary("Bus".into()));
    for t in &mut doc.tracks[..2] {
        t.pan = middle();
        t.routing.sends = vec![Send {
            bus: "Bus".into(),
            gain: 0.5,
            pan: middle(),
            ..Default::default()
        }];
    }
    let t = &mut doc.tracks[0];
    t.gain_points = gains(&[(0, 0.2), (10_000, 1.), (15_000, 0.5)]);
    t.pan_points = pans(&[(0, -1.), (12_000, 1.)]);
    t.routing.sends[0].gain_points = gains(&[(4_000, 1.), (9_000, 0.)]);
    t.routing.sends[0].pan_points = pans(&[(5_000, 0.5)]);
    Ok((dir, project, doc))
}
fn play(doc: &Session, project: &std::path::Path) -> Result<Vec<[f32; 2]>> {
    let mut p = doc.prepare(project)?;
    let mut out = vec![[0.; 2]; LENGTH as usize];
    p.play();
    out.chunks_mut(500).for_each(|part| p.render(part));
    Ok(out)
}
#[track_caller]
fn alike(a: &[[f32; 2]], b: &[[f32; 2]]) {
    let mut pairs = a.iter().flatten().zip(b.iter().flatten());
    assert!(a.len() == b.len() && pairs.all(|(a, b)| (a - b).abs() < 1e-5));
}

#[test]
fn copied_automation_moves_another_track_the_same_way() -> Result<()> {
    for rate in [44_100, 48_000, 88_200, 96_000, 176_400, 192_000] {
        let (_dir, project, mut doc) = session(rate)?;
        // Both tracks play the same, so only the automation tells them apart.
        doc.tracks[1].clips = doc.tracks[0].clips.clone();
        let mut history = History::default();
        let before = doc.clone();
        let all = doc.copy_automation(0, 3_000..11_000, Moves::All)?;
        assert!(!all.is_empty() && all.frames == 8_000);
        assert!(doc.paste_automation(&[(1, &all)], 3_000..11_000)?);
        history.record(before.clone());
        let text = serde_json::to_vec(&doc)?;
        assert_eq!(serde_json::from_slice::<Session>(&text)?, doc);
        let solo = |i: usize| {
            let mut one = doc.clone();
            one.tracks[1 - i].mute = true;
            play(&one, &project)
        };
        let (a, b) = (solo(0)?, solo(1)?);
        alike(&a[3_000..11_000], &b[3_000..11_000]);
        // The other one is as it was around it, to the bit.
        let mut plain = before.clone();
        plain.tracks[0].mute = true;
        let plain = play(&plain, &project)?;
        assert_eq!(b[..2_999], plain[..2_999]);
        assert_eq!(b[11_000..], plain[11_000..]);
        assert_eq!(doc.tracks[0], before.tracks[0]);
        assert!(history.go(&mut doc, 0) && doc == before);
    }
    Ok(())
}
#[test]
fn only_the_chosen_kind_is_touched() -> Result<()> {
    let (_dir, _, doc) = session(48_000)?;
    let one = BTreeSet::from([0]);
    let parts = |d: &Session| {
        let t = &d.tracks[0];
        let send = &t.routing.sends[0];
        (
            [t.gain_points.clone(), send.gain_points.clone()],
            [t.pan_points.clone(), send.pan_points.clone()],
        )
    };
    let (volume, pan) = parts(&doc);
    let mut next = doc.clone();
    assert!(next.clear_automation(&one, 4_500..11_000, Moves::Pan)?);
    assert!(parts(&next).0 == volume && parts(&next).1[0] != pan[0]);
    let mut next = doc.clone();
    assert!(next.clear_automation(&one, 4_500..11_000, Moves::Volume)?);
    let now = parts(&next);
    assert!(now.1 == pan && now.0[0] != volume[0] && now.0[1] == volume[1]);
    // A lane without points gets none.
    let mut next = doc.clone();
    assert!(!next.clear_automation(&BTreeSet::from([1]), 0..LENGTH, Moves::All)?);
    assert_eq!(next, doc);
    let none = doc.copy_automation(1, 0..LENGTH, Moves::All)?;
    assert!(none.is_empty() && !next.paste_automation(&[(0, &none)], 0..LENGTH)?);
    assert_eq!(next, doc);
    Ok(())
}
#[test]
fn copies_fill_a_range_and_the_last_is_cut() -> Result<()> {
    let (_dir, project, mut doc) = session(48_000)?;
    doc.tracks[1].clips = doc.tracks[0].clips.clone();
    let part = doc.copy_automation(0, 8_000..11_000, Moves::Volume)?;
    assert!(doc.paste_automation(&[(1, &part)], 1_000..8_500)?);
    let points = &doc.tracks[1].gain_points;
    let at = |frame: u64| points.iter().find(|p| p.frame == frame).unwrap().gain;
    assert!((at(1_000) - at(4_000)).abs() < 1e-6 && (at(4_000) - at(7_000)).abs() < 1e-6);
    assert_eq!((at(999), at(8_500)), (1., 1.));
    assert!(points.iter().all(|p| p.frame <= 8_500));
    play(&doc, &project)?;
    assert!(doc.paste_automation(&[(1, &part)], 0..u64::MAX).is_err());
    Ok(())
}
#[test]
fn time_goes_out_and_comes_back_in() -> Result<()> {
    let (_dir, _, mut doc) = session(48_000)?;
    let one = BTreeSet::from([0]);
    let last = |d: &Session| d.tracks[0].gain_points.last().unwrap().frame;
    assert!(doc.open_automation(&one, 11_000, 2_000)?);
    assert_eq!(last(&doc), 17_000);
    assert!(doc.close_automation(&one, 11_000..13_000)?);
    assert_eq!(last(&doc), 15_000);
    assert!(doc.open_automation(&one, 11_000, u64::MAX).is_err());
    assert!(doc.open_automation(&BTreeSet::from([9]), 0, 1).is_err());
    Ok(())
}
#[test]
fn refusals_change_nothing() -> Result<()> {
    let (_dir, _, doc) = session(48_000)?;
    let all = doc.copy_automation(0, 0..9_000, Moves::All)?;
    let mut wide = doc.clone();
    wide.tracks[1].pan = Some(Pan {
        left: -1.,
        right: Some(1.),
        center: 0.,
    });
    let before = wide.clone();
    let error = wide.paste_automation(&[(1, &all)], 0..9_000).unwrap_err();
    assert!(error.to_string().contains("does not fit B"), "{error}");
    assert_eq!(wide, before);
    // Sends to places the track does not know are left out.
    let mut bare = doc.clone();
    bare.tracks[1].routing.sends.clear();
    assert!(bare.paste_automation(&[(1, &all)], 0..9_000)?);
    assert!(bare.tracks[1].routing.sends.is_empty());
    let empty = Automation::default();
    assert!(bare.paste_automation(&[(1, &empty)], 0..9_000).is_err());
    assert!(bare.copy_automation(0, 5..5, Moves::All).is_err());
    Ok(())
}
#[test]
fn both_sides_of_a_pair_move_together() -> Result<()> {
    let (_dir, _, mut doc) = session(48_000)?;
    let new = doc.copy_automation(0, 0..9_000, Moves::Volume)?;
    for (i, side) in [(0, 1), (1, 2)] {
        let t = &mut doc.tracks[i];
        (t.pan, t.pan_points, t.gain_points) = (None, Default::default(), Default::default());
        t.routing.sends.clear();
        t.take = Some(Take {
            group: 1,
            lane: 0,
            side,
        });
    }
    let same = |d: &Session| d.tracks[0].gain_points == d.tracks[1].gain_points;
    assert!(doc.paste_automation(&[(1, &new)], 500..9_500)?);
    assert!(same(&doc) && !doc.tracks[0].gain_points.is_empty());
    let left = BTreeSet::from([0]);
    assert!(doc.clear_automation(&left, 600..700, Moves::All)? && same(&doc));
    assert!(doc.thin_automation(&left, 0..LENGTH, Moves::All, Thin::Most)? && same(&doc));
    Ok(())
}
#[test]
fn frozen_tracks_keep_their_automation_in_use() -> Result<()> {
    let (_dir, _, mut doc) = session(48_000)?;
    doc.tracks[0].frozen = Some(Box::new(Frozen {
        made: 1,
        inserts: 0,
        clips: vec![],
    }));
    let one = BTreeSet::from([0]);
    assert!(doc.clear_automation(&one, 1_000..11_000, Moves::All)?);
    // Time cannot move, as the recording under it stays.
    let before = doc.clone();
    assert!(doc.open_automation(&one, 500, 100).is_err());
    assert!(doc.close_automation(&one, 500..600).is_err());
    assert_eq!(doc, before);
    Ok(())
}
#[test]
fn each_side_and_each_send_keeps_its_own_curve() -> Result<()> {
    let (_dir, _, mut doc) = session(48_000)?;
    for (i, side) in [(0, 1), (1, 2)] {
        doc.tracks[i].take = Some(Take {
            group: 1,
            lane: 0,
            side,
        });
        let mut send = doc.tracks[i].routing.sends[0].clone();
        send.pre_fader = true;
        send.gain_points = gains(&[(0, 0.3), (9_000, 0.6 + i as f32 * 0.1)]);
        doc.tracks[i].routing.sends.push(send);
    }
    doc.tracks[0].pan_points = pans(&[(0, -1.), (9_000, -0.5)]);
    doc.tracks[1].pan_points = pans(&[(0, 1.), (9_000, 0.5)]);
    let range = 0..10_000;
    let rows = [0, 1].map(|i| doc.copy_automation(i, range.clone(), Moves::All));
    let [left, right] = rows.map(|r| r.unwrap());
    let before = doc.clone();
    doc.clear_automation(&BTreeSet::from([0]), range.clone(), Moves::All)?;
    assert_ne!(doc, before);
    doc.paste_automation(&[(0, &left), (1, &right)], range.clone())?;
    for (now, was) in doc.tracks[..2].iter().zip(&before.tracks) {
        assert!(was.pan_points.iter().all(|p| now.pan_points.contains(p)));
        for (now, was) in now.routing.sends.iter().zip(&was.routing.sends) {
            assert!(was.gain_points.iter().all(|p| now.gain_points.contains(p)));
        }
    }
    Ok(())
}
#[test]
fn a_paste_that_could_not_play_is_refused() -> Result<()> {
    let (_dir, _, mut doc) = session(48_000)?;
    let dense = (0..1_000).map(|n| (n, (n % 2) as f32)).collect::<Vec<_>>();
    doc.tracks[0].gain_points = Default::default();
    doc.tracks[0].routing.sends[0].gain_points = gains(&dense);
    // Many points on a send alone.
    let sends = doc.copy_automation(0, 0..1_000, Moves::All)?;
    let before = doc.clone();
    assert!(
        doc.paste_automation(&[(1, &sends)], 0..1_000_000_000)
            .is_err()
    );
    // Few points that make many steps as the session plays.
    doc.minimum_frames = Some(48_000 * 3_600);
    doc.tracks[0].pan_points = pans(&[(0, -1.), (1_000, 1.)]);
    let sweep = doc.copy_automation(0, 0..1_001, Moves::Pan)?;
    let full = doc.clone();
    assert!(
        doc.paste_automation(&[(1, &sweep)], 0..1_001 * 80_000)
            .is_err()
    );
    assert_eq!(doc, full);
    // No time put in is no edit.
    let mut doc = before.clone();
    assert!(!doc.open_automation(&BTreeSet::from([0]), 500, 0)?);
    assert_eq!(doc, before);
    Ok(())
}
#[test]
fn a_cut_in_a_moving_pan_is_not_heard_around_it() -> Result<()> {
    let (_dir, project, doc) = session(48_000)?;
    let moves = [
        (0, -1., 12_000, 1.),
        (0, -0.9999, 100, -0.9849),
        (0, 0.9849, 100, 0.99999),
        (0, -0.99, 9_000, 0.999),
        (0, -1., 100, -0.99),
    ];
    let mut worst = 0f32;
    for center in [0., -0.5, -1.5, -3.0103, -4.5, -6.] {
        for (a, from, b, to) in moves {
            let mut doc = doc.clone();
            doc.tracks[1].mute = true;
            doc.tracks[0].gain_points = Default::default();
            doc.tracks[0].routing.sends.clear();
            doc.tracks[0].pan.as_mut().unwrap().center = center;
            doc.tracks[0].pan_points = pans(&[(a, from), (b, to)]);
            let old = play(&doc, &project)?;
            let at = b / 2 + 1;
            let still = doc.copy_automation(0, at..at + 1, Moves::Pan)?;
            doc.paste_automation(&[(0, &still)], at..at + 20)?;
            let new = play(&doc, &project)?;
            let outside = |n: usize| n < at as usize || n >= at as usize + 20;
            for n in (0..old.len()).filter(|n| outside(*n)) {
                // The level that a full-scale signal would differ by.
                let sound = ((n * 3) % 101) as f32 / 202.;
                if sound > 0.1 {
                    let far = |ch: usize| (old[n][ch] - new[n][ch]).abs() / sound;
                    worst = worst.max(far(0)).max(far(1));
                }
            }
        }
    }
    assert!(worst < 5e-4, "{worst}");
    Ok(())
}
#[test]
fn many_short_pans_beside_the_edge_still_play() -> Result<()> {
    let (_dir, project, mut doc) = session(48_000)?;
    let place = |n: u64| (n * 1_000, if n.is_multiple_of(2) { 0.9999 } else { 0.9849 });
    doc.tracks[0].pan.as_mut().unwrap().center = -0.5;
    doc.tracks[0].pan_points = pans(&(0..140_000).map(place).collect::<Vec<_>>());
    doc.minimum_frames = Some(140_000_000);
    doc.prepare(&project)?;
    Ok(())
}
