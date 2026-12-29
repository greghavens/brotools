use super::*;
use crate::{MediaPool, PanPoint, Send, Vca};

fn point(frame: u64, gain: f32) -> GainPoint {
    GainPoint {
        frame,
        gain,
        step: false,
    }
}
fn track(gain: f32, points: &[(u64, f32)]) -> Track {
    let mut track = Track::blank("Vox");
    track.gain = gain;
    track.gain_points = points.iter().map(|p| point(p.0, p.1)).collect();
    track
}
fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4 + b.abs() * 0.0061
}
#[test]
fn a_ride_changes_nothing_outside_and_returns_to_the_curve() -> Result<()> {
    for gain in [0.5, 1.] {
        let old = track(gain, &[(0, 0.2), (1_000, 0.8), (3_000, 0.4), (9_000, 1.)]);
        let mut new = old.clone();
        let ride = (0..=100).map(|n| (2_000 + n * 10, 0.3 + n as f32 * 0.001));
        let ride = ride.collect::<Vec<_>>();
        new.write_volume(&ride, 500)?;
        for frame in (0..2_000).chain(3_500..10_000).step_by(7) {
            assert!(
                (new.level_at(frame) - old.level_at(frame)).abs() < 1e-6,
                "{frame}"
            );
        }
        for (frame, level) in &ride {
            assert!(close(new.level_at(*frame), *level), "{frame}");
        }
        // Half way back.
        let half = (0.4 + old.level_at(3_500)) / 2.;
        assert!(close(new.level_at(3_250), half));
        // One line was enough for all of it, and one more point where the
        // fader was not picked up right where it was.
        let picked = usize::from(old.level_at(2_000) != 0.3);
        assert_eq!(new.gain_points.len(), 6 + picked);
        assert_eq!(new.gain, gain);
    }
    Ok(())
}
#[test]
fn a_ride_on_a_plain_fader_leaves_the_fader_around_it() -> Result<()> {
    let mut new = track(0.25, &[]);
    new.write_volume(&[(100, 2.), (200, 2.)], 1)?;
    let at = [0, 50, 99, 100, 150, 200, 201, 9_000].map(|n| new.level_at(n));
    assert_eq!(at, [0.25, 0.25, 0.25, 2., 2., 2., 0.25, 0.25]);
    Ok(())
}
#[test]
fn loud_rides_fit_a_quiet_fader() -> Result<()> {
    // The points alone cannot lift this fader far enough.
    for gain in [0., 0.01] {
        let old = track(gain, &[(0, 4.), (1_000, 1.)]);
        let mut new = old.clone();
        new.write_volume(&[(2_000, 3.9), (2_100, 3.9)], 100)?;
        for (frame, level) in [(0, 4. * gain), (1_500, gain), (2_050, 3.9), (2_300, gain)] {
            assert!((new.level_at(frame) - level).abs() < 1e-5, "{gain} {frame}");
        }
    }
    // Neither can hold what both make together without the other.
    let mut new = track(4., &[(0, 4.), (1_000, 0.5)]);
    new.write_volume(&[(2_000, 0.1)], 1)?;
    assert!(new.gain_points.iter().all(|p| p.gain <= MAX_GAIN));
    assert!((new.level_at(0) - 16.).abs() < 1e-4 && (new.level_at(1_500) - 2.).abs() < 1e-5);
    Ok(())
}
#[test]
fn held_steps_stay_steps() -> Result<()> {
    let mut old = track(1., &[(0, 0.5), (4_000, 1.), (8_000, 0.25)]);
    let points = old
        .gain_points
        .iter()
        .map(|p| GainPoint { step: true, ..*p });
    old.gain_points = points.collect();
    let mut new = old.clone();
    new.write_volume(&[(1_000, 0.9), (2_000, 0.9)], 100)?;
    for frame in (0..1_000).chain(2_100..9_000) {
        assert_eq!(new.level_at(frame), old.level_at(frame), "{frame}");
    }
    Ok(())
}
#[test]
fn what_makes_no_sense_is_refused() {
    let old = track(1., &[]);
    for ride in [
        vec![(5, 1.), (5, 1.)],
        vec![(5, 1.), (4, 1.)],
        vec![(5, -1.)],
        vec![(5, 4.5)],
        vec![(5, f32::NAN)],
        vec![(u64::MAX, 1.)],
    ] {
        let mut new = old.clone();
        assert!(new.write_volume(&ride, 1).is_err(), "{ride:?}");
        assert_eq!(new, old);
    }
    let mut new = old.clone();
    new.write_volume(&[], 1).unwrap();
    assert_eq!(new, old);
}
#[test]
fn thinning_keeps_every_move_close() {
    let mut level = 0.5f32;
    let ride = (0..5_000u64).map(|n| {
        level = (level + ((n * 7_919 % 13) as f32 - 6.) * 0.0005).clamp(0., 2.);
        (n * 800, level)
    });
    let ride = ride.collect::<Vec<_>>();
    let thin = thin(&ride);
    assert!(thin.len() < ride.len() && thin.last() == ride.last());
    let points = thin.iter().map(|p| point(p.0, p.1)).collect::<Vec<_>>();
    for (frame, level) in &ride {
        assert!(
            close(Curve::new(&points, *frame).sample(), *level),
            "{frame}"
        );
    }
    let still = [(0, 0.7), (10, 0.7), (20, 0.7), (30, 0.)];
    assert_eq!(super::thin(&still), [(0, 0.7), (20, 0.7), (30, 0.)]);
}

fn session(tracks: Vec<Track>) -> Session {
    let text = r#"{"version":1,"sample_rate":48000,"tracks":[]}"#;
    let mut doc = serde_json::from_str::<Session>(text).unwrap();
    doc.tracks = tracks;
    doc
}
#[test]
fn automation_that_is_off_rests_where_it_was_and_comes_back() -> Result<()> {
    let mut vox = track(0.5, &[(0, 0.), (1_000, 1.)]);
    let pan = |left| Pan {
        left,
        right: None,
        center: -3.,
    };
    vox.pan = Some(pan(0.));
    let place = |frame, left| PanPoint {
        frame,
        left,
        right: None,
        step: false,
    };
    vox.pan_points = vec![place(0, -1.), place(1_000, 1.)].into();
    vox.routing.sends = vec![Send {
        bus: "Verb".into(),
        gain: 2.,
        gain_points: vec![point(0, 0.5)].into(),
        ..Default::default()
    }];
    let mut doc = session(vec![vox.clone(), Track::auxiliary("Verb".into())]);
    doc.set_automation(0, AutomationMode::Off, 500)?;
    doc.check_strips()?;
    let heard = doc.heard()?.into_owned();
    let now = &heard.tracks[0];
    assert_eq!((now.gain, now.pan), (0.25, Some(pan(0.))));
    assert_eq!(now.routing.sends[0].gain, 1.);
    assert!(now.gain_points.is_empty() && now.pan_points.is_empty());
    assert!(now.routing.sends[0].gain_points.is_empty());
    // The controls can be moved meanwhile, and the automation keeps its shape.
    doc.turn(0, crate::Control::Volume, 0.9, false)?;
    doc.turn(0, crate::Control::Left, 0.5, false)?;
    doc.turn(0, crate::Control::SendLevel(0), 0.3, false)?;
    let heard = doc.heard()?.into_owned();
    let now = &heard.tracks[0];
    assert_eq!((now.gain, now.pan), (0.9, Some(pan(0.5))));
    assert_eq!((now.routing.sends[0].gain, doc.fader(0)), (0.3, 0.9));
    // A saved session knows both.
    let text = serde_json::to_string(&doc)?;
    assert_eq!(serde_json::from_str::<Session>(&text)?, doc);
    doc.set_automation(0, AutomationMode::Read, 0)?;
    assert_eq!(doc.tracks[0], vox);
    Ok(())
}
#[test]
fn a_fader_without_automation_stays_where_it_was_moved_while_off() -> Result<()> {
    let mut doc = session(vec![track(0.5, &[])]);
    doc.set_automation(0, AutomationMode::Off, 0)?;
    doc.turn(0, crate::Control::Volume, 0.7, false)?;
    doc.set_automation(0, AutomationMode::Touch, 0)?;
    assert_eq!((doc.tracks[0].gain, doc.fader(0)), (0.7, 0.7));
    Ok(())
}
#[test]
fn a_mode_goes_to_the_whole_group() -> Result<()> {
    let mut doc = session(vec![track(1., &[]), track(1., &[]), track(1., &[])]);
    doc.grouping.groups.push(crate::Group::new(1, "Band"));
    for track in &mut doc.tracks[..2] {
        track.props.groups.insert(1);
    }
    doc.set_automation(0, AutomationMode::Latch, 0)?;
    let modes = doc.tracks.iter().map(|t| t.props.automation.mode);
    let latch = AutomationMode::Latch;
    assert_eq!(
        modes.collect::<Vec<_>>(),
        [latch, latch, AutomationMode::Read]
    );
    Ok(())
}
#[test]
fn a_vca_master_with_automation_off_holds_its_members() -> Result<()> {
    let mut master = track(1., &[(0, 0.5), (1_000, 0.)]);
    master.props.vca = Some(Vca { group: Some(1) });
    let mut member = track(0.8, &[]);
    member.props.groups.insert(1);
    let mut doc = session(vec![master, member]);
    doc.grouping.groups.push(crate::Group::new(1, "Band"));
    assert!(!doc.heard()?.tracks[1].gain_points.is_empty());
    let own = |i: usize| doc.tracks[i].level_at(500);
    assert!((doc.fader_with(1, own) - 0.2).abs() < 1e-6);
    assert_eq!(doc.led_by(&BTreeSet::from([0])), BTreeSet::from([0, 1]));
    assert_eq!(doc.led_by(&BTreeSet::from([1])), BTreeSet::from([1]));
    doc.set_automation(0, AutomationMode::Off, 500)?;
    let heard = doc.heard()?;
    assert!(heard.tracks[1].gain_points.is_empty());
    assert!((heard.tracks[1].gain - 0.2).abs() < 1e-6);
    Ok(())
}

/// A constant signal of one, so that the output is the level.
fn steady(tracks: usize) -> (tempfile::TempDir, std::path::PathBuf, Session) {
    let dir = tempfile::tempdir().unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(dir.path().join("one.wav"), spec).unwrap();
    (0..48_000).for_each(|_| wav.write_sample(1f32).unwrap());
    wav.finalize().unwrap();
    let path = dir.path().join("Song.brotools");
    let one = Session::stems(&path, &[dir.path().join("one.wav")]).unwrap();
    let doc = session(vec![one.tracks[0].clone(); tracks]);
    (dir, path, doc)
}
#[test]
fn a_held_fader_takes_over_from_the_curve_without_a_jump() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    for (gain, balance) in [(1., 0.), (0.5, 0.), (1., 0.5)] {
        doc.tracks[0].gain = gain;
        doc.tracks[0].balance = balance;
        doc.tracks[0].gain_points = vec![point(0, 0.2), point(48_000, 0.2)].into();
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        player.enable_monitoring();
        let mixer = player.mixer();
        player.play();
        let mut last = None;
        let mut block = |player: &mut crate::Player, want: f32, n: usize| {
            let mut out = vec![[0.; 2]; n];
            player.render(&mut out);
            for x in &out {
                let step = (x[1] - last.unwrap_or(x[1])).abs();
                assert!(step < 0.01, "jumps by {step}");
                last = Some(x[1]);
            }
            let end = out[n - 1];
            assert!((end[1] - want).abs() < 1e-6, "{} instead of {want}", end[1]);
            assert!((end[0] - want * (1. - balance)).abs() < 1e-6);
        };
        let start = 0.2 * gain;
        mixer.hold(0, start, false);
        block(&mut player, start, 512);
        // Taking hold of it changes nothing.
        mixer.hold(0, start, true);
        block(&mut player, start, 512);
        mixer.hold(0, 0.9, true);
        block(&mut player, 0.9, 512);
        block(&mut player, 0.9, 512);
        mixer.hold(0, 0.9, false);
        block(&mut player, start, 512);
        // A mute is still a mute.
        doc.tracks[0].mute = true;
        mixer.hold(0, 0.9, true);
        mixer.set(0, &doc.tracks[0]);
        doc.tracks[0].mute = false;
        let mut out = vec![[0.; 2]; 1_024];
        player.render(&mut out);
        assert_eq!(out[1_023], [0.; 2]);
    }
    Ok(())
}
#[test]
fn a_held_fader_reaches_the_sends_behind_it() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    let mut bus = Track::auxiliary("Verb".into());
    bus.gain = 1.;
    doc.tracks.push(bus);
    doc.tracks[0].gain_points = vec![point(0, 0.2)].into();
    doc.tracks[0].routing.output = Some("Verb".into());
    for pre_fader in [false, true] {
        doc.tracks[0].routing.sends = vec![Send {
            bus: "Verb".into(),
            gain: 1.,
            pre_fader,
            ..Default::default()
        }];
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        player.mixer().hold(0, 0.6, true);
        player.play();
        let mut out = vec![[0.; 2]; 256];
        player.render(&mut out);
        let want = if pre_fader { 1.6 } else { 1.2 };
        assert!((out[255][0] - want).abs() < 1e-5, "{}", out[255][0]);
    }
    Ok(())
}
#[test]
fn a_written_ride_plays_as_it_was_moved() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    let ride = (0..200).map(|n| (4_000 + n * 100, 0.2 + n as f32 * 0.004));
    let ride = ride.collect::<Vec<_>>();
    doc.tracks[0].write_volume(&ride, 2_000)?;
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.play();
    let mut out = vec![[0.; 2]; 40_000];
    player.render(&mut out);
    for (frame, level) in ride {
        assert!(close(out[frame as usize][0], level), "{frame}");
    }
    assert_eq!((out[3_999], out[30_000]), ([1.; 2], [1.; 2]));
    Ok(())
}
#[test]
fn resting_controls_follow_the_pan_depth() -> Result<()> {
    let mut vox = track(1., &[(0, 0.5)]);
    let pan = |center| {
        Some(Pan {
            left: 0.,
            right: None,
            center,
        })
    };
    vox.pan = pan(-3.);
    vox.routing.sends = vec![Send {
        bus: "Verb".into(),
        pan: pan(-3.),
        ..Default::default()
    }];
    let mut doc = session(vec![vox, Track::auxiliary("Verb".into())]);
    doc.pan_depth = crate::PanDepth::ALL
        .into_iter()
        .find(|d| d.decibels() == -3.)
        .ok_or("no such depth")?;
    doc.set_automation(0, AutomationMode::Off, 0)?;
    let other = crate::PanDepth::ALL
        .into_iter()
        .find(|d| d.decibels() != -3.)
        .ok_or("no other depth")?;
    doc.set_pan_depth(other);
    let heard = doc.heard()?;
    let wanted = pan(other.decibels());
    assert_eq!(heard.tracks[0].pan, wanted);
    assert_eq!(heard.tracks[0].routing.sends[0].pan, wanted);
    Ok(())
}
#[test]
fn copies_and_mono_halves_of_a_track_that_is_off_sound_like_it() -> Result<()> {
    let (dir, path, mut doc) = steady(1);
    doc.tracks[0].gain = 0.8;
    doc.tracks[0].gain_points = vec![point(0, 0.5), point(1_000, 1.)].into();
    doc.set_automation(0, AutomationMode::Off, 0)?;
    doc.tracks[0].set_level(0.3);
    for automation in [true, false] {
        let mut next = doc.clone();
        let what = crate::Duplicate {
            automation,
            ..Default::default()
        };
        let made = next.duplicate_tracks(&[0].into(), &what)?;
        for i in made {
            assert_eq!(next.fader(i), 0.3, "{automation}");
            assert_eq!(next.tracks[i].gain_points.is_empty(), !automation);
        }
        next.check_strips()?;
    }
    // Both sides are heard at that level, not at the one of the curve.
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let two = dir.path().join("two.wav");
    let mut wav = hound::WavWriter::create(&two, spec)?;
    (0..4_800).try_for_each(|_| wav.write_sample(1f32))?;
    wav.finalize()?;
    let clips = Session::stems(&path, &[two])?.tracks[0].clips.clone();
    doc.tracks[0].clips = clips;
    let halves = doc.split_to_mono(&path, &mut crate::MediaPool::default(), &[0].into())?;
    for i in halves {
        assert_eq!(doc.fader(i), 0.3);
    }
    doc.check_strips()?;
    Ok(())
}
