//! Measured behavior of inserts through the public session API.
use brotools_engine::{
    Result, Session,
    plugins::{CATALOG, Identity, Insert, for_identity, spec},
};
use std::{f64::consts::TAU, path::Path};

type Frame = [f32; 2];
const RATE: u32 = 48_000;

fn wav(path: &Path, samples: impl Iterator<Item = f32>) -> Result<()> {
    wav_at(path, RATE, samples)
}
fn wav_at(path: &Path, rate: u32, samples: impl Iterator<Item = f32>) -> Result<()> {
    let mut w = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )?;
    for x in samples {
        w.write_sample(x)?;
    }
    w.finalize()?;
    Ok(())
}
fn sine(hz: f32, level: f32) -> impl Iterator<Item = f32> {
    (0..RATE).map(move |n| {
        // Double precision, or phase rounding would hide steep filter slopes.
        let phase = TAU * f64::from(hz) * f64::from(n) / f64::from(RATE);
        level * phase.sin() as f32
    })
}
/// Tracks named by file, plus the project path.
fn session(dir: &Path, files: Vec<(&str, Vec<f32>)>) -> Result<(std::path::PathBuf, Session)> {
    let project = dir.join("mix.json");
    let mut paths = vec![];
    for (name, data) in files {
        let path = dir.join(format!("{name}.wav"));
        wav(&path, data.into_iter())?;
        paths.push(path);
    }
    let doc = Session::stems(&project, &paths)?;
    Ok((project, doc))
}
fn with(plugin: &str, values: &[(&str, f32)]) -> Insert {
    let spec = spec(plugin).unwrap();
    let mut insert = Insert::new(plugin);
    for (id, value) in values {
        let p = spec.params.iter().find(|p| p.id == *id).unwrap();
        insert.set(p, *value);
        assert_eq!(insert.value(p), *value, "{plugin} {id} outside its range");
    }
    insert
}
fn play(doc: &Session, project: &Path, frames: usize, block: usize) -> Result<Vec<Frame>> {
    let mut p = doc.prepare(project)?;
    let mut out = vec![[0.; 2]; frames];
    p.play();
    for part in out.chunks_mut(block) {
        p.render(part);
    }
    Ok(out)
}
/// Level of the second half in dB relative to a full-scale sine.
fn level(out: &[Frame]) -> f32 {
    let tail = &out[out.len() / 2..];
    let power = tail.iter().map(|f| f[0] * f[0]).sum::<f32>() / tail.len() as f32;
    10. * (power * 2.).max(1e-20).log10()
}
fn response(insert: Insert, hz: f32, input: f32) -> Result<f32> {
    let dir = tempfile::tempdir()?;
    let amp = 10f32.powf(input / 20.);
    let (path, mut doc) = session(dir.path(), vec![("T", sine(hz, amp).collect())])?;
    doc.tracks[0].inserts = vec![insert];
    Ok(level(&play(&doc, &path, RATE as usize, 512)?))
}
#[track_caller]
fn near(got: f32, want: f32, tolerance: f32) {
    assert!((got - want).abs() <= tolerance, "{got} is not near {want}");
}

#[test]
fn trim_polarity_cancels_at_unity_and_mute_silences_either_sign() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let tone = sine(997., 0.25).take(2049).collect::<Vec<_>>();
    let (path, mut doc) = session(dir.path(), vec![("Dry", tone.clone()), ("Copy", tone)])?;
    let both = play(&doc, &path, 2049, 257)?;
    assert!(both.iter().any(|x| x[0].abs() > 0.4));
    for (invert, mute, scale) in [(1., 0., 0.), (1., 1., 0.5), (0., 1., 0.5), (0., 0., 1.)] {
        doc.tracks[1].inserts = vec![with(
            "trim",
            &[("gain", 0.), ("invert", invert), ("mute", mute)],
        )];
        let out = play(&doc, &path, 2049, 131)?;
        for (mixed, dry) in out.iter().zip(&both) {
            assert_eq!(*mixed, dry.map(|v| v * scale));
        }
    }
    Ok(())
}

#[test]
fn equalizer_and_trim_levels() -> Result<()> {
    let peak = || with("eq1", &[("type", 4.), ("gain", 12.)]);
    near(response(peak(), 1000., -20.)?, -8., 0.05);
    near(response(peak(), 50., -20.)?, -20., 0.1);
    let cut = with("eq1", &[("type", 0.), ("freq", 1000.), ("slope", 3.)]);
    near(response(cut.clone(), 1000., -6.)?, -9.01, 0.1);
    near(response(cut, 250., -6.)?, -54.2, 0.4);
    for (slope, down) in [(0., 6.), (1., 12.), (2., 18.), (3., 24.)] {
        let low = with("eq1", &[("type", 5.), ("freq", 100.), ("slope", slope)]);
        let step = response(low.clone(), 800., 0.)? - response(low, 1600., 0.)?;
        near(step, down, 0.4);
    }
    let shelf = with("eq7", &[("lf_gain", 6.), ("hf_gain", -6.)]);
    near(response(shelf.clone(), 20., -20.)?, -14., 0.3);
    near(response(shelf, 18_000., -20.)?, -26., 0.3);
    near(
        response(with("trim", &[("gain", -6.)]), 440., 0.)?,
        -6.,
        0.02,
    );
    // The narrow range stops at six decibels.
    near(
        response(with("trim", &[("gain", 12.)]), 440., -20.)?,
        -14.,
        0.02,
    );
    Ok(())
}

#[test]
fn dynamics_follow_their_static_curves() -> Result<()> {
    let slow = [("threshold", -24.), ("ratio", 4.), ("release", 4000.)];
    near(response(with("comp", &slow), 1000., -4.)?, -19., 0.6);
    near(response(with("comp", &slow), 1000., -30.)?, -30., 0.05);
    let gate = [("threshold", -30.), ("ratio", 100.), ("range", -40.)];
    near(response(with("gate", &gate), 1000., -50.)?, -90., 0.6);
    near(response(with("gate", &gate), 1000., -10.)?, -10., 0.2);
    let ess = [("freq", 4000.), ("range", -12.), ("high_only", 0.)];
    near(response(with("deesser", &ess), 9000., -10.)?, -22., 1.5);
    near(response(with("deesser", &ess), 300., -10.)?, -10., 0.1);
    Ok(())
}

#[test]
fn vintage_processors_follow_their_panels() -> Result<()> {
    // Quiet audio keeps its level at the usual marks.
    near(response(with("fet", &[]), 1000., -40.)?, -40., 0.05);
    let louder = with("fet", &[("input", -20.), ("output", -18.)]);
    near(response(louder, 1000., -50.)?, -40., 0.05);
    let slow = [("release", 1100.), ("attack", 20.)];
    let ratio = |n| [&slow[..], &[("ratio", n)]].concat();
    near(response(with("fet", &ratio(0.)), 1000., -4.)?, -19., 0.8);
    near(response(with("fet", &ratio(3.)), 1000., -4.)?, -19.2, 0.8);
    near(
        response(with("fet", &[("input", -60.)]), 1000., 0.)?,
        -200.,
        1.,
    );
    let opto = |values: &[(&str, f32)]| with("opto", values);
    near(response(opto(&[("reduction", 0.)]), 1000., -4.)?, -4., 0.05);
    let [soft, hard] = [0., 1.].map(|limit| {
        let values = [("reduction", 50.), ("limit", limit)];
        response(opto(&values), 1000., -4.).unwrap()
    });
    near(soft, -14.7, 1.);
    assert!(hard < soft - 1.5, "{hard} {soft}");
    // Without lows in the detector, a bass note passes.
    let bass = opto(&[("reduction", 50.), ("emphasis", 100.)]);
    assert!(response(bass, 60., -4.)? > -7.);
    near(response(with("program", &[]), 1000., -20.)?, -20., 0.01);
    let low = with("program", &[("low_boost", 10.), ("low_freq", 3.)]);
    near(response(low, 20., -20.)?, -6.5, 0.6);
    let high = with("program", &[("high_boost", 10.), ("bandwidth", 0.)]);
    near(response(high, 8000., -20.)?, -2., 0.1);
    let dull = with("program", &[("high_cut", 10.), ("cut_freq", 0.)]);
    near(response(dull, 18_000., -20.)?, -36., 1.);
    // Both low controls together lift the bottom and dip above it.
    let trick = [("low_boost", 6.), ("low_cut", 6.), ("low_freq", 2.)];
    let bottom = response(with("program", &trick), 25., -20.)?;
    let above = response(with("program", &trick), 300., -20.)?;
    assert!(bottom > -19. && above < -20.5, "{bottom} {above}");
    let squash = [
        ("threshold", -24.),
        ("ratio", 4.),
        ("knee", 0.),
        ("release", 4000.),
    ];
    near(response(with("procomp", &squash), 1000., -4.)?, -19., 0.6);
    let dry = [&squash[..], &[("dry", 100.), ("output", -6.)]].concat();
    near(response(with("procomp", &dry), 1000., -4.)?, -10., 0.05);
    let shallow = [&squash[..], &[("depth", 3.)]].concat();
    near(response(with("procomp", &shallow), 1000., -4.)?, -7., 0.1);
    Ok(())
}

#[test]
fn pedals_sweep_echo_and_bend() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let run = |insert: Insert, input: Vec<f32>, frames: usize| -> Result<Vec<Frame>> {
        let (path, mut doc) = session(dir.path(), vec![("T", input)])?;
        doc.tracks[0].inserts = vec![insert];
        play(&doc, &path, frames, 512)
    };
    let peak_near = |out: &[Frame], at: usize| {
        let near = &out[at - 200..at + 200];
        near.iter().map(|f| f[0].abs()).fold(0f32, f32::max)
    };
    // Echoes land on time and each is quieter than the last.
    let echo = with(
        "tapeecho",
        &[
            ("delay", 100.),
            ("mix", 100.),
            ("wow", 0.),
            ("feedback", 5.),
        ],
    );
    let step = RATE as usize / 10;
    let out = run(echo, click(0, RATE as usize), RATE as usize)?;
    let heights = [1, 2, 3].map(|n| peak_near(&out, n * step));
    assert!(heights[0] > 0.1 && peak_near(&out, step / 2) < 1e-4);
    assert!(heights[0] > heights[1] && heights[1] > heights[2] && heights[2] > 0.);
    // The runaway end stays within the tape's limits.
    let wild = with(
        "tapeecho",
        &[("delay", 20.), ("feedback", 10.), ("mix", 100.)],
    );
    let loud = run(wild, sine(300., 1.).collect(), RATE as usize)?;
    assert!(loud.iter().flatten().all(|x| x.abs() < 8.));
    // A resting flanger is a comb: half its delay cancels a matching tone.
    let comb = |ms| {
        with(
            "flanger",
            &[
                ("depth", 0.),
                ("feedback", 0.),
                ("pre_delay", ms),
                ("speed", 0.),
            ],
        )
    };
    assert!(response(comb(0.5), 1000., -10.)? < -50.);
    near(response(comb(1.), 1000., -10.)?, -10., 0.1);
    near(
        response(with("chorus", &[("mix", 0.)]), 1000., -10.)?,
        -10.,
        0.01,
    );
    // Drive limits loud input and adds little to quiet input's shape.
    for voice in [0., 1.] {
        let hot = |level| {
            let values = [("voice", voice), ("drive", 8.)];
            response(with("drive", &values), 1000., level).unwrap()
        };
        assert!(hot(-10.) - hot(-30.) < 6., "{voice}");
    }
    near(
        response(with("drive", &[("mix", 0.)]), 1000., -10.)?,
        -10.,
        0.01,
    );
    Ok(())
}

#[test]
fn every_plugin_is_finite_block_independent_and_repeatable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut seed = 1u32;
    let noise = (0..RATE / 2)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed as f32 / u32::MAX as f32 - 0.5) * 1.8
        })
        .collect();
    let (path, mut doc) = session(dir.path(), vec![("T", noise)])?;
    for spec in CATALOG {
        for pick in [0., 0.5, 1.] {
            let mut insert = Insert::new(spec.id);
            for p in spec.params {
                insert.set(p, p.min + (p.max - p.min) * pick);
            }
            doc.tracks[0].inserts = vec![insert];
            let a = play(&doc, &path, 24_000, 512)?;
            assert!(
                a.iter().flatten().all(|x| x.is_finite()),
                "{} {pick}",
                spec.id
            );
            assert_eq!(a, play(&doc, &path, 24_000, 77)?, "{} {pick}", spec.id);
            let mut p = doc.prepare(&path)?;
            let mut again = vec![[0.; 2]; 24_000];
            p.play();
            p.render(&mut again);
            p.seek(0);
            p.play();
            p.render(&mut again);
            assert_eq!(a, again, "{} keeps state across a seek", spec.id);
        }
    }
    Ok(())
}

#[test]
fn parallel_paths_stay_aligned_and_bounces_start_on_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let click = |at: usize| (0..9600).map(|n| f32::from(n == at)).collect::<Vec<_>>();
    let (path, mut doc) = session(dir.path(), vec![("A", click(1000)), ("B", click(1000))])?;
    let open = [("look_ahead", 1.), ("ratio", 1.)];
    doc.tracks[0].inserts = vec![with("gate", &open)];
    assert_eq!(doc.prepare(&path)?.latency(), 96);
    let out = play(&doc, &path, 4096, 512)?;
    let loud = |out: &[Frame]| {
        let found = out.iter().enumerate().filter(|(_, f)| f[0].abs() > 1e-3);
        found.map(|(n, _)| n).collect::<Vec<_>>()
    };
    assert_eq!(loud(&out), [1096]);
    near(out[1096][0], 2., 1e-3);
    // A bypassed insert keeps its delay, so toggling never shifts timing.
    doc.tracks[0].inserts[0].bypass = true;
    let out = play(&doc, &path, 4096, 512)?;
    assert_eq!((loud(&out), out[1096][0]), (vec![1096], 2.));
    let file = dir.path().join("out.wav");
    doc.prepare(&path)?.bounce_range(&file, 500..1500)?;
    let data = hound::WavReader::open(&file)?
        .into_samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let frames = data.chunks(2).map(|f| [f[0], f[1]]).collect::<Vec<_>>();
    assert_eq!((frames.len(), loud(&frames)), (1000, vec![500]));
    Ok(())
}

#[test]
fn strip_selects_and_filters_its_detector_input() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = vec![
        ("Bass", sine(100., 0.5).collect()),
        ("Key", sine(1000., 0.1).collect()),
    ];
    let (path, mut doc) = session(dir.path(), files)?;
    doc.tracks[1].gain = 0.;
    let mut listen = |source, shape: Option<f32>, routed| -> Result<f32> {
        let mut insert = with(
            "strip",
            &[
                ("key_listen", 1.),
                ("key_source", source),
                ("focus_on", f32::from(shape.is_some())),
                ("focus_type", shape.unwrap_or(0.)),
            ],
        );
        if routed {
            insert.key = Some("Key".into());
        }
        doc.tracks[0].inserts = vec![insert];
        let out = play(&doc, &path, 16000, 177)?;
        Ok(level(&out[8000..]))
    };
    near(listen(1., None, true)?, -6.02, 0.05);
    near(listen(2., None, true)?, -20., 0.05);
    assert!(listen(2., None, false)? < -100.);
    near(listen(1., Some(0.), true)?, -6.02, 0.1);
    assert!(listen(1., Some(1.), true)? < -45.);
    assert!(listen(2., Some(2.), true)? < -90.);
    near(listen(2., Some(3.), true)?, -20., 0.1);
    // Below the selected 1 kHz, the notch passes and the band rejects.
    near(listen(1., Some(2.), true)?, -6.1, 0.1);
    assert!(listen(1., Some(3.), true)? < -22.);
    let mut key = vec![0.; 48000];
    key[1000..1100].fill(1.);
    let (path, mut doc) = session(dir.path(), vec![("Voice", vec![0.5; 48000]), ("Hit", key)])?;
    doc.tracks[1].gain = 0.;
    for (detection, loud) in [(0., false), (1., true)] {
        let mut strip = with(
            "strip",
            &[
                ("key_source", 2.),
                ("key_detection", detection),
                ("comp_on", 1.),
                ("comp_threshold", -10.),
                ("comp_ratio", 100.),
                ("comp_attack", 0.01),
            ],
        );
        strip.key = Some("Hit".into());
        doc.tracks[0].inserts = vec![strip];
        let out = play(&doc, &path, 1600, 111)?;
        assert_eq!(out[1090][0] > 0.45, loud);
    }
    Ok(())
}
#[test]
fn strip_average_reduces_both_sides_equally_in_either_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", vec![0.5; 9600])])?;
    let mut rendered = |quiet: &str| {
        let split = with("adjuster", &[("split", 1.), (quiet, -20.)]);
        let strip = with(
            "strip",
            &[
                ("key_source", 1.),
                ("key_detection", 1.),
                ("comp_on", 1.),
                ("comp_threshold", -20.),
                ("comp_ratio", 100.),
                ("comp_attack", 0.1),
            ],
        );
        doc.tracks[0].inserts = vec![split, strip];
        play(&doc, &path, 9600, 83)
    };
    let right = rendered("r_gain")?;
    let left = rendered("gain")?;
    near(right[9500][0], 0.1, 0.003);
    for (r, l) in right.iter().zip(left) {
        assert_eq!(*r, [l[1], l[0]]);
        near(r[1], 0.1 * r[0], 1e-6);
    }
    Ok(())
}
#[test]
fn key_input_drives_the_detector() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let kick = sine(60., 1.)
        .enumerate()
        .map(|(n, x)| if n < 24_000 { 0. } else { x })
        .collect();
    let (path, mut doc) = session(
        dir.path(),
        vec![("Bass", sine(1000., 0.1).collect()), ("Kick", kick)],
    )?;
    doc.tracks[1].gain = 0.;
    let mut insert = with(
        "comp",
        &[("threshold", -30.), ("ratio", 100.), ("release", 1000.)],
    );
    insert.key = Some("Kick".into());
    doc.tracks[0].inserts = vec![insert];
    let out = play(&doc, &path, RATE as usize, 256)?;
    near(level(&out[..24_000]), -20., 0.05);
    near(level(&out[24_000..]), -49.7, 0.5);
    doc.tracks[0].inserts[0].key = Some("Bass".into());
    assert!(doc.prepare(&path).is_err(), "self-key must be refused");
    doc.tracks[0].inserts[0].key = Some("Gone".into());
    assert!(doc.prepare(&path).is_err());
    Ok(())
}

#[test]
fn reverb_decays_at_the_requested_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let click = (0..RATE * 3).map(|n| f32::from(n == 0)).collect();
    let (path, mut doc) = session(dir.path(), vec![("T", click)])?;
    let set = [("decay", 1.), ("hf_cut", 20_000.), ("algorithm", 2.)];
    doc.tracks[0].inserts = vec![with("verb", &set)];
    let out = play(&doc, &path, RATE as usize * 3, 512)?;
    let energy = |from: usize| {
        let part = &out[from..from + 4800];
        10. * part.iter().map(|f| f[0] * f[0]).sum::<f32>().log10()
    };
    near(energy(12_000) - energy(36_000), 30., 3.);
    Ok(())
}

#[test]
fn delay_lands_on_its_sample() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let click = (0..RATE).map(|n| f32::from(n == 0)).collect();
    let (path, mut doc) = session(dir.path(), vec![("T", click)])?;
    let set = [("l_delay", 100.), ("l_mix", 100.), ("l_feedback", 50.)];
    doc.tracks[0].inserts = vec![with("moddelay", &set)];
    let out = play(&doc, &path, RATE as usize, 512)?;
    for (n, want) in [(0, 0.), (4799, 0.), (4800, 1.), (9600, 0.5), (14_400, 0.25)] {
        near(out[n][0], want, 1e-6);
    }
    Ok(())
}

#[test]
fn live_controls_and_meters() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", sine(1000., 0.5).collect())])?;
    doc.tracks[0].inserts = vec![with("comp", &[("threshold", -30.)])];
    let mut p = doc.prepare(&path)?;
    let live = p.controls()[0][0].clone().unwrap();
    let mut out = vec![[0.; 2]; 12_000];
    p.play();
    p.render(&mut out);
    assert!(live.take_reduction() < -10.);
    doc.tracks[0].inserts[0].bypass = true;
    live.update(&doc.tracks[0].inserts[0]);
    p.render(&mut out);
    near(level(&out), -6.02, 0.05);
    Ok(())
}

#[test]
fn identities_resolve_and_unknown_plugins_survive() -> Result<()> {
    let who = |name: &str, manufacturer: &str, product: &str| Identity {
        name: name.into(),
        manufacturer: manufacturer.into(),
        product: product.into(),
        ..Default::default()
    };
    // Every identity belongs to exactly one processor.
    let mut seen = std::collections::BTreeSet::new();
    for s in CATALOG {
        for &(m, p) in s.replaces {
            assert!(seen.insert((m, p)));
            assert_eq!(for_identity(&who("any", m, p)).unwrap().id, s.id);
        }
    }
    // Bundled plug-ins without a known code go by name, others never do.
    let mut names = std::collections::BTreeSet::new();
    for s in CATALOG {
        for name in s.names {
            assert!(names.insert(name.to_lowercase()), "{name} is listed twice");
            for maker in ["Digi", "Wzoo"] {
                assert_eq!(for_identity(&who(name, maker, "????")).unwrap().id, s.id);
            }
            assert!(for_identity(&who(name, "Else", "????")).is_none());
        }
    }
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", sine(1000., 0.5).collect())])?;
    let plain = play(&doc, &path, 4800, 512)?;
    let mut lost = Insert::standing_in(who("Mystery", "Nope", "none"));
    lost.original_state = Some("00ff10".into());
    assert_eq!((lost.title(), lost.plugin.as_str()), ("Mystery", ""));
    doc.tracks[0].inserts = vec![lost];
    doc.save_new(&path)?;
    let back = Session::load(&path)?;
    assert_eq!(back, doc);
    assert_eq!(play(&back, &path, 4800, 512)?, plain);
    doc.tracks[0].inserts = vec![Insert::new("nothing")];
    assert!(doc.prepare(&path).is_err());
    let mut bad = Insert::new("comp");
    bad.params.insert("ratio".into(), f32::NAN);
    doc.tracks[0].inserts = vec![bad];
    assert!(doc.prepare(&path).is_err());
    Ok(())
}

#[test]
fn a_short_hit_opens_the_gate_through_its_hold() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Quiet bed with one loud sample. The bed must rise after the hit.
    let bed = (0..48_000).map(|n| if n == 24_000 { 1. } else { 0.001 });
    let (path, mut doc) = session(dir.path(), vec![("T", bed.collect())])?;
    let set = [("threshold", -20.), ("ratio", 100.), ("range", -40.)];
    doc.tracks[0].inserts = vec![with("gate", &set)];
    let out = play(&doc, &path, 48_000, 512)?;
    near(out[23_999][0], 0.00001, 2e-6);
    near(out[24_000 + 2_000][0], 0.001, 2e-5);
    assert!(out[47_999][0] < 0.00005);
    Ok(())
}

fn click(at: usize, frames: usize) -> Vec<f32> {
    (0..frames).map(|n| f32::from(n == at)).collect()
}
fn loud(out: &[Frame]) -> Vec<usize> {
    let found = out.iter().enumerate().filter(|(_, f)| f[0].abs() > 1e-3);
    found.map(|(n, _)| n).collect()
}
/// Passes audio untouched, 96 frames late at 48 kHz.
fn late() -> Insert {
    with("gate", &[("look_ahead", 1.), ("ratio", 1.)])
}

#[test]
fn the_last_frame_and_every_echo_are_heard_live_and_offline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Shorter than the latency itself.
    let (path, mut doc) = session(dir.path(), vec![("T", click(49, 50))])?;
    doc.tracks[0].inserts = vec![late()];
    let mut p = doc.prepare(&path)?;
    let mut out = vec![[0.; 2]; 256];
    p.play();
    p.render(&mut out);
    assert_eq!(loud(&out), [145]);
    assert!(p.finished() && p.position() == 50);

    let echo = [("l_delay", 100.), ("l_mix", 100.), ("l_feedback", 50.)];
    doc.tracks[0].inserts = vec![with("moddelay", &echo), late()];
    let out = play(&doc, &path, 60_000, 512)?;
    assert_eq!(loud(&out)[..3], [4945, 9745, 14545]);
    let file = dir.path().join("whole.wav");
    doc.prepare(&path)?.bounce(&file)?;
    let whole = hound::WavReader::open(&file)?
        .into_samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let whole = whole.chunks(2).map(|f| [f[0], f[1]]).collect::<Vec<_>>();
    assert_eq!(loud(&whole)[..3], [4849, 9649, 14449]);
    // A chosen range keeps its exact length.
    let file = dir.path().join("part.wav");
    doc.prepare(&path)?.bounce_range(&file, 0..50)?;
    assert_eq!(hound::WavReader::open(&file)?.duration(), 50);
    let stems = doc.print_stems(
        &path,
        &dir.path().join("Stems"),
        None,
        &mut Default::default(),
    )?;
    let wav = stems.with_file_name("Audio").join("000001.wav");
    let stem = hound::WavReader::open(wav)?
        .into_samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let stem = stem.chunks(2).map(|f| [f[0], f[1]]).collect::<Vec<_>>();
    assert_eq!(stem, whole);
    Ok(())
}

#[test]
fn a_late_key_holds_back_the_keyed_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let hit = || click(1000, 9600);
    let files = vec![("Kick", hit()), ("Bass", hit()), ("Dry", hit())];
    let (path, mut doc) = session(dir.path(), files)?;
    doc.tracks[0].inserts = vec![late()];
    let mut comp = with("comp", &[("ratio", 1.)]);
    comp.key = Some("Kick".into());
    doc.tracks[1].inserts = vec![comp];
    let out = play(&doc, &path, 4096, 100)?;
    assert_eq!((loud(&out), out[1096][0]), (vec![1096], 3.));
    let stems = doc.print_stems(
        &path,
        &dir.path().join("Stems"),
        Some(500..1500),
        &mut Default::default(),
    )?;
    for n in 1..=3 {
        let wav = stems.with_file_name("Audio").join(format!("{n:06}.wav"));
        let data = hound::WavReader::open(wav)?
            .into_samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!((data.len(), data[1000]), (2000, 1.), "stem {n}");
    }
    Ok(())
}

#[test]
fn automation_follows_delayed_audio_around_loops() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ramp = (0..4000).map(|n| 0.1 + n as f32 / 8000.).collect();
    let (path, mut doc) = session(dir.path(), vec![("T", ramp)])?;
    let point = |frame, gain| brotools_engine::GainPoint {
        frame,
        gain,
        step: false,
    };
    doc.tracks[0].gain_points = vec![
        point(0, 1.),
        point(1103, 1.),
        point(1104, 0.25),
        point(4000, 0.5),
    ]
    .into();
    // The second loop is shorter than the delay.
    for range in [1000..1200, 1090..1130] {
        let run = |doc: &Session| -> Result<Vec<Frame>> {
            let mut p = doc.prepare(&path)?;
            p.set_loop(Some(range.clone()))?;
            let mut out = vec![[0.; 2]; 3000];
            p.play();
            for part in out.chunks_mut(170) {
                p.render(part);
            }
            Ok(out)
        };
        let mut plain = doc.clone();
        plain.tracks[0].inserts = vec![];
        let want = run(&plain)?;
        let mut delayed = doc.clone();
        delayed.tracks[0].inserts = vec![late()];
        let got = run(&delayed)?;
        for (n, (a, b)) in want.iter().zip(&got[96..]).enumerate() {
            assert!(
                (a[0] - b[0]).abs() < 1e-6,
                "{range:?} frame {n}: {a:?} {b:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn sweeping_an_equalizer_never_builds_energy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut hit = click(0, 96_000);
    hit[0] = 0.1;
    let (path, mut doc) = session(dir.path(), vec![("T", hit)])?;
    let low = with("eq1", &[("freq", 20.), ("q", 10.), ("gain", 18.)]);
    let high = with("eq1", &[("freq", 20_000.), ("q", 10.), ("gain", 18.)]);
    doc.tracks[0].inserts = vec![low.clone()];
    let mut p = doc.prepare(&path)?;
    let live = p.controls()[0][0].clone().unwrap();
    let mut out = vec![[0.; 2]; 96_000];
    p.play();
    for (n, part) in out.chunks_mut(16).enumerate() {
        live.update(if n % 50 == 0 { &high } else { &low });
        p.render(part);
    }
    let top = out.iter().flatten().fold(0f32, |m, x| m.max(x.abs()));
    assert!(top < 1., "peak {top}");
    let rest = out[90_000..]
        .iter()
        .flatten()
        .fold(0f32, |m, x| m.max(x.abs()));
    assert!(rest < 1e-3, "residue {rest}");
    Ok(())
}

#[test]
fn live_handles_belong_to_one_plugin() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 48_000))])?;
    let echo = [("l_delay", 10.), ("l_mix", 100.)];
    doc.tracks[0].inserts = vec![with("moddelay", &echo)];
    let want = play(&doc, &path, 48_000, 512)?;
    let mut p = doc.prepare(&path)?;
    p.controls()[0][0]
        .clone()
        .unwrap()
        .update(&Insert::new("eq1"));
    let mut out = vec![[0.; 2]; 48_000];
    p.play();
    p.render(&mut out);
    assert_eq!(out, want);
    Ok(())
}

#[test]
fn a_listened_key_keeps_the_reported_latency() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = vec![("A", click(1000, 9600)), ("B", click(1000, 9600))];
    let (path, mut doc) = session(dir.path(), files)?;
    let mut gate = with("gate", &[("look_ahead", 1.), ("key_listen", 1.)]);
    doc.tracks[0].inserts = vec![gate.clone()];
    assert_eq!(loud(&play(&doc, &path, 4096, 512)?), [1096]);
    gate.key = Some("B".into());
    doc.tracks[0].inserts = vec![gate];
    assert_eq!(loud(&play(&doc, &path, 4096, 512)?), [1096]);
    Ok(())
}

#[test]
fn pausing_keeps_echoes_and_seeking_drops_them() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 48_000))])?;
    let echo = [("l_delay", 100.), ("l_mix", 100.), ("l_feedback", 50.)];
    doc.tracks[0].inserts = vec![with("moddelay", &echo), late()];
    let want = play(&doc, &path, 40_000, 512)?;
    assert!(loud(&want).len() >= 3);
    let mut p = doc.prepare(&path)?;
    let mut out = vec![[0.; 2]; 40_000];
    p.play();
    p.render(&mut out[..3000]);
    p.pause();
    p.render(&mut [[0.; 2]; 700]);
    p.play();
    p.render(&mut out[3000..]);
    assert_eq!(out, want);
    // The line holds an impulse when the seek arrives.
    p.seek(10);
    p.play();
    p.render(&mut out);
    assert!(loud(&out).is_empty());
    p.seek(0);
    p.play();
    p.render(&mut out);
    assert_eq!(out, want);
    Ok(())
}

#[test]
fn a_muted_key_is_silent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = vec![
        ("Bass", vec![0.; 4800]),
        ("Kick", sine(200., 0.5).collect()),
    ];
    let (path, mut doc) = session(dir.path(), files)?;
    let mut comp = with("comp", &[("key_listen", 1.)]);
    comp.key = Some("Kick".into());
    doc.tracks[0].inserts = vec![comp];
    doc.tracks[1].gain = 0.;
    assert!(!loud(&play(&doc, &path, 4000, 512)?).is_empty());
    doc.tracks[1].mute = true;
    assert!(loud(&play(&doc, &path, 4000, 512)?).is_empty());
    Ok(())
}

#[test]
fn moving_controls_ignore_block_and_loop_sizes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", vec![0.5; 9600])])?;
    doc.tracks[0].inserts = vec![with("trim", &[("gain", 0.)])];
    let run = |blocks: &[usize], range: Option<std::ops::Range<u64>>| -> Result<Vec<Frame>> {
        let mut p = doc.prepare(&path)?;
        p.set_loop(range)?;
        let live = p.controls()[0][0].clone().unwrap();
        let mut out = vec![[0.; 2]; 4096];
        p.play();
        p.render(&mut out[..1000]);
        live.update(&with("trim", &[("gain", 6.)]));
        let mut at = 1000;
        for block in blocks.iter().cycle() {
            let to = (at + block).min(out.len());
            p.render(&mut out[at..to]);
            at = to;
            if at == out.len() {
                break;
            }
        }
        Ok(out)
    };
    let want = run(&[512], None)?;
    near(want[4095][0], 0.9976, 1e-3);
    assert_eq!(want, run(&[1], None)?);
    assert_eq!(want, run(&[7, 300, 64], None)?);
    assert_eq!(want, run(&[512], Some(0..50))?);
    Ok(())
}

#[test]
fn a_seek_settles_controls_and_bypass() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", vec![0.5; 9600])])?;
    doc.tracks[0].inserts = vec![with("trim", &[("invert", 1.)])];
    let mut p = doc.prepare(&path)?;
    let live = p.controls()[0][0].clone().unwrap();
    let mut out = [[0.; 2]; 1];
    p.play();
    p.render(&mut out);
    assert_eq!(out[0][0], -0.5);
    let mut off = with("trim", &[("invert", 1.)]);
    off.bypass = true;
    live.update(&off);
    p.render(&mut out);
    assert!(out[0][0] < -0.4);
    p.seek(0);
    p.play();
    p.render(&mut out);
    assert_eq!(out[0][0], 0.5);
    Ok(())
}

#[test]
fn overflow_stays_inside_the_plugin_that_caused_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", vec![1.; 9600])])?;
    let hot = with("strip", &[("trim", 36.), ("output", 12.), ("eq_on", 0.)]);
    doc.tracks[0].inserts = vec![hot; 9];
    doc.tracks[0].inserts[8].bypass = true;
    let out = play(&doc, &path, 4096, 512)?;
    assert!(out.iter().flatten().all(|x| x.is_finite()));
    Ok(())
}

#[test]
fn deesser_leaves_the_octave_below_alone() -> Result<()> {
    for high_only in [0., 1.] {
        let ess = [("freq", 4000.), ("high_only", high_only), ("range", -20.)];
        near(response(with("deesser", &ess), 2000., -10.)?, -10., 0.1);
        near(response(with("deesser", &ess), 200., -10.)?, -10., 0.1);
        assert!(response(with("deesser", &ess), 9000., -10.)? < -20.);
    }
    let deep = [("freq", 2000.), ("high_only", 0.), ("range", -40.)];
    near(response(with("deesser", &deep), 9000., 0.)?, -40., 1.);
    let listen = [("freq", 4000.), ("listen", 1.)];
    near(response(with("deesser", &listen), 4000., 0.)?, -3., 0.2);
    near(response(with("deesser", &listen), 2000., 0.)?, -25., 1.);
    Ok(())
}

#[test]
fn shelves_reach_their_full_range() -> Result<()> {
    let low = with("eq1", &[("type", 3.), ("gain", 18.), ("freq", 1000.)]);
    near(response(low, 30., -30.)?, -12., 0.2);
    let high = with("eq1", &[("type", 2.), ("gain", -18.), ("freq", 1000.)]);
    near(response(high, 18_000., 0.)?, -18., 0.2);
    let sharp = |q| {
        with(
            "eq1",
            &[("type", 3.), ("gain", 12.), ("freq", 1000.), ("q", q)],
        )
    };
    let change = response(sharp(10.), 700., -30.)? - response(sharp(2.), 700., -30.)?;
    assert!(change.abs() > 3., "Q above two has no effect");
    Ok(())
}

#[test]
fn strip_fader_placement_and_gate_hysteresis() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut samples = vec![0.05; 48000];
    samples[10000..18000].fill(0.5);
    samples[28000..38000].fill(0.01);
    let (path, mut doc) = session(dir.path(), vec![("T", samples)])?;
    let mut through = |values: &[(&str, f32)]| {
        doc.tracks[0].inserts = vec![with("strip", values)];
        play(&doc, &path, 48000, 256)
    };
    let mut settings = vec![
        ("comp_on", 1.),
        ("comp_ratio", 100.),
        ("comp_threshold", -20.),
        ("comp_attack", 0.1),
        ("output", -20.),
    ];
    let post = through(&settings)?;
    settings.push(("fader_position", 1.));
    let pre = through(&settings)?;
    settings.push(("fader_on", 0.));
    let off = through(&settings)?;
    near(post[17000][0], 0.01, 0.001);
    near(pre[17000][0], 0.05, 0.001);
    near(off[17000][0], 0.10, 0.003);
    let mut gate = vec![
        ("gate_on", 1.),
        ("gate_ratio", 100.),
        ("gate_threshold", -30.),
        ("gate_hysteresis", 10.),
        ("gate_hold", 5.),
        ("gate_release", 5.),
    ];
    let out = through(&gate)?;
    for n in [9000, 47000] {
        assert!(out[n][0] < 0.001);
    }
    near(out[27000][0], 0.05, 1e-5);
    gate[1].1 = 2.;
    near(through(&gate)?[9000][0], 0.05, 1e-5);
    Ok(())
}
#[test]
fn strip_meter_adds_only_simultaneous_reduction() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // The expander works on the bed, the compressor on the loud part.
    let bed = (0..4800)
        .map(|n| if n < 2464 { 0.001 } else { 1. })
        .collect();
    let (path, mut doc) = session(dir.path(), vec![("T", bed)])?;
    doc.tracks[0].inserts = vec![with(
        "strip",
        &[
            ("gate_on", 1.),
            ("comp_on", 1.),
            ("gate_threshold", -40.),
            ("gate_ratio", 100.),
            ("gate_range", -20.),
            ("gate_attack", 0.01),
            ("gate_release", 5.),
            ("comp_threshold", -20.),
            ("comp_ratio", 100.),
            ("comp_attack", 0.01),
        ],
    )];
    let mut p = doc.prepare(&path)?;
    let live = p.controls()[0][0].clone().unwrap();
    p.play();
    p.render(&mut vec![[0.; 2]; 2432]);
    near(live.take_reduction(), -20., 0.1);
    p.render(&mut [[0.; 2]; 128]);
    near(live.take_reduction(), -20., 1.);
    Ok(())
}

#[test]
fn unusable_rates_and_timelines_are_refused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 100))])?;
    doc.tracks[0].inserts = vec![with("moddelay", &[])];
    for rate in [2, u32::MAX] {
        doc.sample_rate = rate;
        let error = doc.prepare(&path).err().unwrap().to_string();
        assert!(error.contains("do not run at"), "{error}");
    }
    doc.sample_rate = RATE;
    doc.minimum_frames = Some(u64::MAX);
    assert!(
        doc.prepare(&path)
            .err()
            .unwrap()
            .to_string()
            .contains("overflow")
    );
    doc.minimum_frames = None;
    let mut wide = doc.clone();
    wide.tracks[0].inserts = vec![with("moddelay", &[]); 10];
    wide.tracks = (0..60)
        .map(|n| {
            let mut t = wide.tracks[0].clone();
            t.name = format!("T{n}");
            t
        })
        .collect();
    let error = wide.prepare(&path).err().unwrap().to_string();
    assert!(error.contains("memory"), "{error}");
    Ok(())
}

fn read(path: &Path) -> Result<Vec<Frame>> {
    let data = hound::WavReader::open(path)?
        .into_samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(data.chunks(2).map(|f| [f[0], f[1]]).collect())
}

#[test]
fn filters_ring_out_after_the_last_clip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let bass = sine(40., 0.5).take(4_800).collect();
    let (path, mut doc) = session(dir.path(), vec![("T", bass)])?;
    let inserts = [
        with("program", &[("low_boost", 10.), ("low_freq", 0.)]),
        with("eq7", &[("lf_gain", 12.), ("lf_freq", 20.)]),
        with(
            "eq1",
            &[("type", 4.), ("freq", 40.), ("gain", 12.), ("q", 10.)],
        ),
        with("strip", &[("lf_gain", 12.), ("lf_freq", 20.)]),
        with("drive", &[]),
        with("comp", &[("key_listen", 1.), ("key_lp", 100.)]),
        with("gate", &[("key_listen", 1.), ("key_hp", 100.)]),
        with("procomp", &[("key_listen", 1.), ("key_lp", 100.)]),
        with(
            "strip",
            &[("comp_on", 1.), ("key_listen", 1.), ("key_lp", 100.)],
        ),
        with("deesser", &[("freq", 500.)]),
        with("deesser", &[("freq", 500.), ("listen", 1.)]),
    ];
    for (n, insert) in inserts.into_iter().enumerate() {
        let name = format!("{} {n}", insert.plugin);
        doc.tracks[0].inserts = vec![insert];
        doc.minimum_frames = None;
        let file = dir.path().join(format!("{name}.wav"));
        doc.prepare(&path)?.bounce(&file)?;
        let short = read(&file)?;
        assert!(short.len() > 4_800, "{name} stops with the clip");
        doc.minimum_frames = Some(96_000);
        let long = play(&doc, &path, 96_000, 512)?;
        assert_eq!(short[..], long[..short.len()], "{name}");
        let peak = |out: &[Frame]| out.iter().map(|f| f[0].abs()).fold(0f32, f32::max);
        assert!(peak(&long[short.len()..]) < peak(&long) * 0.002, "{name}");
    }
    // Without any gain there is nothing to wait for.
    doc.tracks[0].inserts = vec![with("eq7", &[]), with("program", &[])];
    doc.minimum_frames = None;
    assert_eq!(doc.prepare(&path)?.tail(), 0);
    Ok(())
}
#[test]
fn a_listened_key_is_never_blended_with_the_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = vec![
        ("Bass", sine(100., 0.5).collect()),
        ("Kick", sine(1000., 0.1).collect()),
    ];
    let (path, mut doc) = session(dir.path(), files)?;
    doc.tracks[1].gain = 0.;
    for dry in [0., 50., 100.] {
        let mut comp = with("procomp", &[("key_listen", 1.), ("dry", dry)]);
        comp.key = Some("Kick".into());
        doc.tracks[0].inserts = vec![comp];
        let out = play(&doc, &path, RATE as usize, 512)?;
        near(level(&out), -20., 0.05);
    }
    Ok(())
}

#[test]
fn filtered_echoes_and_listened_keys_finish_sounding() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(99, 100))])?;
    for delay in [0., 1.] {
        let set = [("l_delay", delay), ("l_mix", 100.), ("l_lpf", 100.)];
        doc.tracks[0].inserts = vec![with("moddelay", &set)];
        doc.minimum_frames = None;
        let file = dir.path().join(format!("short{delay}.wav"));
        doc.prepare(&path)?.bounce(&file)?;
        let short = read(&file)?;
        doc.minimum_frames = Some(48_000);
        let long = play(&doc, &path, 48_000, 512)?;
        assert_eq!(short[..], long[..short.len()]);
        let left = |out: &[Frame]| out.iter().map(|f| f[0].abs()).sum::<f32>();
        assert!(left(&long[short.len()..]) < left(&long) * 0.002, "{delay}");
    }
    doc.minimum_frames = None;

    let files = vec![("Kick", click(49, 50)), ("Bass", vec![0.; 50])];
    let (path, mut doc) = session(dir.path(), files)?;
    let echo = with("moddelay", &[("l_delay", 100.), ("l_mix", 100.)]);
    doc.tracks[0].inserts = vec![echo.clone()];
    doc.tracks[0].gain = 0.;
    let mut comp = with("comp", &[("key_listen", 1.)]);
    comp.key = Some("Kick".into());
    doc.tracks[1].inserts = vec![comp, echo];
    let file = dir.path().join("keyed.wav");
    doc.prepare(&path)?.bounce(&file)?;
    assert_eq!(loud(&read(&file)?), [49 + 9600]);
    Ok(())
}

#[test]
fn overflow_and_bypass_are_bounded_sample_by_sample() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", vec![0.25, 1., 0.25, 0.25])])?;
    let mut hot = doc.tracks[0].clips[0].clone();
    (hot.start, hot.offset, hot.frames, hot.gain) = (1, 1, 1, 2e38);
    doc.tracks[0].clips[0].frames = 1;
    doc.tracks[0].clips.push(hot);
    doc.tracks[0].inserts = vec![with("trim", &[("gain", 6.)])];
    let whole = play(&doc, &path, 4, 4)?;
    near(whole[0][0], 0.4988, 1e-3);
    assert_eq!(whole[1][0], f32::MAX);
    assert_eq!(whole, play(&doc, &path, 4, 1)?);

    let loud = (0..400).map(|_| 1.).collect();
    let (path, mut doc) = session(dir.path(), vec![("L", loud)])?;
    doc.tracks[0].clips[0].gain = 2e38;
    doc.tracks[0].inserts = vec![with("trim", &[("invert", 1.)])];
    let mut p = doc.prepare(&path)?;
    let live = p.controls()[0][0].clone().unwrap();
    let mut out = [[0.; 2]; 400];
    p.play();
    p.render(&mut out[..10]);
    let mut off = doc.tracks[0].inserts[0].clone();
    off.bypass = true;
    live.update(&off);
    p.render(&mut out[10..]);
    assert!(out.iter().flatten().all(|x| x.is_finite()));
    assert_eq!(out[399][0], 2e38);
    Ok(())
}

#[test]
fn bounces_use_the_latest_live_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 2400))])?;
    let mut echo = with("moddelay", &[("l_delay", 100.), ("l_mix", 100.)]);
    echo.bypass = true;
    doc.tracks[0].inserts = vec![echo.clone()];
    let p = doc.prepare(&path)?;
    echo.bypass = false;
    p.controls()[0][0].as_ref().unwrap().update(&echo);
    let file = dir.path().join("live.wav");
    p.bounce(&file)?;
    assert_eq!(loud(&read(&file)?), [4800]);
    Ok(())
}

#[test]
fn selectors_hold_whole_numbers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 100))])?;
    let mut gate = Insert::new("gate");
    gate.params.insert("look_ahead".into(), 0.75);
    doc.tracks[0].inserts = vec![gate];
    assert!(doc.prepare(&path).is_err());
    Ok(())
}

#[test]
fn alignment_memory_is_checked_before_use() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 100))])?;
    let dry = doc.tracks[0].clone();
    doc.sample_rate = 48_000;
    // Eighty look-ahead returns in series, each with a full rack.
    let mut chain = (0..80)
        .map(|n| {
            let mut t = brotools_engine::Track::auxiliary(format!("R{n}"));
            t.inserts = vec![late(); 10];
            t.routing.output = (n < 79).then(|| format!("R{}", n + 1));
            t
        })
        .collect::<Vec<_>>();
    chain.extend((0..3600).map(|n| {
        let mut t = dry.clone();
        t.name = format!("D{n}");
        t
    }));
    doc.tracks = chain;
    let error = doc.prepare(&path).err().unwrap().to_string();
    assert!(error.contains("memory"), "{error}");
    Ok(())
}

#[test]
fn delay_and_alignment_memory_share_one_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 100))])?;
    let dry = doc.tracks[0].clone();
    doc.sample_rate = 48_000;
    let mut tracks = (0..80)
        .map(|n| {
            let mut t = brotools_engine::Track::auxiliary(format!("R{n}"));
            t.inserts = vec![late(); 10];
            t.routing.output = (n < 79).then(|| format!("R{}", n + 1));
            t
        })
        .collect::<Vec<_>>();
    tracks.extend((0..1540).map(|n| {
        let mut t = dry.clone();
        t.name = format!("D{n}");
        if n < 40 {
            t.inserts = vec![Insert::new("moddelay"); 10];
        }
        t
    }));
    doc.tracks = tracks;
    let error = doc.prepare(&path).err().unwrap().to_string();
    assert!(error.contains("memory"), "{error}");
    Ok(())
}

#[test]
fn both_lines_of_a_key_count_against_the_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", click(0, 100))])?;
    let dry = doc.tracks[0].clone();
    doc.sample_rate = 48_000;
    let mut tracks = (0..80)
        .map(|n| {
            let mut t = brotools_engine::Track::auxiliary(format!("R{n}"));
            t.inserts = vec![late(); 10];
            t.routing.output = (n < 79).then(|| format!("R{}", n + 1));
            t
        })
        .collect::<Vec<_>>();
    // Just enough for one line of each of the keys below.
    tracks.extend((0..3235).map(|n| {
        let mut t = dry.clone();
        t.name = format!("D{n}");
        t
    }));
    doc.tracks = tracks;
    doc.prepare(&path)?;
    // Keys of the last return wait for all of the others.
    for insert in &mut doc.tracks[79].inserts {
        insert.key = Some("D0".into());
    }
    let error = doc.prepare(&path).err().unwrap().to_string();
    assert!(error.contains("memory"), "{error}");
    Ok(())
}

#[test]
fn high_cutoffs_ring_out_too() -> Result<()> {
    for rate in [8_000u32, 44_100, 48_000] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.json");
        let source = dir.path().join("T.wav");
        wav_at(&source, rate, click(99, 100).into_iter())?;
        let mut doc = Session::stems(&path, &[source])?;
        for cutoff in [1_000., 15_000., 21_900.] {
            let set = [
                ("l_mix", 100.),
                ("r_mix", 0.),
                ("l_lpf", cutoff),
                ("l_delay", 0.),
            ];
            doc.tracks[0].inserts = vec![with("moddelay", &set)];
            doc.minimum_frames = None;
            let file = dir.path().join(format!("{cutoff}.wav"));
            doc.prepare(&path)?.bounce(&file)?;
            let short = read(&file)?.len();
            doc.minimum_frames = Some(20_000);
            let long = play(&doc, &path, 20_000, 512)?;
            let sum = |out: &[Frame]| out.iter().map(|f| f[0].abs()).sum::<f32>();
            let lost = sum(&long[short..]) / sum(&long);
            assert!(lost < 0.02, "{rate} Hz, {cutoff}: {lost}");
        }
    }
    Ok(())
}

#[test]
fn strip_overflow_does_not_reach_later_samples() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("T", vec![0.5; 200])])?;
    let mut hot = doc.tracks[0].clips[0].clone();
    (hot.start, hot.offset, hot.frames, hot.gain) = (3, 3, 1, 2e38);
    let mut rest = doc.tracks[0].clips[0].clone();
    (rest.start, rest.offset, rest.frames) = (4, 4, 196);
    doc.tracks[0].clips[0].frames = 3;
    doc.tracks[0].clips.extend([hot, rest]);
    let mut strip = Insert::new("strip");
    let spec = brotools_engine::plugins::spec("strip").unwrap();
    for p in spec.params {
        if p.id.contains("trim") {
            strip.set(p, p.max);
        } else if p.id.ends_with("hpf_on") || p.id.ends_with("hp_on") || p.id == "eq_on" {
            strip.set(p, 1.);
        }
    }
    doc.tracks[0].inserts = vec![strip];
    let whole = play(&doc, &path, 200, 200)?;
    assert!(whole.iter().flatten().all(|x| x.is_finite()));
    assert_eq!(whole, play(&doc, &path, 200, 1)?);
    Ok(())
}

#[test]
fn bypassed_listeners_add_no_tail() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = vec![("Kick", click(0, 50)), ("Bass", vec![0.; 50])];
    let (path, mut doc) = session(dir.path(), files)?;
    let echo = with("moddelay", &[("l_delay", 100.), ("l_mix", 100.)]);
    doc.tracks[0].inserts = vec![echo.clone()];
    let mut comp = with("comp", &[("key_listen", 1.)]);
    comp.key = Some("Kick".into());
    comp.bypass = true;
    doc.tracks[1].inserts = vec![comp, echo];
    let file = dir.path().join("bypassed.wav");
    doc.prepare(&path)?.bounce(&file)?;
    let bypassed = read(&file)?.len();
    doc.tracks[1].inserts[0].params.clear();
    let file = dir.path().join("deaf.wav");
    doc.prepare(&path)?.bounce(&file)?;
    assert_eq!(bypassed, read(&file)?.len());
    Ok(())
}

#[test]
fn a_live_input_sounds_like_its_recording_played_back() -> Result<()> {
    use brotools_engine::{MediaPool, Pan, Track};
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("Live.brotools");
    let wav = dir.path().join("Voice.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let audio = (0..24000)
        .map(|n| {
            [
                (n as f32 * 0.05).sin() * 0.5,
                (n as f32 * 0.031).sin() * 0.3,
            ]
        })
        .collect::<Vec<_>>();
    let mut writer = hound::WavWriter::create(&wav, spec)?;
    for x in audio.iter().flatten() {
        writer.write_sample(*x)?;
    }
    writer.finalize()?;
    let mut doc = Session::stems(&project, &[wav])?;
    let send = |bus: &str, pre_fader| brotools_engine::Send {
        bus: bus.into(),
        gain: 0.7,
        pre_fader,
        ..Default::default()
    };
    let voice = &mut doc.tracks[0];
    (voice.gain, voice.balance) = (0.6, 0.);
    voice.pan = Some(Pan {
        left: -0.5,
        right: Some(1.),
        center: 0.,
    });
    voice.inserts = vec![Insert::new("comp"), Insert::new("limiter")];
    voice.routing.sends = vec![send("Verb", true), send("Echo", false)];
    voice.routing.output = Some("Group".into());
    for (name, insert) in [
        ("Verb", "hall"),
        ("Echo", "moddelay"),
        ("Group", "eq7"),
        ("Other", "hall"),
    ] {
        let mut bus = Track::auxiliary(name.into());
        bus.inserts = vec![Insert::new(insert)];
        doc.tracks.push(bus);
    }
    let mut played = vec![[0.; 2]; audio.len()];
    let mut player = doc.metered(&project, &mut MediaPool::default())?;
    player.enable_monitoring();
    player.play();
    player.render(&mut played);
    let heard = [0].into_iter().collect();
    let (bare, reached) = doc.stripped(&heard);
    assert!(reached.into_iter().eq(0..4));
    assert!(bare.tracks[4].inserts.is_empty() && !bare.tracks[1].inserts.is_empty());
    assert!(bare.tracks[0].clips.is_empty());
    let mut strips = bare.live_strips(&project, &mut MediaPool::default(), &heard, 1024)?;
    let mut live = vec![[0.; 2]; audio.len()];
    let mut at = 0;
    // Any size of block.
    for size in [64, 1024, 7, 500].into_iter().cycle() {
        let count = size.min(audio.len() - at);
        if count == 0 {
            break;
        }
        let mut buses = [[0.; 2]; 1024];
        let own = &mut live[at..at + count];
        let input = |track, from, out: &mut [Frame]| {
            assert_eq!(track, 0);
            out.copy_from_slice(&audio[at + from..][..out.len()]);
        };
        strips.render(own, &mut buses[..count], None, |_| true, input);
        for (x, bus) in own.iter_mut().zip(buses) {
            *x = [x[0] + bus[0], x[1] + bus[1]];
        }
        at += count;
    }
    let late = live
        .iter()
        .zip(&played)
        .flat_map(|(a, b)| [(a[0], b[0]), (a[1], b[1])]);
    let off = late.map(|(a, b)| (a - b).abs()).fold(0., f32::max);
    assert!(
        played.iter().any(|x| x[0].abs() > 0.05) && off < 1e-3,
        "{off}"
    );
    let level = strips.mixer().take_peaks(0);
    assert!(level[0][0] > 0. && level[1][0] > 0. && strips.controls()[0].len() == 2);
    Ok(())
}

/// Renders `doc` with track 0 played live, and returns the mix. The buses of
/// the live strips are left out, as the player has them.
fn live_mix(
    project: &Path,
    doc: &Session,
    voice: &[Frame],
    open: impl Fn(usize) -> bool + Copy,
) -> Result<Vec<Frame>> {
    use brotools_engine::MediaPool;
    let heard = [0].into_iter().collect();
    let mut pool = MediaPool::default();
    let bare = doc.stripped(&heard).0;
    let mut strips = bare.live_strips(project, &mut pool, &heard, 1024)?;
    strips.start(open);
    let mut rest = doc.clone();
    rest.tracks[0].clips.clear();
    rest.tracks[0].inserts.clear();
    rest.tracks[0].routing.sends.clear();
    rest.minimum_frames = Some(voice.len() as u64);
    let mut player = rest.metered(project, &mut pool)?;
    rest.add_keys(
        &mut player,
        project,
        &mut pool,
        &doc.key_sources(&heard),
        500,
    )?;
    player.enable_monitoring();
    player.play();
    let mut mix = vec![[0.; 2]; voice.len()];
    for (n, out) in mix.chunks_mut(500).enumerate() {
        let (mut own, mut buses) = ([[0.; 2]; 500], [[0.; 2]; 500]);
        let count = out.len();
        let input = |_, from, x: &mut [Frame]| {
            x.copy_from_slice(&voice[n * 500 + from..][..x.len()]);
        };
        let keys = player.render_keys(count);
        strips.render(&mut own[..count], &mut buses[..count], keys, open, input);
        player.render_with(out, &[&strips.feed]);
        for (x, own) in out.iter_mut().zip(own) {
            *x = [x[0] + own[0], x[1] + own[1]];
        }
    }
    Ok(mix)
}
fn furthest(a: &[Frame], b: &[Frame]) -> f32 {
    let pairs = a.iter().flatten().zip(b.iter().flatten());
    pairs.map(|(a, b)| (a - b).abs()).fold(0., f32::max)
}
#[test]
fn a_bus_takes_live_and_recorded_audio_together() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let loud = sine(200., 0.6).collect::<Vec<_>>();
    let voice = loud.iter().map(|x| [*x; 2]).collect::<Vec<_>>();
    let files = vec![("Voice", loud), ("Band", sine(90., 0.5).collect())];
    let (project, mut doc) = session(dir.path(), files)?;
    for track in &mut doc.tracks {
        track.routing.output = Some("Group".into());
    }
    let mut bus = brotools_engine::Track::auxiliary("Group".into());
    bus.inserts = vec![Insert::new("comp")];
    doc.tracks.push(bus);
    let play = |doc: &Session| -> Result<Vec<Frame>> {
        let mut player = doc.metered(&project, &mut Default::default())?;
        player.enable_monitoring();
        player.play();
        let mut out = vec![[0.; 2]; voice.len()];
        player.render(&mut out);
        Ok(out)
    };
    // The input comes in over the first 5 ms, and the compressor settles.
    let late = 24000..;
    let together = play(&doc)?;
    let live = live_mix(&project, &doc, &voice, |_| true)?;
    let off = furthest(&live[late.clone()], &together[late.clone()]);
    assert!(off < 1e-3, "{off}");
    // It would not be so if each had the bus to itself.
    let alone = |i: usize| {
        let mut doc = doc.clone();
        doc.tracks[i].mute = true;
        play(&doc)
    };
    let (a, b) = (alone(0)?, alone(1)?);
    let apart = a.iter().zip(&b).map(|(a, b)| [a[0] + b[0], a[1] + b[1]]);
    let apart = apart.collect::<Vec<_>>();
    assert!(furthest(&apart[late.clone()], &together[late]) > 0.01);
    // A generator on the bus sounds once.
    doc.tracks[2].inserts = vec![Insert::new("signal")];
    let together = play(&doc)?;
    let live = live_mix(&project, &doc, &voice, |_| true)?;
    assert!(furthest(&live[1000..], &together[1000..]) < 1e-4);
    Ok(())
}
#[test]
fn the_sends_of_an_input_follow_the_hand() -> Result<()> {
    use brotools_engine::{MediaPool, Send};
    let dir = tempfile::tempdir()?;
    let (project, mut doc) = session(dir.path(), vec![("Voice", vec![0f32; 48000])])?;
    doc.tracks[0].gain = 0.;
    doc.tracks[0].routing.sends = vec![Send {
        bus: "Verb".into(),
        gain: 1.,
        pre_fader: true,
        pan: Some(brotools_engine::Pan {
            left: -1.,
            right: None,
            center: 0.,
        }),
        ..Default::default()
    }];
    let bus = brotools_engine::Track::auxiliary("Verb".into());
    doc.tracks.push(bus);
    let heard = [0].into_iter().collect();
    for led in [false, true] {
        let mut pool = MediaPool::default();
        let bare = doc.stripped(&heard).0;
        let mut strips = bare.live_strips(&project, &mut pool, &heard, 500)?;
        let mut rest = doc.clone();
        rest.tracks[0].routing.sends.clear();
        let mut player = rest.metered(&project, &mut pool)?;
        player.enable_monitoring();
        player.play();
        // What the buses play by themselves, and what a player has of them.
        let mut block = |strips: &mut brotools_engine::Strips| {
            let (mut own, mut buses, mut out) = ([[0.; 2]; 500], [[0.; 2]; 500], [[0.; 2]; 500]);
            let input = |_, _, x: &mut [Frame]| x.fill([0.5; 2]);
            strips.render(&mut own, &mut buses, None, |_| true, input);
            player.render_with(&mut out, &[&strips.feed]);
            (buses, out)
        };
        let mixer = strips.mixer();
        let mut track = bare.tracks[0].clone();
        let mut turn = |gain, left| {
            let send = &mut track.routing.sends[0];
            send.gain = gain;
            send.pan.as_mut().unwrap().left = left;
            assert!(mixer.set(0, &track));
        };
        // Set before it starts, it is there from the first frame on.
        turn(0.5, -1.);
        if led {
            strips.lead(|_| true);
        }
        strips.start(|_| true);
        let (first, _) = block(&mut strips);
        let full = first[499][0];
        assert!(full > 0.1 && first[0][0] == full, "{led} {:?}", first[0]);
        turn(0.25, -1.);
        if led {
            // Nothing is heard before it is accepted.
            assert_eq!(block(&mut strips).0[499][0], full);
            strips.look(|_| true);
            strips.accept();
        }
        let (bus, out) = block(&mut strips);
        assert!(bus[1][0] > full * 0.9, "no jump");
        assert!(bus[120][0] < full * 0.9 && bus[120][0] > full * 0.6);
        assert!((bus[499][0] - full / 2.).abs() < 1e-6);
        assert!((out[499][0] - full / 2.).abs() < 1e-6, "{:?}", out[499]);
        turn(0., 1.);
        if led {
            strips.look(|_| true);
            strips.accept();
        }
        block(&mut strips);
        let (bus, out) = block(&mut strips);
        assert!(bus.iter().chain(&out).all(|x| *x == [0.; 2]));
        turn(0.25, 1.);
        if led {
            strips.look(|_| true);
            strips.accept();
        }
        let (bus, _) = block(&mut strips);
        assert!((bus[499][1] - full / 2.).abs() < 1e-6 && bus[499][0].abs() < 1e-6);
    }
    Ok(())
}
#[test]
fn a_closed_live_strip_lets_nothing_out() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = vec![0f32; 48000];
    let files = vec![("Voice", quiet.clone()), ("Band", quiet)];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks[0].inserts = vec![Insert::new("signal")];
    doc.tracks[0].routing.sends = vec![brotools_engine::Send {
        bus: "Verb".into(),
        gain: 1.,
        pre_fader: true,
        ..Default::default()
    }];
    let mut bus = brotools_engine::Track::auxiliary("Verb".into());
    bus.gain = 0.5;
    doc.tracks.push(bus);
    let voice = vec![[0.; 2]; 48000];
    let live = live_mix(&project, &doc, &voice, |_| true)?;
    assert!(live[1000..].iter().any(|x| x[0].abs() > 0.05));
    let live = live_mix(&project, &doc, &voice, |_| false)?;
    assert!(live.iter().all(|x| *x == [0.; 2]));
    Ok(())
}
#[test]
fn a_live_key_is_heard_once_and_in_time() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Bursts, so that the time of the key matters.
    let voice = sine(300., 0.7).enumerate();
    let voice = voice.map(|(n, x)| if n / 6000 % 2 == 0 { x } else { 0. });
    let voice = voice.collect::<Vec<_>>();
    let live = voice.iter().map(|x| [*x; 2]).collect::<Vec<_>>();
    let files = vec![("Voice", voice), ("Band", sine(90., 0.5).collect())];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks[0].routing.output = Some("Group".into());
    doc.tracks
        .push(brotools_engine::Track::auxiliary("Group".into()));
    for key in ["Voice", "Group"] {
        let mut insert = Insert::new("comp");
        insert.key = Some(key.into());
        doc.tracks[1].inserts = vec![insert];
        let mut player = doc.metered(&project, &mut Default::default())?;
        player.enable_monitoring();
        player.play();
        let mut wanted = vec![[0.; 2]; live.len()];
        player.render(&mut wanted);
        let mix = live_mix(&project, &doc, &live, |_| true)?;
        let off = furthest(&mix[12000..], &wanted[12000..]);
        assert!(off < 2e-3, "{key}: {off}");
    }
    Ok(())
}
fn bursts(hz: f32) -> Vec<f32> {
    let wave = sine(hz, 0.7).enumerate();
    let wave = wave.map(|(n, x)| if n / 6000 % 2 == 0 { x } else { 0. });
    wave.collect()
}
#[test]
fn playback_drives_the_keys_of_a_live_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let voice = sine(300., 0.5).collect::<Vec<_>>();
    let live = voice.iter().map(|x| [*x; 2]).collect::<Vec<_>>();
    let files = vec![("Voice", voice), ("Band", bursts(90.))];
    let (project, mut doc) = session(dir.path(), files)?;
    let mut group = brotools_engine::Track::auxiliary("Group".into());
    group.inserts = vec![with("eq7", &[])];
    doc.tracks.push(group);
    doc.tracks[1].routing.output = Some("Group".into());
    for key in ["Band", "Group"] {
        let mut insert = with("comp", &[("threshold", -40.), ("ratio", 10.)]);
        insert.key = Some(key.into());
        doc.tracks[0].inserts = vec![insert];
        let wanted = |doc: &Session| -> Result<Vec<Frame>> {
            let mut player = doc.metered(&project, &mut Default::default())?;
            player.enable_monitoring();
            player.play();
            let mut out = vec![[0.; 2]; live.len()];
            player.render(&mut out);
            Ok(out)
        };
        let together = wanted(&doc)?;
        let mix = live_mix(&project, &doc, &live, |_| true)?;
        let off = furthest(&mix[1000..], &together[1000..]);
        assert!(off < 1e-3, "{key}: {off}");
        // The key makes a difference.
        doc.tracks[0].inserts[0].key = None;
        assert!(furthest(&wanted(&doc)?, &together) > 0.05, "{key}");
    }
    Ok(())
}
#[test]
fn a_live_key_follows_whatever_playback_does() -> Result<()> {
    for sends in [false, true] {
        follows(true, sends)?;
        follows(false, sends)?;
    }
    Ok(())
}
/// With plug-ins on the key track itself, or none. The key is that track or a
/// bus that it sends to.
fn follows(processed: bool, sends: bool) -> Result<()> {
    use brotools_engine::MediaPool;
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 48000];
    let files = vec![("Voice", quiet()), ("Band", bursts(90.)), ("Late", quiet())];
    let (project, mut doc) = session(dir.path(), files)?;
    // What the live strip hears as its key is all it lets out.
    let mut comp = with("comp", &[("key_listen", 1.)]);
    comp.key = Some("Band".into());
    doc.tracks[0].inserts = vec![comp];
    if sends {
        // The key of a track itself comes before its pan.
        doc.tracks[1].pan = Some(brotools_engine::Pan {
            left: -0.5,
            right: None,
            center: -3.,
        });
        doc.tracks[0].inserts[0].key = Some("Key".into());
        doc.tracks[1].routing.output = Some("Dry".into());
        doc.tracks[1].routing.sends = [("Dry", 0.9), ("Key", 0.7)]
            .map(|(bus, gain)| brotools_engine::Send {
                bus: bus.into(),
                gain,
                ..Default::default()
            })
            .into();
        doc.tracks[1].routing.sends[1].pan = doc.tracks[1].pan;
        for (name, gain) in [("Dry", 0.), ("Key", 1.)] {
            let mut bus = brotools_engine::Track::auxiliary(name.into());
            bus.gain = gain;
            doc.tracks.push(bus);
        }
    }
    // One plug-in that delays, and one to turn while it plays.
    let delay = with("limiter", &[]);
    if processed {
        doc.tracks[1].inserts = vec![delay.clone(), with("eq7", &[])];
    }
    // All else waits for this one.
    doc.tracks[2].inserts = vec![delay.clone(), delay];
    let heard = [0].into_iter().collect();
    let mut pool = MediaPool::default();
    let bare = doc.stripped(&heard).0;
    let mut strips = bare.live_strips(&project, &mut pool, &heard, 1024)?;
    strips.start(|_| true);
    let mut player = doc.metered(&project, &mut pool)?;
    let sources = doc.key_sources(&heard);
    assert!(sources.iter().eq(&[if sends { 4 } else { 1 }]));
    doc.add_keys(&mut player, &project, &mut pool, &sources, 1024)?;
    player.set_loop(Some(2000..2777))?;
    player.enable_monitoring();
    player.expect_curves()?;
    assert!(player.latency() > 0);
    player.play();
    let mixer = player.mixer();
    let controls = player.controls();
    // Its own recording gives way to the input.
    let mut muted = doc.tracks[0].clone();
    muted.mute = true;
    mixer.set(0, &muted);
    player.enable_monitoring();
    let mut loud = 0;
    for n in 0..400 {
        match n {
            60 => player.set_loop(None)?,
            62 => player.seek(2500),
            90 => player.pause(),
            95 => player.play(),
            120 => player.seek(30_000),
            // The pan moves by itself, and goes back to the hand.
            // The second of two in a row begins as soon as the first is over.
            // One changes while playback is paused, and fades once it goes on.
            30 | 38 | 39 | 50 | 92 | 124 | 134 if sends => {
                let at = |frame, left| brotools_engine::PanPoint {
                    frame,
                    left,
                    right: None,
                    step: false,
                };
                let points = match n {
                    30 => vec![at(2000, -1.), at(2700, 1.)],
                    38 => vec![at(2000, 1.)],
                    124 => vec![at(30_000, 1.), at(36_000, -1.)],
                    _ => vec![],
                };
                let own = &mut doc.tracks[1];
                own.pan.as_mut().unwrap().left += 0.2;
                let gains = doc.tracks.iter().map(|t| t.gain_points.clone());
                let new = brotools_engine::Curves::new(gains.collect());
                let mut new = new.pans(&player.delays(), [(1, &*points, -3.)])?;
                assert!(player.turn_over(&mut new), "{n}");
                assert!(mixer.set(1, &doc.tracks[1]));
            }
            // So do the level and the pan of what feeds the key.
            34 | 43 | 44 | 55 | 94 | 126 | 136 if sends => {
                let level = |frame, gain| brotools_engine::GainPoint {
                    frame,
                    gain,
                    step: false,
                };
                let place = |frame, left| brotools_engine::PanPoint {
                    frame,
                    left,
                    right: None,
                    step: false,
                };
                let send = &mut doc.tracks[1].routing.sends[1];
                (send.gain_points, send.pan_points) = match n {
                    34 => (
                        vec![level(2000, 1.), level(2700, 0.2)].into(),
                        vec![place(2000, 1.), place(2700, -1.)].into(),
                    ),
                    43 => (
                        vec![level(2000, 0.3), level(2100, 0.3)].into(),
                        vec![place(2000, -1.)].into(),
                    ),
                    94 => (
                        vec![level(0, 0.2), level(1, 0.2)].into(),
                        vec![place(0, -1.)].into(),
                    ),
                    126 => (
                        vec![level(30_000, 0.2), level(36_000, 1.)].into(),
                        vec![place(30_000, -1.), place(36_000, 1.)].into(),
                    ),
                    _ => Default::default(),
                };
                send.gain -= 0.05;
                send.pan.as_mut().unwrap().left += 0.1;
                let gains = doc.tracks.iter().map(|t| t.gain_points.clone());
                let new = brotools_engine::Curves::new(gains.collect());
                let send = &doc.tracks[1].routing.sends[1];
                let mut new = new.sends(&player.delays(), [(1, 1, send)])?;
                assert!(player.turn_over(&mut new), "{n}");
                assert!(mixer.set(1, &doc.tracks[1]));
            }
            // The level does the same.
            70 | 93 if sends => {
                let at = |frame, gain| brotools_engine::GainPoint {
                    frame,
                    gain,
                    step: false,
                };
                let points = match n {
                    70 => vec![at(0, 0.4), at(1, 0.4)],
                    _ => vec![],
                };
                doc.tracks[1].gain_points = points.into();
                let gains = doc.tracks.iter().map(|t| t.gain_points.clone());
                let mut new = brotools_engine::Curves::new(gains.collect());
                assert!(player.turn_over(&mut new), "{n}");
            }
            // Mutes, and comes back.
            130 | 140 => {
                doc.tracks[1].mute ^= true;
                assert!(mixer.set(1, &doc.tracks[1]));
            }
            20 | 160 | 170 if sends => {
                let own = &mut doc.tracks[1].routing.sends;
                own[0].gain -= 0.2;
                own[1].gain += 0.1;
                assert!(mixer.set(1, &doc.tracks[1]));
            }
            150 if processed => {
                let spec = spec("eq7").unwrap();
                let gain = spec.params.iter().find(|p| p.id == "output");
                let insert = &mut doc.tracks[1].inserts[1];
                insert.set(gain.unwrap(), -6.);
                controls[1][1].as_ref().unwrap().update(insert);
            }
            // Beyond the end and back.
            300 => {
                player.stop();
                player.play();
            }
            _ => {}
        }
        let count = [64, 500, 7, 1024, 128][n % 5];
        let (mut own, mut buses) = ([[0.; 2]; 1024], [[0.; 2]; 1024]);
        let mut out = [[0.; 2]; 1024];
        let keys = player.render_keys(count);
        strips.render(
            &mut own[..count],
            &mut buses[..count],
            keys,
            |_| true,
            |_, _, x| {
                x.fill([0.; 2]);
            },
        );
        player.render(&mut out[..count]);
        let off = furthest(&own, &out);
        assert!(off < 1e-4, "block {n}: {off}");
        loud += usize::from(out.iter().any(|x| x[0].abs() > 0.1));
    }
    assert!(loud > 60, "{loud}");
    Ok(())
}
#[test]
fn only_what_a_key_needs_is_played_twice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 100];
    let files = ["Voice", "Kick", "Snare", "Band"].map(|n| (n, quiet()));
    let (_, mut doc) = session(dir.path(), files.into())?;
    let heard = [0].into_iter().collect();
    assert!(doc.key_sources(&heard).is_empty());
    let keyed = |name: &str| {
        let mut insert = with("comp", &[]);
        insert.key = Some(name.into());
        vec![insert]
    };
    // One on the track, one on the bus that it leads to, one of no concern.
    let mut bus = brotools_engine::Track::auxiliary("Group".into());
    bus.inserts = keyed("Snare");
    doc.tracks.push(bus);
    doc.tracks[0].inserts = keyed("Kick");
    doc.tracks[0].routing.output = Some("Group".into());
    doc.tracks[3].inserts = keyed("Voice");
    assert!(doc.key_sources(&heard).iter().eq(&[1, 2]));
    Ok(())
}
/// The faders of the player, and the plug-ins of it and of the live strips.
struct Both(
    brotools_engine::Mixer,
    [brotools_engine::plugins::Controls; 2],
);
impl Both {
    /// Set a plug-in of a track, as the window does.
    fn turn(&self, at: (usize, usize), insert: &Insert) {
        (0..2).for_each(|side| self.turn_one(side, at, insert));
    }
    /// The same for the player or for the strips alone.
    fn turn_one(&self, side: usize, (track, place): (usize, usize), insert: &Insert) {
        if let Some(Some(live)) = self.1[side][track].get(place) {
            live.update(insert);
        }
    }
}
/// Blocks of a session whose tracks in `heard` are live and get `input`. Each
/// gives what the live tracks and what the player let out. The player gets what
/// they send to its buses. `act` comes before the keys of a block are played,
/// and again before the rest of it.
fn beside(
    (project, doc): (&std::path::Path, &Session),
    heard: &[usize],
    input: impl Fn(usize) -> f32,
    blocks: usize,
    mut act: impl FnMut(usize, bool, &mut Both),
) -> Result<Vec<[Vec<Frame>; 2]>> {
    const MOST: usize = 512;
    let heard = heard.iter().copied().collect();
    let mut pool = brotools_engine::MediaPool::default();
    let bare = doc.stripped(&heard).0;
    let mut strips = bare.live_strips(project, &mut pool, &heard, MOST)?;
    strips.start(|_| true);
    let mut player = doc.metered(project, &mut pool)?;
    let mixer = player.mixer();
    for &i in &heard {
        let mut own = doc.tracks[i].clone();
        own.mute = true;
        mixer.set(i, &own);
    }
    doc.add_keys(
        &mut player,
        project,
        &mut pool,
        &doc.key_sources(&heard),
        MOST,
    )?;
    player.play();
    let mut both = Both(player.mixer(), [player.controls(), strips.controls()]);
    let mut all = vec![];
    for n in 0..blocks {
        act(n, false, &mut both);
        let [mut own, mut buses, mut out] = [(); 3].map(|()| vec![[0.; 2]; MOST]);
        let keys = player.render_keys(MOST);
        strips.render(
            &mut own,
            &mut buses,
            keys,
            |_| true,
            |track, _, x| {
                x.fill([input(track); 2]);
            },
        );
        act(n, true, &mut both);
        let feeds = [&strips.feed];
        player.render_with(&mut out, &feeds);
        all.push([own, out]);
    }
    Ok(all)
}
fn keyed(id: &str, key: &str, values: &[(&str, f32)]) -> Vec<Insert> {
    let mut insert = with(id, values);
    insert.key = Some(key.into());
    vec![insert]
}
#[test]
fn a_bus_that_passes_a_key_on_counts_it_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 48000];
    let files = vec![
        ("Voice", quiet()),
        ("Other", quiet()),
        ("Band", bursts(90.)),
    ];
    let (project, mut doc) = session(dir.path(), files)?;
    let mut bus = brotools_engine::Track::auxiliary("Bus".into());
    bus.inserts = keyed("comp", "Band", &[("key_listen", 1.)]);
    doc.tracks.push(bus);
    doc.tracks[0].routing.output = Some("Bus".into());
    let mut loudest = |key: &str| -> Result<f32> {
        doc.tracks[1].inserts = keyed("comp", key, &[("key_listen", 1.)]);
        let all = beside((&project, &doc), &[0, 1], |_| 0., 90, |_, _, _| ())?;
        let own = all.iter().skip(20).flat_map(|b| &b[0]).flatten();
        Ok(own.fold(0., |a: f32, x| a.max(x.abs())))
    };
    let (direct, through) = (loudest("Band")?, loudest("Bus")?);
    assert!(direct > 0.3, "{direct}");
    assert!((through / direct - 1.).abs() < 0.02, "{direct} {through}");
    Ok(())
}
#[test]
fn a_bus_that_starts_to_pass_a_key_on_counts_it_once() -> Result<()> {
    passes(false)?;
    passes(true)
}
/// With a plug-in ahead of the listener that looks ahead, so keys wait for it.
fn passes(waits: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 48000];
    let band = sine(90., 0.7).collect();
    let files = vec![("Voice", quiet()), ("Other", quiet()), ("Band", band)];
    let (project, mut doc) = session(dir.path(), files)?;
    let mut bus = brotools_engine::Track::auxiliary("Bus".into());
    bus.inserts = keyed("comp", "Band", &[("key_listen", 0.)]);
    doc.tracks.push(bus);
    doc.tracks[0].routing.output = Some("Bus".into());
    doc.tracks[1].inserts = keyed("comp", "Bus", &[("key_listen", 1.)]);
    // Only the bus is heard, so the other track has to pass on the same.
    doc.tracks[2].gain = 0.;
    let mut insert = doc.tracks[3].inserts[0].clone();
    let listen = spec("comp").unwrap();
    let listen = listen.params.iter().find(|p| p.id == "key_listen").unwrap();
    if waits {
        doc.tracks[3].inserts.insert(0, with("limiter", &[]));
    }
    let at = usize::from(waits);
    let act = |n: usize, amid: bool, player: &mut Both| {
        match (n, amid) {
            (10, false) | (31, true) => insert.set(listen, 1.),
            (20, true) => insert.set(listen, 0.),
            (40, false) | (60, true) => insert.bypass = true,
            (50, true) | (70, false) => insert.bypass = false,
            _ => return,
        }
        player.turn((3, at), &insert);
    };
    let all = beside((&project, &doc), &[0, 1], |_| 0., 80, act)?;
    for (n, [own, out]) in all.iter().enumerate() {
        let off = furthest(own, out);
        assert!(off < 1e-4, "block {n}: {off}");
    }
    let loud = |n: usize| all[n][1].iter().any(|x| x[0].abs() > 0.5);
    assert!(!loud(5) && loud(15) && !loud(25) && loud(35) && !loud(45) && loud(55));
    Ok(())
}
/// A bus whose plug-in looks ahead by itself, with the switch read by the
/// player and by the live strips in different blocks.
#[test]
fn a_switch_read_at_two_moments_counts_a_key_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 48000];
    let band = sine(90., 0.7).collect();
    let files = vec![("Voice", quiet()), ("Other", quiet()), ("Band", band)];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks
        .push(brotools_engine::Track::auxiliary("Bus".into()));
    doc.tracks[0].routing.output = Some("Bus".into());
    doc.tracks[1].inserts = keyed("comp", "Bus", &[("key_listen", 1.)]);
    doc.tracks[2].gain = 0.;
    let ahead = [("key_listen", 0.), ("look_ahead", 1.), ("key_hpf", 60.)];
    for (id, ahead) in [
        ("comp", &ahead[..1]),
        ("gate", &ahead),
        ("expander", &ahead),
    ] {
        let known = spec(id).unwrap().params;
        let ahead = ahead.iter().filter(|a| known.iter().any(|p| p.id == a.0));
        let ahead = ahead.copied().collect::<Vec<_>>();
        doc.tracks[3].inserts = keyed(id, "Band", &ahead);
        let listen = known.iter().find(|p| p.id == "key_listen").unwrap();
        for first in [0, 1] {
            let mut insert = doc.tracks[3].inserts[0].clone();
            let act = |n: usize, amid: bool, both: &mut Both| {
                // Every tenth block, and the other side a block later.
                let side = match n % 10 {
                    0 => first,
                    1 => 1 - first,
                    _ => return,
                };
                if n < 10 || amid {
                    return;
                }
                insert.set(listen, (n / 10 % 2) as f32);
                both.turn_one(side, (3, 0), &insert);
            };
            let all = beside((&project, &doc), &[0, 1], |_| 0., 80, act)?;
            for (n, [own, out]) in all.iter().enumerate() {
                let off = furthest(own, out);
                assert!(off < 1e-4, "{id} {first} block {n}: {off}");
            }
            let loud = |n: usize| all[n][1].iter().any(|x| x[0].abs() > 0.3);
            assert!(!loud(5) && loud(15) && !loud(25) && loud(35), "{id}");
        }
    }
    Ok(())
}
#[test]
fn an_old_key_does_not_wait_for_the_next_player() -> Result<()> {
    const MOST: usize = 512;
    let dir = tempfile::tempdir()?;
    let files = vec![("Voice", vec![0.; 1024]), ("Hit", vec![0.8; 1024])];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks[0].inserts = keyed("comp", "Hit", &[("key_listen", 1.)]);
    doc.tracks[0].inserts.insert(0, with("limiter", &[]));
    let heard = [0].into();
    let mut pool = brotools_engine::MediaPool::default();
    let bare = doc.stripped(&heard).0;
    let mut strips = bare.live_strips(&project, &mut pool, &heard, MOST)?;
    strips.start(|_| true);
    let mut player = doc.metered(&project, &mut pool)?;
    doc.add_keys(&mut player, &project, &mut pool, &[1].into(), MOST)?;
    player.play();
    let mut loud = vec![];
    for n in 0..8 {
        let [mut own, mut buses, mut out] = [(); 3].map(|()| vec![[0.; 2]; MOST]);
        // Two blocks of the hit, then nothing at all, then a silent player.
        if n == 5 {
            doc.tracks[1].clips.clear();
            doc.minimum_frames = Some(9000);
            player = doc.metered(&project, &mut pool)?;
            doc.add_keys(&mut player, &project, &mut pool, &[1].into(), MOST)?;
            player.play();
        }
        let plays = !(2..5).contains(&n);
        let keys = plays.then(|| player.render_keys(MOST)).flatten();
        assert_eq!(keys.is_some(), plays);
        strips.render(
            &mut own,
            &mut buses,
            keys,
            |_| true,
            |_, _, x| {
                x.fill([0.; 2]);
            },
        );
        if plays {
            player.render(&mut out);
        }
        loud.push(own.iter().any(|x| x[0].abs() > 0.1));
    }
    // What waited for the limiter sounds right after, and not with the next.
    assert!(loud[1] && loud[2] && !loud[3..].contains(&true), "{loud:?}");
    Ok(())
}
#[test]
fn a_key_lasts_as_long_as_its_track_is_heard() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 5000];
    let files = vec![("Voice", quiet()), ("Tone", quiet()), ("Long", quiet())];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks[0].inserts = keyed("comp", "Tone", &[("key_listen", 1.)]);
    doc.tracks[1].inserts = vec![with("signal", &[])];
    // Rings on after the end, which the tone does not know of.
    doc.tracks[2].inserts = vec![with("hall", &[])];
    // The end lies in block 9. The hall comes or goes just before that block,
    // or amid it.
    let turns = [None, Some((9, false)), Some((9, true)), Some((10, false))];
    for (turn, starts) in turns.into_iter().flat_map(|t| [(t, true), (t, false)]) {
        doc.tracks[2].inserts[0].bypass = !starts;
        let mut insert = doc.tracks[2].inserts[0].clone();
        let act = |n: usize, amid: bool, player: &mut Both| {
            if turn == Some((n, amid)) {
                insert.bypass ^= true;
                player.turn((2, 0), &insert);
            }
        };
        let all = beside((&project, &doc), &[0], |_| 0., 60, act)?;
        for (n, [own, out]) in all.iter().enumerate() {
            let off = furthest(own, out);
            assert!(off < 1e-4, "{turn:?} {starts} block {n}: {off}");
        }
        // The live inputs keep it going, whether or not the hall rings.
        assert!(all[59][1].iter().any(|x| x[0].abs() > 0.05));
    }
    Ok(())
}
#[test]
fn a_change_amid_a_block_reaches_a_key_when_it_is_heard() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 48000];
    let (project, mut doc) = session(dir.path(), vec![("Voice", quiet()), ("Band", bursts(90.))])?;
    doc.tracks[0].inserts = keyed("comp", "Band", &[("key_listen", 1.)]);
    doc.tracks[1].inserts = vec![with("eq7", &[])];
    let mut band = doc.tracks[1].clone();
    let spec = spec("eq7").unwrap();
    let gain = spec.params.iter().find(|p| p.id == "output").unwrap();
    let all = beside(
        (&project, &doc),
        &[0],
        |_| 0.,
        80,
        |n, amid, player| {
            if !amid {
                return;
            }
            match n {
                3 | 5 => {
                    band.mute ^= true;
                    player.0.set(1, &band);
                }
                26 => {
                    band.inserts[0].set(gain, -12.);
                    player.turn((1, 0), &band.inserts[0]);
                }
                30 => {
                    band.inserts[0].bypass = true;
                    player.turn((1, 0), &band.inserts[0]);
                }
                _ => {}
            }
        },
    )?;
    for (n, [own, out]) in all.iter().enumerate() {
        let off = furthest(own, out);
        assert!(off < 1e-4, "block {n}: {off}");
    }
    let loud = |n: usize| all[n][1].iter().any(|x| x[0].abs() > 0.1);
    assert!(loud(2) && !loud(5) && loud(7) && loud(27) && loud(31));
    Ok(())
}
#[test]
fn only_what_is_heard_moves_a_reduction_meter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 48000];
    let files = vec![
        ("Voice", quiet()),
        ("Other", quiet()),
        ("Band", bursts(90.)),
    ];
    let (project, mut doc) = session(dir.path(), files)?;
    // The live voice opens the gate, which the keys are played without.
    doc.tracks[2].inserts = keyed("gate", "Voice", &[]);
    doc.tracks[1].inserts = keyed("comp", "Band", &[]);
    let reduced = |level: f32| -> Result<f32> {
        let mut most = 0f32;
        beside(
            (&project, &doc),
            &[0, 1],
            |i| if i == 0 { level } else { 0. },
            60,
            |n, _, player| {
                let part = player.1[0][2][0].as_ref().unwrap().take_reduction();
                if n > 20 {
                    most = most.min(part);
                }
            },
        )?;
        Ok(most)
    };
    let (open, shut) = (reduced(0.9)?, reduced(0.)?);
    assert!(open > -1. && shut < -10., "{open} {shut}");
    Ok(())
}
#[test]
fn a_sleeping_lane_or_a_stale_track_leaves_the_keys_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let quiet = || vec![0f32; 48000];
    let files = vec![("Voice", quiet()), ("Band", bursts(90.)), ("Lane", quiet())];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks
        .push(brotools_engine::Track::auxiliary("Bus".into()));
    doc.tracks[0].inserts = keyed("comp", "Bus", &[("key_listen", 1.)]);
    doc.tracks[1].routing.output = Some("Bus".into());
    // Awake, this one would listen to the bus that it leads to.
    let lane = |lane| {
        Some(brotools_engine::Take {
            group: 1,
            lane,
            side: 0,
        })
    };
    doc.tracks[1].take = lane(0);
    doc.tracks[2].take = lane(1);
    doc.tracks[2].mute = true;
    doc.tracks[2].routing.output = Some("Bus".into());
    doc.tracks[2].inserts = keyed("comp", "Bus", &[]);
    let all = beside((&project, &doc), &[0], |_| 0., 40, |_, _, _| ())?;
    assert!(all.iter().flat_map(|b| &b[0]).any(|x| x[0].abs() > 0.1));
    let mut pool = brotools_engine::MediaPool::default();
    let mut player = doc.metered(&project, &mut pool)?;
    let gone = [doc.tracks.len()].into_iter().collect();
    assert!(
        doc.add_keys(&mut player, &project, &mut pool, &gone, 512)
            .is_err()
    );
    Ok(())
}
#[test]
fn a_reverb_opened_by_the_last_frames_still_rings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut hit = vec![0f32; 5000];
    hit[4900..].fill(0.8);
    let files = vec![("Voice", vec![0.; 5000]), ("Hit", hit)];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks[0].inserts = keyed("comp", "Hit", &[("key_listen", 1.)]);
    // The first reflection comes in the block with the end.
    doc.tracks[1].inserts = vec![with(
        "hall",
        &[("mix", 0.), ("pre_delay", 0.), ("er_1_time", 2.)],
    )];
    let mut insert = doc.tracks[1].inserts[0].clone();
    let hall = spec("hall").unwrap();
    let mix = hall.params.iter().find(|p| p.id == "mix").unwrap();
    let act = |n: usize, amid: bool, player: &mut Both| {
        if (n, amid) == (9, false) {
            insert.set(mix, 100.);
            player.turn((1, 0), &insert);
        }
    };
    let all = beside((&project, &doc), &[0], |_| 0., 40, act)?;
    let loud = |block: &[Frame]| block.iter().any(|x| x[0].abs() > 1e-4);
    assert!(loud(&all[20][1]) && loud(&all[30][1]));
    assert!(loud(&all[9][1][5000 - 9 * 512..]));
    for (n, [own, out]) in all.iter().enumerate() {
        let off = furthest(own, out);
        assert!(off < 1e-4, "block {n}: {off}");
    }
    // By itself the player goes on for the hall alone.
    let mut player = doc.prepare(&project)?;
    let controls = player.controls();
    player.play();
    let mut out = [[0.; 2]; 512];
    for n in 0..31 {
        if n == 9 {
            controls[1][0].as_ref().unwrap().update(&insert);
        }
        player.render(&mut out);
    }
    assert!(loud(&out));
    Ok(())
}
#[test]
fn a_mute_before_the_first_block_leaks_nothing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let files = vec![("Voice", vec![0.; 9000]), ("Band", vec![0.5; 9000])];
    let (project, mut doc) = session(dir.path(), files)?;
    doc.tracks[0].inserts = keyed("comp", "Band", &[("key_listen", 1.)]);
    let mut pool = brotools_engine::MediaPool::default();
    let mut player = doc.metered(&project, &mut pool)?;
    doc.add_keys(&mut player, &project, &mut pool, &[1].into(), 512)?;
    let mut band = doc.tracks[1].clone();
    let mut shut = doc.tracks[0].clone();
    (band.mute, shut.mute) = (true, true);
    player.mixer().set(0, &shut);
    player.mixer().set(1, &band);
    player.play();
    let mut out = [[0.; 2]; 512];
    player.render_keys(512);
    player.render(&mut out);
    assert_eq!(out, [[0.; 2]; 512]);
    // From then on it fades.
    band.mute = false;
    player.mixer().set(1, &band);
    player.render_keys(512);
    player.render(&mut out);
    assert!(out[0][0].abs() < 0.01 && out[511][0].abs() > 0.3);
    Ok(())
}

#[test]
fn a_muted_send_is_silent_and_keeps_its_level() -> Result<()> {
    use brotools_engine::{GainPoint, Send, Track};
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("Voice", vec![0.5; 2000])])?;
    doc.tracks.push(Track::auxiliary("Verb".into()));
    let play = |doc: &Session| -> Result<Vec<Frame>> {
        let mut p = doc.prepare(&path)?;
        let mut out = vec![[0.; 2]; 1000];
        p.play();
        p.render(&mut out);
        Ok(out)
    };
    let bare = play(&doc)?;
    let ride = [(0, 1.), (900, 0.5)].map(|(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    });
    for pre_fader in [false, true] {
        for points in [&ride[..0], &ride[..1], &ride] {
            let send = Send {
                bus: "Verb".into(),
                gain: 0.5,
                pre_fader,
                gain_points: points.into(),
                ..Default::default()
            };
            doc.tracks[0].routing.sends = vec![send.clone()];
            let heard = play(&doc)?;
            assert_ne!(heard, bare);
            // It is written only where it is on, so older files stay as they are.
            let text = serde_json::to_string(&doc.tracks[0].routing)?;
            assert_eq!(text.matches("mute").count(), 0);
            doc.tracks[0].routing.sends[0].mute = true;
            assert_eq!(play(&doc)?, bare, "{pre_fader} {points:?}");
            let text = serde_json::to_string(&doc.tracks[0].routing)?;
            let read: brotools_engine::Routing = serde_json::from_str(&text)?;
            assert_eq!(read, doc.tracks[0].routing);
            assert_eq!(read.sends[0].gain, 0.5);
            doc.tracks[0].routing.sends[0].mute = false;
            assert_eq!(play(&doc)?, heard);

            // Pressed while it plays, it fades and comes back.
            let mut p = doc.prepare(&path)?;
            p.enable_monitoring();
            let mixer = p.mixer();
            p.play();
            let mut out = vec![[0.; 2]; 900];
            p.render(&mut out[..100]);
            let mut track = doc.tracks[0].clone();
            track.routing.sends[0].mute = true;
            assert!(mixer.set(0, &track));
            p.render(&mut out[100..500]);
            track.routing.sends[0].mute = false;
            assert!(mixer.set(0, &track));
            p.render(&mut out[500..]);
            let off = |n: usize, like: &[Frame]| (out[n][0] - like[n][0]).abs();
            assert!(off(99, &heard) < 1e-6 && off(499, &bare) < 1e-6);
            assert!(off(899, &heard) < 1e-6);
            let steps = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs());
            assert!(steps.fold(0., f32::max) < 0.02, "it glides");
        }
    }
    Ok(())
}
#[test]
fn a_plug_in_that_is_missing_here_keeps_all_it_had() -> Result<()> {
    use brotools_engine::{
        MediaPool,
        plugins::{Foreign, State},
    };
    let dir = tempfile::tempdir()?;
    let (path, plain) = session(dir.path(), vec![("A", sine(100., 0.5).collect())])?;
    let path = path.with_extension("brotools");
    let mut doc = plain.clone();
    let foreign = Foreign {
        instrument: false,
        format: "clap".into(),
        id: "org.nobody.echo".into(),
        name: "Echo".into(),
        instance: u64::MAX,
        vendor: "Nobody".into(),
        version: "3.1".into(),
        values: [(9, 0.1 + 0.2), (4_000_000_000, -1e-300)].into(),
        automated: Default::default(),
        state: Some(State((0..100_000).map(|n| (n % 251) as u8).collect())),
    };
    doc.tracks[0].inserts = vec![Insert {
        foreign: Some(foreign.clone()),
        ..Insert::default()
    }];
    assert_eq!(doc.tracks[0].inserts[0].title(), "Echo");
    // It passes the audio.
    let heard = play(&doc, &path, 1000, 128)?;
    assert_eq!(heard, play(&plain, &path, 1000, 128)?);
    // Every way of saving, with other changes in between.
    doc.save_new(&path)?;
    let mut now = Session::load(&path)?;
    assert_eq!(now, doc);
    now.tracks[0].name = "Other".into();
    now.set_bypass(0, 0, true)?;
    now.save_revision(&path, &doc, &mut MediaPool::default())?;
    assert_eq!(Session::load(&path)?, now);
    let copy = dir.path().join("Copy.brotools");
    now.save_recovery_copy(&path, &copy)?;
    for doc in [&now, &Session::load(&path)?, &Session::load(&copy)?] {
        let insert = &doc.tracks[0].inserts[0];
        assert!(insert.bypass);
        assert_eq!(insert.foreign.as_ref(), Some(&foreign));
    }
    // Its controls cannot be told from here, and it stands for nothing else.
    assert!(now.set_param(0, 0, "x", 1.).is_err());
    now.tracks[0].inserts[0].plugin = "gain".into();
    assert!(now.prepare(&path).is_err());
    // Without one a session is written as before.
    assert!(!serde_json::to_string(&plain)?.contains("foreign"));
    Ok(())
}
#[test]
fn a_control_without_a_number_never_reaches_a_file() -> Result<()> {
    use brotools_engine::{MediaPool, plugins::Foreign};
    let dir = tempfile::tempdir()?;
    let (path, mut doc) = session(dir.path(), vec![("A", sine(100., 0.5).collect())])?;
    let path = path.with_extension("brotools");
    doc.tracks[0].inserts = vec![Insert {
        foreign: Some(Foreign {
            format: "clap".into(),
            id: "a".into(),
            name: "Echo".into(),
            values: [(1, 0.5)].into(),
            ..Foreign::default()
        }),
        ..Insert::default()
    }];
    doc.save_new(&path)?;
    let bytes = std::fs::read(&path)?;
    let mut bad = doc.clone();
    let own = bad.tracks[0].inserts[0].foreign.as_mut().unwrap();
    own.values.insert(2, f64::NAN);
    let (new, copy) = (dir.path().join("B.brotools"), dir.path().join("C.brotools"));
    let told = bad.save_new(&new).unwrap_err().to_string();
    assert!(told.contains("Echo on A"), "{told}");
    assert!(bad.save_recovery_copy(&path, &copy).is_err());
    let mut pool = MediaPool::default();
    assert!(bad.save_revision(&path, &doc, &mut pool).is_err());
    assert!(!new.exists() && !copy.exists());
    assert_eq!(std::fs::read(&path)?, bytes);
    Ok(())
}
/// A gate can turn at any time, and everything goes by one reading of it.
#[test]
fn live_strips_ask_once_for_each_gate() -> Result<()> {
    use std::cell::Cell;
    let dir = tempfile::tempdir()?;
    let (project, doc) = session(dir.path(), vec![("Voice", vec![0.; 9000])])?;
    let heard = [0].into();
    let mut pool = brotools_engine::MediaPool::default();
    let bare = doc.stripped(&heard).0;
    // Open for whoever asks first.
    let asked = Cell::new(0);
    let gate = |_: usize| asked.replace(asked.get() + 1) == 0;
    for leads in [false, true] {
        let mut strips = bare.live_strips(&project, &mut pool, &heard, 512)?;
        strips.start(|_| true);
        let mixer = strips.mixer();
        let (mut out, mut buses) = ([[0.; 2]; 512], [[0.; 2]; 512]);
        asked.set(0);
        if leads {
            strips.lead(gate);
        }
        let sing = |_: usize, _: usize, x: &mut [Frame]| x.fill([0.5; 2]);
        strips.render(&mut out, &mut buses, None, gate, sing);
        assert_eq!(asked.get(), 1, "{leads}");
        // It sounds, and shows that it does.
        assert!(out[511][0] > 0.4 && mixer.take_peaks(0)[1][0] > 0.4);
    }
    Ok(())
}
