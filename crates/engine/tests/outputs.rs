//! Outputs beside the stereo master.
use brotools_engine::{HardwareOutput, MediaPool, Result, Send, Session, Track, plugins::Insert};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

type Frame = [f32; 2];

fn output(name: &str, first: u16) -> HardwareOutput {
    let name = name.into();
    HardwareOutput {
        name,
        first,
        stereo: true,
        ..Default::default()
    }
}
fn send(bus: &str, gain: f32, pre_fader: bool) -> Send {
    Send {
        bus: bus.into(),
        gain,
        pre_fader,
        ..Default::default()
    }
}
/// Two tracks of noise that never repeats, and the outputs "Cans" and "Desk".
fn session() -> Result<(tempfile::TempDir, PathBuf, Session)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mix.brotools");
    let mut files = vec![];
    for seed in 1..3u32 {
        let file = dir.path().join(format!("T{seed}.wav"));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(&file, spec)?;
        let mut x = seed;
        for _ in 0..4_800 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            w.write_sample((x >> 16) as f32 / 65_536. * 0.4 - 0.2)?;
        }
        w.finalize()?;
        files.push(file);
    }
    let mut doc = Session::stems(&path, &files)?;
    doc.outputs = vec![output("Desk", 4), output("Cans", 2)];
    Ok((dir, path, doc))
}
/// What the master and each output play, from the first sample on.
fn play(doc: &Session, path: &Path, frames: usize, block: usize) -> Result<Vec<Vec<Frame>>> {
    let mut p = doc.prepare(path)?;
    p.open_outputs(block);
    let late = p.latency();
    let mut out = vec![vec![]; 1 + doc.outputs.len()];
    p.play();
    while out[0].len() < frames + late {
        let mut part = vec![[0.; 2]; block];
        p.render(&mut part);
        out[0].extend(part);
        for (i, part) in p.outputs(block) {
            out[1 + i].extend(part);
        }
    }
    for one in out.iter_mut().filter(|o| !o.is_empty()) {
        one.truncate(frames + late);
        one.drain(..late);
    }
    Ok(out)
}
fn near(a: &[Frame], b: &[Frame]) {
    assert_eq!(a.len(), b.len());
    let same = |(a, b): (&Frame, &Frame)| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
    let odd = a.iter().zip(b).position(|p| !same(p));
    assert_eq!(odd, None);
}
#[test]
fn tracks_and_sends_play_into_the_outputs_they_name() -> Result<()> {
    let (_dir, path, doc) = session()?;
    let alone = |i: usize| -> Result<Vec<Frame>> {
        let mut doc = doc.clone();
        doc.tracks[1 - i].mute = true;
        Ok(play(&doc, &path, 6_000, 256)?.swap_remove(0))
    };
    let (first, second) = (alone(0)?, alone(1)?);
    let mut mix = doc.clone();
    mix.tracks[0].routing.output = Some("Desk".into());
    mix.tracks[1].routing.sends = vec![send("Cans", 0.5, true)];
    // Any size of blocks sounds the same.
    for block in [1, 100, 128, 300, 1_024] {
        let all = play(&mix, &path, 6_000, block)?;
        near(&all[0], &second);
        near(&all[1], &first);
        let half = second.iter().map(|x| x.map(|x| x / 2.)).collect::<Vec<_>>();
        near(&all[2], &half);
    }
    // A bounce is the master only, and a player that was not asked keeps none.
    let bounced = path.with_file_name("bounce.wav");
    mix.prepare(&path)?.bounce(&bounced)?;
    let mut wav = hound::WavReader::open(&bounced)?;
    let heard = wav
        .samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let heard = heard.chunks(2).map(|x| [x[0], x[1]]).collect::<Vec<_>>();
    near(&heard, &second[..heard.len()]);
    assert_eq!(mix.prepare(&path)?.outputs(64).count(), 0);
    Ok(())
}
#[test]
fn outputs_stay_in_phase_and_have_the_tails_of_plugins() -> Result<()> {
    let (_dir, path, doc) = session()?;
    let mut late = doc.clone();
    late.tracks[0].inserts = vec![Insert::new("limiter")];
    let want = play(&late, &path, 6_000, 256)?.swap_remove(0);
    // Now the late track goes elsewhere, and the other one waits for it.
    late.tracks[0].routing.output = Some("Desk".into());
    let mut both = play(&late, &path, 6_000, 256)?;
    let desk = std::mem::take(&mut both[1]);
    let sum = both[0]
        .iter()
        .zip(&desk)
        .map(|(a, b)| [a[0] + b[0], a[1] + b[1]]);
    near(&sum.collect::<Vec<_>>(), &want);
    let mut room = Track::auxiliary("Room".into());
    room.inserts = vec![Insert::new("hall")];
    room.routing.output = Some("Cans".into());
    let mut doc = doc;
    doc.tracks.push(room);
    doc.tracks[0].routing.sends = vec![send("Room", 1., false)];
    let all = play(&doc, &path, 12_000, 256)?;
    assert!(all[2][6_000..].iter().flatten().any(|x| x.abs() > 1e-4));
    Ok(())
}
#[test]
fn a_loop_repeats_in_the_outputs_too() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    doc.tracks[0].routing.output = Some("Cans".into());
    for length in [50, 200, 700] {
        let mut p = doc.prepare(&path)?;
        p.open_outputs(4_096);
        p.set_loop(Some(100..100 + length))?;
        p.seek(100);
        p.play();
        p.render(&mut [[0.; 2]; 4_096]);
        let (_, heard) = p.outputs(4_096).next().unwrap();
        let turn = &heard[..length as usize];
        assert!(turn.iter().flatten().any(|x| x.abs() > 0.01));
        for next in heard.chunks_exact(length as usize) {
            near(next, turn);
        }
    }
    Ok(())
}
#[test]
fn outputs_change_with_what_plays_into_them() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    doc.tracks[0].routing.output = Some("Desk".into());
    doc.tracks[1].routing.sends = vec![send("Desk", 1., true), send("Cans", 0.5, true)];
    // They swap names, which must not mix them up.
    doc.set_outputs(vec![
        (Some(0), output("Cans", 4)),
        (Some(1), output("Desk", 2)),
    ])?;
    assert_eq!(doc.tracks[0].routing.output.as_deref(), Some("Cans"));
    let sends = |doc: &Session| {
        let all = doc.tracks[1].routing.sends.iter();
        all.map(|s| (s.bus.clone(), s.gain)).collect::<Vec<_>>()
    };
    assert_eq!(sends(&doc), [("Cans".into(), 1.), ("Desk".into(), 0.5)]);
    let text = serde_json::to_vec(&doc)?;
    assert_eq!(serde_json::from_slice::<Session>(&text)?, doc);
    doc.set_outputs(vec![(Some(1), output("Desk", 2))])?;
    assert_eq!(doc.tracks[0].routing.output, None);
    assert_eq!(sends(&doc), [("Desk".into(), 0.5)]);
    // Names are shared with the buses, in both directions.
    let before = doc.clone();
    for name in ["", " x", "Master", "Desk"] {
        let new = vec![(Some(0), output("Desk", 2)), (None, output(name, 0))];
        assert!(doc.set_outputs(new).is_err(), "{name:?}");
        assert_eq!(doc, before);
    }
    doc.tracks.push(Track::auxiliary("Desk".into()));
    assert!(doc.prepare(&path).is_err());
    Ok(())
}
#[test]
fn live_inputs_reach_the_outputs() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    doc.tracks[0].routing.sends = vec![send("Cans", 0.5, true)];
    let heard = BTreeSet::from([0]);
    let (bare, _) = doc.stripped(&heard);
    let mut strips = bare.live_strips(&path, &mut MediaPool::default(), &heard, 256)?;
    strips.open_outputs(256);
    strips.start(|_| true);
    let [mut out, mut bus] = [[[0.; 2]; 256]; 2];
    for _ in 0..2 {
        let fill = |_: usize, _: usize, x: &mut [Frame]| x.fill([0.25; 2]);
        strips.render(&mut out, &mut bus, None, |_| true, fill);
        let all = strips.outputs(256).collect::<Vec<_>>();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].0, all[0].1), (1, &[[0.125; 2]; 256][..]));
        assert_eq!((out, bus), ([[0.25; 2]; 256], [[0.; 2]; 256]));
    }
    Ok(())
}
#[test]
fn a_key_from_a_track_named_like_an_output_is_that_track() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    doc.tracks[1].name = "Cans".into();
    let mut squeeze = Insert::new("comp");
    squeeze.key = Some("Cans".into());
    doc.tracks[0].inserts = vec![squeeze];
    let plain = play(&doc, &path, 6_000, 256)?;
    doc.tracks[1].routing.sends = vec![send("Cans", 1., true)];
    near(&play(&doc, &path, 6_000, 256)?[0], &plain[0]);
    Ok(())
}
#[test]
fn what_live_inputs_send_to_an_output_never_lands_in_a_bus() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    for t in &mut doc.tracks {
        t.clips.clear();
    }
    doc.minimum_frames = Some(48_000);
    doc.tracks[0].routing.output = Some("Cans".into());
    let heard = BTreeSet::from([0]);
    let (bare, _) = doc.stripped(&heard);
    let mut strips = bare.live_strips(&path, &mut MediaPool::default(), &heard, 256)?;
    strips.open_outputs(256);
    strips.start(|_| true);
    let [mut out, mut bus] = [[[0.; 2]; 256]; 2];
    let fill = |_: usize, _: usize, x: &mut [Frame]| x.fill([0.25; 2]);
    strips.render(&mut out, &mut bus, None, |_| true, fill);
    // The next mix has a bus where the strip of the output was.
    doc.tracks.push(Track::auxiliary("Room".into()));
    let mut player = doc.metered(&path, &mut MediaPool::default())?;
    player.open_outputs(256);
    player.play();
    // It comes in with the first block.
    for _ in 0..3 {
        player.render_with(&mut out, &[&strips.feed]);
        assert_eq!(out, [[0.; 2]; 256]);
    }
    let (at, cans) = player.outputs(256).next().unwrap();
    assert_eq!(at, 1);
    assert!(cans.iter().all(|x| x[0] > 0.2), "{:?}", cans[255]);
    Ok(())
}
#[test]
fn files_have_no_tail_of_what_only_outputs_play() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    let mut room = Track::auxiliary("Room".into());
    room.inserts = vec![Insert::new("hall")];
    room.routing.output = Some("Cans".into());
    doc.tracks.push(room);
    let length = |doc: &Session, name: &str| -> Result<u32> {
        let file = path.with_file_name(name);
        doc.prepare(&path)?.bounce(&file)?;
        Ok(hound::WavReader::open(&file)?.duration())
    };
    let dry = length(&doc, "a.wav")?;
    doc.tracks[0].routing.sends = vec![send("Room", 1., false)];
    assert_eq!(length(&doc, "b.wav")?, dry);
    assert!(doc.prepare(&path)?.tail() > 48_000 / 4);
    doc.tracks[2].routing.output = None;
    assert!(length(&doc, "c.wav")? > dry);
    Ok(())
}
#[test]
fn names_of_outputs_are_taken_for_buses_only() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    doc.outputs.push(output("elsewhere 0", 6));
    doc.tracks.push(Track::auxiliary("Room".into()));
    let rename = |doc: &mut Session, i, name: &str| {
        doc.rename_tracks(&std::collections::BTreeMap::from([(i, name.to_owned())]))
    };
    let before = doc.clone();
    assert!(rename(&mut doc, 2, "Cans").is_err());
    assert_eq!(doc, before);
    rename(&mut doc, 1, "Cans")?;
    rename(&mut doc, 2, "Hall")?;
    doc.prepare(&path)?;
    // Printing a track needs a bus of its own for all others.
    let watch = brotools_engine::Watch::default();
    let reserved = brotools_engine::Reserved::default();
    doc.freeze_tracks(
        &path,
        &mut MediaPool::default(),
        &[(0, None)],
        &reserved,
        &watch,
    )?;
    assert!(doc.tracks[0].frozen.is_some());
    Ok(())
}
#[test]
fn outputs_say_which_ones_they_were() -> Result<()> {
    let (_dir, _, mut doc) = session()?;
    doc.tracks[0].routing.output = Some("Desk".into());
    let before = doc.clone();
    for was in [[Some(2), None], [Some(0), Some(0)]] {
        let new = vec![(was[0], output("A", 2)), (was[1], output("B", 4))];
        assert!(doc.set_outputs(new).is_err());
        assert_eq!(doc, before);
    }
    Ok(())
}
#[test]
fn outputs_hold_only_the_last_block() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    doc.tracks[0].routing.output = Some("Cans".into());
    let mut p = doc.prepare(&path)?;
    p.open_outputs(256);
    p.play();
    p.render(&mut [[0.; 2]; 256]);
    assert_eq!(p.outputs(256).count(), 1);
    p.render(&mut [[0.; 2]; 64]);
    assert_eq!((p.outputs(64).count(), p.outputs(65).count()), (1, 0));
    Ok(())
}
#[test]
fn outputs_can_be_opened_again_for_smaller_blocks() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    doc.outputs = vec![output("Cans", 2)];
    doc.tracks[0].routing.output = Some("Cans".into());
    let mut p = doc.prepare(&path)?;
    p.open_outputs(256);
    p.play();
    p.render(&mut [[0.; 2]; 256]);
    assert_eq!(p.outputs(256).count(), 1);
    p.open_outputs(64);
    // Nothing was played into the new ones yet.
    assert_eq!(p.outputs(64).count(), 0);
    p.render(&mut [[0.; 2]; 64]);
    let heard = p.outputs(64).map(|o| o.1.len()).collect::<Vec<_>>();
    assert_eq!(heard, [64]);
    Ok(())
}
#[test]
fn an_output_is_not_the_track_with_its_name() -> Result<()> {
    let (_dir, _, mut doc) = session()?;
    doc.tracks[0].name = "Cans".into();
    doc.tracks[1].routing.output = Some("Cans".into());
    let heard = doc.heard()?;
    let output = heard.tracks[doc.tracks.len()..].iter();
    let output = output.clone().find(|t| t.name == "Cans").unwrap();
    assert!(!output.is(&doc.tracks[0]) && !doc.tracks[0].is(output));
    // It is the same one wherever it stands.
    assert!(output.is(&output.clone()) && doc.tracks[0].is(&heard.tracks[0]));
    Ok(())
}
/// A send that stays shut carries nothing into the master, and one that opens
/// behind the end does.
#[test]
fn files_have_no_tail_of_what_a_muted_send_holds_back() -> Result<()> {
    use brotools_engine::MutePoint;
    let (_dir, path, mut doc) = session()?;
    let mut echo = Insert::new("moddelay");
    let params = brotools_engine::plugins::spec("moddelay").unwrap().params;
    for (id, value) in [("l_feedback", 90.), ("l_mix", 100.)] {
        echo.set(params.iter().find(|p| p.id == id).unwrap(), value);
    }
    doc.tracks.push(Track::auxiliary("Room".into()));
    doc.tracks[0].inserts = vec![echo];
    doc.tracks[0].routing.output = Some("Cans".into());
    doc.tracks[0].routing.sends = vec![send("Room", 1., false)];
    let end = doc.prepare(&path)?.end();
    let length = |doc: &Session, name: &str| -> Result<u64> {
        let file = path.with_file_name(name);
        doc.prepare(&path)?.bounce(&file)?;
        Ok(hound::WavReader::open(&file)?.duration().into())
    };
    let open = length(&doc, "open.wav")?;
    assert!(open > end + 48_000, "{open}");
    let mut shut = doc.clone();
    shut.tracks[0].routing.sends[0].mute = true;
    let short = length(&shut, "shut.wav")?;
    assert!(short < end + 4_800, "{short} {end}");
    // Playback can still have it opened.
    assert!(shut.prepare(&path)?.tail() > 48_000);
    let mutes = |points: &[(u64, bool)]| {
        let point = |&(frame, mute): &(u64, bool)| MutePoint { frame, mute };
        points.iter().map(point).collect()
    };
    let send = &mut doc.tracks[0].routing.sends[0];
    send.mute_points = mutes(&[(0, false), (100, true)]);
    assert_eq!(length(&doc, "closes.wav")?, short);
    let send = &mut doc.tracks[0].routing.sends[0];
    send.mute_points = mutes(&[(0, true), (end + 4_800, false)]);
    assert_eq!(length(&doc, "opens.wav")?, open);
    // The same for the fader of the strip it goes to, and by hand.
    doc.tracks[0].routing.sends[0].mute_points = Default::default();
    let room = doc.tracks.len() - 1;
    doc.tracks[room].mute = true;
    assert_eq!(length(&doc, "room.wav")?, short);
    let player = doc.prepare(&path)?;
    doc.tracks[room].mute = false;
    assert!(player.mixer().set(room, &doc.tracks[room]));
    let file = path.with_file_name("by hand.wav");
    player.bounce(&file)?;
    let heard = u64::from(hound::WavReader::open(&file)?.duration());
    assert_eq!(heard, open);
    // Whoever turns something else leaves what is shut as it is.
    let player = shut.prepare(&path)?;
    shut.tracks[1].balance = 0.5;
    assert!(player.mixer().set(1, &shut.tracks[1]));
    let file = path.with_file_name("beside.wav");
    player.bounce(&file)?;
    let heard = u64::from(hound::WavReader::open(&file)?.duration());
    assert_eq!(heard, short);
    // A curve that is changed counts as it is then.
    let mut player = doc.prepare(&path)?;
    let zero = brotools_engine::GainPoint {
        frame: 0,
        gain: 0.,
        step: true,
    };
    let curves = |doc: &Session| -> Vec<_> {
        let all = doc.tracks.iter().map(|t| t.gain_points.clone());
        // The output has a strip of its own behind them.
        all.chain([Default::default()]).collect()
    };
    doc.tracks[room].gain_points = [zero, brotools_engine::GainPoint { frame: 1, ..zero }].into();
    assert!(player.turn_over(&mut brotools_engine::Curves::new(curves(&doc))));
    let file = path.with_file_name("curve.wav");
    player.bounce(&file)?;
    let heard = u64::from(hound::WavReader::open(&file)?.duration());
    assert_eq!(heard, short);
    Ok(())
}
#[test]
fn soloed_tracks_play_into_the_path_of_afl_and_pfl() -> Result<()> {
    use brotools_engine::{Listen, SoloMode};
    let (_dir, path, mut doc) = session()?;
    assert!(!serde_json::to_string(&doc)?.contains("listen"));
    // The other track is late, and the soloed one has to stay in time with it.
    doc.tracks[1].inserts = vec![Insert::new("limiter")];
    doc.tracks[0].gain = 0.5;
    let heard = |doc: &Session, on: bool| -> Result<Vec<Vec<Frame>>> {
        let mut p = doc.metered(&path, &mut MediaPool::default())?;
        p.open_outputs(256);
        p.mixer().listen(&doc.grouping.listen, on, |i| i == 0);
        let late = p.latency();
        assert!(late > 0);
        p.play();
        let mut out = vec![vec![]; 2];
        for _ in 0..16 {
            let mut part = vec![[0.; 2]; 256];
            p.render(&mut part);
            out[0].extend(part);
            let desk = p.outputs(256).find(|o| o.0 == 0);
            out[1].extend(desk.map_or(vec![[0.; 2]; 256], |o| o.1.to_vec()));
        }
        // Once it has come in.
        out.iter_mut().for_each(|o| _ = o.drain(..late + 1_000));
        Ok(out)
    };
    let usual = heard(&doc, true)?;
    let mut alone = doc.clone();
    alone.tracks[1].mute = true;
    let alone = heard(&alone, false)?.swap_remove(0);
    let times = |x: f32| alone.iter().map(|f| f.map(|s| s * x)).collect::<Vec<_>>();
    doc.grouping.audition = Some("Desk".into());
    doc.grouping.listen = Listen {
        mode: SoloMode::Afl,
        path: Some(Listen::MASTER.into()),
        afl: -200,
        pfl: 0,
    };
    assert_eq!(
        serde_json::from_str::<Session>(&serde_json::to_string(&doc)?)?,
        doc
    );
    // Behind the fader, and in place of the master.
    near(&heard(&doc, true)?[0], &times(0.1));
    near(&heard(&doc, false)?[0], &usual[0]);
    // Ahead of the fader and the mute, on an output beside the master.
    doc.tracks[0].mute = true;
    let muted = heard(&doc, false)?.swap_remove(0);
    (doc.grouping.listen.mode, doc.grouping.listen.path) = (SoloMode::Pfl, Some("Desk".into()));
    let [master, desk] = &heard(&doc, true)?[..] else {
        panic!("two were asked for");
    };
    near(master, &muted);
    near(desk, &times(2.));
    // The path goes along with its output, and is gone with it.
    doc.set_outputs(vec![(Some(0), output("Big", 4))])?;
    assert_eq!(doc.grouping.listen.path.as_deref(), Some("Big"));
    assert_eq!(doc.grouping.audition.as_deref(), Some("Big"));
    doc.set_outputs(vec![])?;
    assert_eq!(doc.grouping.listen.mode(), SoloMode::Sip);
    assert!(doc.grouping.audition.is_none());
    Ok(())
}
