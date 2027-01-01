//! Files of the master, outputs and buses.
use brotools_engine::{
    Cancelled, Depth, Format, GainPoint, HardwareOutput, MasterPath, MediaPool, MixSource, Mixdown,
    Pan, Reserved, Result, Send, Session, Take, Track, Watch, plugins::Insert,
};
use std::path::{Path, PathBuf};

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
    let from = odd.unwrap_or(0);
    let some = from..(from + 6).min(a.len());
    assert_eq!(odd, None, "{:?} for {:?}", &a[some.clone()], &b[some]);
}
fn with(plugin: &str, values: &[(&str, f32)]) -> Insert {
    let mut insert = Insert::new(plugin);
    for (id, value) in values {
        insert.params.insert((*id).into(), *value);
    }
    insert
}
fn options(dir: &Path, name: &str, sources: Vec<MixSource>) -> Mixdown {
    Mixdown {
        sources,
        range: None,
        name: name.into(),
        folder: dir.join("out"),
        format: Format::Interleaved,
        depth: Depth::Float,
        flac: false,
        stems: false,
        rate: None,
    }
}
fn bounce(doc: &Session, path: &Path, options: &Mixdown) -> Result<Vec<Vec<f32>>> {
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let mut pool = MediaPool::default();
    let files = doc.bounce_mix(path, &mut pool, options, &reserved, &watch)?;
    let read = |file| -> Result<Vec<f32>> {
        let all = hound::WavReader::open(file)?.into_samples::<f32>();
        Ok(all.collect::<std::result::Result<_, _>>()?)
    };
    files.iter().map(read).collect()
}
fn frames(file: &[f32]) -> Vec<Frame> {
    file.as_chunks::<2>().0.to_vec()
}
/// The first track in the desk with a plug-in that looks ahead, the second in the
/// master with a send to the cans, and a room that both reach.
fn mix() -> Result<(tempfile::TempDir, PathBuf, Session)> {
    let (dir, path, mut doc) = session()?;
    doc.tracks[0].inserts = vec![with("gate", &[("look_ahead", 1.), ("threshold", -80.)])];
    doc.tracks[0].routing.output = Some("Desk".into());
    doc.tracks[0].routing.sends = vec![send("Room", 0.5, true)];
    doc.tracks[1].routing.sends = vec![send("Cans", 0.25, true), send("Room", 1., false)];
    doc.tracks[1].gain = 0.7;
    doc.tracks.push(Track::auxiliary("Room".into()));
    Ok((dir, path, doc))
}

#[test]
fn files_hold_what_the_master_and_the_outputs_play() -> Result<()> {
    let (dir, path, doc) = mix()?;
    let live = play(&doc, &path, 4_800, 256)?;
    let sources = vec![
        MixSource::Output(1),
        MixSource::Master,
        MixSource::Output(0),
    ];
    let files = bounce(&doc, &path, &options(dir.path(), "Mix", sources))?;
    for (file, place) in files.iter().zip([2, 0, 1]) {
        near(&frames(file)[..4_800], &live[place]);
        assert!(file.iter().any(|x| x.abs() > 0.01));
    }
    for name in ["Mix_Cans_1", "Mix_Master_2", "Mix_Desk_3"] {
        assert!(
            dir.path().join(format!("out/{name}.wav")).is_file(),
            "{name}"
        );
    }
    let side = dir.path().join("out/Single.L.wav");
    std::fs::write(&side, b"reserved side")?;
    bounce(
        &doc,
        &path,
        &options(dir.path(), "Single", vec![MixSource::Master]),
    )?;
    assert_eq!(std::fs::read(side)?, b"reserved side");
    let names = doc.mix_sources().into_iter().map(|s| s.1);
    assert_eq!(
        names.collect::<Vec<_>>(),
        ["Master", "Desk", "Cans", "Room"]
    );
    Ok(())
}
#[test]
fn master_faders_set_the_level_of_their_paths_ahead_of_their_plug_ins() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    // It delays what it passes on, so the master gets its sound late.
    doc.tracks[2].inserts = vec![with("gate", &[("look_ahead", 1.), ("threshold", -80.)])];
    let mut plain = doc.clone();
    for (track, n, gain) in [(0, 0, 0.25), (1, 1, 0.5)] {
        plain.tracks[track].routing.sends[n].gain = gain;
    }
    let plain = play(&plain, &path, 4_800, 256)?;
    let step = |frame, gain| GainPoint {
        frame,
        gain,
        step: true,
    };
    let mut main = Track::master_fader("Main", false, None);
    main.gain_points = [step(0, 1.), step(1_000, 0.25)].into();
    main.inserts = vec![with("adjuster", &[("delay", 300.)])];
    let mut room = Track::master_fader("Trim", false, None);
    // It has no button that could silence it.
    (room.gain, room.mute) = (0.5, true);
    doc.tracks.extend([main, room]);
    doc.set_master_path(3, MasterPath::Main)?;
    doc.set_master_path(4, MasterPath::To("Room".into()))?;
    let taken = doc.set_master_path(4, MasterPath::Main).unwrap_err();
    assert!(taken.to_string().contains("already"));
    let saved = serde_json::to_string(&doc)?;
    let doc = serde_json::from_str::<Session>(&saved)?;
    // The fader comes first, so its step is as late as the sound behind it.
    let expected = (0..4_800usize).map(|n| {
        let Some(from) = n.checked_sub(300) else {
            return [0.; 2];
        };
        let gain = if from < 1_000 { 1. } else { 0.25 };
        plain[0][from].map(|x| x * gain)
    });
    let expected = expected.collect::<Vec<_>>();
    for block in [64, 256] {
        let live = play(&doc, &path, 4_800, block)?;
        near(&live[0], &expected);
        near(&live[1], &plain[1]);
    }
    let sources = vec![MixSource::Master];
    let file = bounce(&doc, &path, &options(dir.path(), "Mix", sources))?;
    near(&frames(&file[0])[..4_800], &expected);
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let own = brotools_engine::Bounce {
        flac: false,
        tracks: [3].into(),
        range: Some(0..4_800),
        volume: true,
        pan: true,
        name: "Own".into(),
        folder: dir.path().join("own"),
        format: Format::Interleaved,
        depth: Depth::Float,
    };
    doc.bounce_tracks(&path, &mut MediaPool::default(), &own, &reserved, &watch)?;
    let all = hound::WavReader::open(dir.path().join("own/Own.wav"))?.into_samples::<f32>();
    let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
    near(&frames(&all), &expected);
    // Stems are what the Master Fader gets, and it is none of them.
    let mut stems = options(dir.path(), "Stem", vec![MixSource::Master]);
    stems.stems = true;
    let parts = bounce(&doc, &path, &stems)?;
    for (source, label, indices) in [
        (MixSource::Output(1), "Cans", vec![1, 2]),
        (MixSource::Bus(2), "Room", vec![0, 1]),
    ] {
        let dir = dir.path().join(label);
        let file = doc.print_path_stems(
            &path,
            &dir,
            source.clone(),
            Some(100..1300),
            &mut MediaPool::default(),
        )?;
        let printed = Session::load(&file)?;
        assert_eq!(printed.tracks.len(), 2);
        assert!(
            printed
                .tracks
                .iter()
                .all(|t| t.clips[0].frames == 1200 && t.clips[0].start == 0)
        );
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("Stems.json"))?)?;
        assert_eq!(data["source_track_indices"], serde_json::json!(indices));
        assert_eq!(data["path"], label);
        assert_eq!(data["start_frame"], 100);
        assert_eq!(data["stems"][0]["label"], printed.tracks[0].name);
        if label == "Cans" {
            // Room contributes its upstream mix once, beside a direct send.
            near(
                &play(&printed, &file, 1200, 100)?[0],
                &frames(&whole[1])[100..1300],
            );
        }
        assert!(
            doc.print_path_stems(&path, &dir, source, None, &mut MediaPool::default())
                .is_err()
        );
        assert_eq!(Session::load(&file)?, printed);
    }
    assert_eq!(parts.len(), 2);
    let sum = (0..4_800).map(|n| [0, 1].map(|ch| parts[0][2 * n + ch] + parts[1][2 * n + ch]));
    near(&sum.collect::<Vec<_>>(), &plain[0]);
    // It goes with its output through an edit, and the one of the other output ends.
    let mut doc = doc;
    for (i, name) in [(5, "Desk"), (6, "Cans")] {
        doc.tracks.push(Track::master_fader(name, false, None));
        doc.set_master_path(i, MasterPath::To(name.into()))?;
    }
    doc.set_outputs(vec![(Some(1), output("Desk", 2))])?;
    assert_eq!(doc.master_of(&MasterPath::To("Desk".into())), Some(6));
    let path = &doc.tracks[5].routing.master.as_ref().unwrap().path;
    assert_eq!(*path, MasterPath::Nothing);
    Ok(())
}
#[test]
fn stems_of_any_path_add_up_to_it() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    // The bus delays what it passes on, and the first track also plays into it.
    doc.tracks[2].inserts = vec![with("gate", &[("look_ahead", 1.), ("threshold", -80.)])];
    doc.tracks[2].routing.sends = vec![send("Cans", 0.5, false)];
    let sources = vec![
        MixSource::Master,
        MixSource::Output(1),
        MixSource::Bus(2),
        MixSource::Output(0),
    ];
    let whole = bounce(&doc, &path, &options(dir.path(), "Mix", sources.clone()))?;
    let mut stems = options(dir.path(), "Stem", sources);
    stems.stems = true;
    let parts = bounce(&doc, &path, &stems)?;
    let mut twins = doc.clone();
    twins.tracks[1].name = twins.tracks[0].name.clone();
    let printed = twins.print_path_stems(
        &path,
        &dir.path().join("Twins"),
        MixSource::Bus(2),
        None,
        &mut MediaPool::default(),
    )?;
    let tracks = Session::load(&printed)?.tracks;
    assert_ne!(tracks[0].name, tracks[1].name);
    let names = [
        "Master_T2_1",
        "Master_Room_2",
        "Cans_T2_3",
        "Cans_Room_4",
        "Room_T1_5",
        "Room_T2_6",
        "Desk_T1_7",
    ];
    assert_eq!(parts.len(), names.len());
    for name in names {
        let file = dir.path().join(format!("out/Stem_{name}.wav"));
        assert!(file.is_file(), "{name}");
    }
    for (whole, own) in whole.iter().zip([0..2, 2..4, 4..6, 6..7]) {
        assert!(whole.iter().any(|x| x.abs() > 0.01));
        let mut sum = vec![[0f32; 2]; 4_800];
        for part in &parts[own] {
            assert!(part.iter().any(|x| x.abs() > 0.01));
            for (all, x) in sum.iter_mut().zip(frames(part)) {
                *all = [all[0] + x[0], all[1] + x[1]];
            }
        }
        near(&sum, &frames(whole)[..4_800]);
    }
    // None of them is written over.
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let again = doc.bounce_mix(&path, &mut MediaPool::default(), &stems, &reserved, &watch);
    assert!(again.unwrap_err().to_string().contains("already exists"));
    Ok(())
}
#[test]
fn a_bus_is_taken_ahead_of_its_plug_ins_and_changes_nothing_else() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    // A track that sends nothing to the bus and listens to it.
    let mut third = doc.tracks[0].clone();
    third.name = "Third".into();
    third.inserts.clear();
    third.routing = Default::default();
    doc.tracks.push(third);
    // With nothing in it, the bus plays just what it gets.
    let mut plain = doc.clone();
    plain.tracks[2].routing.output = Some("Cans".into());
    plain.tracks[1].routing.sends.remove(0);
    let wanted = play(&plain, &path, 4_800, 256)?.remove(2);
    doc.tracks[2].inserts = vec![with("gate", &[("look_ahead", 1.)]), Insert::new("hall")];
    doc.tracks[2].gain = 0.3;
    let mut comp = with("comp", &[("threshold", -50.), ("ratio", 10.)]);
    comp.key = Some("Room".into());
    doc.tracks[3].inserts = vec![comp];
    let alone = bounce(
        &doc,
        &path,
        &options(dir.path(), "A", vec![MixSource::Master]),
    )?;
    let sources = vec![MixSource::Bus(2), MixSource::Master];
    let both = bounce(&doc, &path, &options(dir.path(), "B", sources))?;
    let len = alone[0].len();
    near(&frames(&both[1][..len]), &frames(&alone[0]));
    assert!(both[1].iter().any(|x| x.abs() > 0.01));
    let bus = bounce(
        &doc,
        &path,
        &options(dir.path(), "C", vec![MixSource::Bus(2)]),
    )?;
    near(&frames(&bus[0])[..4_800], &wanted);
    Ok(())
}
#[test]
fn files_have_the_chosen_shape() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    doc.outputs[1].stereo = false;
    doc.tracks[1].pan = Some(brotools_engine::Pan {
        left: -1.,
        right: None,
        center: 0.,
    });
    // Only the second track reaches the master.
    doc.tracks[0].routing.sends.clear();
    doc.tracks[1].routing.sends.truncate(1);
    let sources = vec![MixSource::Master, MixSource::Output(1)];
    let mut wide = options(dir.path(), "Wide", sources);
    let whole = bounce(&doc, &path, &wide)?;
    let master = frames(&whole[0]);
    assert!(master.iter().all(|f| f[1] == 0.) && master.iter().any(|f| f[0] != 0.));
    // Both sides are the same there, and one channel is no louder than they are.
    let mut stereo = doc.clone();
    stereo.outputs[1].stereo = true;
    let only = options(dir.path(), "Stereo", vec![MixSource::Output(1)]);
    let sides = bounce(&stereo, &path, &only)?;
    assert!(whole[1].iter().any(|x| x.abs() > 0.01));
    for (x, f) in whole[1].iter().zip(frames(&sides[0])) {
        assert!((x - (f[0] + f[1]) / 2.).abs() < 1e-6);
    }
    // An output with one channel is one file of one channel, whatever is asked for.
    assert_eq!(whole[1].len(), master.len());
    (wide.format, wide.name) = (Format::MultipleMono, "Split".into());
    let split = bounce(&doc, &path, &wide)?;
    assert_eq!(split.len(), 3);
    assert!(split[0].iter().zip(&master).all(|(x, f)| *x == f[0]));
    assert!(split[1].iter().all(|x| *x == 0.));
    assert_eq!(split[2], whole[1]);
    assert!(dir.path().join("out/Split_Master_1.L.wav").is_file());
    (wide.format, wide.name) = (Format::Mono, "Sum".into());
    let sum = bounce(&doc, &path, &wide)?;
    let half = std::f32::consts::FRAC_1_SQRT_2;
    assert!(sum[0].iter().zip(&master).all(|(x, f)| *x == f[0] * half));
    assert_eq!(sum[1], whole[1]);
    // Exactly the selected time.
    (wide.format, wide.name) = (Format::Interleaved, "Part".into());
    wide.range = Some(1_000..1_500);
    let part = bounce(&doc, &path, &wide)?;
    near(&frames(&part[0]), &master[1_000..1_500]);
    Ok(())
}
#[test]
fn echoes_count_where_they_are_written() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    doc.tracks[2].inserts = vec![Insert::new("hall")];
    doc.tracks[2].routing.output = Some("Cans".into());
    let length = |name: &str, source: MixSource| -> Result<usize> {
        let files = bounce(&doc, &path, &options(dir.path(), name, vec![source]))?;
        Ok(files[0].len() / 2)
    };
    let dry = length("Dry", MixSource::Master)?;
    assert!(length("Wet", MixSource::Output(1))? > dry + 10_000);
    Ok(())
}
#[test]
fn nothing_is_written_if_a_file_is_there_or_a_choice_is_wrong() -> Result<()> {
    let (dir, path, doc) = mix()?;
    let both = vec![MixSource::Master, MixSource::Output(0)];
    let good = options(dir.path(), "Mix", both.clone());
    std::fs::create_dir_all(&good.folder)?;
    let old = good.folder.join("Mix_Desk_2.wav");
    std::fs::write(&old, b"mine")?;
    assert!(bounce(&doc, &path, &good).is_err());
    assert_eq!(std::fs::read(&old)?, b"mine");
    let one = |source| vec![source];
    for (name, sources) in [
        ("a/b", both),
        ("None", vec![]),
        ("Twice", vec![MixSource::Master; 2]),
        ("Many", (0..17).map(MixSource::Bus).collect()),
        ("Output", one(MixSource::Output(2))),
        ("Bus", one(MixSource::Bus(0))),
        ("Track", one(MixSource::Bus(9))),
    ] {
        let wrong = options(dir.path(), name, sources);
        let said = bounce(&doc, &path, &wrong).unwrap_err().to_string();
        assert!(
            name != "Many" || said.contains("between 1 and 16"),
            "{said}"
        );
    }
    assert_eq!(std::fs::read_dir(&good.folder)?.count(), 1);
    // Cancelled halfway, nothing stays either.
    let watch = Watch::default();
    watch.cancel();
    let good = options(dir.path(), "New", vec![MixSource::Master]);
    let pool = &mut MediaPool::default();
    assert!(
        doc.bounce_mix(&path, pool, &good, &Reserved::default(), &watch)
            .is_err()
    );
    assert_eq!(std::fs::read_dir(&good.folder)?.count(), 1);
    Ok(())
}
#[test]
fn a_wrong_bus_after_a_good_one_is_refused() -> Result<()> {
    let (dir, path, doc) = mix()?;
    let end = doc.tracks.len();
    let sources = vec![MixSource::Bus(end - 1), MixSource::Bus(end)];
    assert!(bounce(&doc, &path, &options(dir.path(), "Mix", sources)).is_err());
    assert!(!dir.path().join("out").exists());
    Ok(())
}
#[test]
fn buses_need_none_of_the_outputs_of_a_session() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    let bus = |name| options(dir.path(), name, vec![MixSource::Bus(2)]);
    let few = bounce(&doc, &path, &bus("Few"))?;
    let more = brotools_engine::MOST_OUTPUTS - doc.outputs.len();
    let more = (0..more as u16).map(|n| output(&format!("Out {n}"), 6 + 2 * n));
    doc.outputs.extend(more);
    assert_eq!(bounce(&doc, &path, &bus("All"))?, few);
    assert!(few[0].iter().any(|x| x.abs() > 0.01));
    Ok(())
}
#[test]
fn an_output_that_only_inactive_tracks_reach_is_no_source() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    let offered = |doc: &Session| {
        doc.mix_sources()
            .iter()
            .any(|s| s.0 == MixSource::Output(0))
    };
    assert!(offered(&doc));
    doc.tracks[0].props.inactive = true;
    assert!(!offered(&doc));
    let desk = options(dir.path(), "Desk", vec![MixSource::Output(0)]);
    assert!(bounce(&doc, &path, &desk).is_err());
    assert!(!dir.path().join("out").exists());
    Ok(())
}
#[test]
fn a_selection_past_the_end_is_written_whole() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    let part = |doc: &Session, name: &str, range| {
        let mut one = options(dir.path(), name, vec![MixSource::Master, MixSource::Bus(2)]);
        one.range = range;
        bounce(doc, &path, &one)
    };
    doc.tracks[2].inserts = vec![Insert::new("hall")];
    let whole = part(&doc, "Whole", None)?;
    let over = part(&doc, "Over", Some(4_000..8_000))?;
    let after = part(&doc, "After", Some(5_000..6_000))?;
    for n in 0..2 {
        near(&frames(&over[n]), &frames(&whole[n])[4_000..8_000]);
        near(&frames(&after[n]), &frames(&whole[n])[5_000..6_000]);
    }
    assert!(after[0].iter().any(|x| x.abs() > 1e-4));
    // Without plug-ins nothing sounds there, and the files are as long.
    doc.tracks.iter_mut().for_each(|t| t.inserts.clear());
    let whole = part(&doc, "Dry", None)?;
    let over = part(&doc, "Dry over", Some(4_000..8_000))?;
    let after = part(&doc, "Dry after", Some(4_800..6_000))?;
    for n in 0..2 {
        near(&frames(&over[n])[..800], &frames(&whole[n])[4_000..4_800]);
        assert_eq!(over[n].len(), 8_000);
        assert!(over[n][1_600..].iter().all(|x| *x == 0.));
        assert_eq!(after[n], vec![0.; 2_400]);
    }
    assert!(part(&doc, "Empty", Some(4_000..4_000)).is_err());
    Ok(())
}
#[test]
fn a_bus_beside_it_changes_no_bit_of_the_master() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    doc.tracks[0].routing.output = Some("Room".into());
    let mut third = doc.tracks[1].clone();
    (third.name, third.gain) = ("Third".into(), 0.31);
    doc.tracks.insert(1, Track::auxiliary("Room".into()));
    doc.tracks.push(third);
    let master = options(dir.path(), "A", vec![MixSource::Master]);
    let alone = bounce(&doc, &path, &master)?;
    let sources = vec![MixSource::Master, MixSource::Bus(1)];
    let both = bounce(&doc, &path, &options(dir.path(), "B", sources))?;
    assert_eq!(both[0], alone[0]);
    assert_ne!(both[1], alone[0]);
    Ok(())
}
#[test]
fn a_frozen_bus_still_shows_what_goes_to_it() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    doc.tracks[2].inserts = vec![with("gate", &[("look_ahead", 1.)]), Insert::new("hall")];
    let bus = |name| options(dir.path(), name, vec![MixSource::Bus(2), MixSource::Master]);
    let live = bounce(&doc, &path, &bus("Live"))?;
    let (pool, reserved) = (&mut MediaPool::default(), Reserved::default());
    doc.freeze_tracks(&path, pool, &[(2, None)], &reserved, &Watch::default())?;
    let frozen = bounce(&doc, &path, &bus("Frozen"))?;
    for n in 0..2 {
        near(&frames(&frozen[n])[..4_800], &frames(&live[n])[..4_800]);
        assert!(frozen[n].iter().any(|x| x.abs() > 0.01));
    }
    Ok(())
}
#[test]
fn cancel_is_noticed_ahead_of_the_selection() -> Result<()> {
    let (dir, path, doc) = mix()?;
    let mut late = options(dir.path(), "Late", vec![MixSource::Master]);
    late.range = Some(4_000..4_800);
    let (pool, watch) = (&mut MediaPool::default(), Watch::default());
    watch.cancel();
    assert!(
        doc.bounce_mix(&path, pool, &late, &Reserved::default(), &watch)
            .is_err()
    );
    // The selection itself starts at more than a third.
    assert!(watch.share() < 0.1);
    Ok(())
}
#[test]
fn echoes_that_reach_a_frozen_bus_are_written_whole() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    let (pool, reserved) = (&mut MediaPool::default(), Reserved::default());
    doc.freeze_tracks(&path, pool, &[(2, None)], &reserved, &Watch::default())?;
    doc.tracks[1].routing.output = Some("Room".into());
    // Nothing else may lead it out, or its echoes would count there.
    doc.tracks[1].routing.sends.clear();
    let bus = |name| options(dir.path(), name, vec![MixSource::Bus(2)]);
    let dry = bounce(&doc, &path, &bus("Dry"))?;
    doc.tracks[1].inserts = vec![Insert::new("hall")];
    let wet = bounce(&doc, &path, &bus("Wet"))?;
    assert!(wet[0].len() > dry[0].len() + 20_000);
    Ok(())
}
#[test]
fn echoes_of_a_bus_that_ends_in_a_frozen_one_are_written_whole() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    doc.tracks.truncate(1);
    doc.tracks[0].routing.output = Some("First".into());
    let mut first = Track::auxiliary("First".into());
    first.routing.output = Some("Second".into());
    doc.tracks
        .extend([first, Track::auxiliary("Second".into())]);
    let (pool, reserved) = (&mut MediaPool::default(), Reserved::default());
    doc.freeze_tracks(&path, pool, &[(2, None)], &reserved, &Watch::default())?;
    let bus = |name| options(dir.path(), name, vec![MixSource::Bus(1)]);
    let dry = bounce(&doc, &path, &bus("Dry"))?;
    doc.tracks[0].inserts = vec![Insert::new("hall")];
    let wet = bounce(&doc, &path, &bus("Wet"))?;
    assert!(wet[0].len() > dry[0].len() + 20_000);
    Ok(())
}
#[test]
fn a_frozen_bus_beside_it_changes_no_bit_of_the_master() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    doc.tracks[0].routing.output = Some("Room".into());
    let mut third = doc.tracks[1].clone();
    (third.name, third.gain) = ("Third".into(), 0.31);
    doc.tracks.insert(1, Track::auxiliary("Room".into()));
    doc.tracks.push(third);
    let (pool, reserved) = (&mut MediaPool::default(), Reserved::default());
    doc.freeze_tracks(&path, pool, &[(1, None)], &reserved, &Watch::default())?;
    let master = options(dir.path(), "A", vec![MixSource::Master]);
    let alone = bounce(&doc, &path, &master)?;
    let sources = vec![MixSource::Master, MixSource::Bus(1)];
    let both = bounce(&doc, &path, &options(dir.path(), "B", sources))?;
    assert_eq!(both[0], alone[0]);
    assert!(both[1].iter().any(|x| x.abs() > 0.01));
    Ok(())
}
#[test]
fn a_selection_at_the_end_of_time_is_refused() -> Result<()> {
    let (dir, path, mut doc) = mix()?;
    doc.tracks[0].inserts = vec![with("gate", &[("look_ahead", 1.)])];
    let mut last = options(dir.path(), "Last", vec![MixSource::Master]);
    last.range = Some(u64::MAX - 1..u64::MAX);
    assert!(bounce(&doc, &path, &last).is_err());
    let files = std::fs::read_dir(dir.path())?;
    let names = files.map(|f| Ok(f?.file_name().into_string().unwrap()));
    let names = names.collect::<Result<Vec<_>>>()?;
    assert!(!names.iter().any(|n| n.starts_with("Last")), "{names:?}");
    Ok(())
}
/// What a bounce gives the Clip List, and where it can go from there.
#[test]
fn bounced_files_become_clips_that_can_be_laid_on_tracks() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    let mut all = options(dir.path(), "Song", vec![MixSource::Master]);
    all.format = Format::MultipleMono;
    all.range = Some(1_000..3_000);
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let mut pool = MediaPool::default();
    let files = doc.bounce_mix(&path, &mut pool, &all, &reserved, &watch)?;
    let clips = doc.clips_of(&path, &files, 1_000, &watch)?;
    let [clip] = &clips[..] else {
        panic!("{clips:?}")
    };
    assert_eq!((clip.start, clip.offset, clip.frames), (1_000, 0, 2_000));
    assert_eq!(clip.media, Path::new("out/Song.L.wav"));
    assert_eq!(
        clip.right.as_ref().unwrap().media,
        Path::new("out/Song.R.wav")
    );
    // It changes nothing that is heard, and is saved with the session.
    let before = play(&doc, &path, 4_800, 256)?;
    doc.loose = clips.clone();
    near(&before[0], &play(&doc, &path, 4_800, 256)?[0]);
    doc.save_new(&path)?;
    assert_eq!(Session::load(&path)?, doc);
    // A copy of the project takes the files along.
    let copy = doc.collect_as(&path, &dir.path().join("Copy"), "Copy.brotools", None, None)?;
    let copied = Session::load(&copy)?;
    for (media, sha256) in copied.loose[0].files() {
        assert!(sha256.is_some() && copy.parent().unwrap().join(media).is_file());
    }
    // On a track it takes the place of what was there.
    let master = play(&doc, &path, 4_800, 256)?;
    let mut laid = doc.clone();
    laid.tracks[1].mute = true;
    assert_eq!(laid.lay_clip(&path, clip, 0, 2_000, (false, true))?, 2_000);
    let mut spans = laid.tracks[0].clips.iter().map(|c| (c.start, c.frames));
    let mut spans = spans.by_ref().collect::<Vec<_>>();
    spans.sort();
    assert_eq!(spans, [(0, 2_000), (2_000, 2_000), (4_000, 800)]);
    let heard = play(&laid, &path, 4_800, 256)?;
    near(&heard[0][2_000..4_000], &master[0][1_000..3_000]);
    // Shuffle makes room at the nearest edge.
    let mut laid = doc.clone();
    assert_eq!(laid.lay_clip(&path, clip, 0, 1_500, (true, true))?, 0);
    assert_eq!(laid.tracks[0].clips[0].start, 2_000);
    assert_eq!(laid.lay_clip(&path, clip, 0, 6_000, (true, true))?, 6_800);
    // Nothing else takes audio.
    laid.tracks.push(Track::auxiliary("Room".into()));
    let kept = laid.clone();
    assert!(laid.lay_clip(&path, clip, 2, 0, (false, true)).is_err());
    assert!(laid.lay_clip(&path, clip, 9, 0, (false, true)).is_err());
    assert!(
        laid.lay_clip(&path, clip, 0, u64::MAX, (false, true))
            .is_err()
    );
    assert_eq!(laid, kept);
    // On a linked pair each side gets its own side of the sound. A mono
    // recording is not as wide.
    let mut pair = doc.clone();
    for (i, side) in [(0, 1), (1, 2)] {
        pair.tracks[i].take = Some(Take {
            group: 1,
            lane: 0,
            side,
        });
        pair.tracks[i].clips.clear();
    }
    let mut stereo = pair.clone();
    assert_eq!(stereo.lay_clip(&path, clip, 1, 0, (false, true))?, 0);
    let sides = [0, 1].map(|i| stereo.tracks[i].clips[0].media.clone());
    assert_eq!(
        sides,
        ["out/Song.L.wav", "out/Song.R.wav"].map(PathBuf::from)
    );
    play(&stereo, &path, 4_800, 256)?;
    let mut mono = clip.clone();
    mono.right = None;
    let empty = pair.clone();
    assert!(pair.lay_clip(&path, &mono, 0, 0, (false, true)).is_err());
    assert_eq!(pair, empty);
    // A clip without a length, or longer than its file, would never have been one.
    doc.loose[0].frames = 0;
    assert!(doc.prepare(&path).is_err());
    doc.loose[0].frames = 2_001;
    let copy = dir.path().join("Again");
    assert!(
        doc.collect_as(&path, &copy, "Again.brotools", None, None)
            .is_err()
    );
    assert!(!copy.exists());
    Ok(())
}

/// Whole files and pairs stand beside each other in one bounce.
#[test]
fn each_bounced_sound_becomes_one_clip() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    doc.outputs[1].stereo = false;
    doc.tracks[1].routing.output = Some("Cans".into());
    let phones = MixSource::Output(1);
    let (reserved, watch) = (Reserved::default(), Watch::default());
    for (n, sources) in [
        vec![phones.clone(), MixSource::Master],
        vec![MixSource::Master, phones],
    ]
    .into_iter()
    .enumerate()
    {
        let mut all = options(dir.path(), &format!("Mix{n}"), sources);
        all.format = Format::MultipleMono;
        let files = doc.bounce_mix(&path, &mut MediaPool::default(), &all, &reserved, &watch)?;
        assert_eq!(files.len(), 3);
        let clips = doc.clips_of(&path, &files, 0, &watch)?;
        let pairs = clips.iter().map(|c| c.right.is_some()).collect::<Vec<_>>();
        assert_eq!(pairs, [n == 1, n == 0]);
        for clip in clips.iter().filter(|c| c.right.is_some()) {
            let name = |p: &Path| p.to_string_lossy().into_owned();
            let left = name(&clip.media);
            let right = name(&clip.right.as_ref().unwrap().media);
            assert_eq!(left.replace(".L.", ".R."), right);
            assert_ne!(left, right);
        }
    }
    Ok(())
}
#[test]
fn a_file_that_took_the_place_of_a_bounce_is_no_clip() -> Result<()> {
    let (dir, path, doc) = session()?;
    let all = options(dir.path(), "Song", vec![MixSource::Master]);
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let files = doc.bounce_mix(&path, &mut MediaPool::default(), &all, &reserved, &watch)?;
    let other = dir.path().join("other.wav");
    std::fs::copy(&files[0], &other)?;
    std::fs::rename(&other, &files[0])?;
    let refused = doc.clips_of(&path, &files, 0, &watch).unwrap_err();
    assert!(
        refused.to_string().contains("changed meanwhile"),
        "{refused}"
    );
    // Cancelled, nothing more is read.
    watch.cancel();
    let refused = doc.clips_of(&path, &files, 0, &watch).unwrap_err();
    assert!(refused.is::<Cancelled>());
    assert!(files[0].exists());
    Ok(())
}
#[test]
fn a_clip_from_the_list_fits_where_it_lands() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    let all = options(dir.path(), "Song", vec![MixSource::Master]);
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let files = doc.bounce_mix(&path, &mut MediaPool::default(), &all, &reserved, &watch)?;
    let clip = doc.clips_of(&path, &files, 0, &watch)?.remove(0);
    // A mono track would lose the right side.
    let mut mono = doc.clone();
    mono.tracks[0].pan = Some(Pan {
        left: 0.,
        right: None,
        center: -3.,
    });
    let kept = mono.clone();
    assert!(mono.lay_clip(&path, &clip, 0, 0, (false, true)).is_err());
    assert_eq!(mono, kept);
    let mut one = clip.clone();
    one.props.channel = Some(1);
    mono.lay_clip(&path, &one, 0, 0, (false, true))?;
    // Automation moves with what makes room, unless it stays apart.
    let fade = [(1_000, 1.), (2_000, 0.5)].map(|(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    });
    doc.tracks[0].gain_points = fade.to_vec().into();
    let at = |doc: &Session| {
        let points = doc.tracks[0].gain_points.iter();
        points.map(|p| p.frame).max()
    };
    let mut apart = doc.clone();
    apart.lay_clip(&path, &clip, 0, 0, (true, false))?;
    assert_eq!(at(&apart), Some(2_000));
    let mut along = doc.clone();
    along.lay_clip(&path, &clip, 0, 0, (true, true))?;
    assert_eq!(at(&along), Some(2_000 + clip.frames));
    // A copy of a grouped clip leaves the group alone.
    doc.group_clips(&[0].into(), 0..1_000, None)?;
    let grouped = doc.tracks[0]
        .clips
        .iter()
        .find(|c| !c.props.groups.is_empty());
    let grouped = grouped.unwrap().clone();
    doc.lay_clip(&path, &grouped, 1, 0, (false, true))?;
    let copy = doc.tracks[1]
        .clips
        .iter()
        .position(|c| c.start == 0)
        .unwrap();
    assert_eq!(doc.whole_clips(&[(1, copy)].into())?, [(1, copy)].into());
    Ok(())
}
#[test]
fn files_that_only_the_list_uses_are_checked() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    let all = options(dir.path(), "Song", vec![MixSource::Master]);
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let files = doc.bounce_mix(&path, &mut MediaPool::default(), &all, &reserved, &watch)?;
    doc.loose = doc.clips_of(&path, &files, 0, &watch)?;
    assert!(doc.check_loose(&path).is_empty());
    let mut long = doc.clone();
    long.loose[0].frames += 1;
    assert_eq!(long.check_loose(&path).len(), 1);
    let mut other = doc.clone();
    other.loose[0].sha256 = Some("0".repeat(64));
    assert_eq!(other.check_loose(&path).len(), 1);
    std::fs::rename(&files[0], dir.path().join("moved.wav"))?;
    assert!(doc.check_loose(&path)[0].ends_with("is missing"));
    // It still can be saved elsewhere, and says where the file was.
    let old = path.parent().unwrap().join(&doc.loose[0].media);
    let there = path.with_file_name("elsewhere");
    std::fs::create_dir(&there)?;
    let to = there.join("Copy.brotools");
    let copy = doc.rebase(&path, &to)?;
    copy.save_new(&to)?;
    let (Some(was), Some(is)) = (old.file_name(), copy.loose[0].media.file_name()) else {
        return Err("no name".into());
    };
    assert_eq!(was, is);
    assert!(
        there
            .join(&copy.loose[0].media)
            .parent()
            .unwrap()
            .canonicalize()?
            == old.parent().unwrap().canonicalize()?
    );
    // What a track plays has to be there.
    let mut heard = doc.clone();
    heard.tracks[0].clips.push(doc.loose[0].clone());
    assert!(heard.rebase(&path, &to).is_err());
    // It is no reason to refuse the rest.
    assert!(doc.prepare(&path).is_ok());
    Ok(())
}

#[test]
fn a_plan_for_a_track_that_is_gone_is_refused() -> Result<()> {
    let (_dir, path, mut doc) = session()?;
    let clip = doc.tracks[0].clips[0].clone();
    let last = doc.tracks.len() - 1;
    let held = [(clip.clone(), clip.is_wide(&path)?)];
    let plan = doc.plan_drop(&held, last, 0, Default::default())?;
    doc.try_plan(&plan)?;
    doc.tracks.pop();
    assert!(doc.try_plan(&plan).is_err());
    Ok(())
}
/// An echo that only goes on in an output that is not bounced, or behind a mute, adds
/// no silence to files.
#[test]
fn files_end_with_what_plays_into_them() -> Result<()> {
    let (dir, path, mut doc) = session()?;
    let echo = with("moddelay", &[("l_feedback", 90.), ("l_mix", 100.)]);
    doc.tracks[0].inserts = vec![echo];
    doc.tracks[0].routing.output = Some("Cans".into());
    doc.tracks[0].routing.sends = vec![send("Room", 1., false)];
    doc.tracks.push(Track::auxiliary("Room".into()));
    let end = 4_800;
    for (mute, stems) in [(false, false), (false, true), (true, false), (true, true)] {
        doc.tracks[0].routing.sends[0].mute = mute;
        let source = if stems {
            MixSource::Master
        } else {
            MixSource::Bus(2)
        };
        let name = format!("{mute} {stems}");
        let options = Mixdown {
            stems,
            ..options(dir.path(), &name, vec![source])
        };
        for file in bounce(&doc, &path, &options)? {
            let length = frames(&file).len();
            assert_eq!(length > end + 48_000, !mute, "{name}: {length}");
            assert!(length >= end);
        }
    }
    Ok(())
}
