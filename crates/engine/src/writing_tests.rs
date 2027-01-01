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
fn moves(levels: &[(u64, f32)]) -> Ride {
    let mut ride = Ride::default();
    levels.iter().for_each(|l| ride.note(l.0, l.1));
    ride
}
impl Track {
    fn write_volume(&mut self, ride: &[(u64, f32)], back: u64) -> Result<()> {
        (self.gain, self.gain_points) = write(&self.volume(), &moves(ride), back)?;
        Ok(())
    }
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
fn the_way_back_keeps_what_the_automation_does() -> Result<()> {
    let steps = [
        (0, 0.5),
        (2_000, 0.9),
        (2_050, 0.2),
        (2_500, 0.6),
        (4_000, 1.),
    ];
    for step in [false, true] {
        let mut old = track(1., &steps);
        let points = old.gain_points.iter().map(|p| GainPoint { step, ..*p });
        old.gain_points = points.collect();
        // Put where it is already, it changes nothing at all.
        let mut new = old.clone();
        let level = old.level_at(1_500);
        new.write_volume(&[(1_500, level)], 1_000)?;
        for frame in 1_500..4_500 {
            let (is, was) = (new.level_at(frame), old.level_at(frame));
            assert!((is - was).abs() < 1e-5, "{step} {frame}: {is} {was}");
        }
        // Elsewhere, only the difference fades.
        let mut new = old.clone();
        new.write_volume(&[(1_500, level + 0.4)], 1_000)?;
        for frame in 1_500..4_500 {
            let left = 1. - (frame.min(2_500) - 1_500) as f32 / 1_000.;
            let want = old.level_at(frame) + 0.4 * left;
            let is = new.level_at(frame);
            assert!((is - want).abs() < 1e-3, "{step} {frame}: {is} {want}");
        }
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
        vec![(5, -1.)],
        vec![(5, f32::INFINITY)],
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
    let thin = moves(&ride).lines();
    assert!(thin.len() < ride.len() && thin.last() == ride.last());
    let points = thin.iter().map(|p| point(p.0, p.1)).collect::<Vec<_>>();
    for (frame, level) in &ride {
        assert!(
            close(Curve::new(&points, *frame).sample(), *level),
            "{frame}"
        );
    }
    let still = [(0, 0.7), (10, 0.7), (20, 0.7), (30, 0.)];
    assert_eq!(moves(&still).lines(), [(0, 0.7), (20, 0.7), (30, 0.)]);
}
#[test]
fn the_last_level_of_a_frame_counts() {
    // It was set several times, also at a corner and at the very start.
    let ride = [
        (0, 0.9),
        (0, 0.5),
        (10, 0.5),
        (20, 0.1),
        (20, 0.5),
        (30, 0.7),
    ];
    let mut all = moves(&ride);
    let plain = moves(&[(0, 0.5), (10, 0.5), (20, 0.5), (30, 0.7)]);
    assert_eq!(all.lines(), plain.lines());
    assert_eq!(all.lines(), [(0, 0.5), (20, 0.5), (30, 0.7)]);
    // Only the level that replaced another one makes a corner.
    let bent = [(0, 0.5), (10, 0.5), (20, 0.5), (20, 0.9), (30, 0.5)];
    let corners = [(0, 0.5), (10, 0.5), (20, 0.9), (30, 0.5)];
    assert_eq!(moves(&bent).lines(), corners);
    // The past stays as it is.
    all.note(25, 0.6);
    assert_eq!(all.lines().last(), Some(&(30, 0.6)));
    all.restart();
    all.note(40, 0.6);
    assert_eq!(all.lines(), [(30, 0.6), (40, 0.6)]);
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
fn suspended_lanes_rest_independently_and_retain_their_points() -> Result<()> {
    use crate::{
        Axis, Surround,
        plugins::{BYPASS, Insert},
    };
    let mut vox = track(0.5, &[(0, 0.5)]);
    vox.pan = Some(pan(0., Some(0.)));
    vox.pan_points = places(&[(0, -1., Some(1.), false)]);
    vox.mute_points = vec![MutePoint {
        frame: 0,
        mute: true,
    }]
    .into();
    let mut send = Send {
        bus: "Verb".into(),
        gain: 0.75,
        gain_points: vec![point(0, 0.5)].into(),
        ..Default::default()
    };
    let mut room = Surround::default();
    room.set_line(Axis::Center, vec![point(0, 0.25)].into());
    room.set_line(Axis::Lfe, vec![point(0, 0.75)].into());
    send.surround = Some(Box::new(room));
    vox.routing.sends.push(send);
    let mut insert = Insert::new("limiter");
    insert
        .moves
        .insert(BYPASS.into(), vec![point(0, 1.)].into());
    vox.inserts.push(insert);
    let original = vox.clone();
    let state = &mut vox.props.automation.suspended;
    state.left = true;
    state.mute = true;
    let send = &mut vox.routing.sends[0];
    send.suspended.volume = true;
    send.surround
        .as_mut()
        .unwrap()
        .suspended
        .insert(Axis::Center);
    vox.inserts[0].suspended.insert(BYPASS.into());
    let doc = session(vec![vox.clone(), Track::auxiliary("Verb".into())]);
    let loaded = serde_json::from_str::<Session>(&serde_json::to_string(&doc)?)?;
    assert_eq!(loaded, doc);
    let heard = loaded.heard()?;
    let now = &heard.tracks[0];
    assert_eq!(now.level_at(0), 0.25);
    assert!(!now.mute_at(0));
    assert_eq!(now.place_at(0), Some(pan(0., Some(1.))));
    assert_eq!(now.place_at(0), vox.place_at(0));
    let send = &now.routing.sends[0];
    assert_eq!(send.level_at(0), 0.75);
    let room = send.surround.as_ref().unwrap().now(0);
    assert_eq!((room.center, room.lfe), (1., 0.75));
    assert!(!now.inserts[0].at(0).bypass);
    assert!(now.inserts[0].moves[BYPASS].is_empty());
    assert!(original.inserts[0].at(0).bypass);
    vox.resume_lanes();
    assert_eq!(original, vox);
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
fn separate_trim_matches_merged_playback_and_rejects_lossy_commits() -> Result<()> {
    let mut doc = led(0.5, 0.8);
    let raw: Points = vec![point(0, 0.25), point(1000, 1.)].into();
    let trim: Points = vec![point(0, 1.5), point(1000, 0.25)].into();
    let master = &mut doc.tracks[0];
    master.gain_points = raw.clone();
    master.set_trim_points(trim.clone());
    let before = doc.heard()?.into_owned();
    let mut merged = doc.clone();
    merged.tracks[0].coalesce_trim()?;
    assert!(!merged.tracks[0].has_trim());
    let after = merged.heard()?;
    for at in [0, 1, 127, 500, 983, 1000, 1010] {
        let combined = doc.tracks[0].level_at(at);
        assert!((combined - after.tracks[0].level_at(at)).abs() < 0.00002);
        assert!((combined * 0.8 - before.tracks[1].level_at(at)).abs() < 0.00002);
        assert!((combined * 0.8 - after.tracks[1].level_at(at)).abs() < 0.00002);
    }
    doc.tracks[0].props.automation.suspended.volume = true;
    assert!(doc.heard()?.tracks[1].gain_points.is_empty());
    assert_eq!(doc.tracks[0].gain_points, raw);
    assert_eq!(doc.tracks[0].trim_points(), &trim);
    let mut vox = track(1., &[]);
    vox.set_trim_points(trim);
    vox.routing.sends.push(Send {
        bus: "Verb".into(),
        gain: 4.,
        gain_points: vec![point(0, 4.)].into(),
        trim_points: vec![point(0, 2.)].into(),
        ..Default::default()
    });
    let before = vox.clone();
    assert!(vox.coalesce_trim().is_err());
    assert_eq!(before, vox);
    vox.routing.sends[0].trim_points = vec![point(10, 1.), point(0, 1.)].into();
    assert!(vox.coalesce_trim().is_err());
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

#[test]
fn a_fader_and_its_points_can_be_louder_than_either() -> Result<()> {
    let mut vox = track(2., &[(0, 3.)]);
    vox.routing.sends = vec![Send {
        bus: "Verb".into(),
        gain: 4.,
        gain_points: vec![point(0, 4.)].into(),
        ..Default::default()
    }];
    let mut doc = session(vec![vox, Track::auxiliary("Verb".into())]);
    // A ride that starts there keeps all of it.
    let mut ridden = doc.tracks[0].clone();
    ridden.write_volume(&[(1_000, 6.), (2_000, 15.)], 100)?;
    for (frame, level) in [(0, 6.), (1_000, 6.), (2_000, 15.), (2_100, 6.)] {
        assert!(close(ridden.level_at(frame), level), "{frame}");
    }
    assert!(ridden.gain_points.iter().all(|p| p.gain <= MAX_GAIN));
    doc.set_automation(0, AutomationMode::Off, 0)?;
    doc.check_strips()?;
    let heard = doc.heard()?;
    let (now, send) = (&heard.tracks[0], &heard.tracks[0].routing.sends[0]);
    // A send control goes up to 4, and a point makes up for the rest.
    assert_eq!(
        (now.gain, send.gain, send.gain_points[0].gain),
        (6., 4., 4.)
    );
    Ok(())
}
#[test]
fn a_loud_plain_fader_can_be_written() -> Result<()> {
    let mut new = track(12., &[]);
    new.write_volume(&[(100, 0.5), (200, 9.)], 1)?;
    for (frame, level) in [(0, 12.), (100, 0.5), (200, 9.), (300, 12.)] {
        assert!(close(new.level_at(frame), level), "{frame}");
    }
    assert!(new.gain_points.iter().all(|p| p.gain <= MAX_GAIN));
    Ok(())
}
#[test]
fn a_mode_and_its_resting_controls_belong_together() -> Result<()> {
    let mut doc = session(vec![track(0.5, &[(0, 0.5)])]);
    doc.set_automation(0, AutomationMode::Off, 0)?;
    let mut plain = doc.tracks[0].clone();
    plain.rest();
    let left = &plain.props.automation;
    assert_eq!((left.mode, left.still), (AutomationMode::Read, None));
    doc.check_strips()?;
    doc.tracks[0].props.automation.still = None;
    assert!(doc.check_strips().is_err());
    Ok(())
}
/// A VCA master over one member, each with these levels.
fn led(master: f32, member: f32) -> Session {
    let mut vca = track(master, &[]);
    vca.name = "VCA".into();
    vca.props.vca = Some(Vca { group: Some(1) });
    let mut vox = track(member, &[]);
    vox.props.groups.insert(1);
    let mut doc = session(vec![vca, vox]);
    doc.grouping.groups.push(crate::Group::new(1, "Band"));
    doc
}
#[test]
fn coalescing_sounds_the_same_with_automation_off() -> Result<()> {
    for off in [vec![0], vec![1], vec![0, 1]] {
        let mut doc = led(0.5, 0.8);
        for &i in &off {
            doc.tracks[i].set_mode(AutomationMode::Off, 0);
        }
        doc.coalesce_vca(0)?;
        doc.check_strips()?;
        assert!((doc.fader(1) - 0.4).abs() < 1e-6, "{off:?}");
        assert!((doc.heard()?.tracks[1].gain - 0.4).abs() < 1e-6);
        assert_eq!((doc.fader(0), doc.tracks[0].gain), (1., 1.));
        // The automation comes back at the same level.
        for i in off {
            doc.tracks[i].set_mode(AutomationMode::Read, 0);
        }
        assert!((doc.fader(1) - 0.4).abs() < 1e-6);
    }
    Ok(())
}
#[test]
fn a_track_that_is_off_takes_no_moves_over() -> Result<()> {
    let mut doc = led(1., 0.8);
    doc.tracks[0].gain_points = vec![point(0, 0.5), point(1_000, 1.)].into();
    doc.tracks[1].set_mode(AutomationMode::Off, 0);
    let kept = doc.clone();
    let told = doc.coalesce_vca(0).unwrap_err().to_string();
    assert!(told.contains("Vox") && told.contains("VCA"), "{told}");
    assert_eq!(doc, kept);
    doc.tracks[1].set_mode(AutomationMode::Read, 0);
    doc.coalesce_vca(0)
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
/// The levels and curves that `doc` now has, as the window hands them on.
fn hand_on(player: &mut crate::Player, doc: &Session) -> Result<()> {
    let heard = doc.heard()?;
    for (i, track) in heard.tracks.iter().enumerate() {
        assert!(player.mixer().set(i, track));
    }
    let curves = heard.tracks.iter().map(|t| t.gain_points.clone());
    player.look();
    player.accept();
    assert!(player.turn_over(&mut crate::Curves::new(curves.collect())));
    Ok(())
}
#[test]
fn a_fader_changes_over_from_one_curve_to_another_without_a_jump() -> Result<()> {
    let (_dir, path, mut doc) = steady(2);
    doc.tracks[1].mute = true;
    for (gain, balance, late, bare) in [
        (1., 0., 0, false),
        (0.5, 0., 0, false),
        (1., 0.5, 0, false),
        (0.5, 0., 1, false),
        (0.5, 0., 1, true),
        (0.5, 0., 0, true),
    ] {
        doc.tracks[0].gain = gain;
        doc.tracks[0].balance = balance;
        doc.tracks[0].gain_points = vec![point(0, 0.2), point(48_000, 0.2)].into();
        // Bypassed, it only delays.
        let mut limiter = crate::plugins::Insert::new("limiter");
        limiter.bypass = true;
        doc.tracks[0].inserts = vec![limiter; late];
        let written = doc.tracks[0].clone();
        if bare {
            // The first curve comes while it plays.
            doc.tracks[0].stand(0.2 * gain);
        }
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        assert_eq!(player.latency() > 0, late > 0);
        player.lead();
        player.expect_curves()?;
        player.play();
        let mut last = None;
        let mut block = |player: &mut crate::Player, want: Option<f32>, n: usize| {
            let mut out = vec![[0.; 2]; n];
            player.render(&mut out);
            let before = last;
            for x in out.iter().skip(if last.is_none() { 1_000 } else { 0 }) {
                let step = (x[1] - last.unwrap_or(x[1])).abs();
                assert!(step < 0.01, "jumps by {step}");
                // It does not even dip where both sides are at one level.
                let flat = before.zip(want).is_some_and(|(a, b)| (a - b).abs() < 1e-4);
                assert!(!flat || (x[1] - before.unwrap_or(x[1])).abs() < 1e-3);
                last = Some(x[1]);
            }
            if let Some(want) = want {
                let end = out[n - 1];
                assert!((end[1] - want).abs() < 1e-4, "{} not {want}", end[1]);
                assert!((end[0] - want * (1. - balance)).abs() < 1e-4);
            }
        };
        let start = 0.2 * gain;
        block(&mut player, Some(start), 4_096);
        // Held: the fader stands at its level, which moves by itself.
        doc.tracks[0].stand(start);
        hand_on(&mut player, &doc)?;
        block(&mut player, Some(start), 2_048);
        doc.tracks[0].gain = 0.9;
        player.mixer().set(0, &doc.tracks[0]);
        player.look();
        player.accept();
        block(&mut player, Some(0.9), 2_048);
        // A curve where there was none, with audio on its way.
        doc.tracks[0] = written;
        hand_on(&mut player, &doc)?;
        block(&mut player, Some(start), 2_048);
        // A mute is still a mute.
        doc.tracks[0].mute = true;
        doc.tracks[0].stand(0.9);
        hand_on(&mut player, &doc)?;
        block(&mut player, Some(0.), 2_048);
        doc.tracks[0].mute = false;
    }
    Ok(())
}
#[test]
fn sends_wait_for_the_faders_they_were_set_with() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    doc.tracks.push(Track::auxiliary("Bus".into()));
    doc.tracks.push(Track::auxiliary("None".into()));
    doc.tracks[2].gain = 0.;
    doc.tracks[0].routing.output = Some("None".into());
    doc.tracks[0].routing.sends = vec![Send {
        bus: "Bus".into(),
        gain: 1.,
        ..Default::default()
    }];
    let mut player = doc.prepare(&path)?;
    player.lead();
    player.play();
    let mut out = [[0.; 2]; 600];
    player.render(&mut out);
    let full = out[599][0];
    assert!(full > 0.);
    doc.tracks[0].routing.sends[0].gain = 0.5;
    assert!(player.mixer().set(0, &doc.tracks[0]));
    // Neither set nor read is enough.
    player.render(&mut out);
    assert_eq!(out[599][0], full);
    player.look();
    player.render(&mut out);
    assert_eq!(out[599][0], full);
    player.accept();
    player.render(&mut out);
    assert!((out[599][0] - full / 2.).abs() < 1e-6);
    Ok(())
}
#[test]
fn a_held_level_above_the_control_gives_way_to_a_new_one() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    doc.tracks.push(Track::auxiliary("Bus".into()));
    doc.tracks[0].gain = 0.;
    doc.tracks[0].routing.sends = vec![Send {
        bus: "Bus".into(),
        gain: 1.,
        pre_fader: true,
        ..Default::default()
    }];
    let play = |player: &mut crate::Player| {
        let mut out = [[0.; 2]; 600];
        player.render(&mut out);
        out[599][0]
    };
    let mut player = doc.prepare(&path)?;
    player.enable_monitoring();
    player.play();
    let unity = play(&mut player);
    let send = &mut doc.tracks[0].routing.sends[0];
    send.gain = 3.;
    send.gain_points = vec![GainPoint {
        frame: 0,
        gain: 2.,
        step: false,
    }]
    .into();
    doc.tracks[0].set_mode(AutomationMode::Off, 0);
    let heard = doc.heard()?.into_owned();
    let mut player = heard.prepare(&path)?;
    player.enable_monitoring();
    player.play();
    assert!((play(&mut player) - 6. * unity).abs() < 1e-5);
    let still = doc.tracks[0].routing.sends[0].still.as_mut().unwrap();
    still.gain = 1.;
    assert!(player.mixer().set(0, &doc.heard()?.tracks[0]));
    assert!((play(&mut player) - unity).abs() < 1e-6);
    // An input sounds the same.
    let live = heard.stripped(&[0].into()).0;
    assert!((live.tracks[0].routing.sends[0].start() - 6.).abs() < 1e-6);
    Ok(())
}
#[test]
fn no_strip_waits_for_the_fade_of_another() -> Result<()> {
    let (_dir, path, mut doc) = steady(3);
    // The first one looks ahead, the others do not.
    let mut limiter = crate::plugins::Insert::new("limiter");
    limiter.bypass = true;
    doc.tracks[0].inserts = vec![limiter];
    let mut bus = Track::auxiliary("Late".into());
    bus.gain = 0.;
    doc.tracks.push(bus);
    for track in &mut doc.tracks[1..3] {
        track.routing.output = Some("Late".into());
        track.gain_points = vec![point(0, 0.5)].into();
    }
    doc.tracks[0].gain_points = vec![point(0, 0.5)].into();
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    let late = player.latency();
    assert!(late > 0);
    player.lead();
    player.expect_curves()?;
    player.play();
    let mut out = vec![[0.; 2]; 4_096];
    player.render(&mut out);
    let curves = |levels: [f32; 3]| {
        let line = |level| vec![point(0, level)].into();
        let mut all = levels.map(line).to_vec();
        all.push(vec![].into());
        crate::Curves::new(all)
    };
    assert!(player.turn_over(&mut curves([0.2, 0.2, 0.2])));
    // Longer than the fade alone, but not until the late one is through.
    player.render(&mut out[..240]);
    let mut next = curves([0.8, 0.8, 0.8]);
    doc.tracks[0].gain = 0.5;
    doc.tracks[1].gain = 0.5;
    for (i, track) in doc.tracks[..2].iter().enumerate() {
        assert!(player.mixer().set(i, track));
    }
    player.look();
    assert!(!player.turn_over(&mut next));
    // All of them wait for the last one.
    for i in 0..3 {
        assert_eq!(player.curves[i][0].gain, 0.2);
        assert_eq!(next.own.curves[i][0].gain, 0.8);
    }
    player.render(&mut out[..late + 240]);
    assert!(player.turn_over(&mut next));
    player.accept();
    assert!((0..3).all(|i| player.curves[i][0].gain == 0.8));
    let seen = player.seen.as_ref().unwrap();
    assert_eq!([0, 1].map(|i| seen.now[i][1][1]), [0.5, 0.5]);
    Ok(())
}
/// A pan from this point on, all the way.
fn pinned(left: f32) -> Vec<PanPoint> {
    vec![PanPoint {
        frame: 0,
        left,
        right: None,
        step: false,
    }]
}
#[test]
fn a_pan_changes_over_to_a_hand_and_back_without_a_jump() -> Result<()> {
    for (delayed, led, looped) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (false, true, true),
        (true, true, true),
    ] {
        let name = format!("{delayed} {led} {looped}");
        let (_dir, path, mut doc) = steady(1);
        if delayed {
            let mut limiter = crate::plugins::Insert::new("limiter");
            limiter.bypass = true;
            doc.tracks[0].inserts = vec![limiter];
        }
        doc.tracks[0].pan = Some(Pan {
            left: 1.,
            right: None,
            center: 0.,
        });
        doc.tracks[0].pan_points = pinned(-1.).into();
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        let late = player.latency();
        assert_eq!(late > 0, delayed);
        match led {
            true => player.lead(),
            false => player.enable_monitoring(),
        }
        player.expect_curves()?;
        if looped {
            player.set_loop(Some(0..100))?;
        }
        player.play();
        let mut out = vec![[0.; 2]; 4_096];
        player.render(&mut out);
        let full = out[4_095][0];
        assert!(full > 0.5 && out[4_095][1].abs() < 1e-6, "{name}");
        let delays = player.delays();
        let gains = doc.tracks[0].gain_points.clone();
        let curves = |points: &[PanPoint]| {
            let same = crate::Curves::new(vec![gains.clone()]);
            same.pans(&delays, [(0, points, 0.)])
        };
        let hand = |player: &mut crate::Player, doc: &mut Session, left: f32| {
            doc.tracks[0].pan.as_mut().unwrap().left = left;
            assert!(player.mixer().set(0, &doc.tracks[0]));
            player.look();
            player.accept();
        };
        let mut change = |player: &mut crate::Player, points: &[PanPoint], from: usize| {
            let mut new = curves(points).unwrap();
            assert!(player.turn_over(&mut new));
            // While this fades, no other one is taken.
            let mut next = curves(&pinned(0.5)).unwrap();
            for (n, block) in out[..late + 480].chunks_mut(60).enumerate() {
                if n * 60 < late + 240 {
                    assert!(!player.turn_over(&mut next), "{name} {n}");
                }
                player.render(block);
            }
            let to = 1 - from;
            for (n, x) in out[..late + 480].iter().enumerate() {
                let gone = (n + 1).saturating_sub(late).min(240) as f32 / 240.;
                assert!(
                    (x[from] - full * (1. - gone)).abs() < 1e-5,
                    "{name} {n} {x:?}"
                );
                assert!((x[to] - full * gone).abs() < 1e-5, "{name} {n} {x:?}");
            }
        };
        // Nothing but the hand counts, which is all the way over already.
        change(&mut player, &[], 0);
        hand(&mut player, &mut doc.clone(), -1.);
        let mut block = [[0.; 2]; 480];
        player.render(&mut block);
        assert!((block[479][0] - full).abs() < 1e-5, "{name}");
        // The hand moves on in the same block that it lets go in, which the
        // new path does not show.
        doc.tracks[0].pan.as_mut().unwrap().left = 0.3;
        assert!(player.mixer().set(0, &doc.tracks[0]));
        player.look();
        player.accept();
        change(&mut player, &pinned(1.), 0);
    }
    Ok(())
}
/// A strip that looks ahead, with a pan of its own.
fn placed(right: Option<f32>) -> (tempfile::TempDir, std::path::PathBuf, Session) {
    let (dir, path, mut doc) = steady(1);
    let mut limiter = crate::plugins::Insert::new("limiter");
    limiter.bypass = true;
    doc.tracks[0].inserts = vec![limiter];
    doc.tracks[0].pan = Some(Pan {
        left: 0.,
        right,
        center: 0.,
    });
    doc.tracks[0].pan_points = match right {
        None => pinned(-1.).into(),
        Some(_) => Default::default(),
    };
    (dir, path, doc)
}
#[test]
fn a_pan_fades_without_monitoring_and_through_a_pause() -> Result<()> {
    let (_dir, path, late) = placed(None);
    let mut bare = late.clone();
    bare.tracks[0].inserts.clear();
    let pauses = [None, Some(0), Some(60), Some(120), Some(300)];
    let lives = [0, 1, 2, 60, 0].into_iter().cycle();
    let again = [false, true, true, false].into_iter().cycle();
    let docs = [late, bare];
    let all = docs.iter().flat_map(|d| pauses.map(|p| (d, p)));
    for (((doc, stops), lives), again) in all.zip(lives).zip(again) {
        let change = |player: &crate::Player, left: f32| {
            let same = crate::Curves::new(vec![doc.tracks[0].gain_points.clone()]);
            same.pans(&player.delays(), [(0, &pinned(left)[..], 0.)])
        };
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        player.expect_curves()?;
        player.play();
        let mut out = vec![[0.; 2]; 4_096];
        player.render(&mut out);
        let (full, late) = (out[4_095][0], player.latency());
        assert!(full > 0.5 && (late > 0) != doc.tracks[0].inserts.is_empty());
        assert!(player.turn_over(&mut change(&player, 1.)?));
        let mut heard = vec![];
        let mut next = change(&player, 0.)?;
        while heard.len() < late + 480 {
            if stops.filter(|&s| s < late + 240) == Some(heard.len()) {
                player.pause();
                // The rest of the fade is still to come, however often it is asked.
                for _ in 0..3 {
                    assert!(!player.turn_over(&mut next));
                    player.render(&mut [[0.; 2]; 60]);
                }
                player.play();
            }
            let mut block = [[0.; 2]; 60];
            player.render(&mut block);
            heard.extend(block);
        }
        for (n, x) in heard.iter().enumerate() {
            let gone = (n + 1).saturating_sub(late).min(240) as f32 / 240.;
            let off = [x[0] - full * (1. - gone), x[1] - full * gone];
            assert!(off.iter().all(|o| o.abs() < 1e-5), "{stops:?} {n} {x:?}");
        }
        assert!(player.turn_over(&mut next));
        // It ends in the middle of the next one, and nothing waits for that.
        player.seek(player.end() - 60);
        player.render(&mut [[0.; 2]; 30]);
        assert!(player.turn_over(&mut change(&player, 1.)?));
        let mut next = change(&player, 0.)?;
        player.render(&mut [[0.; 2]; 10]);
        assert!(!player.turn_over(&mut next));
        // It may be paused in what still sounds, which goes on later. Without
        // a delay that ends with the session.
        let more = if late > 0 { 30 } else { 10 };
        player.render(&mut vec![[0.; 2]; more]);
        player.pause();
        player.render(&mut [[0.; 2]; 20]);
        assert!(!player.turn_over(&mut next));
        player.play();
        // Inputs that are live go on for a while after the end.
        let feed = crate::routing::Feed::default();
        for _ in 0..lives {
            player.render_with(&mut [[0.; 2]; 60], &[&feed]);
        }
        assert_eq!(player.turn_over(&mut next), lives > 9);
        for _ in 0..200 {
            if again {
                player.play();
            }
            player.render(&mut [[0.; 2]; 4_096]);
        }
        assert!(player.finished() && player.turn_over(&mut next));
    }
    Ok(())
}
#[test]
fn a_tail_that_comes_after_the_end_keeps_its_fades() -> Result<()> {
    let (_dir, path, mut doc) = placed(None);
    let mut echo = crate::plugins::Insert::new("moddelay");
    echo.bypass = true;
    doc.tracks[0].inserts = vec![echo.clone()];
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.expect_curves()?;
    let change = |player: &crate::Player, left: f32| {
        let same = crate::Curves::new(vec![doc.tracks[0].gain_points.clone()]);
        same.pans(&player.delays(), [(0, &pinned(left)[..], 0.)])
    };
    player.seek(player.end() - 6_000);
    player.play();
    let mut out = vec![[0.; 2]; 4_096];
    while !player.finished() {
        player.render(&mut out);
    }
    echo.bypass = false;
    player.controls()[0][0].as_ref().unwrap().update(&echo);
    player.play();
    player.render(&mut [[0.; 2]; 60]);
    assert!(!player.finished());
    assert!(player.turn_over(&mut change(&player, 1.)?));
    let mut next = change(&player, 0.)?;
    player.render(&mut [[0.; 2]; 60]);
    player.pause();
    player.render(&mut [[0.; 2]; 60]);
    assert!(!player.turn_over(&mut next));
    // It goes on from there, and then the next one has its turn.
    player.play();
    player.render(&mut [[0.; 2]; 120]);
    assert!(!player.turn_over(&mut next));
    player.render(&mut [[0.; 2]; 60]);
    assert!(player.turn_over(&mut next));
    Ok(())
}
#[test]
fn curves_are_expected_before_anything_is_heard() -> Result<()> {
    let (_dir, path, doc) = placed(None);
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.play();
    player.render(&mut [[0.; 2]; 60]);
    assert!(player.expect_curves().is_err());
    // This one knows what was heard.
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.enable_monitoring();
    player.play();
    player.render(&mut [[0.; 2]; 60]);
    let since = player.since;
    player.expect_curves()?;
    assert_eq!(player.since, since);
    Ok(())
}
#[test]
fn a_pan_that_does_not_fit_its_strip_is_refused() -> Result<()> {
    let wide = |points: Vec<PanPoint>| -> Vec<PanPoint> {
        let both = |p: PanPoint| PanPoint {
            right: Some(-p.left),
            ..p
        };
        points.into_iter().map(both).collect()
    };
    let turned = vec![pinned(0.)[0], pinned(1.)[0]];
    for (right, good) in [(None, pinned(0.5)), (Some(0.), wide(pinned(0.5)))] {
        let (_dir, path, mut doc) = placed(right);
        // The second strip has no pan of its own.
        doc.tracks.push(Track::blank("Bare"));
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        player.expect_curves()?;
        let delays = player.delays();
        let gains = doc.tracks.iter().map(|t| t.gain_points.clone());
        let gains = gains.collect::<Vec<_>>();
        let make = |all: &[(usize, &[PanPoint], f32)]| {
            crate::Curves::new(gains.clone()).pans(&delays, all.iter().copied())
        };
        let new = make(&[(0, &good, -3.), (1, &good, -3.), (7, &good, -3.)])?;
        let strips = new.own.paths.iter().map(|p| p.0);
        assert_eq!(strips.collect::<Vec<_>>(), [0]);
        assert!(make(&[(0, &[], -3.)]).is_ok());
        assert!(make(&[(0, &good, -3.), (0, &good, -3.)]).is_err());
        let again = new.pans(&delays, [(0, &good[..], -3.)]);
        assert!(again.is_err());
        let other = match right {
            None => wide(pinned(0.5)),
            Some(_) => pinned(0.5),
        };
        assert!(make(&[(0, &other, -3.)]).is_err());
        assert!(make(&[(0, &good, 1.)]).is_err());
        let fit = |points: Vec<PanPoint>| match right {
            None => points,
            Some(_) => wide(points),
        };
        assert!(make(&[(0, &fit(pinned(1.2)), -3.)]).is_err());
        assert!(make(&[(0, &fit(turned.clone()), -3.)]).is_err());
    }
    Ok(())
}
#[test]
fn a_pan_goes_to_the_hand_that_moves_in_the_same_moment() -> Result<()> {
    for delayed in [false, true] {
        let (_dir, path, mut doc) = steady(1);
        if delayed {
            let mut limiter = crate::plugins::Insert::new("limiter");
            limiter.bypass = true;
            doc.tracks[0].inserts = vec![limiter];
        }
        doc.tracks[0].pan = Some(Pan {
            left: 1.,
            right: None,
            center: -3.,
        });
        let mut points = pinned(-1.);
        points.push(PanPoint {
            frame: 100,
            ..pinned(-0.2)[0]
        });
        doc.tracks[0].pan_points = points.into();
        let ready = |lead: bool| -> Result<crate::Player> {
            let mut player = doc.metered(&path, &mut MediaPool::default())?;
            match lead {
                true => player.lead(),
                false => player.enable_monitoring(),
            }
            player.expect_curves()?;
            player.set_loop(Some(0..100))?;
            player.play();
            player.render(&mut [[0.; 2]; 4_050]);
            Ok(player)
        };
        for led in [false, true] {
            // One goes on by its points, across the edges of the loop.
            let (mut same, mut player) = (ready(led)?, ready(led)?);
            let mut next = doc.tracks[0].clone();
            next.pan.as_mut().unwrap().left = -0.6;
            assert!(player.mixer().set(0, &next));
            player.look();
            player.accept();
            let new = crate::Curves::new(vec![next.gain_points.clone()]);
            let mut new = new.pans(&player.delays(), [(0, &[][..], -3.)])?;
            assert!(player.turn_over(&mut new));
            let (mut old, mut out) = ([[0.; 2]; 480], [[0.; 2]; 480]);
            for (a, b) in old.chunks_mut(37).zip(out.chunks_mut(37)) {
                same.render(a);
                player.render(b);
            }
            let hand = next.pan.unwrap().spread()[0];
            let late = player.latency();
            for n in 0..480usize {
                let gone = (n + 1).saturating_sub(late).min(240) as f32 / 240.;
                for ch in 0..2 {
                    let wanted = old[n][ch] * (1. - gone) + hand[ch] * gone;
                    assert!(
                        (out[n][ch] - wanted).abs() < 1e-5,
                        "{delayed} {led} {n}: {:?} {wanted}",
                        out[n]
                    );
                }
            }
        }
    }
    Ok(())
}
#[test]
fn a_moving_pan_is_heard_in_time_after_it_changes_over() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    let mut limiter = crate::plugins::Insert::new("limiter");
    limiter.bypass = true;
    doc.tracks[0].inserts = vec![limiter];
    doc.tracks[0].pan = Some(Pan {
        left: 0.,
        right: None,
        center: -3.,
    });
    let mut moved = doc.clone();
    let mut points = pinned(-1.);
    points.push(PanPoint {
        frame: 30_000,
        ..pinned(1.)[0]
    });
    moved.tracks[0].pan_points = points.clone().into();
    let render = |player: &mut crate::Player, out: &mut [crate::Frame]| {
        // Blocks that do not fit into the tiles.
        out.chunks_mut(333).for_each(|b| {
            player.render(b);
        });
    };
    let mut whole = moved.metered(&path, &mut MediaPool::default())?;
    whole.enable_monitoring();
    whole.play();
    let mut right = vec![[0.; 2]; 40_000];
    render(&mut whole, &mut right);
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.enable_monitoring();
    player.expect_curves()?;
    player.play();
    let mut out = vec![[0.; 2]; 40_000];
    render(&mut player, &mut out[..9_990]);
    let old = vec![doc.tracks[0].gain_points.clone()];
    let mut new = crate::Curves::new(old).pans(&player.delays(), [(0, &*points, -3.)])?;
    assert!(player.turn_over(&mut new));
    render(&mut player, &mut out[9_990..]);
    let late = player.latency();
    let off = |range: std::ops::Range<usize>| {
        let pairs = out[range.clone()].iter().flatten();
        let pairs = pairs.zip(right[range].iter().flatten());
        pairs.map(|(a, b)| (a - b).abs()).fold(0., f32::max)
    };
    assert!(off(9_990 + late + 240..40_000) < 1e-6);
    assert!(off(9_000..9_990) > 0.1);
    // A jump leaves nothing to fade from, even while another change goes on.
    let old = vec![doc.tracks[0].gain_points.clone()];
    let mut again = crate::Curves::new(old).pans(&player.delays(), [(0, &pinned(-1.)[..], -3.)])?;
    assert!(player.turn_over(&mut again));
    render(&mut player, &mut out[..50]);
    let mut none = crate::Curves::new(vec![doc.tracks[0].gain_points.clone()]);
    none = none.pans(&player.delays(), [(0, &[][..], -3.)])?;
    player.cut_over(&mut none);
    player.seek(0);
    render(&mut player, &mut out[..4_000]);
    let still = out[3_999];
    assert!((still[0] - still[1]).abs() < 1e-6);
    assert!(out[late + 300..4_000].iter().all(|x| *x == still));
    Ok(())
}
#[test]
fn room_for_curves_counts_as_delay() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    doc.tracks[0].inserts = vec![crate::plugins::Insert::new("limiter")];
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    let before = player.graph.as_ref().unwrap().storage;
    player.expect_curves()?;
    let graph = player.graph.as_mut().unwrap();
    let more = (graph.late[0] * size_of::<crate::Frame>()) as f64;
    assert!(more > 0. && graph.storage == before + more);
    // Nothing is made twice, and too much is refused.
    graph.expect_curves()?;
    assert_eq!(graph.storage, before + more);
    graph.storage = 2e9 + 1.;
    assert!(graph.expect_curves().is_err());
    // A strip with a pan of its own has room for two more paths.
    doc.tracks[0].pan = Some(Pan {
        left: 0.,
        right: None,
        center: 0.,
    });
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    let before = player.graph.as_ref().unwrap().storage;
    player.expect_curves()?;
    player.expect_curves()?;
    assert_eq!(player.graph.as_ref().unwrap().storage, before + 5. * more);
    // So does a send, for its level and for a pan of its own. The bus it goes to
    // can get a curve as well.
    doc.tracks.push(Track::auxiliary("Bus".into()));
    for (own, times) in [(None, 10.), (Some(pan(0., None)), 14.)] {
        doc.tracks[0].routing.sends = vec![Send {
            bus: "Bus".into(),
            gain: 1.,
            pan: own,
            ..Default::default()
        }];
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        let before = player.graph.as_ref().unwrap().storage;
        player.expect_curves()?;
        assert_eq!(
            player.graph.as_ref().unwrap().storage,
            before + times * more
        );
    }
    Ok(())
}
#[test]
fn a_loud_send_plays_saves_and_loads_while_off() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    doc.tracks[0].gain = 0.;
    doc.tracks[0].routing.sends = vec![Send {
        bus: "Verb".into(),
        gain: 4.,
        pre_fader: true,
        gain_points: vec![point(0, 4.)].into(),
        ..Default::default()
    }];
    doc.tracks.push(Track::auxiliary("Verb".into()));
    let play = |doc: &Session| -> Result<f32> {
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        player.play();
        let mut out = vec![[0.; 2]; 1_024];
        player.render(&mut out);
        Ok(out[1_023][0])
    };
    let on = play(&doc)?;
    assert!((on - 16.).abs() < 1e-3, "{on}");
    doc.set_automation(0, AutomationMode::Off, 100)?;
    assert!((play(&doc)? - 16.).abs() < 1e-3);
    doc.save_new(&path)?;
    let mut doc = Session::load(&path)?;
    assert!((play(&doc)? - 16.).abs() < 1e-3);
    doc.set_automation(0, AutomationMode::Read, 100)?;
    assert_eq!(doc.tracks[0].routing.sends[0].gain, 4.);
    assert!((play(&doc)? - 16.).abs() < 1e-3);
    Ok(())
}
#[test]
fn new_curves_reach_the_sends_and_loops() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    let mut bus = Track::auxiliary("Verb".into());
    bus.gain = 1.;
    doc.tracks.push(bus);
    doc.tracks[0].routing.output = Some("Verb".into());
    for (pre_fader, frames) in [(false, 1), (true, 1), (false, 100), (true, 700)] {
        doc.tracks[0].gain_points = vec![point(0, 0.2)].into();
        doc.tracks[0].routing.sends = vec![Send {
            bus: "Verb".into(),
            gain: 1.,
            pre_fader,
            ..Default::default()
        }];
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        player.set_loop(Some(100..100 + frames))?;
        player.lead();
        player.expect_curves()?;
        player.play();
        let mut out = vec![[0.; 2]; 512];
        player.render(&mut out);
        doc.tracks[0].gain_points = vec![point(0, 0.6)].into();
        hand_on(&mut player, &doc)?;
        player.render(&mut out);
        let want = if pre_fader { 1.6 } else { 1.2 };
        assert!((out[511][0] - want).abs() < 1e-5, "{}", out[511][0]);
        // Every turn counts, however they are rendered.
        let gone = (player.turns() * frames) + player.position() - 100;
        assert_eq!(gone, 1_024, "{frames}");
        player.render(&mut out);
        let gone = (player.turns() * frames) + player.position() - 100;
        assert_eq!(gone, 1_536, "{frames}");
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
#[test]
fn copies_keep_the_level_without_their_group() -> Result<()> {
    for automation in [false, true] {
        let mut doc = led(0.5, 0.8);
        doc.tracks[1].set_mode(AutomationMode::Off, 0);
        let what = crate::Duplicate {
            automation,
            groups: false,
            ..Default::default()
        };
        let made = doc.duplicate_tracks(&BTreeSet::from([1]), &what)?;
        doc.check_strips()?;
        let &copy = made.first().ok_or("no copy")?;
        assert!((doc.fader(copy) - 0.4).abs() < 1e-6);
        assert!((doc.heard()?.tracks[copy].gain - 0.4).abs() < 1e-6);
        assert_eq!(doc.tracks[copy].is_automation_off(), automation);
    }
    Ok(())
}
#[test]
fn a_committed_track_keeps_the_level_of_its_master() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    let mut vca = track(0.5, &[]);
    vca.name = "VCA".into();
    vca.props.vca = Some(Vca { group: Some(1) });
    doc.tracks[0].props.groups.insert(1);
    doc.tracks.push(vca);
    doc.grouping.groups.push(crate::Group::new(1, "Band"));
    doc.tracks[0].set_mode(AutomationMode::Off, 0);
    let options = crate::Commit {
        tracks: BTreeSet::from([0]),
        up_to: None,
        range: None,
        consolidate: false,
        volume: false,
        pan: false,
        sends: true,
        groups: false,
        after_last: false,
        source: Default::default(),
    };
    let made = doc.commit_tracks(
        &path,
        &mut MediaPool::default(),
        &options,
        &Default::default(),
        &Default::default(),
    )?;
    let &new = made.tracks.first().ok_or("nothing made")?;
    assert!((doc.fader(new) - 0.5).abs() < 1e-6, "{}", doc.fader(new));
    assert!((doc.heard()?.tracks[new].gain - 0.5).abs() < 1e-6);
    Ok(())
}

fn pan(left: f32, right: Option<f32>) -> Pan {
    Pan {
        left,
        right,
        center: -3.,
    }
}
fn places(points: &[(u64, f32, Option<f32>, bool)]) -> Arc<[PanPoint]> {
    let point = |&(frame, left, right, step): &_| PanPoint {
        frame,
        left,
        right,
        step,
    };
    points.iter().map(point).collect()
}
fn stands((own, points): &Path, frame: u64) -> [f32; 2] {
    let pan = pan_at(Some(*own), points, frame).unwrap_or(*own);
    [pan.left, pan.right.unwrap_or(pan.left)]
}
/// What both sides of a pan did, each written by itself.
#[derive(Clone)]
struct Both(PanRide, Option<PanRide>);
impl Both {
    fn new(frame: u64, pan: Pan) -> Self {
        let side = |at| PanRide::new(frame, at);
        Self(side(pan.left), pan.right.map(side))
    }
    fn note(&mut self, frame: u64, pan: Pan) {
        self.0.note(frame, pan.left);
        if let (Some(ride), Some(at)) = (&mut self.1, pan.right) {
            ride.note(frame, at);
        }
    }
    fn restart(&mut self) {
        self.0.restart();
        self.1.iter_mut().for_each(PanRide::restart);
    }
    fn write(&self, old: &Path, back: u64) -> Result<Path> {
        let left = write_pan(old, old, PanSide::Left, &self.0, back)?;
        match &self.1 {
            Some(ride) => write_pan(old, &left, PanSide::Right, ride, back),
            None => Ok(left),
        }
    }
}
fn near(a: [f32; 2], b: [f32; 2], by: f32) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by)
}
#[test]
fn a_pan_move_changes_nothing_outside_and_returns_to_its_path() -> Result<()> {
    let one = places(&[(0, -0.5, None, false), (9_000, 0.5, None, false)]);
    let two = places(&[(0, -1., Some(1.), false), (9_000, 0., Some(0.4), false)]);
    let held = places(&[(0, -1., Some(1.), true), (3_300, 0.2, Some(0.4), true)]);
    for (own, old) in [
        (pan(-0.25, None), Default::default()),
        (pan(-0.25, Some(0.75)), Default::default()),
        (pan(0., None), one),
        (pan(0., Some(0.)), two),
        (pan(0., Some(0.)), held),
    ] {
        let old = (own, old);
        // The sides turn at different times.
        let hand = |frame: u64| {
            let t = (frame - 2_000) as f32 / 1_000.;
            let left = if t < 0.3 { t } else { 0.3 };
            let right = if t < 0.7 { 0.9 } else { 0.9 - (t - 0.7) };
            pan(left, own.right.map(|_| right))
        };
        let mut ride = Both::new(2_000, hand(2_000));
        (2_010..=3_000)
            .step_by(10)
            .for_each(|n| ride.note(n, hand(n)));
        let new = ride.write(&old, 500)?;
        assert_eq!(new.0, own);
        for frame in (0..2_000).chain(3_500..10_000) {
            assert!(
                near(stands(&new, frame), stands(&old, frame), 1e-5),
                "{frame}"
            );
        }
        for frame in (2_000..=3_000).step_by(10) {
            let want = hand(frame);
            let want = [want.left, want.right.unwrap_or(want.left)];
            assert!(near(stands(&new, frame), want, 0.0051), "{frame}");
        }
        // Half of what it was off by is left half way back.
        let off = |n: usize| stands(&new, 3_000)[n] - stands(&old, 3_000)[n];
        let was = stands(&old, 3_250);
        let half = [was[0] + off(0) / 2., was[1] + off(1) / 2.];
        assert!(near(stands(&new, 3_250), half, 1e-3));
        assert!(new.1.len() < old.1.len() + 12, "{}", new.1.len());
        let mut track = Track::blank("Vox");
        (track.pan, track.pan_points) = (Some(new.0), new.1);
        assert!(crate::automation::valid_pans(&track.pan_points, track.pan));
    }
    Ok(())
}
#[test]
fn a_pan_move_that_does_not_fit_is_refused() {
    let mono = (pan(0., None), places(&[(0, 0.2, None, false)]));
    let wide = (pan(0., Some(0.)), places(&[(0, 0.2, Some(0.3), false)]));
    let ride = |pan| Both::new(100, pan);
    let right = write_pan(&mono, &mono, PanSide::Right, &PanRide::new(100, 0.1), 10);
    assert!(right.is_err());
    for off in [1.01, -1.01, f32::NAN, f32::INFINITY] {
        assert!(ride(pan(off, None)).write(&mono, 10).is_err());
        assert!(ride(pan(0., Some(off))).write(&wide, 10).is_err());
    }
    assert!(Both::new(u64::MAX, pan(0., None)).write(&mono, 10).is_err());
}
#[test]
fn a_pan_move_goes_on_from_its_last_place() -> Result<()> {
    let old = (pan(-0.4, Some(0.4)), Default::default());
    let mut ride = Both::new(100, pan(-1., Some(1.)));
    ride.note(200, pan(0., Some(0.5)));
    // The last of several places for one frame counts.
    ride.note(200, pan(0., Some(0.)));
    ride.restart();
    assert_eq!(ride.0.last(), Some(200));
    let new = ride.write(&old, 100)?;
    assert_eq!(stands(&new, 199), [-0.4, 0.4]);
    assert_eq!(stands(&new, 200), [0.; 2]);
    ride.note(400, pan(0., Some(0.003)));
    ride.note(600, pan(0., Some(0.)));
    // Still within the slack after a restart, so it is one line.
    assert_eq!(ride.1.unwrap().ride.lines().len(), 2);
    Ok(())
}
#[test]
fn a_pan_move_leaves_the_other_side_alone() -> Result<()> {
    let ramp = [(0, -1., Some(1.), false), (9_000, 0.5, Some(-1.), false)];
    let held = [
        (100, -1., Some(1.), true),
        (2_400, 0.2, Some(0.4), true),
        (3_300, 0.6, Some(-0.4), false),
        (3_301, 0.1, Some(0.9), true),
        (5_000, -0.3, Some(0.2), true),
    ];
    let bare = pan(-0.25, Some(0.75));
    for points in [Arc::default(), places(&ramp), places(&held)] {
        let old = (bare, points);
        for (n, side) in [PanSide::Left, PanSide::Right].into_iter().enumerate() {
            let mut ride = PanRide::new(2_000, -0.9);
            ride.note(2_500, 0.3);
            ride.note(3_000, -0.6);
            let new = write_pan(&old, &old, side, &ride, 500)?;
            for frame in 0..10_000 {
                let (is, was) = (stands(&new, frame), stands(&old, frame));
                assert!((is[1 - n] - was[1 - n]).abs() < 1e-5, "{side:?} {frame}");
                let outside = !(2_000..3_500).contains(&frame);
                assert!(
                    !outside || (is[n] - was[n]).abs() < 1e-5,
                    "{side:?} {frame}"
                );
            }
            assert!((stands(&new, 2_500)[n] - 0.3).abs() < 0.0051);
            // The other side then goes over what it has by now.
            let both = write_pan(&old, &new, [PanSide::Right, PanSide::Left][n], &ride, 500)?;
            for frame in 0..10_000 {
                let (is, was) = (stands(&both, frame)[n], stands(&new, frame)[n]);
                assert!((is - was).abs() < 1e-5, "{side:?} {frame}");
            }
            // A side that stands still leaves the moves of the other one.
            let mut track = Track::blank("Vox");
            (track.pan, track.pan_points) = (Some(old.0), old.1.clone());
            track.stand_side(side, 0.4);
            for frame in 0..10_000 {
                let is = track.place_at(frame).unwrap();
                let is = [is.left, is.right.unwrap()];
                assert!((is[n] - 0.4).abs() < 1e-6);
                assert!(
                    (is[1 - n] - stands(&old, frame)[1 - n]).abs() < 1e-5,
                    "{frame}"
                );
            }
            track.stand_side([PanSide::Right, PanSide::Left][n], 0.1);
            assert!(track.pan_points.is_empty());
        }
    }
    Ok(())
}
#[test]
fn points_that_change_nothing_go_unless_they_were_there() -> Result<()> {
    let line = [
        (0, -1., Some(0.), true),
        (100, -1., Some(0.), true),
        (200, -1., Some(0.4), false),
        (300, 0., Some(0.6), false),
        (400, 1., Some(0.8), false),
        (500, 1., Some(0.8), true),
        (600, 0.99, Some(0.8), true),
        (700, 1., Some(-0.2), true),
    ];
    let path = (pan(0., Some(0.)), places(&line));
    for side in [PanSide::Left, PanSide::Right] {
        let all = one_side(&path, side).unwrap();
        let thin = thinned(all.clone(), &[]);
        for frame in 0..1_000 {
            let off = on_side(&thin, frame) - on_side(&all, frame);
            assert!(off.abs() < 1e-6, "{side:?} {frame}");
        }
        assert!(thin.len() < 7, "{side:?} {}", thin.len());
        assert_eq!(thinned(all.clone(), &path.1), all);
    }
    Ok(())
}
#[test]
fn a_long_pan_is_thinned_in_one_go() {
    // One side stays and the other one has a corner everywhere.
    let line = |at: fn(u64) -> f32| {
        let point = |n: u64| ((n * 256, [at(n); 2]), false);
        (0..200_000).map(point).collect::<Vec<_>>()
    };
    let still = thinned(line(|_| -0.8), &[]);
    assert_eq!(still.len(), 1);
    let ramp = line(|n| n as f32 / 200_000.);
    let thin = thinned(ramp.clone(), &[]);
    assert!(thin.len() < 100, "{}", thin.len());
    for n in (0..200_000).step_by(997) {
        let (frame, was) = (n * 256 + 100, on_side(&ramp, n * 256 + 100));
        assert!((on_side(&thin, frame) - was).abs() < 2e-6);
    }
    let bent = line(|n| (n % 2) as f32 / 2.);
    assert_eq!(thinned(bent.clone(), &[]), bent);
    // Right next to a side is not all the way there, and the other way round.
    let near = 1. - f32::EPSILON;
    for (all, one) in [(1., near), (near, 1.), (-1., -near), (-near, -1.)] {
        let brief = [all, one, all].into_iter().zip([0, 256, 512]);
        let brief = brief.map(|(at, frame)| ((frame, [at; 2]), false));
        let brief = brief.collect::<Vec<_>>();
        assert_eq!(thinned(brief.clone(), &[]), brief);
    }
}
#[test]
fn a_pan_that_leaves_the_far_end_for_a_moment_is_heard_again() -> Result<()> {
    for (end, near) in [(-1., -0.997), (1., 0.997)] {
        let own = Pan {
            center: 0.,
            ..pan(end, None)
        };
        let old = (own, Arc::default());
        let mut ride = PanRide::new(0, end);
        let hand = |n: u64| if n == 50 { near } else { end };
        (1..=100).for_each(|n| ride.note(n * 100, hand(n)));
        let new = write_pan(&old, &old, PanSide::Left, &ride, 10)?;
        for n in 0..=100 {
            let is = pan_at(Some(new.0), &new.1, n * 100).unwrap();
            let far = |p: Pan| p.spread()[0].map(|v| v > 0.);
            let want = Pan {
                left: hand(n),
                ..own
            };
            assert_eq!(far(is), far(want), "{n}");
        }
        assert!(new.1.len() < 10, "{}", new.1.len());
    }
    Ok(())
}

#[test]
fn a_pan_that_was_nowhere_is_refused_even_between_corners() -> Result<()> {
    let mono = (pan(0., None), Arc::default());
    let wide = (pan(0., Some(0.)), Arc::default());
    let ways = [
        (&mono, pan(1., None), pan(1.004, None)),
        (&mono, pan(1., None), pan(f32::NAN, None)),
        (&wide, pan(0., Some(-1.)), pan(0., Some(-1.004))),
        (&wide, pan(-1., Some(1.)), pan(-1.1, Some(1.))),
    ];
    for (old, fine, wrong) in ways {
        let mut ride = Both::new(0, fine);
        ride.note(1, wrong);
        assert!(ride.write(old, 10).is_err());
        // The last one for a frame counts.
        let mut mended = ride.clone();
        mended.note(1, fine);
        mended.note(2, fine);
        assert!(mended.write(old, 10).is_ok());
        ride.note(2, fine);
        assert!(ride.write(old, 10).is_err());
        ride.restart();
        ride.note(3, fine);
        assert!(ride.write(old, 10).is_ok());
        // One it goes on from still counts.
        ride.note(4, wrong);
        ride.restart();
        assert!(ride.write(old, 10).is_err());
    }
    Ok(())
}
#[test]
fn a_path_that_makes_no_sense_stays_as_it_is() {
    let ride = Both::new(10, pan(0., None));
    let late = places(&[(0, 0., None, false), (90, 1.2, None, false)]);
    let turned = places(&[(9, 0., None, false), (4, 0., None, false)]);
    let off = Pan {
        center: 1.,
        ..pan(0., None)
    };
    for old in [
        (pan(1.2, None), Arc::default()),
        (pan(0., None), late),
        (pan(0., None), turned),
        (off, Arc::default()),
    ] {
        assert!(ride.write(&old, 10).is_err());
    }
}
#[test]
fn the_way_back_is_cut_off_only_beyond_the_limits() -> Result<()> {
    let own = pan(0., Some(0.));
    let rise = places(&[(0, -1., Some(1.), false), (100, 1., Some(-0.5), false)]);
    let old = (own, rise);
    let new = Both::new(0, pan(0., Some(0.9))).write(&old, 200)?;
    let mut cut = 0;
    for frame in 1..=200 {
        let was = stands(&old, frame);
        let left = (200 - frame) as f32 / 200.;
        let free = [was[0] + left, was[1] - 0.1 * left];
        let want = free.map(|v| v.clamp(-1., 1.));
        cut += usize::from(free != want);
        assert!(near(stands(&new, frame), want, 1e-4), "{frame} {want:?}");
    }
    assert!(cut > 50, "{cut}");
    // The same for a volume that comes back from above to silence.
    let old = track(1., &[(0, 1.), (100, 0.), (300, 0.)]);
    let mut new = old.clone();
    new.write_volume(&[(0, 0.5)], 200)?;
    for frame in 1..=200 {
        let want = old.level_at(frame) - 0.5 * (200 - frame) as f32 / 200.;
        assert!((new.level_at(frame) - want.max(0.)).abs() < 1e-4, "{frame}");
    }
    Ok(())
}

#[test]
fn moves_at_the_last_frames_there_are_fail_or_fit() -> Result<()> {
    let last = u64::MAX;
    let mut one = track(1., &[(last, 0.5)]);
    assert!(one.write_volume(&[(last, 0.2)], 1).is_err());
    one.write_volume(&[(last - 1, 0.2)], 1)?;
    assert_eq!((one.level_at(last - 1), one.level_at(last)), (0.2, 0.5));
    let mut far = track(1., &[(0, 1.), (1, 0.), (last - 1, 1e-18)]);
    far.write_volume(&[(0, 0.)], last - 1)?;
    assert_eq!(far.level_at(0), 0.);
    Ok(())
}
/// A flat law sends a side to both speakers until it is all the way over.
#[test]
fn the_other_side_is_all_the_way_over_from_the_same_frame_on() -> Result<()> {
    let tiny = 1. - f32::EPSILON / 2.;
    let ramps = [
        (-1., -tiny),
        (-tiny, -1.),
        (1., tiny),
        (tiny, 1.),
        (-1., 1.),
        (-1., -0.999_99),
    ];
    for (from, to) in ramps {
        let line = [(0, 0.1, Some(from), false), (48_000, 0.1, Some(to), false)];
        let old = (pan(0., Some(0.)), places(&line));
        for last in [1, 700, 25_600, 47_000] {
            let mut ride = PanRide::new(0, -0.5);
            ride.note(last / 2, 0.3);
            ride.note(last, -0.2);
            let new = write_pan(&old, &old, PanSide::Left, &ride, 100)?;
            assert!(new.1.len() < 16, "{}", new.1.len());
            let mut lanes = crate::automation::Lanes::default();
            let mut heard = [&new, &old].map(|p| lanes.pan(&p.1, 0.).unwrap());
            for frame in 0..48_100 {
                let [is, was] = heard.each_mut().map(|l| l.sample().unwrap()[1]);
                assert!(
                    near(is, was, 1e-5),
                    "{from} {to} {last} {frame} {is:?} {was:?}"
                );
                let (is, was) = (stands(&new, frame)[1], stands(&old, frame)[1]);
                let over = |at: f32| at.abs() == 1.;
                assert_eq!(over(is), over(was), "{from} {to} {last} {frame}");
                assert!((is - was).abs() < 1e-6);
            }
        }
    }
    Ok(())
}
#[test]
fn a_bus_that_live_inputs_play_changes_without_a_jump_after_the_end() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    let mut bus = Track::blank("Bus");
    bus.routing.auxiliary = true;
    bus.pan = Some(pan(0., None));
    bus.pan_points = pinned(-1.).into();
    doc.tracks.push(bus);
    doc.tracks[0].mute = true;
    let mut feed = crate::routing::Feed::new(&doc.tracks, &BTreeSet::from([1]), 60);
    let bus = crate::routing::Address::Track(1);
    feed.part(bus, 0, 60).unwrap().fill([0.5; 2]);
    let full = 0.5;
    for (left, gain) in [(1., 1.), (-1., 0.25)] {
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        player.enable_monitoring();
        player.expect_curves()?;
        let level = |gain| GainPoint {
            frame: 0,
            gain,
            step: false,
        };
        let change = |player: &crate::Player, left: f32, gain: f32| {
            let own = doc.tracks[0].gain_points.clone();
            let all = crate::Curves::new(vec![own, vec![level(gain)].into()]);
            all.pans(&player.delays(), [(1, &pinned(left)[..], 0.)])
        };
        player.seek(player.end() - 600);
        player.play();
        let mut block = [[0.; 2]; 60];
        while !player.finished() {
            player.render_with(&mut block, &[&feed]);
        }
        player.render_with(&mut block, &[&feed]);
        assert!(near(block[59], [full, 0.], 1e-5), "{:?}", block[59]);
        assert!(player.turn_over(&mut change(&player, left, gain)?));
        let mut last = block[59];
        for _ in 0..5 {
            player.render_with(&mut block, &[&feed]);
            for x in block {
                assert!(near(x, last, full / 100.), "{left} {gain} {last:?} {x:?}");
                last = x;
            }
        }
        let goal = if left > 0. {
            [0., full]
        } else {
            [full * gain, 0.]
        };
        assert!(near(last, goal, 1e-5), "{last:?}");
        // Once the inputs are gone, nothing is left to fade from.
        player.render(&mut block);
        assert!(player.turn_over(&mut change(&player, -1., 1.)?));
        player.render_with(&mut block, &[&feed]);
        assert!(near(block[0], [full, 0.], 1e-5), "{:?}", block[0]);
    }
    Ok(())
}
/// Rounding must not take a side all the way over that stops right beside it.
#[test]
fn a_side_that_stops_beside_the_end_is_heard_as_before() -> Result<()> {
    let end = 67_108_864;
    let tiny = 1. - f32::EPSILON / 2.;
    for (from, to) in [(-1., tiny), (1., -tiny), (-tiny, tiny)] {
        let line = [(0, 0.1, Some(from), false), (end, 0.1, Some(to), false)];
        let old = (pan(0., Some(0.)), places(&line));
        let mut ride = PanRide::new(0, -0.5);
        ride.note(end - 101, -0.2);
        let new = write_pan(&old, &old, PanSide::Left, &ride, 100)?;
        let mut lanes = crate::automation::Lanes::default();
        let mut heard = [&new, &old].map(|p| lanes.pan(&p.1, 0.).unwrap());
        heard.iter_mut().for_each(|l| l.seek(end - 200));
        for frame in end - 200..end + 2 {
            let [is, was] = heard.each_mut().map(|l| l.sample().unwrap()[1]);
            assert!(near(is, was, 1e-5), "{from} {to} {frame} {is:?} {was:?}");
            assert!(stands(&new, frame)[1].abs() < 1.);
        }
    }
    Ok(())
}
/// As many short moves next to an end as could always be played.
#[test]
fn moves_beside_the_end_do_not_fill_up_the_mix() -> Result<()> {
    let tiny = 1. - f32::EPSILON / 2.;
    let inside = Some([0., 0.007_812_5]);
    for (rest, side, other) in [
        (-1., -tiny, None),
        (1., tiny, None),
        (-1., -tiny, inside),
        (1., tiny, inside),
    ] {
        let point = |n: u64| PanPoint {
            frame: n * 10,
            left: if n.is_multiple_of(2) { rest } else { side },
            right: other.map(|o| o[(n % 2) as usize]),
            step: false,
        };
        let points = (0..=900_000).map(point).collect::<Vec<_>>();
        crate::automation::Lanes::default().pan(&points, 0.)?;
    }
    Ok(())
}
/// One side stays at its end for long, and the other one is heard moving.
#[test]
fn a_side_at_rest_beside_the_end_does_not_hold_up_the_other() -> Result<()> {
    let tiny = 1. - f32::EPSILON / 2.;
    let end = 48_000;
    let side = |from, to| [(0, from, Some(-1.), false), (end, to, Some(-tiny), false)];
    for (from, to) in [(-1., 1.), (1., -1.), (-0.4, 0.7)] {
        let both = places(&side(from, to));
        let alone = [0, end].map(|frame| PanPoint {
            frame,
            left: if frame == 0 { from } else { to },
            right: None,
            step: false,
        });
        let mut lanes = crate::automation::Lanes::default();
        let mut heard = [lanes.pan(&both, 0.)?, lanes.pan(&alone, 0.)?];
        for frame in 0..end + 2 {
            let [is, was] = heard.each_mut().map(|l| l.sample().unwrap()[0]);
            assert!(near(is, was, 1e-5), "{from} {to} {frame} {is:?} {was:?}");
        }
    }
    Ok(())
}
#[test]
fn a_send_changes_over_to_a_hand_and_back_without_a_jump() -> Result<()> {
    for (own, other, led, looped) in [
        (false, false, false, false),
        (false, false, true, true),
        (true, false, true, false),
        (false, true, true, false),
        (false, true, false, true),
        (true, true, true, true),
    ] {
        let name = format!("{own} {other} {led} {looped}");
        let (_dir, path, mut doc) = steady(2);
        // The other strip holds up the bus, so the send waits for it.
        let mut limiter = crate::plugins::Insert::new("limiter");
        limiter.bypass = true;
        if own {
            doc.tracks[0].inserts = vec![limiter.clone()];
        }
        if other {
            doc.tracks[1].inserts = vec![limiter.clone(), limiter];
        }
        doc.tracks[1].gain = 0.;
        doc.tracks[1].routing.output = Some("Bus".into());
        doc.tracks[0].gain = 0.;
        doc.tracks[0].routing.sends = vec![Send {
            suspended: Default::default(),
            trim_points: Default::default(),
            surround: None,
            mark: Default::default(),
            bus: "Bus".into(),
            gain: 0.8,
            mute: false,
            pre_fader: true,
            pan: Some(pan(1., None)),
            gain_points: vec![point(0, 0.5), point(1_000, 0.5)].into(),
            pan_points: pinned(-1.).into(),
            mute_points: Default::default(),
            still: None,
            safe: false,
        }];
        doc.tracks.push(Track::auxiliary("Bus".into()));
        let mut player = doc.metered(&path, &mut MediaPool::default())?;
        match led {
            true => player.lead(),
            false => player.enable_monitoring(),
        }
        player.expect_curves()?;
        if looped {
            player.set_loop(Some(0..100))?;
        }
        player.play();
        let mut out = vec![[0.; 2]; 4_096];
        player.render(&mut out);
        let full = out[4_095][0] / 0.4;
        assert!(full > 0.4 && out[4_095][1].abs() < 1e-6, "{name}");
        let delays = player.delays();
        let late = delays.sends[0][0].late[0];
        assert_eq!(late > 0, own || other);
        assert_eq!(late > delays.sends[0][0].late[1], other, "{name}");
        let gains = doc.tracks.iter().map(|t| t.gain_points.clone());
        let gains = gains.collect::<Vec<_>>();
        let curves = |send: &Send| crate::Curves::new(gains.clone()).sends(&delays, [(0, 0, send)]);
        let mut change = |player: &mut crate::Player, doc: &Session, was: f32, now: f32| {
            let send = &doc.tracks[0].routing.sends[0];
            assert!(player.mixer().set(0, &doc.tracks[0]));
            player.look();
            let mut new = curves(send).unwrap();
            assert!(player.turn_over(&mut new));
            player.accept();
            let mut next = curves(send).unwrap();
            for (n, block) in out[..late + 480].chunks_mut(60).enumerate() {
                if n * 60 < late + 240 {
                    assert!(!player.turn_over(&mut next), "{name} {n}");
                }
                player.render(block);
            }
            for (n, x) in out[..late + 480].iter().enumerate() {
                let gone = (n + 1).saturating_sub(late).min(240) as f32 / 240.;
                let level = full * (was * (1. - gone) + now * gone);
                let mut goal = [level * (1. - gone), level * gone];
                if was > now {
                    goal.reverse();
                }
                assert!(near(*x, goal, 1e-5), "{name} {n} {x:?} {goal:?}");
            }
        };
        // The hand takes over, all the way on the other side and louder.
        let old = doc.tracks[0].routing.sends[0].clone();
        let send = &mut doc.tracks[0].routing.sends[0];
        (send.gain, send.gain_points) = (0.9, Default::default());
        send.pan_points = Default::default();
        change(&mut player, &doc, 0.4, 0.9);
        // It lets go.
        doc.tracks[0].routing.sends[0] = old;
        change(&mut player, &doc, 0.9, 0.4);
        // Nothing waits for a fade when it goes on from elsewhere.
        let old = doc.tracks[0].routing.sends[0].clone();
        let mut hand = old.clone();
        (hand.gain_points, hand.pan_points) = Default::default();
        assert!(player.turn_over(&mut curves(&hand).unwrap()));
        player.cut_over(&mut curves(&old).unwrap());
        player.seek(0);
        player.render(&mut out);
        assert!(near(out[4_095], [full * 0.4, 0.], 1e-5), "{name}");
    }
    Ok(())
}
#[test]
fn automation_that_does_not_fit_its_send_is_refused() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    let send = Send {
        bus: "Bus".into(),
        gain: 1.,
        ..Default::default()
    };
    doc.tracks[0].routing.sends = vec![send.clone()];
    doc.tracks.push(Track::auxiliary("Bus".into()));
    let player = doc.metered(&path, &mut MediaPool::default())?;
    let delays = player.delays();
    let new = || crate::Curves::new(vec![Default::default(); 2]);
    assert!(new().sends(&delays, [(0, 0, &send)]).is_ok());
    assert!(
        new()
            .sends(&delays, [(0, 0, &send), (0, 0, &send)])
            .is_err()
    );
    let placed = Send {
        pan: Some(pan(0., None)),
        ..send.clone()
    };
    assert!(new().sends(&delays, [(0, 0, &placed)]).is_err());
    assert!(new().sends(&delays, [(0, 1, &send)]).is_err());
    assert!(new().sends(&delays, [(0, usize::MAX, &send)]).is_err());
    // Nor does it change twice if that is told one by one.
    let once = new().sends(&delays, [(0, 0, &send)])?;
    assert!(once.sends(&delays, [(0, 0, &send)]).is_err());
    // One without any is left out.
    assert!(new().sends(&delays, [(1, 0, &send)]).is_ok());
    let send_to_bus = send.clone();
    let loud = Send {
        gain_points: vec![point(0, 1e9)].into(),
        ..send
    };
    assert!(new().sends(&delays, [(0, 0, &loud)]).is_err());
    // Nor is there any place that far behind the sends of another strip.
    doc.tracks.push(Track::auxiliary("Deep".into()));
    let deep = Send {
        bus: "Deep".into(),
        ..send_to_bus.clone()
    };
    doc.tracks[1].routing.sends = vec![deep.clone()];
    let player = doc.metered(&path, &mut MediaPool::default())?;
    let delays = player.delays();
    let three = || crate::Curves::new(vec![Default::default(); 3]);
    assert!(three().sends(&delays, [(1, 0, &deep)]).is_ok());
    assert!(three().sends(&delays, [(1, usize::MAX, &deep)]).is_err());
    doc.tracks.pop();
    doc.tracks[1].routing.sends.clear();
    // A pan with one side is not one with two.
    doc.tracks[0].routing.sends = vec![placed.clone()];
    let player = doc.metered(&path, &mut MediaPool::default())?;
    let delays = player.delays();
    assert!(new().sends(&delays, [(0, 0, &placed)]).is_ok());
    let both = Send {
        pan: Some(pan(0., Some(0.))),
        ..placed.clone()
    };
    assert!(new().sends(&delays, [(0, 0, &both)]).is_err());
    let nowhere = Send {
        pan_points: pinned(2.).into(),
        ..placed
    };
    assert!(new().sends(&delays, [(0, 0, &nowhere)]).is_err());
    Ok(())
}
#[test]
fn a_send_is_found_behind_a_track_that_is_off_and_a_frozen_bus() -> Result<()> {
    let (_dir, path, mut doc) = steady(2);
    let send = |bus: &str| Send {
        bus: bus.into(),
        gain: 1.,
        pre_fader: true,
        ..Default::default()
    };
    doc.tracks[0].props.inactive = true;
    doc.tracks[0].routing.sends = vec![send("Heard")];
    doc.tracks[1].gain = 0.;
    doc.tracks[1].routing.sends = vec![send("Ice"), send("Quiet"), send("Heard")];
    doc.tracks.push(Track::auxiliary("Heard".into()));
    doc.tracks.push(Track::auxiliary("Quiet".into()));
    doc.tracks[3].gain = 0.;
    let mut ice = Track::auxiliary("Ice".into());
    ice.frozen = Some(Box::new(crate::freeze::Frozen {
        more: vec![],
        made: 1,
        lead: 0,
        shift: 0,
        inserts: 0,
        clips: vec![],
    }));
    doc.tracks.push(ice);
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.expect_curves()?;
    player.play();
    let mut out = vec![[0.; 2]; 4_096];
    player.render(&mut out);
    let full = out[4_095][0];
    assert!(full > 0.);
    let low = Send {
        gain_points: vec![point(0, 0.25), point(1, 0.25)].into(),
        ..send("Heard")
    };
    let delays = player.delays();
    let turn = |player: &mut crate::Player, strip, place| -> Result<bool> {
        let new = crate::Curves::new(vec![Default::default(); 5]);
        Ok(player.turn_over(&mut new.sends(&delays, [(strip, place, &low)])?))
    };
    // Those of the one that is off, to the frozen bus and to the quiet one are
    // not heard.
    let turns = [(0, 0, 1.), (1, 0, 1.), (1, 1, 1.), (1, 2, 0.25)];
    for (strip, place, level) in turns {
        assert!(turn(&mut player, strip, place)?);
        player.render(&mut out);
        let now = out[4_095][0];
        assert!((now - full * level).abs() < 1e-5, "{strip} {place} {now}");
    }
    assert!(turn(&mut player, 1, 3).is_err());
    Ok(())
}
#[test]
fn a_hand_glides_after_a_change_ahead_of_the_first_block() -> Result<()> {
    let (_dir, path, mut doc) = steady(1);
    doc.tracks[0].gain = 0.;
    doc.tracks[0].routing.sends = vec![Send {
        bus: "Bus".into(),
        gain: 1.,
        pre_fader: true,
        gain_points: vec![point(0, 0.5), point(1, 0.5)].into(),
        ..Default::default()
    }];
    doc.tracks.push(Track::auxiliary("Bus".into()));
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.lead();
    player.expect_curves()?;
    player.play();
    let mut hand = doc.tracks[0].routing.sends[0].clone();
    hand.gain_points = Default::default();
    let new = crate::Curves::new(vec![Default::default(); 2]);
    let mut new = new.sends(&player.delays(), [(0, 0, &hand)])?;
    assert!(player.turn_over(&mut new));
    let mut out = vec![[0.; 2]; 4_096];
    player.render(&mut out);
    let full = out[4_095][0];
    hand.gain = 0.5;
    doc.tracks[0].routing.sends = vec![hand];
    assert!(player.mixer().set(0, &doc.tracks[0]));
    player.look();
    player.accept();
    player.render(&mut out[..480]);
    assert!(out[0][0] > full * 0.99, "{} {full}", out[0][0]);
    assert!((out[479][0] - full / 2.).abs() < 1e-5);
    Ok(())
}

/// What the controls of a track or a send are asked and told, with all answers.
macro_rules! answers {
    ($of:expr, $kind:ty) => {{
        let of: &mut $kind = &mut $of;
        let mut all = vec![];
        let mut look = |of: &mut $kind| {
            all.push((
                (of.is_automation_off(), of.is_ridden(), of.is_panned()),
                (of.level(), of.level_at(500), of.place(), of.place_at(500)),
                (of.volume(), of.path()),
            ));
        };
        look(of);
        of.put_side(PanSide::Left, &(pan(0.5, Some(0.5)), Default::default()));
        look(of);
        of.stand_side(PanSide::Right, 0.25);
        look(of);
        of.set_level(0.5);
        of.set_place(pan(-0.5, Some(0.75)));
        look(of);
        of.stand(0.125);
        of.stand_at(pan(0., Some(0.)));
        look(of);
        all
    }};
}
#[test]
fn a_send_answers_and_moves_as_a_track_does() {
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    let own = pan(-1., Some(1.));
    let gain_points: Points = vec![point(0, 1.), point(1_000, 0.5)].into();
    let pan_points = places(&[(0, -1., Some(1.), false), (1_000, 0., Some(-1.), false)]);
    for off in [false, true] {
        let still = off.then_some(crate::Still {
            gain: 0.75,
            pan: Some(pan(0.1, Some(0.2))),
        });
        let mut track = Track::auxiliary("Verb".into());
        (track.gain, track.gain_points) = (0.8, gain_points.clone());
        (track.pan, track.pan_points) = (Some(own), pan_points.clone());
        track.props.automation.still = still;
        let mut send = crate::Send {
            gain: 0.8,
            gain_points: gain_points.clone(),
            pan: Some(own),
            pan_points: pan_points.clone(),
            still,
            ..Default::default()
        };
        let (a, b) = (answers!(track, Track), answers!(send, crate::Send));
        assert_eq!(a, b);
        // They do say something else after each of these.
        assert!(a.windows(2).skip(1).all(|w| w[0] != w[1]), "{off}");
        assert_eq!(a[0].0, (off, !off, !off));
    }
}
/// A track with three sends, the second ahead of the fader, and an offset for
/// each of them and for the fader.
fn offsets(doc: &mut Session) {
    use crate::Control;
    let send = |pre_fader| crate::Send {
        bus: "Verb".into(),
        pre_fader,
        ..Default::default()
    };
    doc.tracks[0].routing.sends = [false, true, false].map(send).into();
    doc.tracks[0].props.over = vec![
        (Control::SendRight(2), 1.2),
        (Control::Volume, 2.),
        (Control::SendLevel(1), 3.),
        (Control::SendLeft(0), 1.4),
    ];
    doc.tracks.push(Track::auxiliary("Verb".into()));
}
#[test]
fn group_offsets_move_up_with_their_sends() {
    use crate::Control::*;
    let (_dir, _path, mut doc) = steady(1);
    offsets(&mut doc);
    let after = |slot| {
        let mut track = doc.tracks[0].clone();
        track.remove_send(slot);
        assert_eq!(track.routing.sends.len(), 2);
        track.props.over
    };
    let (volume, left) = ((Volume, 2.), (SendLeft(0), 1.4));
    let (level, right) = ((SendLevel(1), 3.), (SendRight(2), 1.2));
    assert_eq!(after(0), [(SendRight(1), 1.2), volume, (SendLevel(0), 3.)]);
    assert_eq!(after(1), [(SendRight(1), 1.2), volume, left]);
    assert_eq!(after(2), [volume, level, left]);
    let mut track = doc.tracks[0].clone();
    track.keep_sends(|_| true);
    assert_eq!(track.props.over, [right, volume, level, left]);
}
#[test]
fn copies_without_their_sends_have_no_offsets_of_them() -> Result<()> {
    use crate::Control::*;
    let (_dir, path, mut doc) = steady(1);
    offsets(&mut doc);
    let what = crate::Duplicate {
        sends: false,
        ..Default::default()
    };
    let mut copied = doc.clone();
    let made = copied.duplicate_tracks(&BTreeSet::from([0]), &what)?;
    let &copy = made.first().ok_or("no copy")?;
    assert_eq!(copied.tracks[copy].props.over, [(Volume, 2.)]);
    let options = crate::Commit {
        tracks: BTreeSet::from([0]),
        up_to: None,
        range: None,
        consolidate: false,
        volume: false,
        pan: false,
        sends: false,
        groups: true,
        after_last: false,
        source: Default::default(),
    };
    let made = doc.commit_tracks(
        &path,
        &mut MediaPool::default(),
        &options,
        &Default::default(),
        &Default::default(),
    )?;
    let new = &doc.tracks[*made.tracks.first().ok_or("nothing made")?];
    assert!(new.routing.sends.is_empty());
    assert_eq!(new.props.over, [(Volume, 2.)]);
    Ok(())
}
#[test]
fn a_send_goes_from_a_track_with_more_than_controls_reach() {
    use crate::Control::*;
    let (_dir, _path, mut doc) = steady(1);
    let track = &mut doc.tracks[0];
    track.routing.sends = vec![crate::Send::default(); 258];
    track.props.over = vec![(SendLevel(255), 3.), (SendLeft(0), 1.4), (SendLeft(1), 1.2)];
    track.remove_send(0);
    assert_eq!(track.routing.sends.len(), 257);
    assert_eq!(track.props.over, [(SendLevel(254), 3.), (SendLeft(0), 1.2)]);
}
#[test]
fn a_group_moves_its_points_in_relation() -> Result<()> {
    use breakpoints::PointEdit;
    let add = |frame, at| PointEdit::Add { frame, at };
    let near = |a: f32, b: f32| assert!(close(a, b), "{a} {b}");
    let all = [(100, 1.), (200, 1.)];
    let mut doc = session(vec![
        track(1., &all),
        track(0.5, &all),
        track(0.5, &[]),
        track(1., &all),
    ]);
    let others = BTreeSet::from([0, 1, 2]);
    let level = |doc: &Session, i: usize, f| doc.tracks[i].level_at(f);
    let edit = |doc: &mut Session, e| doc.edit_points(0, &others, crate::Control::Volume, &e);
    let quiet = doc.tracks[2].clone();
    edit(
        &mut doc,
        PointEdit::Move {
            from: 200,
            to: 180,
            at: 0.5,
        },
    )?;
    near(level(&doc, 0, 180), 0.5);
    near(level(&doc, 1, 180), 0.25);
    // No point there, and not in the group.
    assert_eq!(doc.tracks[2], quiet);
    assert_eq!(doc.tracks[3].gain_points[1].frame, 200);
    // A new one is put on every curve.
    edit(&mut doc, add(50, None))?;
    edit(&mut doc, add(120, Some(0.5)))?;
    assert!((0..3).all(|i| doc.tracks[i].gain_points.iter().any(|p| p.frame == 50)));
    near(level(&doc, 0, 120), 0.5);
    // One that fails changes nothing.
    let before = doc.clone();
    assert!(edit(&mut doc, PointEdit::Remove { frame: 7 }).is_err());
    assert_eq!(doc, before);
    assert!(
        doc.edit_points(0, &others, crate::Control::SendLevel(0), &add(5, None))
            .is_err()
    );
    assert!(
        doc.edit_points(9, &others, crate::Control::Volume, &add(5, None))
            .is_err()
    );
    Ok(())
}
#[test]
fn a_group_edit_leaves_alone_what_it_cannot_move() -> Result<()> {
    use breakpoints::PointEdit;
    let add = |frame, at| PointEdit::Add { frame, at };
    let moved = |from, to, at| PointEdit::Move { from, to, at };
    let others = BTreeSet::from([1]);
    let volume = crate::Control::Volume;
    let pair = |a: Track, b: Track| session(vec![a, b]);
    let frames = |t: &Track| t.gain_points.iter().map(|p| p.frame).collect::<Vec<_>>();
    // Points that are together stay together, as far as both can go.
    let lead = track(1., &[(200, 1.), (300, 1.)]);
    let mut doc = pair(lead.clone(), track(1., &[(200, 1.), (500, 1.)]));
    assert_eq!(
        doc.edit_points(0, &others, volume, &moved(200, 400, 1.))?,
        0
    );
    assert_eq!(frames(&doc.tracks[0]), [299, 300]);
    assert_eq!(frames(&doc.tracks[1]), [299, 500]);
    let mut doc = pair(track(1., &[(200, 1.)]), track(1., &[(150, 1.), (200, 1.)]));
    doc.edit_points(0, &others, volume, &moved(200, 10, 1.))?;
    assert_eq!(
        (frames(&doc.tracks[0]), frames(&doc.tracks[1])),
        (vec![151], vec![150, 151])
    );
    // One without such a point is told of and does not hold the others up.
    let mut doc = pair(lead.clone(), track(1., &[(250, 1.)]));
    let quiet = doc.tracks[1].clone();
    assert_eq!(
        doc.edit_points(0, &others, volume, &moved(200, 280, 0.5))?,
        1
    );
    assert_eq!(
        (frames(&doc.tracks[0]), &doc.tracks[1]),
        (vec![280, 300], &quiet)
    );
    // So is one without the control.
    let send = crate::Send {
        bus: "Verb".into(),
        gain: 1.,
        ..Default::default()
    };
    doc.tracks[0].routing.sends = vec![send];
    let level = crate::Control::SendLevel(0);
    assert_eq!(doc.edit_points(0, &others, level, &add(70, None))?, 1);
    assert_eq!(
        (
            doc.tracks[0].routing.sends[0].gain_points.len(),
            &doc.tracks[1]
        ),
        (1, &quiet)
    );
    // A new point does not take the place of one that another track has.
    let mut doc = pair(track(1., &[]), track(1., &[(100, 0.5), (200, 1.)]));
    let before = doc.clone();
    assert!(
        doc.edit_points(0, &others, volume, &add(100, Some(0.5)))
            .is_err()
    );
    assert_eq!(doc, before);
    assert_eq!(doc.edit_points(0, &others, volume, &add(100, None))?, 1);
    assert_eq!(
        (frames(&doc.tracks[0]), &doc.tracks[1]),
        (vec![100], &before.tracks[1])
    );
    // A nudge takes the selected points of all along, or of none.
    let nudge = |by| crate::PointEdit::Nudge {
        from: 100,
        to: 150,
        by,
    };
    let mut doc = pair(track(1., &[(100, 1.)]), track(1., &[(120, 1.), (200, 1.)]));
    let before = doc.clone();
    assert!(doc.edit_points(0, &others, volume, &nudge(90)).is_err());
    assert_eq!(doc, before);
    assert_eq!(doc.edit_points(0, &others, volume, &nudge(30))?, 0);
    assert_eq!(
        (frames(&doc.tracks[0]), frames(&doc.tracks[1])),
        (vec![130], vec![150, 200])
    );
    let mut doc = pair(track(1., &[(100, 1.)]), track(1., &[(200, 1.)]));
    assert_eq!(doc.edit_points(0, &others, volume, &nudge(30))?, 1);
    // A fader that is down keeps its curve, which goes along for later.
    let mut doc = pair(track(1., &[(100, 1.)]), track(0., &[(100, 0.5), (200, 2.)]));
    doc.edit_points(0, &others, volume, &moved(100, 100, 0.5))?;
    assert_eq!(doc.tracks[1], track(0., &[(100, 0.25), (200, 2.)]));
    // Nothing is a share of nothing.
    let mut doc = pair(track(1., &[(100, 0.)]), track(1., &[(100, 0.5)]));
    let before = doc.clone();
    assert!(
        doc.edit_points(0, &others, volume, &moved(100, 100, 0.5))
            .is_err()
    );
    assert_eq!(doc, before);
    doc.edit_points(0, &others, volume, &moved(100, 130, 0.))?;
    assert_eq!(doc.tracks[1], track(1., &[(130, 0.5)]));
    doc.edit_points(0, &BTreeSet::new(), volume, &moved(130, 130, 0.5))?;
    assert_eq!(doc.tracks[0], track(1., &[(130, 0.5)]));
    // A loud one is not pulled down to where faders end.
    let mut doc = pair(track(1., &[(100, 0.5)]), track(4., &[(100, 2.), (200, 4.)]));
    doc.edit_points(0, &others, volume, &moved(100, 100, 0.55))?;
    assert!(close(doc.tracks[1].level_at(100), 8.));
    assert_eq!(doc.tracks[1].level_at(200), 16.);
    // Without its last point one of them would be quieter, so none goes.
    let mut doc = pair(track(1., &[(100, 1.)]), track(4., &[(100, 4.)]));
    let before = doc.clone();
    let gone = PointEdit::Remove { frame: 100 };
    assert!(doc.edit_points(0, &others, volume, &gone).is_err());
    assert_eq!(doc, before);
    Ok(())
}
#[test]
fn a_track_edited_alone_still_goes_with_its_other_side() {
    let mut doc = session(vec![track(1., &[]); 3]);
    let mut group = crate::Group::new(1, "Band");
    (group.edit, group.edit_on) = (true, true);
    doc.grouping.groups.push(group);
    for (i, track) in doc.tracks.iter_mut().enumerate() {
        track.props.groups.insert(1);
        track.take = (i < 2).then_some(crate::Take {
            group: 7,
            lane: 0,
            side: i as u8 + 1,
        });
    }
    let with = |what, alone| doc.point_followers(0, what, alone);
    assert_eq!(with(Attribute::Volume, false), BTreeSet::from([1, 2]));
    assert_eq!(with(Attribute::Volume, true), BTreeSet::from([1]));
    assert_eq!(with(Attribute::Pan, true), BTreeSet::new());
}

fn switches(all: &[(u64, bool)]) -> Arc<[MutePoint]> {
    let point = |&(frame, mute)| MutePoint { frame, mute };
    all.iter().map(point).collect()
}
#[test]
fn a_mute_is_written_where_it_was_pressed_and_nowhere_else() {
    // The rule itself: within the moves they count, and elsewhere what was there.
    let olds = [
        (false, switches(&[])),
        (true, switches(&[])),
        (
            false,
            switches(&[(0, false), (30, true), (50, false), (90, true)]),
        ),
        (true, switches(&[(40, true), (61, false)])),
        (false, switches(&[(20, false), (60, true), (70, true)])),
    ];
    let rides: [&[(u64, bool)]; 6] = [
        &[(40, true), (60, true)],
        &[(40, false), (45, true), (60, false)],
        &[(0, true), (60, true)],
        &[(40, true), (40, false), (60, false)],
        &[(40, true), (60, false), (60, true)],
        &[(55, false)],
    ];
    for old in &olds {
        for moves in rides {
            let mut ride = MuteRide::new(moves[0].0, moves[0].1);
            moves[1..].iter().for_each(|m| ride.note(m.0, m.1));
            let new = write_mutes(old, &ride).unwrap();
            assert!(crate::automation::valid_mutes(&new.1), "{old:?} {moves:?}");
            let (from, last) = (moves[0].0, moves[moves.len() - 1].0);
            for frame in 0..120 {
                let hand = moves.iter().rev().find(|m| m.0 <= frame);
                let want = match hand.filter(|_| (from..=last).contains(&frame)) {
                    Some(m) => m.1,
                    None => muted_at((old.0, &old.1), frame),
                };
                let is = muted_at((new.0, &new.1), frame);
                assert_eq!(is, want, "{old:?} {moves:?} at {frame}");
            }
            // Points outside of the moves are somebody's and stay.
            let kept = |p: &&MutePoint| p.frame < from || p.frame > last + 1;
            assert!(old.1.iter().filter(kept).all(|p| new.1.contains(p)));
        }
    }
}
#[test]
fn a_mute_that_never_changed_stays_with_its_button() {
    for on in [false, true] {
        let mut ride = MuteRide::new(10, on);
        ride.note(500, on);
        let old = (on, switches(&[]));
        assert_eq!(write_mutes(&old, &ride).unwrap(), old);
    }
}
#[test]
fn a_mute_goes_on_from_its_last_state_and_never_back() {
    let mut ride = MuteRide::new(100, true);
    ride.note(50, false);
    assert_eq!(ride, MuteRide::new(100, false));
    ride.note(200, true);
    ride.note(300, true);
    ride.restart();
    assert_eq!((ride.last(), &ride), (300, &MuteRide::new(300, true)));
    let end = MuteRide::new(u64::MAX, true);
    assert!(write_mutes(&(false, switches(&[])), &end).is_err());
}
/// Points that hardly turn a side still say at which frame it leaves the edge.
#[test]
fn a_side_that_leaves_the_edge_keeps_its_points() -> Result<()> {
    use breakpoints::{PointEdit, edit_pan};
    let step = 2f32.powi(-24);
    for sign in [1., -1.] {
        let point = |(frame, by): (u64, f32)| PanPoint {
            frame,
            left: -0.5 + frame as f32 / 1_000.,
            right: Some(sign * (1. - by)),
            step: false,
        };
        let all = [
            (0, 0.),
            (100, 0.),
            (200, step),
            (300, 3. * step),
            (900, 0.5),
        ];
        let own = Pan {
            left: 0.,
            right: Some(0.),
            center: 0.,
        };
        let path = (own, all.map(point).into());
        let nudge = PointEdit::Nudge {
            from: 0,
            to: 301,
            by: 50,
        };
        let done = edit_pan(&path, PanSide::Left, &nudge)?;
        for frame in 0..900 {
            let right = |path: &(Pan, Arc<[PanPoint]>)| {
                let pan = pan_at(Some(path.0), &path.1, frame).unwrap();
                pan.right.unwrap()
            };
            let (was, is) = (right(&path), right(&done));
            assert_eq!(was.abs() == 1., is.abs() == 1., "{sign} {frame} {was} {is}");
        }
    }
    Ok(())
}
/// Next to the edge as anywhere: a point that changes nothing goes away with the
/// one on the other side, and so does not come back or stand in the way.
#[test]
fn a_spare_point_beside_the_edge_goes_along() -> Result<()> {
    use breakpoints::{PointEdit, edit_pan};
    for sign in [1., -1.] {
        let point = |(frame, by): (u64, f32)| PanPoint {
            frame,
            left: 0.,
            right: Some(sign * (1. - by)),
            step: false,
        };
        let own = Pan {
            left: 0.,
            right: Some(0.),
            center: 0.,
        };
        let path = (
            own,
            [(0, 0.), (48_000, 0.5), (96_000, 1.)].map(point).into(),
        );
        let frames =
            |path: &(Pan, Arc<[PanPoint]>)| path.1.iter().map(|p| p.frame).collect::<Vec<_>>();
        let gone = edit_pan(&path, PanSide::Left, &PointEdit::Remove { frame: 48_000 })?;
        assert_eq!(frames(&gone), [0, 96_000], "{sign}");
        let nudge = |from, by| PointEdit::Nudge {
            from,
            to: from + 1,
            by,
        };
        let away = edit_pan(&path, PanSide::Left, &nudge(48_000, 100))?;
        assert_eq!(frames(&away), [0, 48_100, 96_000], "{sign}");
        let back = edit_pan(&away, PanSide::Left, &nudge(48_100, -100))?;
        assert_eq!(frames(&back), [0, 48_000, 96_000], "{sign}");
        let right = |path: &(Pan, Arc<[PanPoint]>), frame| {
            let pan = pan_at(Some(path.0), &path.1, frame).unwrap();
            pan.right.unwrap()
        };
        for done in [&gone, &away, &back] {
            for frame in 0..96_100 {
                let (was, is) = (right(&path, frame), right(done, frame));
                assert!((was - is).abs() < 1e-6, "{sign} {frame} {was} {is}");
                assert_eq!(was.abs() == 1., is.abs() == 1., "{sign} {frame}");
            }
        }
    }
    Ok(())
}
