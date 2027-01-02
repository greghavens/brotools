//! Controls of plug-ins that move over time.
use brotools_engine::{
    AutomationMode, GainPoint, HardwareOutput, MediaPool, Moves, Result, Send, Session, Thin,
    Track,
    midi::{Event, MidiTrack},
    plugins::{BYPASS, CATALOG, Insert, Role, spec},
};
use std::path::{Path, PathBuf};

type Frame = [f32; 2];
const RATE: u32 = 48_000;
const LONG: usize = 48_000;

/// One track that plays a constant level through these.
fn steady(dir: &Path, inserts: Vec<Insert>) -> Result<(PathBuf, Session)> {
    let file = dir.join("one.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&file, spec)?;
    (0..LONG).try_for_each(|_| w.write_sample(0.25f32))?;
    w.finalize()?;
    let path = dir.join("mix.json");
    let mut doc = Session::stems(&path, &[file])?;
    doc.tracks[0].inserts = inserts;
    Ok((path, doc))
}
fn line(points: &[(u64, f32)], step: bool) -> std::sync::Arc<[GainPoint]> {
    let point = |&(frame, gain): &(u64, f32)| GainPoint { frame, gain, step };
    points.iter().map(point).collect()
}
fn spot(plugin: &str, id: &str, value: f32) -> f32 {
    let mut all = spec(plugin).unwrap().params.iter();
    all.find(|p| p.id == id).unwrap().spot(value)
}
fn moved(plugin: &str, id: &str, points: &[(u64, f32)], step: bool) -> Insert {
    let mut insert = Insert::new(plugin);
    let points = points.iter().map(|&(at, v)| (at, spot(plugin, id, v)));
    let points = points.collect::<Vec<_>>();
    insert.moves.insert(id.into(), line(&points, step));
    insert
}
fn play(doc: &Session, path: &Path, from: u64, frames: usize, block: usize) -> Result<Vec<Frame>> {
    let mut p = doc.prepare(path)?;
    p.seek(from);
    p.play();
    let mut out = vec![[0.; 2]; frames];
    out.chunks_mut(block).for_each(|part| p.render(part));
    Ok(out)
}
/// All samples of a file, one channel after the other for each frame.
fn samples(file: &Path) -> Result<Vec<f32>> {
    let mut file = hound::WavReader::open(file)?;
    let most = 2f32.powi(i32::from(file.spec().bits_per_sample) - 1);
    Ok(match file.spec().sample_format {
        hound::SampleFormat::Float => file
            .samples::<f32>()
            .collect::<std::result::Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let all = file.samples::<i32>().map(|x| x.map(|x| x as f32 / most));
            all.collect::<std::result::Result<_, _>>()?
        }
    })
}
/// Against what comes in.
fn db(x: Frame) -> f32 {
    20. * (x[0] / 0.25).abs().max(1e-6).log10()
}
#[track_caller]
fn near(got: f32, want: f32, by: f32) {
    assert!((got - want).abs() <= by, "{got} is not near {want}");
}

#[test]
fn moddelay_link_follows_either_knob_and_restores_the_right_lane() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut echo = moved("moddelay", "r_mix", &[(0, 0.), (1000, 100.)], true);
    let param = |id: &str| {
        spec("moddelay")
            .unwrap()
            .params
            .iter()
            .find(|p| p.id == id)
            .unwrap()
    };
    assert_eq!(spec("moddelay").unwrap().params[23].id, "link");
    assert_eq!(echo.value(param("link")), 0.);
    for (id, v) in [
        ("r_delay", 75.),
        ("r_gain", -6.),
        ("r_invert", 1.),
        ("l_mix", 100.),
        ("link", 1.),
    ] {
        echo.turn(param(id), v);
    }
    echo.turn(param("r_delay"), 100.);
    assert_eq!(echo.value(param("l_delay")), 100.);
    assert_eq!(echo.value(param("r_delay")), 75.);
    for p in spec("moddelay").unwrap().params {
        if let Some(key) = p.id.strip_prefix("r_") {
            let target = echo.linked_control(p);
            if matches!(key, "gain" | "invert") {
                assert_eq!(target.id, p.id);
            } else {
                assert_eq!(target.id.strip_prefix("l_"), Some(key));
            }
        }
    }
    let (path, doc) = steady(dir.path(), vec![echo.clone()])?;
    doc.save_new(&path)?;
    let mut doc = Session::load(&path)?;
    let linked = play(&doc, &path, 0, 6000, 123)?;
    let right = -0.25 * 10f32.powf(-6. / 20.);
    for n in [0, 2000, 3000, 4799, 4800, 5000] {
        let on = f32::from(n >= 4800);
        near(linked[n][0], on * 0.25, 1e-5);
        near(linked[n][1], on * right, 1e-5);
    }
    let own = &mut doc.tracks[0].inserts[0];
    own.turn(param("link"), 0.);
    assert_eq!(own.moves, echo.moves);
    assert_eq!(own.value(param("r_delay")), 75.);
    let path = dir.path().join("unlinked.brotools");
    doc.save_new(&path)?;
    let doc = Session::load(&path)?;
    let saved = &doc.tracks[0].inserts[0];
    assert_eq!(saved.moves, echo.moves);
    assert_eq!(saved.value(param("link")), 0.);
    assert_eq!(saved.value(param("l_delay")), 100.);
    assert_eq!(saved.value(param("r_delay")), 75.);
    let apart = play(&doc, &path, 0, 6000, 77)?;
    near(apart[0][1], right, 1e-5);
    // Leave the wet/dry control time to settle before the right echo at 3600.
    near(apart[3200][1], 0., 1e-5);
    near(apart[4200][1], right, 1e-5);
    near(apart[4200][0], 0., 1e-5);
    Ok(())
}
#[test]
fn stereo_balance_follows_every_frame_of_an_edited_lane() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mix.brotools");
    let audio = dir.path().join("stereo.wav");
    let mut writer = hound::WavWriter::create(
        &audio,
        hound::WavSpec {
            channels: 2,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for _ in 0..512 {
        writer.write_sample(0.25f32)?;
        writer.write_sample(-0.5f32)?;
    }
    writer.finalize()?;
    let mut doc = Session::stems(&path, &[audio])?;
    let mut insert = moved(
        "balance",
        "position",
        &[(0, -1.), (33, 1.), (67, -0.5), (103, 0.)],
        false,
    );
    let lane = insert.moves.get_mut("position").unwrap();
    std::sync::Arc::make_mut(lane)[1].step = true;
    *lane = brotools_engine::edit_spots(
        lane,
        0.5,
        false,
        &brotools_engine::PointEdit::Move {
            from: 103,
            to: 103,
            at: 0.75,
        },
    )?;
    doc.tracks[0].inserts.push(insert);
    doc.save_new(&path)?;
    let restored = Session::load(&path)?;
    assert_eq!(restored, doc);
    let out = play(&restored, &path, 0, 256, 79)?;
    assert_eq!(out, play(&restored, &path, 0, 256, 1)?);
    for start in [15, 33, 66, 67, 94] {
        assert_eq!(
            out[start..start + 80],
            play(&restored, &path, start as u64, 80, 23)?
        );
    }
    for (frame, sample) in out.iter().enumerate() {
        let position = match frame {
            0..33 => -1. + 2. * frame as f32 / 33.,
            33..67 => 1.,
            67..103 => -0.5 + (frame - 67) as f32 / 36.,
            _ => 0.5,
        };
        near(sample[0], 0.25 * (1. - position.max(0.)), 1e-7);
        near(sample[1], -0.5 * (1. + position.min(0.)), 1e-7);
    }
    Ok(())
}

#[test]
fn a_control_follows_its_line_wherever_playback_starts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ramp = moved("trim", "gain", &[(0, -24.), (40_000, 0.)], false);
    let (path, doc) = steady(dir.path(), vec![ramp])?;
    let whole = play(&doc, &path, 0, LONG, 512)?;
    for at in [0, 10_000, 20_000, 30_000] {
        near(db(whole[at]), -24. + at as f32 * 24. / 40_000., 0.2);
    }
    near(db(whole[45_000]), 0., 0.01);
    // It opens where the line is, and does not glide there.
    let late = play(&doc, &path, 20_000, 4_000, 512)?;
    near(db(late[0]), -12., 0.05);
    near(db(late[3_000]), db(whole[23_000]), 0.05);
    Ok(())
}

#[test]
fn blocks_of_any_size_sound_the_same() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = vec![
        moved(
            "trim",
            "gain",
            &[(0, -24.), (20_000, 0.), (30_000, -12.)],
            false,
        ),
        moved("trim", "mute", &[(0, 0.), (25_003, 1.), (26_001, 0.)], true),
    ];
    let (path, doc) = steady(dir.path(), all)?;
    let whole = play(&doc, &path, 0, LONG, 512)?;
    for block in [1, 37, 64, 1_000] {
        assert!(play(&doc, &path, 0, LONG, block)? == whole, "{block}");
    }
    Ok(())
}

#[test]
fn a_bounce_has_the_same_moves() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ramp = moved("trim", "gain", &[(0, -24.), (40_000, 0.)], false);
    let (path, doc) = steady(dir.path(), vec![ramp])?;
    let out = dir.path().join("out.wav");
    doc.prepare(&path)?.bounce(&out)?;
    let heard = play(&doc, &path, 0, LONG, 512)?;
    let made = samples(&out)?;
    for at in (0..LONG).step_by(997) {
        near(made[at * 2], heard[at][0], 1e-3);
    }
    Ok(())
}

#[test]
fn a_reverb_that_grows_rings_out_in_files_too() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let grows = moved("verb", "decay", &[(0, 0.2), (40_000, 3.)], false);
    let (path, doc) = steady(dir.path(), vec![grows])?;
    let mut long = doc.clone();
    long.tracks[0].inserts[0] = doc.tracks[0].inserts[0].at(LONG as u64);
    let frames = |doc: &Session, name: &str| -> Result<[u32; 2]> {
        let out = dir.path().join(format!("{name}.wav"));
        doc.prepare(&path)?.bounce(&out)?;
        let stems = dir.path().join(name);
        doc.print_stems(&path, &stems, None, &mut MediaPool::default())?;
        let length = |f: &Path| -> Result<u32> { Ok(hound::WavReader::open(f)?.duration()) };
        Ok([length(&out)?, length(&stems.join("Audio/000001.wav"))?])
    };
    let own = frames(&doc, "own")?;
    assert_eq!(own, frames(&long, "long")?);
    assert!(own[0] > LONG as u32 + 2 * RATE);
    // It still begins with the short one.
    let heard = play(&doc, &path, 0, LONG, 512)?;
    let made = samples(&dir.path().join("own.wav"))?;
    for at in (0..LONG).step_by(997) {
        near(made[at * 2], heard[at][0], 1e-3);
    }
    Ok(())
}

#[test]
fn a_growing_reverb_beside_the_master_adds_nothing_to_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = steady(dir.path(), vec![])?;
    let length = |doc: &Session| -> Result<u64> {
        let out = tempfile::tempdir()?;
        let file = out.path().join("out.wav");
        doc.prepare(&path)?.bounce(&file)?;
        Ok(hound::WavReader::open(&file)?.duration().into())
    };
    let dry = length(&doc)?;
    doc.outputs = vec![HardwareOutput {
        name: "Cans".into(),
        first: 2,
        stereo: true,
        wide: None,
        apart: false,
    }];
    let mut room = Track::auxiliary("Room".into());
    room.inserts = vec![moved("verb", "decay", &[(0, 0.2), (40_000, 3.)], false)];
    room.routing.output = Some("Cans".into());
    doc.tracks.push(room);
    doc.tracks[0].routing.sends = vec![Send {
        bus: "Room".into(),
        gain: 1.,
        ..Default::default()
    }];
    let grown = |doc: &Session| {
        let mut doc = doc.clone();
        let room = &mut doc.tracks[1].inserts[0];
        *room = room.at(LONG as u64);
        doc
    };
    // Playback goes on until the output is silent, and a file does not.
    let rings = doc.prepare(&path)?.tail();
    assert!(rings > 2 * u64::from(RATE), "{rings}");
    assert_eq!(rings, grown(&doc).prepare(&path)?.tail());
    assert_eq!(length(&doc)?, dry);
    // In the master it counts in both, for as long as it is by the end.
    doc.tracks[1].routing.output = None;
    let long = length(&doc)?;
    assert!(long > dry + 2 * u64::from(RATE), "{long}");
    assert_eq!(long, length(&grown(&doc))?);
    Ok(())
}

/// A bounce is what plays, from the first frame to where nothing is heard any
/// more. Returns how long it is.
#[track_caller]
fn ends_as_it_plays(doc: &Session, path: &Path) -> Result<usize> {
    let out = tempfile::tempdir()?;
    let file = out.path().join("out.wav");
    doc.prepare(path)?.bounce(&file)?;
    let made = samples(&file)?;
    let long = made.len() / 2;
    for block in [64, 997] {
        let heard = play(doc, path, 0, long + 4 * RATE as usize, block)?;
        for (n, x) in heard.iter().enumerate() {
            let own = made.get(n * 2).copied().unwrap_or(0.);
            assert!((own - x[0]).abs() < 1e-3, "{own} and {} at {n}", x[0]);
        }
    }
    Ok(long)
}

#[test]
fn what_rings_on_keeps_moving_in_files_too() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let end = LONG as u64;
    let grows = [(0, 0.5), (end, 0.5), (end + 4_000, 2.)];
    let mute = [(0, 0.), (end + 30_000, 1.)];
    let all = vec![
        moved("verb", "decay", &grows, false),
        moved("trim", "mute", &mute, true),
    ];
    let (path, mut doc) = steady(dir.path(), all)?;
    ends_as_it_plays(&doc, &path)?;
    let heard = play(&doc, &path, 0, LONG + 60_000, 512)?;
    assert!(heard[LONG + 25_000][0].abs() > 1e-4);
    assert!(heard[LONG + 35_000..].iter().all(|x| x[0].abs() < 1e-6));
    // It has a part that is still on its way when the last sample comes.
    for at in [end, end - 1, end - 20, end - 3_000] {
        let off = moved("verb", "mix", &[(0, 100.), (at, 0.)], true);
        doc.tracks[0].inserts = vec![off];
        assert!(ends_as_it_plays(&doc, &path)? > LONG);
    }
    Ok(())
}
#[test]
fn nothing_starts_as_it_will_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let faster = moved("rotor", "speed", &[(0, 1.), (40_000, 2.)], true);
    let (path, mut doc) = steady(dir.path(), vec![faster])?;
    ends_as_it_plays(&doc, &path)?;
    // Both start as one that never gets any faster.
    let own = play(&doc, &path, 0, 40_000, 512)?;
    doc.tracks[0].inserts[0].moves.clear();
    assert!(own == play(&doc, &path, 0, 40_000, 512)?);
    Ok(())
}
#[test]
fn a_note_rings_as_it_was_struck() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut soon = moved("layers", "release", &[(0, 100.), (20_000, -100.)], true);
    let sound = spec("layers").unwrap().params.iter();
    let sound = sound.clone().find(|p| p.id == "a_sound").unwrap();
    let pad = sound.choices.iter().position(|c| c.contains("ad")).unwrap();
    soon.set(sound, pad as f32);
    let (path, mut doc) = steady(dir.path(), vec![soon])?;
    let mut midi = MidiTrack::empty(480, "Keys");
    let all = std::sync::Arc::make_mut(&mut midi.events);
    let mut end = all.pop().unwrap();
    for (tick, status, level) in [(0, 0x90, 100), (950, 0x80, 0)] {
        all.push(Event {
            tick,
            status,
            meta: None,
            data: vec![60, level],
            was: None,
        });
    }
    end.tick = 960;
    all.push(end);
    let keys = &mut doc.tracks[0];
    keys.clips.clear();
    keys.midi = Some(midi);
    let long = ends_as_it_plays(&doc, &path)?;
    let short = {
        let mut doc = doc.clone();
        doc.tracks[0].inserts[0] = doc.tracks[0].inserts[0].at(LONG as u64);
        ends_as_it_plays(&doc, &path)?
    };
    assert!(long > short + 4_000, "{long} and {short}");
    Ok(())
}
#[test]
fn what_stays_bypassed_adds_no_silence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut hall = moved("verb", "decay", &[(0, 60.)], false);
    hall.moves.insert(BYPASS.into(), line(&[(0, 1.)], true));
    let (path, doc) = steady(dir.path(), vec![hall])?;
    let long = ends_as_it_plays(&doc, &path)?;
    assert!(long <= LONG + RATE as usize / 4, "{long}");
    Ok(())
}
#[test]
fn a_loop_moves_delayed_audio_by_where_it_comes_from() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut pitch = Insert::new("pitch");
    let grain = spec("pitch").unwrap().params.iter();
    let grain = grain.clone().find(|p| p.structural).unwrap();
    pitch.set(grain, 40.);
    let mute = moved("trim", "mute", &[(0, 0.), (18_000, 1.), (20_000, 0.)], true);
    let (path, doc) = steady(dir.path(), vec![pitch, mute])?;
    let mut p = doc.prepare(&path)?;
    p.set_loop(Some(10_000..20_000))?;
    p.seek(10_000);
    p.play();
    let mut out = vec![[0.; 2]; 40_000];
    out.chunks_mut(512).for_each(|part| p.render(part));
    // Two whole rounds, once the delay is full.
    let quiet = out[20_000..].iter().filter(|x| x[0].abs() < 0.01).count();
    assert!(quiet.abs_diff(4_000) < 200, "{quiet}");
    Ok(())
}
#[test]
fn switches_are_never_thinned() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let near = [(0, 0.4999), (24_000, 0.5001), (48_000, 0.4999)];
    let mut own = moved(
        "trim",
        "gain",
        &[(0, -24.), (20_000, -12.), (40_000, 0.)],
        false,
    );
    own.moves.insert(BYPASS.into(), line(&near, false));
    own.moves.insert("mute".into(), line(&near, false));
    let (_, mut doc) = steady(dir.path(), vec![own.clone()])?;
    let all = [0].into();
    for degree in [Thin::Little, Thin::Most] {
        doc.thin_automation(&all, 0..50_000, Moves::Plugins, degree)?;
        let now = &doc.tracks[0].inserts[0].moves;
        assert_eq!(now[BYPASS], own.moves[BYPASS]);
        assert_eq!(now["mute"], own.moves["mute"]);
        assert_eq!(now["gain"].len(), 2);
    }
    Ok(())
}
#[test]
fn moves_that_do_not_count_yet_are_checked_too() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut pitch = Insert::new("pitch");
    let grain = spec("pitch").unwrap().params.iter();
    let grain = grain.clone().find(|p| p.structural).unwrap();
    pitch.moves.insert(grain.id.into(), line(&[(0, 0.5)], true));
    let mut odd = moved("trim", "gain", &[(0, 0.)], true);
    odd.moves
        .insert("gain".into(), line(&[(9, 0.5), (3, 0.5)], true));
    for bad in [pitch, odd] {
        let (path, mut doc) = steady(dir.path(), vec![])?;
        doc.set_automation(0, AutomationMode::Off, 0)?;
        doc.prepare(&path)?;
        doc.tracks[0].inserts = vec![bad.clone()];
        assert!(doc.prepare(&path).is_err());
        assert!(doc.save_new(&dir.path().join("new.brotools")).is_err());
        let (path, mut doc) = steady(dir.path(), vec![bad])?;
        doc.tracks[0].props.inactive = true;
        assert!(doc.prepare(&path).is_err());
        // Nobody can tell what one from somewhere else may do.
        doc.tracks[0].inserts[0].plugin = "from elsewhere".into();
        doc.prepare(&path)?;
    }
    Ok(())
}

#[test]
fn a_switch_jumps_and_has_nothing_in_between() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Drawn as a slope, it still turns in one go.
    let slope = moved("trim", "mute", &[(10_000, 0.), (20_000, 1.)], false);
    let (path, doc) = steady(dir.path(), vec![slope])?;
    let out = play(&doc, &path, 0, LONG, 512)?;
    near(db(out[14_900]), 0., 0.01);
    assert!(out[17_000][0].abs() < 1e-4);
    Ok(())
}

#[test]
fn the_bypass_moves_too() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut trim = Insert::new("trim");
    trim.params.insert("gain".into(), -12.);
    trim.moves.insert(
        BYPASS.into(),
        line(&[(0, 0.), (20_000, 1.), (30_000, 0.)], true),
    );
    let (path, doc) = steady(dir.path(), vec![trim])?;
    let out = play(&doc, &path, 0, LONG, 512)?;
    near(db(out[19_000]), -12., 0.05);
    near(db(out[25_000]), 0., 0.05);
    near(db(out[35_000]), -12., 0.05);
    assert!(
        !CATALOG
            .iter()
            .flat_map(|s| s.params)
            .any(|p| p.id == BYPASS)
    );
    Ok(())
}

#[test]
fn a_delay_ahead_of_it_shifts_the_moves_with_the_audio() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut pitch = Insert::new("pitch");
    let grain = spec("pitch").unwrap().params.iter();
    let grain = grain.clone().find(|p| p.structural).unwrap();
    pitch.set(grain, 40.);
    let mute = moved("trim", "mute", &[(0, 1.), (20_000, 0.)], true);
    let (path, mut doc) = steady(dir.path(), vec![pitch, mute.clone()])?;
    // A second track without any delay is held up as long.
    let mut plain = doc.tracks[0].clone();
    (plain.name, plain.inserts) = ("Plain".into(), vec![mute]);
    doc.tracks.push(plain);
    let opens = |doc: &Session| -> Result<usize> {
        let out = play(doc, &path, 0, LONG, 512)?;
        Ok(out.iter().position(|x| x[0].abs() > 0.01).unwrap())
    };
    let mut alone = doc.clone();
    alone.tracks[1].mute = true;
    let first = opens(&alone)?;
    alone.tracks[1].mute = false;
    alone.tracks[0].mute = true;
    let second = opens(&alone)?;
    assert!(first.abs_diff(second) <= 64, "{first} and {second}");
    Ok(())
}

#[test]
fn off_leaves_controls_where_they_were() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ramp = moved("trim", "gain", &[(0, -24.), (40_000, 0.)], false);
    let (path, mut doc) = steady(dir.path(), vec![ramp])?;
    doc.set_automation(0, AutomationMode::Off, 20_000)?;
    let out = play(&doc, &path, 0, LONG, 512)?;
    for at in [0, 10_000, 45_000] {
        near(db(out[at]), -12., 0.02);
    }
    assert!(doc.tracks[0].inserts[0].is_ridden());
    doc.set_automation(0, AutomationMode::Read, 0)?;
    let out = play(&doc, &path, 0, LONG, 512)?;
    near(db(out[45_000]), 0., 0.02);
    Ok(())
}

#[test]
fn a_running_player_can_have_a_control_taken_over() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut ramp = moved("trim", "gain", &[(0, -24.), (40_000, 0.)], false);
    ramp.moves.insert(BYPASS.into(), line(&[(0, 0.)], true));
    let (path, doc) = steady(dir.path(), vec![ramp.clone()])?;
    let mut p = doc.prepare(&path)?;
    let live = p.controls()[0][0].clone().unwrap();
    p.play();
    let mut out = vec![[0.; 2]; 20_000];
    out[..10_000]
        .chunks_mut(100)
        .for_each(|part| p.render(part));
    // Without its points it goes by its setting, whatever was prepared.
    let mut held = ramp.clone();
    held.moves.remove("gain");
    held.params.insert("gain".into(), -3.);
    live.update(&held);
    out[10_000..]
        .chunks_mut(100)
        .for_each(|part| p.render(part));
    near(db(out[9_900]), -18., 0.2);
    near(db(out[15_000]), -3., 0.05);
    // It gets there in small steps, like a knob that is turned.
    let steps = out[9_000..].windows(2).map(|w| (w[1][0] - w[0][0]).abs());
    assert!(steps.fold(0., f32::max) < 0.03);
    held.moves.remove(BYPASS);
    held.bypass = true;
    live.update(&held);
    out.chunks_mut(100).for_each(|part| p.render(part));
    near(db(out[10_000]), 0., 0.01);
    // Given back, it goes on by its line.
    live.update(&ramp);
    let mut out = vec![[0.; 2]; 2_000];
    p.render(&mut out);
    near(db(out[1_999]), 0., 0.05);
    Ok(())
}

#[test]
fn sessions_without_moves_are_written_as_before() -> Result<()> {
    let old = r#"{"plugin":"trim","params":{"gain":-6.0}}"#;
    let insert: Insert = serde_json::from_str(old)?;
    assert_eq!(serde_json::to_string(&insert)?, old);
    let ramp = moved("eq1", "freq", &[(0, 100.), (900, 5_000.)], false);
    let again: Insert = serde_json::from_str(&serde_json::to_string(&ramp)?)?;
    assert_eq!(again, ramp);
    Ok(())
}

#[test]
fn what_cannot_move_is_refused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = steady(dir.path(), vec![])?;
    let mut check = |insert: Insert| {
        doc.tracks[0].inserts = vec![insert];
        doc.prepare(&path).is_ok()
    };
    let with = |plugin: &str, id: &str, points: &[(u64, f32)]| {
        let mut insert = Insert::new(plugin);
        insert.moves.insert(id.into(), line(points, false));
        insert
    };
    assert!(check(with("trim", "gain", &[(0, 0.), (9, 1.)])));
    assert!(!check(with("trim", "nothing", &[(0, 0.)])));
    assert!(!check(with("gate", "look_ahead", &[(0, 0.)])));
    assert!(!check(with("trim", "gain", &[(0, 1.1)])));
    assert!(!check(with("trim", "gain", &[(0, f32::NAN)])));
    assert!(!check(with("trim", "gain", &[(9, 0.), (9, 1.)])));
    let notes = CATALOG.iter().find(|s| s.role == Role::Notes).unwrap();
    assert!(!check(with(notes.id, BYPASS, &[(0, 0.)])));
    Ok(())
}

#[test]
fn every_control_comes_back_from_its_place() {
    for p in CATALOG.iter().flat_map(|s| s.params) {
        for value in [p.min, p.default, p.max] {
            let back = p.at(p.spot(value));
            let near = (back - value).abs() <= (p.max - p.min) * 1e-5;
            assert!(near, "{} {value} became {back}", p.id);
        }
    }
}

#[test]
fn edits_of_a_range_take_the_moves_along() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ramp = moved("trim", "gain", &[(0, -24.), (40_000, 0.)], false);
    let (_, doc) = steady(dir.path(), vec![ramp.clone(), ramp])?;
    let at = |doc: &Session, slot: usize, frame: u64| {
        let now = doc.tracks[0].inserts[slot].at(frame);
        now.params.get("gain").copied().unwrap_or(0.)
    };
    let all = [0].into();
    let part = doc.copy_automation(0, 10_000..20_000, Moves::Plugins)?;
    let mut next = doc.clone();
    assert!(next.paste_automation(&[(0, &part)], 30_000..40_000)?);
    for slot in 0..2 {
        near(at(&next, slot, 30_000), -18., 0.01);
        near(at(&next, slot, 35_000), -15., 0.01);
        near(at(&next, slot, 20_000), -12., 0.01);
    }
    let mut next = doc.clone();
    assert!(next.close_automation(&all, 0..10_000)?);
    near(at(&next, 0, 0), -18., 0.01);
    let mut next = doc.clone();
    assert!(next.open_automation(&all, 20_000, 5_000)?);
    near(at(&next, 0, 30_000), at(&doc, 0, 25_000), 0.01);
    // The volume edits leave plug-ins alone, and the other way round.
    let mut next = doc.clone();
    assert!(!next.clear_automation(&all, 0..50_000, Moves::Volume)?);
    // Both ends keep their values, with a straight line in between.
    assert!(next.clear_automation(&all, 0..50_000, Moves::Plugins)?);
    near(at(&next, 0, 0), -24., 0.01);
    near(at(&doc, 0, 25_000), -9., 0.01);
    near(at(&next, 0, 25_000), -12., 0.01);
    Ok(())
}
/// A short click as the last sound, and these behind it.
fn click(dir: &Path, inserts: Vec<Insert>) -> Result<(PathBuf, Session)> {
    let (path, mut doc) = steady(dir, inserts)?;
    let file = dir.join("click.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(&file, spec)?;
    for n in 0..LONG {
        w.write_sample(if n > LONG - 200 { 0.5f32 } else { 0. })?;
    }
    w.finalize()?;
    let made = Session::stems(&path, &[file])?;
    let old = std::mem::replace(&mut doc.tracks[0], made.tracks[0].clone());
    doc.tracks[0].inserts = old.inserts;
    Ok((path, doc))
}
/// Neither of them alone would have it ring.
#[test]
fn an_echo_that_two_controls_make_together_is_not_cut_off() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let end = LONG as u64;
    for turn in [end - 9_600, end + 4_800] {
        let mut echo = moved("moddelay", "l_delay", &[(0, 0.), (turn, 500.)], true);
        let mix = moved("moddelay", "l_mix", &[(0, 0.), (turn, 100.)], true);
        echo.moves.extend(mix.moves);
        for (id, value) in [("r_mix", 0.), ("r_delay", 0.)] {
            let all = spec("moddelay").unwrap().params.iter();
            echo.set(all.clone().find(|p| p.id == id).unwrap(), value);
        }
        let (path, doc) = click(dir.path(), vec![echo])?;
        let long = ends_as_it_plays(&doc, &path)?;
        let heard = play(&doc, &path, 0, LONG + 30_000, 512)?;
        let echo = &heard[LONG + 23_800..LONG + 24_000];
        assert!(echo.iter().any(|x| x[0].abs() > 0.1), "{turn}");
        assert!(long >= LONG + 24_000, "{long}");
        // Nor is it silent for much longer.
        assert!(long < LONG + 72_000, "{long}");
    }
    Ok(())
}
#[test]
fn a_bypass_that_opens_again_lets_out_what_still_rings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let end = LONG as u64;
    let shut = [(0, 0.), (end + 2_400, 1.), (end + 48_000, 0.)];
    for (first, opens) in [(0., true), (1., true), (1., false)] {
        let mut hall = moved("verb", "decay", &[(0, 8.)], false);
        let mut shut = shut.to_vec();
        shut[0].1 = first;
        if !opens {
            shut.pop();
        }
        hall.moves.insert(BYPASS.into(), line(&shut, true));
        let (path, doc) = steady(dir.path(), vec![hall])?;
        let long = ends_as_it_plays(&doc, &path)?;
        assert_eq!(long > LONG + 96_000, opens, "{long}");
    }
    Ok(())
}
#[test]
fn a_pre_roll_begins_with_the_settings_of_its_first_frame() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let louder = || moved("trim", "gain", &[(0, -24.), (20_000, 0.)], true);
    let mut late = Insert::new("pitch");
    let grain = spec("pitch").unwrap().params.iter();
    late.set(grain.clone().find(|p| p.structural).unwrap(), 40.);
    let faster = moved("rotor", "speed", &[(0, 1.), (20_000, 2.)], true);
    for chain in [vec![louder()], vec![late, louder()], vec![faster]] {
        let (path, doc) = steady(dir.path(), chain)?;
        let from = |ahead: bool| -> Result<Vec<Frame>> {
            let mut p = doc.prepare(&path)?;
            match ahead {
                true => {
                    p.set_loop(Some(20_000..40_000))?;
                    p.approach(12_000);
                }
                false => p.seek(12_000),
            }
            p.play();
            let mut out = vec![[0.; 2]; 7_000];
            out.chunks_mut(256).for_each(|part| p.render(part));
            Ok(out)
        };
        assert!(from(true)? == from(false)?);
    }
    Ok(())
}
/// Halfway is on, as playback reads it.
#[test]
fn an_echo_through_a_key_that_is_listened_to_is_whole() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let echo = || {
        let mut echo = Insert::new("moddelay");
        for (id, value) in [
            ("l_delay", 500.),
            ("l_mix", 100.),
            ("r_delay", 500.),
            ("r_mix", 100.),
        ] {
            let all = spec("moddelay").unwrap().params.iter();
            echo.set(all.clone().find(|p| p.id == id).unwrap(), value);
        }
        echo
    };
    let (path, mut doc) = click(dir.path(), vec![echo()])?;
    let mut other = doc.tracks[0].clone();
    other.name = "Listens".into();
    let mut comp = Insert::new("comp");
    comp.key = Some(doc.tracks[0].name.clone());
    let half = GainPoint {
        frame: 0,
        gain: 0.5,
        step: true,
    };
    comp.moves.insert("key_listen".into(), [half].into());
    other.inserts = vec![comp, echo()];
    doc.tracks[0].gain = 0.;
    doc.tracks.push(other);
    let long = ends_as_it_plays(&doc, &path)?;
    assert!(long >= LONG + 48_000, "{long}");
    let heard = play(&doc, &path, 0, LONG + 50_000, 512)?;
    let echo = &heard[LONG + 47_800..LONG + 48_000];
    assert!(echo.iter().any(|x| x[0].abs() > 0.05));
    Ok(())
}
/// It goes round inside unheard, and is let out as it stops doing so.
#[test]
fn what_goes_round_inside_is_heard_once_it_is_let_out() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let late = LONG as u64 + 24_000;
    let mut echo = moved("moddelay", "l_feedback", &[(0, 90.), (late, 0.)], true);
    let mix = moved("moddelay", "l_mix", &[(0, 0.), (late, 100.)], true);
    echo.moves.extend(mix.moves);
    for (id, value) in [("l_delay", 100.), ("r_mix", 0.), ("r_delay", 0.)] {
        let all = spec("moddelay").unwrap().params.iter();
        echo.set(all.clone().find(|p| p.id == id).unwrap(), value);
    }
    let (path, doc) = click(dir.path(), vec![echo])?;
    let long = ends_as_it_plays(&doc, &path)?;
    let heard = play(&doc, &path, 0, LONG + 40_000, 512)?;
    let out = &heard[late as usize + 1_000..];
    assert!(out.iter().any(|x| x[0].abs() > 0.05));
    assert!(long > late as usize + 4_000, "{long}");
    Ok(())
}
/// Settings of the two sides of a delay that is only heard on the left.
fn left_only(echo: &mut Insert, all: &[(&str, f32)]) {
    for &(id, value) in [("r_mix", 0.), ("r_delay", 0.)].iter().chain(all) {
        let params = spec("moddelay").unwrap().params.iter();
        echo.set(params.clone().find(|p| p.id == id).unwrap(), value);
    }
}
/// The line gets longer as it stops to go round, so its tail as such is shorter.
#[test]
fn what_went_round_before_the_line_got_longer_is_whole() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let turn = LONG as u64 + 21_600;
    let mut echo = moved("moddelay", "l_delay", &[(0, 100.), (turn, 1_000.)], true);
    let back = moved("moddelay", "l_feedback", &[(0, 50.), (turn, 0.)], true);
    echo.moves.extend(back.moves);
    left_only(&mut echo, &[("l_mix", 100.)]);
    let (path, doc) = click(dir.path(), vec![echo])?;
    let long = ends_as_it_plays(&doc, &path)?;
    let heard = play(&doc, &path, 0, LONG + 120_000, 512)?;
    let last = heard.iter().rposition(|x| x[0].abs() > 1e-3).unwrap();
    assert!(last > LONG + 60_000 && long > last, "{long} {last}");
    Ok(())
}
/// It is let in just as it is turned down, and glides on the way.
#[test]
fn an_echo_between_a_bypass_and_its_mix_is_whole() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let turn = LONG as u64 + 23_808;
    let mut echo = moved("moddelay", "l_mix", &[(0, 100.), (turn, 0.)], true);
    let shut = line(&[(0, 1.), (turn, 0.)], true);
    echo.moves.insert(BYPASS.into(), shut);
    left_only(&mut echo, &[("l_delay", 500.), ("l_feedback", 0.)]);
    let (path, doc) = click(dir.path(), vec![echo])?;
    let long = ends_as_it_plays(&doc, &path)?;
    let heard = play(&doc, &path, 0, LONG + 40_000, 512)?;
    let last = heard.iter().rposition(|x| x[0].abs() > 1e-4).unwrap();
    assert!(last > LONG + 23_000 && long > last, "{long} {last}");
    Ok(())
}
/// Each part of what came in is read once, however often the delay changes.
#[test]
fn a_delay_that_only_gets_shorter_adds_no_silence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let step = |n: u64| (LONG as u64 + n * 9_600, 500. - n as f32 * 10.);
    let mut all = vec![(0, 500.)];
    all.extend((1..=40).map(step));
    let mut echo = moved("moddelay", "l_delay", &all, true);
    left_only(&mut echo, &[("l_mix", 100.), ("l_feedback", 0.)]);
    let (path, doc) = click(dir.path(), vec![echo])?;
    let long = ends_as_it_plays(&doc, &path)?;
    let heard = play(&doc, &path, 0, LONG + 480_000, 512)?;
    let last = heard.iter().rposition(|x| x[0].abs() > 1e-4).unwrap();
    assert!(long > last && long < LONG + 36_000, "{long} {last}");
    Ok(())
}
/// What new inserts do that those in sessions of before must not, as they only keep what
/// differs from the defaults: one compresses, one limits notes by itself.
#[test]
fn new_inserts_begin_where_old_ones_stay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let set = |insert: &mut Insert, all: &[(&str, f32)]| {
        let params = spec(&insert.plugin).unwrap().params;
        for (id, value) in all {
            insert.turn(params.iter().find(|p| p.id == *id).unwrap(), *value);
        }
    };
    let event = |tick, status: u8, meta: Option<u8>, data: &[u8]| Event {
        tick,
        status,
        meta,
        data: data.into(),
        was: None,
    };
    let (path, mut doc) = steady(dir.path(), vec![])?;
    let mut keys = doc.tracks[0].clone();
    (keys.name, keys.clips) = ("Keys".into(), vec![]);
    let mut midi = MidiTrack::empty(480, "Keys");
    let events = std::sync::Arc::make_mut(&mut midi.events);
    let mut end = events.pop().unwrap();
    for n in 0..4 {
        events.push(event(n * 200, 0x90, None, &[60, 100]));
        events.push(event(n * 200 + 100, 0x80, None, &[60, 0]));
    }
    end.tick = 800;
    events.push(end);
    (keys.midi, keys.mute) = (Some(midi), true);
    doc.tracks.push(keys);
    let level = |doc: &Session| -> Result<f32> { Ok(db(play(doc, &path, 0, LONG, 512)?[40_000])) };
    doc.tracks[0].inserts = vec![Insert::new("multiband")];
    near(level(&doc)?, 0., 0.01);
    doc.tracks[0].inserts = vec![Insert::fresh("multiband")];
    assert!(level(&doc)? < -2.);

    doc.tracks.remove(0);
    doc.tracks[0].mute = false;
    let mut played = |insert: Insert| -> Result<Vec<Frame>> {
        doc.tracks[0].inserts = vec![insert, Insert::new("solo")];
        play(&doc, &path, 0, LONG, 512)
    };
    let plain = played(Insert::fresh("velocitycontrol"))?;
    let mut old = Insert::new("velocitycontrol");
    old.params
        .extend([("limit".into(), 1.), ("limit_high".into(), 30.)]);
    assert!(played(old.clone())? == plain);
    set(&mut old, &[("limit_high", 40.)]);
    let soft = played(old)?;
    let most = |all: &[Frame]| all.iter().fold(0f32, |m, x| m.max(x[0].abs()));
    assert!(most(&soft) < most(&plain) * 0.6);
    Ok(())
}
/// 120 beats a minute, and 60 from the middle of the first beat on.
#[test]
fn what_follows_the_tempo_is_where_the_session_is() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let event = |tick, kind, data: &[u8]| brotools_engine::midi::Event {
        tick,
        status: 0xff,
        meta: Some(kind),
        data: data.into(),
        was: None,
    };
    let with = |plugin: &str, set: &[(&str, f32)]| {
        let mut insert = Insert::new(plugin);
        let all = [("sync", 1.)].into_iter().chain(set.iter().copied());
        insert.params = all.map(|(id, v)| (id.into(), v)).collect();
        insert
    };
    let (path, mut doc) = steady(dir.path(), vec![])?;
    doc.song = Some(std::sync::Arc::new(brotools_engine::Song {
        ppq: 480,
        events: vec![
            event(0, 0x51, &[0x07, 0xa1, 0x20]),
            event(240, 0x51, &[0x0f, 0x42, 0x40]),
        ],
        start: 0,
        spread: vec![],
        was: vec![],
    }));
    let place = |x: Frame| x[1].atan2(x[0]) / std::f32::consts::FRAC_PI_2;
    // A ramp up over each beat, which ends at frame 36,000.
    let ramp = with("autopan", &[("duration", 2.), ("wave", 2.)]);
    for single in [false, true] {
        let mut restart = moved(
            "autopan",
            "restart",
            &[(0, 0.), (9_000, 1.), (18_000, 0.)],
            true,
        );
        restart.params = ramp.params.clone();
        if single {
            restart.params.insert("single".into(), 1.);
            restart.params.insert("duration".into(), 0.);
        }
        doc.tracks[0].inserts = vec![restart];
        let played = play(&doc, &path, 0, 24_000, 512)?;
        assert_eq!(played, play(&doc, &path, 0, 24_000, 67)?);
        for (frame, period) in [(9000, 24_000.), (18_000, 48_000.)] {
            let fraction = 1200. / period * if single { 4. } else { 1. };
            near(place(played[frame + 1200]), fraction, 0.012);
        }
    }
    doc.tracks[0].inserts = vec![ramp.clone()];
    let whole = play(&doc, &path, 0, LONG, 512)?;
    for (at, wanted) in [
        (6_000, 0.25),
        (12_000, 0.5),
        (24_000, 0.75),
        (42_000, 0.125),
    ] {
        near(place(whole[at]), wanted, 0.005);
    }
    let mut curved = doc.clone();
    curved.connect_tempo(0, true)?;
    let played = play(&curved, &path, 0, 20_000, 512)?;
    let tiled = play(&curved, &path, 0, 20_000, 67)?;
    assert_eq!(played, tiled);
    for frame in [9000, 12_000, 15_000, 16_634, 16_635, 16_636, 16_637, 18_000] {
        // 120 to 60 BPM over half a quarter note.
        let edge = 24_000. * std::f32::consts::LN_2;
        let expected = if (frame as f32) < edge {
            1. - (-2. * frame as f32 / 48_000.).exp()
        } else {
            0.5 + (frame as f32 - edge) / 48_000.
        };
        // The first sample of a seek precedes the pan control's
        // one-millisecond smoothing on subsequent samples.
        let sought = play(&curved, &path, frame as u64, 1, 67)?;
        near(place(sought[0]), expected, 0.00001);
    }
    let late = play(&doc, &path, 24_000, 2_000, 300)?;
    near(place(late[0]), 0.75, 0.001);
    near(place(late[1_900]), place(whole[25_900]), 0.001);
    // A loop of 32 frames stays where it is.
    let mut p = doc.prepare(&path)?;
    p.set_loop(Some(24_000..24_032))?;
    p.seek(24_000);
    p.play();
    let mut round = vec![[0.; 2]; 20_000];
    round.chunks_mut(256).for_each(|part| p.render(part));
    near(place(round[19_999]), 0.75, 0.005);
    // A trigger that waits until frame 20,000 leaves no trace behind that.
    let mut held = ramp;
    held.params.insert("threshold".into(), 0.);
    held.moves
        .insert("trigger".into(), line(&[(0, 1.), (20_000, 0.)], true));
    doc.tracks[0].inserts = vec![held];
    near(place(play(&doc, &path, 0, LONG, 512)?[24_000]), 0.75, 0.005);
    // The second beat of a random wave is the same wherever it begins.
    doc.tracks[0].inserts = vec![with("autopan", &[("duration", 2.), ("wave", 5.)])];
    let whole = play(&doc, &path, 0, LONG, 512)?;
    near(
        place(play(&doc, &path, 40_000, 2_000, 512)?[1_000]),
        place(whole[41_000]),
        0.001,
    );
    assert!((place(whole[41_000]) - place(whole[30_000])).abs() > 0.01);
    // The first echo comes a sixteenth later, or as much as its value says.
    let echo = |feel| {
        let wet = [("l_mix", 100.), ("r_mix", 100.)];
        let note = [
            ("l_note", 4.),
            ("r_note", 4.),
            ("l_feel", feel),
            ("r_feel", feel),
        ];
        with("moddelay", &[&wet[..], &note].concat())
    };
    let tape = with("tapeecho", &[("mix", 100.), ("wow", 0.), ("note", 4.)]);
    for (insert, from, wanted) in [
        (echo(0.), 0, 6_000),
        (echo(1.), 0, 9_000),
        (echo(2.), 0, 4_000),
        (echo(0.), 20_000, 12_000),
        (tape, 20_000, 12_000),
    ] {
        doc.tracks[0].inserts = vec![insert];
        let out = play(&doc, &path, from, 16_000, 512)?;
        let first = out.iter().position(|x| x[0].abs() > 0.01);
        assert!(
            first.is_some_and(|n| n.abs_diff(wanted) <= 3),
            "{first:?} {wanted}"
        );
    }
    // A file has the last echo, which comes as late as the tempo has it there.
    let mut pool = MediaPool::default();
    let file = dir.path().join("Out.wav");
    doc.tracks[0].inserts = vec![echo(0.)];
    doc.bounce_file(&path, &mut pool, &file, None)?;
    let last = samples(&file)?.iter().rposition(|x| x.abs() > 0.01);
    assert_eq!(last.map(|n| n / 2), Some(LONG + 12_000 - 1));
    // What is frozen keeps the meter that it was made with.
    let (reserved, watch) = Default::default();
    doc.freeze_tracks(&path, &mut pool, &[(0, None)], &reserved, &watch)?;
    let mut next = doc.clone();
    let song = std::sync::Arc::make_mut(next.song.as_mut().unwrap());
    song.events.insert(0, event(0, 0x58, &[3, 2, 24, 8]));
    let why = doc.check_frozen(&next).unwrap_err().to_string();
    assert!(why.starts_with("the meter cannot change"), "{why}");
    Ok(())
}
