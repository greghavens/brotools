//! Controls of plug-ins that move over time.
use brotools_engine::{
    AutomationMode, GainPoint, MediaPool, Moves, Result, Session,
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
fn nothing_moves_behind_the_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Behind the end it would ring on for a minute, or be silent at once.
    let way = [(0, 1.), (LONG as u64, 1.), (LONG as u64 + 4_000, 60.)];
    let mute = [(0, 0.), (LONG as u64 + 9_000, 1.)];
    let all = vec![
        moved("verb", "decay", &way, false),
        moved("trim", "mute", &mute, true),
    ];
    let (path, doc) = steady(dir.path(), all)?;
    let mut still = doc.clone();
    still.tracks[0].inserts = still.tracks[0]
        .inserts
        .iter()
        .map(|i| i.at(LONG as u64))
        .collect();
    let mut made = vec![];
    for (doc, name) in [(&doc, "own.wav"), (&still, "still.wav")] {
        let out = dir.path().join(name);
        doc.prepare(&path)?.bounce(&out)?;
        made.push((
            samples(&out)?,
            play(doc, &path, 0, LONG + 3 * RATE as usize, 512)?,
        ));
    }
    assert_eq!(made[0].0.len(), made[1].0.len());
    assert!(made[0].1 == made[1].1);
    assert!(made[0].1[LONG + 12_000..].iter().any(|x| x[0].abs() > 1e-4));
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
