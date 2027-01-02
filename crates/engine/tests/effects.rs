//! Measured behavior of the effects, instruments and note effects.
use brotools_engine::{
    History, MediaPool, Result, Session,
    midi::{Event, MidiTrack},
    plugins::{CATALOG, Impulse, Insert, Role, spec},
};
use std::{f64::consts::TAU, fs, path::Path, sync::Arc};

type Frame = [f32; 2];
const RATE: u32 = 48_000;

struct Bench {
    dir: tempfile::TempDir,
    doc: Session,
}
fn write(path: &Path, rate: u32, samples: &[f32]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    for x in samples {
        w.write_sample(*x)?;
    }
    Ok(w.finalize()?)
}
impl Bench {
    fn at(rate: u32, samples: &[f32], inserts: &[Insert]) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let wav = dir.path().join("T.wav");
        write(&wav, rate, samples)?;
        let mut doc = Session::stems(&dir.path().join("mix.json"), &[wav])?;
        doc.tracks[0].inserts = inserts.to_vec();
        Ok(Self { dir, doc })
    }
    fn new(samples: &[f32], insert: Insert) -> Result<Self> {
        Self::at(RATE, samples, &[insert])
    }
    /// One track of notes: tick, end, key and velocity. A tick is 50 frames.
    fn notes(rate: u32, notes: &[(u64, u64, u8, u8)], inserts: &[Insert]) -> Result<Self> {
        let mut bench = Self::at(rate, &[0.; 16], inserts)?;
        let event = |tick, status, data: &[u8]| Event {
            tick,
            status,
            meta: None,
            data: data.into(),
            was: None,
        };
        let mut events = notes
            .iter()
            .flat_map(|&(from, to, key, velocity)| {
                [
                    event(from, 0x90, &[key, velocity]),
                    event(to, 0x80, &[key, 0]),
                ]
            })
            .collect::<Vec<_>>();
        events.sort_by_key(|e| e.tick);
        events.push(Event {
            tick: events.last().map_or(0, |e| e.tick),
            status: 0xff,
            meta: Some(0x2f),
            data: vec![],
            was: None,
        });
        let track = &mut bench.doc.tracks[0];
        track.clips.clear();
        track.midi = Some(MidiTrack {
            patch: Default::default(),
            format: 1,
            ppq: 480,
            events: Arc::new(events),
        });
        Ok(bench)
    }
    /// Adds an event ahead of the others at its tick.
    fn event(&mut self, tick: u64, status: u8, meta: Option<u8>, data: &[u8]) {
        let midi = self.doc.tracks[0].midi.as_mut().expect("notes");
        let events = Arc::make_mut(&mut midi.events);
        let at = events.partition_point(|e| e.tick < tick);
        let data = data.into();
        events.insert(
            at,
            Event {
                tick,
                status,
                meta,
                data,
                was: None,
            },
        );
    }
    fn play(&self, frames: usize, block: usize) -> Result<Vec<Frame>> {
        let mut p = self.doc.prepare(&self.dir.path().join("mix.json"))?;
        let mut out = vec![[0.; 2]; frames];
        p.play();
        for part in out.chunks_mut(block) {
            p.render(part);
        }
        Ok(out)
    }
    fn latency(&self) -> Result<usize> {
        Ok(self
            .doc
            .prepare(&self.dir.path().join("mix.json"))?
            .latency())
    }
}
fn with(plugin: &str, values: &[(&str, f32)]) -> Insert {
    let spec = spec(plugin).unwrap();
    let mut insert = Insert::new(plugin);
    for (id, value) in values {
        let p = spec.params.iter().find(|p| p.id == *id).expect(id);
        insert.set(p, *value);
        assert_eq!(insert.value(p), *value, "{plugin} {id} outside its range");
    }
    insert
}
fn sine(hz: f64, db: f64) -> Vec<f32> {
    let level = 10f64.powf(db / 20.);
    let at = |n: u32| (TAU * hz * f64::from(n) / f64::from(RATE)).sin();
    (0..RATE).map(|n| (at(n) * level) as f32).collect()
}
fn click(at: usize, frames: usize) -> Vec<f32> {
    (0..frames).map(|n| f32::from(n == at)).collect()
}
/// Level of one frequency over whole seconds or halves, in dB of a full sine.
fn part(out: &[Frame], ch: usize, hz: f64) -> f64 {
    let (mut re, mut im, mut all) = (0., 0., 0.);
    for (n, f) in out.iter().enumerate() {
        let x = n as f64 / out.len() as f64;
        let window = 0.5 - 0.5 * (TAU * x).cos();
        let (sin, cos) = (TAU * hz * n as f64 / f64::from(RATE)).sin_cos();
        re += f64::from(f[ch]) * cos * window;
        im += f64::from(f[ch]) * sin * window;
        all += window;
    }
    20. * (2. * re.hypot(im) / all).max(1e-10).log10()
}
fn power(out: &[Frame], ch: usize) -> f64 {
    let sum = out.iter().map(|f| f64::from(f[ch]).powi(2)).sum::<f64>();
    10. * (2. * sum / out.len() as f64).max(1e-20).log10()
}
/// Level of a steady tone after the first half second.
fn response(insert: Insert, hz: f64, db: f64) -> Result<f64> {
    let out = Bench::new(&sine(hz, db), insert)?.play(RATE as usize, 512)?;
    Ok(part(&out[24_000..], 0, hz))
}
fn first(out: &[Frame], over: f32) -> Option<usize> {
    out.iter().position(|f| f[0].abs().max(f[1].abs()) > over)
}
#[track_caller]
fn near(got: f64, want: f64, tolerance: f64) {
    assert!((got - want).abs() <= tolerance, "{got} is not near {want}");
}

#[test]
fn tape_bends_loud_sound_and_keeps_quiet_sound() -> Result<()> {
    near(response(Insert::new("tape"), 1000., -40.)?, -40., 0.5);
    let hot = |drive| response(with("tape", &[("drive", drive)]), 1000., 0.);
    assert!(hot(12.)? < hot(0.)? - 3.);
    let hot = Bench::new(&sine(1000., 0.), with("tape", &[("drive", 6.)]))?.play(48_000, 512)?;
    assert!(part(&hot[24_000..], 0, 3000.) > -40.);
    let narrow = with("tape", &[("machine", 2.)]);
    assert!(response(narrow, 12_000., -40.)? < -55.);
    let quiet = Bench::new(&[0.; 9600], with("tape", &[("noise", -40.)]))?.play(9600, 512)?;
    near(power(&quiet, 0), -42., 3.);
    Ok(())
}

#[test]
fn preamp_and_amp_follow_their_panels() -> Result<()> {
    let level = |values: &[(&str, f32)], hz, db| response(with("preamp", values), hz, db);
    let lift = level(&[("buzz", 8.)], 80., -70.)? - level(&[], 80., -70.)?;
    assert!(lift > 4., "{lift}");
    let hot = [("drive", 9.)];
    let step = level(&hot, 500., -10.)? - level(&hot, 500., -50.)?;
    assert!(step < 25., "{step}");
    near(
        level(&[("level", 6.)], 500., -30.)? - level(&[], 500., -30.)?,
        4.8,
        0.05,
    );
    // With both halves off only the trims remain.
    let bare = with("amp", &[("amp_on", 0.), ("cab_on", 0.), ("output", -6.)]);
    near(response(bare, 440., -20.)?, -26., 0.05);
    let cab = with("amp", &[("amp_on", 0.)]);
    assert!(response(cab.clone(), 14_000., -20.)? < response(cab, 1000., -20.)? - 15.);
    let gate = |db| {
        let gate = [("gate", -40.), ("amp_on", 0.), ("cab_on", 0.)];
        response(with("amp", &gate), 440., db)
    };
    assert!(gate(-50.)? < -100.);
    near(gate(-30.)?, -30., 0.1);
    let lead = |db| response(with("amp", &[("voice", 3.)]), 300., db);
    assert!(lead(-10.)? - lead(-40.)? < 6.);
    Ok(())
}

#[test]
fn mixer_saturation_follows_the_audio_track() -> Result<()> {
    use brotools_engine::{Destination, SessionData, saturation::Master};
    let input = sine(1000., -6.);
    let mut bench = Bench::at(RATE, &input, &[])?;
    let plain = bench.play(48000, 512)?;
    let path = bench.dir.path().join("mix.json");
    let original = bench.doc.clone();
    bench.doc.grouping.saturation = Master {
        enabled: true,
        tone: 80,
        ..Default::default()
    };
    assert_eq!(bench.play(48000, 91)?, plain);
    bench.doc.grouping.saturation.tone = 0;
    bench.doc.grouping.saturation.drive = -100;
    let odd = bench.play(48000, 512)?;
    let third = part(&odd[24000..], 0, 3000.);
    assert!(third > -50. && part(&odd[24000..], 0, 2000.) < third - 40.);
    bench.doc.grouping.saturation.drive = 100;
    let both = bench.play(48000, 79)?;
    assert!(part(&both[24000..], 0, 2000.) > -40.);
    assert!(part(&both[24000..], 0, 3000.) > -65.);
    let mut player = bench.doc.metered(&path, &mut MediaPool::default())?;
    player.play();
    let mut block = [[0.; 2]; 128];
    player.render(&mut block);
    assert_eq!(block[..], both[..128]);
    let change = block
        .iter()
        .flatten()
        .zip(plain.iter().flatten())
        .map(|(x, y)| (x - y).abs())
        .sum::<f32>()
        / 256.;
    assert!(change > 0.);
    near(
        f64::from(player.mixer().take_saturation(0)),
        f64::from(change),
        1e-6,
    );

    let heard = std::collections::BTreeSet::from([0]);
    let (bare, _) = bench.doc.stripped(&heard);
    let mut strips = bare.live_strips(&path, &mut MediaPool::default(), &heard, 128)?;
    strips.start(|_| true);
    let [mut out, mut bus] = [[[0.; 2]; 128]; 2];
    strips.render(
        &mut out,
        &mut bus,
        None,
        |_| true,
        |_, from, x| x.copy_from_slice(&plain[from..][..x.len()]),
    );
    assert_eq!(out, block);
    near(
        f64::from(strips.mixer().take_saturation(0)),
        f64::from(change),
        1e-6,
    );

    assert_eq!(strips.mixer().take_saturation(0), 0.);
    bench.doc.grouping.saturation.bypass = true;
    assert_eq!(bench.play(48000, 512)?, plain);
    bench.doc.tracks[0].props.saturation.bypass = true;
    bench.doc.grouping.saturation.bypass = false;
    assert_eq!(bench.play(48000, 512)?, plain);
    bench.doc.tracks[0].props.saturation.bypass = false;
    bench.doc.tracks[0].inserts = vec![with("trim", &[("gain", -12.)])];
    let post = bench.play(48000, 512)?;
    bench.doc.tracks[0].props.saturation.pre = true;
    let pre = bench.play(48000, 512)?;
    assert!(part(&pre[24000..], 0, 3000.) > part(&post[24000..], 0, 3000.) + 10.);
    bench.doc.grouping.saturation.tone = 75;
    assert_ne!(bench.play(48000, 512)?, pre);
    bench.doc.save_new(&path)?;
    let source = Session::load(&path)?;
    assert_eq!(source.grouping.saturation, bench.doc.grouping.saturation);
    assert!(source.tracks[0].props.saturation.pre);
    let colored = bench.play(48000, 512)?;
    bench.doc.freeze_tracks(
        &path,
        &mut MediaPool::default(),
        &[(0, None)],
        &brotools_engine::Reserved::default(),
        &brotools_engine::Watch::default(),
    )?;
    assert_eq!(bench.play(48000, 512)?, colored);
    assert!(bench.doc.unfreeze_tracks(&heard));
    assert_eq!(bench.doc, source);
    let mut untouched = original.clone();
    untouched.import_session(
        &source,
        &SessionData {
            to: vec![Destination::New],
            ..Default::default()
        },
    )?;
    assert_eq!(untouched.grouping.saturation, Master::default());
    assert!(!untouched.tracks[1].props.saturation.pre);
    let mut target = original;
    let what = SessionData {
        to: vec![Destination::New],
        saturation: true,
        ..Default::default()
    };
    target.import_session(&source, &what)?;
    assert_eq!(target.grouping.saturation, source.grouping.saturation);
    assert!(!target.tracks[0].props.saturation.pre);
    assert!(target.tracks[1].props.saturation.pre);
    Ok(())
}

#[test]
fn warmth_and_rectifier_make_the_harmonics_they_promise() -> Result<()> {
    let input = sine(1000., -6.);
    let plain = Bench::new(&input, Insert::new("trim"))?.play(48_000, 512)?;
    let rest = Bench::new(&input, Insert::new("warmth"))?.play(48_000, 512)?;
    assert_eq!(plain, rest);
    let harmonics = |drive| -> Result<[f64; 2]> {
        let out = Bench::new(&input, with("warmth", &[("drive", drive)]))?.play(48_000, 512)?;
        Ok([2000., 3000.].map(|hz| part(&out[24_000..], 0, hz)))
    };
    let [second, _] = harmonics(6.)?;
    assert!(second > -40., "{second}");
    let [second, third] = harmonics(-6.)?;
    assert!(third > -50. && second < third - 40., "{second} {third}");
    let out = Bench::new(&sine(1000., 0.), Insert::new("rectifier"))?.play(48_000, 512)?;
    let mean = out.iter().map(|f| f64::from(f[0])).sum::<f64>() / out.len() as f64;
    near(mean, 2. / std::f64::consts::PI, 0.005);
    assert!(part(&out[24_000..], 0, 1000.) < -80.);
    // Every other wave turned over halves the pitch.
    let half = with("rectifier", &[("kind", 2.)]);
    let out = Bench::new(&sine(1000., 0.), half)?.play(48_000, 512)?;
    assert!(part(&out[24_000..], 0, 500.) > -10.);
    Ok(())
}

#[test]
fn modulators_move_what_they_should() -> Result<()> {
    // Still voices arrive after the pre-delay.
    let still = [("depth", 0.), ("pre_delay", 10.), ("mix", 100.)];
    let out = Bench::new(&click(1000, 4800), with("ensemble", &still))?.play(4800, 64)?;
    assert_eq!(first(&out, 0.5), Some(1480));
    for (mode, there, gone) in [(0., 1100., 900.), (1., 900., 1100.)] {
        let shift = with("shifter", &[("mode", mode), ("freq", 100.)]);
        let out = Bench::new(&sine(1000., -6.), shift)?.play(48_000, 512)?;
        near(part(&out[24_000..], 0, there), -6., 0.2);
        assert!(part(&out[24_000..], 0, gone) < -45.);
        assert!(part(&out[24_000..], 0, 1000.) < -60.);
    }
    let ring = with("modular", &[("freq", 300.), ("amount", 100.)]);
    let out = Bench::new(&sine(1000., 0.), ring)?.play(48_000, 512)?;
    for hz in [700., 1300.] {
        near(part(&out[24_000..], 0, hz), -6., 0.2);
    }
    let low = |hz| {
        let still = [("cutoff", 200.), ("resonance", 0.), ("drive", -12.)];
        response(with("ladder", &still), hz, -40.)
    };
    near(low(1600.)? - low(3200.)?, 24., 1.);
    // Four stages at their center turn half way round and cancel the input.
    let still = [("depth", 0.), ("feedback", 0.), ("center", 1000.)];
    assert!(response(with("phaser", &still), 1000. * 0.4142, 0.)? < -40.);
    Ok(())
}

#[test]
fn places_follow_width_and_panning() -> Result<()> {
    let input = sine(1000., -6.);
    let comb = |width| {
        let set = [("mode", 1.), ("width", width), ("delay", 5.)];
        Bench::new(&input, with("width", &set))?.play(48_000, 512)
    };
    assert!(comb(0.)?.iter().all(|f| f[0] == f[1]));
    let wide = comb(100.)?;
    assert!(wide.iter().any(|f| (f[0] - f[1]).abs() > 0.1));
    // Both sides together still give the original.
    for (f, x) in wide.iter().zip(&input) {
        near(f64::from(f[0] + f[1]) / 2., f64::from(*x), 1e-5);
    }
    let one = vec![1f32; 48_000];
    let beat = with("autopan", &[("duration", 2.), ("tempo", 60.)]);
    let out = Bench::new(&one, beat)?.play(48_000, 512)?;
    for f in &out {
        near(f64::from(f[0]).hypot(f[1].into()), 1., 1e-4);
    }
    assert!(out[200][0] > 0.99 && out[24_100][1] > 0.99);
    near(out[12_048][0].into(), 0.5f64.sqrt(), 0.01);
    let still = with("autopan", &[("width", 0.), ("manual", 0.)]);
    let out = Bench::new(&one, still)?.play(4800, 512)?;
    assert!(out.iter().all(|f| f[0] == 1. && f[1].abs() < 1e-6));
    Ok(())
}

fn master_meter() -> Result<()> {
    use brotools_engine::plugins::master_meter::{LIMIT, Meter};
    let signal: Vec<_> = (0..100)
        .map(|n| [if n % 4 < 2 { 0.8 } else { -0.8 }, 0.])
        .collect();
    for (rate, factor) in [(44100, 8), (48000, 8), (88200, 4), (96000, 4), (192000, 2)] {
        let mut measured = Meter::new(rate, 0.)?;
        assert_eq!(measured.factor(), factor);
        for block in signal.chunks(7) {
            measured.push(block);
        }
        measured.gap(0);
        assert_eq!(measured.sample.peak, [0.8, 0.]);
        assert!(measured.sample.events().is_empty());
        assert!(measured.reconstructed.peak[0] > 1.12);
        assert_eq!(measured.reconstructed.lights, [true, false]);
        let events = measured.reconstructed.events();
        assert!(
            events
                .iter()
                .all(|e| e.side == 0 && e.min >= 1. && e.min <= e.max && e.end > e.start)
        );
        assert!(events.iter().any(|e| e.start > 90 * factor));
        assert!(events.last().unwrap().end <= 100 * factor);
        let mut one = Meter::new(rate, 0.)?;
        one.push(&signal);
        one.gap(0);
        assert_eq!(one.reconstructed.events(), events);
    }
    let mut m = Meter::new(48000, -6.)?;
    m.push(&[[0.25, 1.], [0.6, -0.8], [-0.9, 0.]]);
    m.gap(11);
    m.push(&[[1., 0.]]);
    m.gap(0);
    let e = m.sample.events();
    assert_eq!(e.len(), 3);
    assert_eq!(
        (e[0].side, e[0].start, e[0].end, e[0].min, e[0].max),
        (1, 0, 2, 0.8, 1.)
    );
    assert_eq!((e[1].side, e[1].start, e[1].end), (0, 1, 3));
    assert_eq!((e[2].start, e[2].end), (14, 15));
    assert!(m.reconstructed.events().iter().any(|e| e.start >= 14 * 8));
    m.clear();
    assert!(m.sample.events().is_empty() && m.reconstructed.events().is_empty());
    assert_eq!(m.sample.peak, [0.; 2]);
    assert_eq!(m.reconstructed.lights, [false; 2]);
    for _ in 0..=LIMIT {
        m.push(&[[1., 1.], [0., 0.]]);
    }
    m.gap(0);
    assert_eq!(m.sample.events().len(), LIMIT);
    assert_eq!(m.reconstructed.events().len(), LIMIT);
    m.sample.take_live();
    m.reconstructed.take_live();
    m.push(&[[2., -3.]]);
    m.gap(0);
    assert_eq!(m.sample.events().len(), LIMIT);
    assert_eq!(m.reconstructed.events().len(), LIMIT);
    assert_eq!(m.sample.take_live(), [2., 3.]);
    assert_eq!(m.sample.take_live(), [0., 0.]);
    assert!(m.reconstructed.take_live()[1] >= 3.);
    assert_eq!(m.sample.peak, [2., 3.]);
    Ok(())
}

#[test]
fn levels_follow_their_curves() -> Result<()> {
    master_meter()?;
    let set = [
        ("threshold", -40.),
        ("ratio", 2.),
        ("attack", 100.),
        ("depth", 60.),
    ];
    near(response(with("expander", &set), 1000., -50.)?, -60., 1.);
    near(response(with("expander", &set), 1000., -30.)?, -30., 0.1);
    let set = [("threshold", -20.), ("ratio", 1.), ("release", 2500.)];
    near(response(with("bus", &set), 1000., -4.)?, -16., 0.7);
    near(response(with("bus", &set), 1000., -30.)?, -30., 0.05);
    // At rest the four bands add up to the input.
    for hz in [40., 150., 700., 2500., 9000.] {
        near(response(Insert::new("multiband"), hz, -30.)?, -30., 0.1);
    }
    let one = [("low_gain", 12.)];
    near(response(with("multiband", &one), 30., -40.)?, -28., 0.5);
    near(response(with("multiband", &one), 8000., -40.)?, -40., 0.1);
    let mut set = [
        ("highmid_threshold", -30.),
        ("highmid_slope", 100.),
        ("highmid_knee", 0.),
        ("highmid_depth", -36.),
        ("highmid_solo", 1.),
        ("highmid_release", 1000.),
    ];
    near(response(with("multiband", &set), 2500., -10.)?, -30., 0.7);
    // Upward, quiet sound rises to the threshold and loud sound stays.
    let up = [&set[..], &[("highmid_flip", 1.), ("highmid_release", 100.)]].concat();
    set[3].1 = 36.;
    let up = [&up[..], &set[3..4]].concat();
    near(response(with("multiband", &up), 2500., -40.)?, -30., 1.);
    // Alone, a band loses half a decibel to the slopes beside it.
    near(response(with("multiband", &up), 2500., -10.)?, -10.5, 0.2);
    Ok(())
}

#[test]
fn the_limiter_holds_its_ceiling_and_reports_its_delay() -> Result<()> {
    let mut seed = 7u32;
    let loud = (0..48_000)
        .map(|n| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let burst = if n / 3000 % 2 == 0 { 4. } else { 0.2 };
            (seed as f32 / u32::MAX as f32 - 0.5) * burst
        })
        .collect::<Vec<_>>();
    for character in [0., 100.] {
        let set = [
            ("threshold", -12.),
            ("ceiling", -1.),
            ("character", character),
            ("release", 0.1),
        ];
        let out = Bench::new(&loud, with("limiter", &set))?.play(48_000, 512)?;
        let top = out.iter().flatten().fold(0f32, |a, x| a.max(x.abs()));
        assert!(top <= 10f32.powf(-1. / 20.) + 1e-6, "{top}");
    }
    let mut linked = with(
        "limiter",
        &[("link", 1.), ("threshold", -8.), ("ceiling", -2.)],
    );
    let p = spec("limiter").unwrap().params;
    linked.turn(&p[0], 0.);
    assert_eq!((linked.value(&p[0]), linked.value(&p[1])), (-6., 0.));
    linked.turn(&p[1], -30.);
    assert_eq!((linked.value(&p[0]), linked.value(&p[1])), (-30., -24.));
    let render = |settings: &[(&str, f32)], block| {
        Bench::new(&loud[..4096], with("limiter", settings))?.play(4096, block)
    };
    assert_eq!(
        render(&[], 64)?,
        render(&[("bits", 2.), ("shaping", 1.)], 64)?
    );
    for (i, bits) in [16, 18, 20, 24].into_iter().enumerate() {
        let mut settings = [
            ("dither", 1.),
            ("bits", i as f32),
            ("ceiling", -1.),
            ("shaping", 0.),
        ];
        let dry = render(&settings, 127)?;
        settings[3].1 = 1.;
        let shaped = render(&settings, 127)?;
        assert_ne!(dry, shaped);
        assert_eq!(shaped, render(&settings, 512)?);
        let steps = (1u32 << (bits - 1)) as f32;
        assert!(
            shaped
                .iter()
                .flatten()
                .all(|x| (*x * steps).fract() == 0. && x.abs() <= 10f32.powf(-1. / 20.))
        );
    }
    // Noise peaks between samples, a tone of this pitch hardly does.
    let set = [("threshold", -12.), ("ceiling", -1.)];
    near(response(with("limiter", &set), 440., -3.)?, -1., 0.1);
    near(response(with("limiter", &set), 440., -30.)?, -19., 0.05);
    for name in ["limiter", "pitch", "space"] {
        let quiet = click(1000, 9600)
            .iter()
            .map(|x| x * 0.1)
            .collect::<Vec<_>>();
        let mut insert = Insert::new(name);
        if name == "space" {
            insert = with("space", &[("mix", 0.)]);
        }
        let bench = Bench::new(&quiet, insert)?;
        let late = bench.latency()?;
        assert!(late > 0);
        let out = bench.play(9600, 512)?;
        // Convolution without a file still waits like one that has it.
        let at = out.iter().position(|f| f[0].abs() > 0.05).ok_or("silent")?;
        assert_eq!(at, 1000 + late, "{name}");
    }
    Ok(())
}

#[test]
fn halls_decay_on_time_and_reflect_where_told() -> Result<()> {
    for time in [1., 3.] {
        let set = [
            ("time", time),
            ("er_on", 0.),
            ("damping", 24_000.),
            ("chorus", 0.),
        ];
        let out = Bench::new(&click(0, 96_000), with("hall", &set))?.play(96_000, 512)?;
        let half = (time * 24_000.) as usize / 2;
        let from = 14_400;
        let level = |at: usize| power(&out[at..at + 4800], 0);
        // A quarter of the time takes a quarter of sixty decibels.
        near(level(from) - level(from + half), 15., 2.5);
    }
    let mut set = vec![("level", 0.), ("er_level", 100.), ("er_1_level", 0.)];
    let rest = ["er_2_level", "er_3_level", "er_4_level", "er_5_level"];
    set.extend(rest.map(|id| (id, -54.)));
    set.extend([("er_6_level", -54.), ("er_1_time", 450.)]);
    let out = Bench::new(&click(100, 48_000), with("hall", &set))?.play(48_000, 512)?;
    assert_eq!(first(&out, 0.1), Some(100 + 21_600));
    Ok(())
}

#[test]
fn convolution_matches_a_direct_sum() -> Result<()> {
    // Prime spacing crosses the borders between parts.
    let mut taps = vec![0f32; 9001];
    for (i, at) in [0, 511, 1025, 4999, 9000].into_iter().enumerate() {
        taps[at] = 0.8f32.powi(i as i32) * if i % 2 == 0 { 1. } else { -1. };
    }
    let energy = taps.iter().map(|x| x * x).sum::<f32>().sqrt();
    let mut insert = with("space", &[("mix", 100.)]);
    insert.impulse = Some(Impulse {
        media: "room.wav".into(),
        sha256: None,
    });
    let mut bench = Bench::new(&click(300, 24_000), insert)?;
    write(&bench.dir.path().join("room.wav"), RATE, &taps)?;
    let late = bench.latency()?;
    let out = bench.play(24_000, 512)?;
    for (n, f) in out.iter().enumerate() {
        let want = n.checked_sub(300 + late).and_then(|n| taps.get(n));
        let want = want.map_or(0., |x| x / energy);
        near(f[0].into(), want.into(), 1e-5);
    }
    assert_eq!(out, bench.play(24_000, 77)?);
    // The file belongs to the session and has to stay the same.
    bench.doc.tracks[0].inserts[0]
        .impulse
        .as_mut()
        .ok_or("none")?
        .sha256 = Some("0".repeat(64));
    assert!(bench.play(1, 1).is_err());
    Ok(())
}

fn downmix_layouts() -> Result<()> {
    use brotools_engine::{
        Watch,
        plugins::downmix::{Plan, Trim},
    };
    let t = tempfile::tempdir()?;
    let root = t.path();
    // One impulse per speaker, one frame apart. B reaches both outputs.
    for (layout, names, directions) in [
        ("Stereo", "L R", "MM"),
        ("LCR", "L C R", "LBR"),
        ("LCRS", "L C R S", "LBRB"),
        ("5.0", "L C R Ls Rs", "LBRLR"),
        ("5.1", "L C R Ls Rs LFE", "LBRLRB"),
        ("7.1 DTS", "L C R Lss Rss Lsr Rsr LFE", "LBRLRLRB"),
        ("7.1 SDDS", "L Lc C Rc R Ls Rs LFE", "LLBRRLRB"),
        ("7.0.2", "L C R Lss Rss Lsr Rsr Lts Rts", "LBRLRLRLR"),
        ("7.1.2", "L C R Lss Rss Lsr Rsr LFE Lts Rts", "LBRLRLRBLR"),
    ] {
        let n = directions.len();
        let mut plan = Plan {
            layout: layout.into(),
            files: vec!["wide.wav".into()],
            trims: Default::default(),
            output: 0.,
        };
        assert_eq!(plan.speakers()?.join(" "), names);
        let mut source = hound::WavWriter::create(
            root.join("wide.wav"),
            hound::WavSpec {
                channels: n as u16,
                sample_rate: RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for i in 0..n {
            for j in 0..n {
                source.write_sample(if i == j { 8192i16 } else { 0 })?;
            }
        }
        source.finalize()?;
        for pass in 0..3 {
            if pass > 0 {
                plan.output = -3.;
                for &name in plan.speakers()? {
                    plan.trims.insert(
                        name.into(),
                        Trim {
                            level: 9.,
                            invert: true,
                            mute: pass == 2,
                        },
                    );
                }
            }
            let out = root.join(format!("{layout}-{pass}.wav"));
            let peaks = plan.render(root, &out, &Watch::default())?;
            assert!(peaks.input.values().all(|&v| v == 0.25));
            let f = match pass {
                0 => 0.25,
                1 => (-0.25 * 10f64.powf(0.3)) as f32,
                _ => 0.,
            };
            let mut reader = hound::WavReader::open(&out)?;
            let expected = if n == 2 { 1 } else { 2 };
            assert_eq!(reader.spec().channels, expected);
            assert_eq!(peaks.output, vec![f.abs(); usize::from(expected)]);
            let mut got = reader.samples::<f32>();
            for code in directions.bytes() {
                let left = if code == b'R' { 0. } else { f };
                let right = if code == b'L' { 0. } else { f };
                assert_eq!(got.next().unwrap()?, left);
                if n != 2 {
                    assert_eq!(got.next().unwrap()?, right);
                }
            }
            assert!(got.next().is_none());
            assert!(plan.render(root, &out, &Watch::default()).is_err());
        }
    }
    for name in ["l", "c", "r"] {
        write(&root.join(name), RATE, &[0.5])?;
    }
    let mut plan: Plan = serde_json::from_str(
        r#"{"layout":"LCR","files":["l","c","r"],"output":0,"trims":{"L":{"invert":true},"R":{"mute":true}}}"#,
    )?;
    let peaks = plan.render(root, &root.join("sum.wav"), &Watch::default())?;
    assert_eq!(peaks.output, [0., 0.5]);
    let bad = root.join("bad.wav");
    let watch = Watch::default();
    watch.cancel();
    assert!(plan.render(root, &bad, &watch).is_err());
    write(&root.join("c"), 44100, &[0.5])?;
    assert!(plan.render(root, &bad, &Watch::default()).is_err());
    write(&root.join("c"), RATE, &[f32::NAN])?;
    assert!(plan.render(root, &bad, &Watch::default()).is_err());
    plan.output = 13.;
    assert!(plan.render(root, &bad, &Watch::default()).is_err());
    assert!(!bad.exists());
    Ok(())
}

#[test]
fn lofi_noise_follows_input_level_and_is_silent_at_rest() -> Result<()> {
    let mut input = vec![0.; 48000];
    input[8000..32000].fill(0.25);
    let effect = |level| Bench::new(&input, with("lofi", &[("noise", level)]));
    let dry = effect(0.)?.play(input.len(), 257)?;
    assert!(dry.iter().zip(&input).all(|(x, v)| *x == [*v; 2]));
    let wet = effect(100.)?;
    let out = wet.play(input.len(), 512)?;
    assert_eq!(out, wet.play(input.len(), 73)?);
    assert!(
        out[..8000]
            .iter()
            .chain(&out[47000..])
            .all(|x| *x == [0.; 2])
    );
    assert_ne!(out[20000][0], out[20000][1]);
    for ch in 0..2 {
        let rms = out[12000..32000]
            .iter()
            .map(|x| f64::from(x[ch] - 0.25).powi(2))
            .sum::<f64>()
            / 20000.;
        near(rms.sqrt(), 0.25, 0.005);
    }
    Ok(())
}
#[test]
fn time_adjuster_keeps_each_side_and_reports_no_compensable_delay() -> Result<()> {
    let values = [
        ("delay", 7.),
        ("gain", -6.),
        ("invert", 1.),
        ("split", 1.),
        ("r_delay", 8192.),
        ("r_gain", 6.),
    ];
    let mut bench = Bench::new(&click(100, 9600), with("adjuster", &values))?;
    let path = bench.dir.path().join("saved.brotools");
    bench.doc.save_new(&path)?;
    bench.doc = Session::load(&path)?;
    let mut player = bench.doc.prepare(&path)?;
    assert_eq!(player.latency(), 0);
    assert_eq!(player.tail(), 8192);
    let out = bench.play(9600, 67)?;
    assert_eq!(out, bench.play(9600, 512)?);
    for (n, sample) in out.iter().enumerate() {
        let l = if n == 107 { -10f64.powf(-0.3) } else { 0. };
        let r = if n == 8292 { 10f64.powf(0.3) } else { 0. };
        near(sample[0].into(), l, 1e-6);
        near(sample[1].into(), r, 1e-6);
    }
    let split = spec("adjuster")
        .unwrap()
        .params
        .iter()
        .find(|p| p.id == "split")
        .unwrap();
    bench.doc.tracks[0].inserts[0].set(split, 0.);
    assert!(bench.play(9600, 113)?.iter().all(|x| x[0] == x[1]));
    bench.doc.tracks[0].inserts[0].set(split, 1.);
    assert_eq!(bench.play(9600, 91)?, out);
    Ok(())
}
#[test]
fn pitch_links_shift_and_effects_independently() -> Result<()> {
    let options = [("coarse", 12.), ("r_coarse", -12.), ("link_pitch", 0.)];
    let shifted = Bench::new(&sine(1000., -6.), with("pitch", &options))?.play(48_000, 89)?;
    assert!(part(&shifted[24000..], 0, 2000.) > -9.);
    assert!(part(&shifted[24000..], 1, 500.) > -9.);
    let mut own = with(
        "pitch",
        &[("r_invert", 1.), ("r_delay", 10.), ("link_fx", 0.)],
    );
    let p = |id: &str| {
        spec("pitch")
            .unwrap()
            .params
            .iter()
            .find(|p| p.id == id)
            .unwrap()
    };
    let pulse = click(100, 4800);
    let bench = Bench::new(&pulse, own.clone())?;
    let late = bench.latency()?;
    let out = bench.play(4800, 128)?;
    assert_eq!(out[100 + late], [1., 0.]);
    assert_eq!(out[580 + late], [0., -1.]);
    own.turn(p("link_fx"), 1.);
    let together = Bench::new(&pulse, own.clone())?.play(4800, 67)?;
    assert_eq!(together[100 + late], [1., -1.]);
    own.turn(p("r_delay"), 30.);
    own.turn(p("r_coarse"), -12.);
    assert_eq!(own.value(p("delay")), 30.);
    assert_eq!(own.value(p("r_delay")), 10.);
    assert_eq!(own.value(p("coarse")), -12.);
    assert_eq!(own.value(p("r_coarse")), 0.);
    Ok(())
}
#[test]
fn pitch_protects_attacks_and_follows_source_decay() -> Result<()> {
    let mut options = vec![("coarse", 12.), ("threshold", -20.)];
    let source = click(1000, 9600);
    let bench = Bench::new(&source, with("pitch", &options))?;
    let marked = bench.play(9600, 157)?;
    let n = 1000 + bench.latency()?;
    assert_eq!(marked[n], [1.; 2]);
    options.push(("range", 1.));
    let low = Bench::new(&source, with("pitch", &options))?.play(9600, 117)?;
    assert_eq!(low[n], [0.; 2]);
    let mut source = sine(1000., -6.);
    source[20000..].fill(0.);
    let echo = |follow| {
        Bench::new(
            &source,
            with("pitch", &[("coarse", -12.), ("follow", follow)]),
        )
    };
    let plain = echo(0.)?.play(25000, 512)?;
    let followed = echo(1.)?.play(25000, 69)?;
    let tail = |out: &[Frame]| out[20720..].iter().map(|f| f[0] * f[0]).sum::<f32>();
    assert!(tail(&plain) > 0.);
    assert!(tail(&followed) < tail(&plain));
    Ok(())
}
#[test]
fn pitch_voice_formants_are_independent_and_time_aligned() -> Result<()> {
    for rate in [8_000, 48_000, 192_000] {
        let pulse = click(100, 16000);
        let expected = (f64::from(rate) * 0.015).round() as usize;
        let standard = Bench::at(rate, &pulse, &[Insert::new("pitch")])?;
        assert_eq!(standard.latency()?, expected);
        let at = 100
            + expected
            + match rate {
                8_000 => 256,
                48_000 => 1024,
                _ => 4096,
            };
        for mix in [0., 50., 100.] {
            let voice = with("pitch", &[("audio_type", 1.), ("mix", mix)]);
            let bench = Bench::at(rate, &pulse, &[voice])?;
            assert_eq!(bench.latency()?, at - 100);
            let out = bench.play(16000, 131)?;
            for (n, x) in out.iter().enumerate() {
                assert_eq!(*x, [f32::from(n == at); 2]);
            }
        }
    }
    let mut source = sine(1000., -9.);
    for (x, y) in source.iter_mut().zip(sine(2000., -29.)) {
        *x += y;
    }
    let voice = with(
        "pitch",
        &[("audio_type", 1.), ("link_pitch", 0.), ("r_formant", 12.)],
    );
    let bench = Bench::new(&source, voice)?;
    let out = bench.play(source.len(), 77)?;
    assert!(out == bench.play(source.len(), 512)?);
    let steady = &out[24000..];
    near(part(steady, 0, 1000.), -9., 0.1);
    near(part(steady, 0, 2000.), -29., 0.1);
    assert!(part(steady, 1, 2000.) > part(steady, 1, 1000.) + 6.);
    Ok(())
}
#[test]
fn tools_do_exactly_what_they_say() -> Result<()> {
    downmix_layouts()?;
    let set = [("delay", 777.), ("gain", -6.), ("invert", 1.)];
    let bench = Bench::new(&click(100, 4800), with("adjuster", &set))?;
    // This delay is the point of the effect, so nothing makes up for it.
    assert_eq!(bench.latency()?, 0);
    let out = bench.play(4800, 64)?;
    assert_eq!(first(&out, 1e-6), Some(877));
    near(out[877][0].into(), -(10f64.powf(-0.3)), 1e-6);
    assert!(out.iter().all(|f| f[0] == f[1]));
    let silent = vec![0f32; 48_000];
    let tone = |wave, reference| {
        let set = [("freq", 1000.), ("wave", wave), ("reference", reference)];
        Bench::new(&silent, with("signal", &set))?.play(48_000, 512)
    };
    near(part(&tone(0., 0.)?[24_000..], 0, 1000.), -20., 0.01);
    near(power(&tone(1., 0.)?, 0), -17., 0.2);
    let set = with("dither", &[]);
    let low = vec![0.25f32 / 32_768.; 48_000];
    let out = Bench::new(&low, set)?.play(48_000, 512)?;
    let steps = out.iter().map(|f| f64::from(f[0]) * 32_768.);
    assert!(steps.clone().all(|x| x.fract() == 0. && x.abs() <= 2.));
    // A quarter of a step survives in the average.
    near(steps.sum::<f64>() / 48_000., 0.25, 0.02);
    let fold = with("fold", &[("r_mute", 1.), ("output", 0.)]);
    near(response(fold, 440., -20.)?, -20., 0.01);
    for (steps, hz) in [(12., 2000.), (-12., 500.)] {
        let out = Bench::new(&sine(1000., -6.), with("pitch", &[("coarse", steps)]))?;
        let out = out.play(48_000, 512)?;
        assert!(part(&out[24_000..], 0, hz) > -9., "{hz}");
        assert!(part(&out[24_000..], 0, 1000.) < -25., "{hz}");
    }
    Ok(())
}

#[test]
fn manual_click_uses_independent_straight_dotted_and_triplet_patterns() -> Result<()> {
    let source = vec![0.; 100_000];
    let mut settings = vec![("accent_sound", 4.), ("beat_sound", 2.)];
    let heard = |values: &[(&str, f32)]| Bench::new(&source, with("click", values));
    let reference = heard(&settings)?.play(source.len(), 256)?;
    let accent = &reference[..128];
    let beat = &reference[24_000..24_128];
    assert_ne!(accent, beat);
    assert!(accent[0][0] > 0.4 && beat[0][0].abs() > 0.01);
    settings.extend([
        ("meter", 0.),
        ("accent_note", 2.),
        ("accent_feel", 1.),
        ("beat_note", 3.),
        ("beat_feel", 2.),
    ]);
    let manual = heard(&settings)?;
    let out = manual.play(source.len(), 77)?;
    assert_eq!(out, manual.play(source.len(), 512)?);
    // Dotted quarters at 36,000 and eighth-note triplets at 8,000.
    // Only the accent sounds at the shared positions of 0 and 72,000.
    for n in (0..96_000).step_by(8_000).chain([36_000]) {
        let sample = if n % 36_000 == 0 { accent } else { beat };
        assert_eq!(&out[n..n + 128], sample, "frame {n}");
    }
    settings[3].1 = 1.;
    settings[4].1 = 0.;
    settings[6].1 = 0.;
    let straight = heard(&settings)?.play(source.len(), 113)?;
    for n in (0..96_001).step_by(12_000) {
        assert_eq!(
            &straight[n..n + 128],
            if n % 48_000 == 0 { accent } else { beat }
        );
    }
    Ok(())
}
#[test]
fn clicks_land_on_beats_and_accent_bars() -> Result<()> {
    let mut bench = Bench::notes(RATE, &[(0, 480 * 8, 60, 1)], &[Insert::new("click")])?;
    let hits = |out: &[Frame]| {
        let mut hits = vec![];
        let mut quiet = 0;
        for (n, f) in out.iter().enumerate() {
            if f[0].abs() > 0.05 {
                if quiet > 4000 || n == 0 {
                    let top = out[n..(n + 500).min(out.len())].iter();
                    hits.push((n, top.fold(0f32, |a, f| a.max(f[0].abs())) > 0.3));
                }
                quiet = 0;
            } else {
                quiet += 1;
            }
        }
        hits
    };
    // The voice of the notes themselves is taken out of the way.
    bench.doc.tracks[0].inserts.insert(0, Insert::new("grand"));
    let set = with("grand", &[("level", -48.)]);
    bench.doc.tracks[0].inserts[0] = set;
    let beats = hits(&bench.play(24_000 * 5, 512)?);
    let want = [0, 1, 2, 3, 4].map(|n| (n * 24_000, n % 4 == 0));
    assert_eq!(beats, want);
    // Three beats of a half note at another tempo.
    let midi = bench.doc.tracks[0].midi.as_mut().ok_or("no notes")?;
    let mut events = midi.events.to_vec();
    let meta = |kind, data: &[u8]| Event {
        tick: 0,
        status: 0xff,
        meta: Some(kind),
        data: data.into(),
        was: None,
    };
    events.insert(0, meta(0x58, &[3, 1, 24, 8]));
    events.insert(0, meta(0x51, &250_000u32.to_be_bytes()[1..]));
    midi.events = Arc::new(events);
    let beats = hits(&bench.play(24_000 * 5, 512)?);
    // The session ends where the fifth would sound.
    let want = [0, 1, 2, 3].map(|n| (n * 24_000, n % 3 == 0));
    assert_eq!(beats, want);
    Ok(())
}

#[test]
fn instruments_play_in_tune_on_time_and_let_go() -> Result<()> {
    for s in CATALOG.iter().filter(|s| s.role == Role::Instrument) {
        // Middle A, or the first pad of a kit.
        let key = if s.id == "drums" { 36 } else { 69 };
        let bench = Bench::notes(RATE, &[(100, 400, key, 100)], &[Insert::new(s.id)])?;
        let out = bench.play(RATE as usize * 4, 512)?;
        let begin = first(&out, 1e-4).ok_or(s.id)?;
        assert!((5000..5600).contains(&begin), "{} starts at {begin}", s.id);
        assert!(out[..5000].iter().all(|f| *f == [0.; 2]), "{}", s.id);
        assert_eq!(out, bench.play(RATE as usize * 4, 77)?, "{}", s.id);
        assert!(power(&out[180_000..], 0) < -70., "{} hangs", s.id);
        if s.id != "drums" {
            let held = &out[8000..20_000];
            let own = part(held, 0, 440.).max(part(held, 0, 880.));
            assert!(own > part(held, 0, 466.16) + 15., "{} is out of tune", s.id);
        }
        // Without notes there is nothing to hear.
        let empty = Bench::notes(RATE, &[], &[Insert::new(s.id)])?;
        assert!(empty.play(4800, 512)?.iter().all(|f| *f == [0.; 2]));
    }
    Ok(())
}

#[test]
fn organ_bars_and_parts_choose_what_sounds() -> Result<()> {
    let bars = |on: usize| {
        let ids = (1..=9).map(|n| format!("bar_{n}")).collect::<Vec<_>>();
        let mut set = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.as_str(), if i + 1 == on { 8. } else { 0. }))
            .collect::<Vec<_>>();
        set.extend([("rotor", 0.), ("key_click", 0.)]);
        Bench::notes(RATE, &[(0, 960, 69, 100)], &[with("organ", &set)])?.play(48_000, 512)
    };
    for (bar, hz) in [(1, 220.), (3, 440.), (4, 880.), (6, 1760.), (9, 3520.)] {
        let out = bars(bar)?;
        let held = &out[12_000..36_000];
        for other in [220., 440., 880., 1760., 3520.] {
            let level = part(held, 0, other);
            assert_eq!(other == hz, level > -40., "bar {bar} at {other}: {level}");
        }
    }
    let split = |key| {
        let set = [("a_high", 59.), ("a_transpose", 12.)];
        let bench = Bench::notes(RATE, &[(0, 480, key, 100)], &[with("layers", &set)])?;
        bench.play(24_000, 512)
    };
    assert!(split(60)?.iter().all(|f| *f == [0.; 2]));
    let out = split(57)?;
    let held = &out[12_000..24_000];
    assert!(part(held, 0, 440.) > part(held, 0, 220.) + 20.);
    Ok(())
}

#[test]
fn note_effects_change_what_the_instrument_hears() -> Result<()> {
    // An organ stop makes one sine for each note.
    let mut set = vec![("bar_1", 0.), ("bar_2", 0.)];
    set.extend([("rotor", 0.), ("key_click", 0.)]);
    let stop = with("organ", &set);
    let heard = |effects: &[Insert], velocity| -> Result<Vec<Frame>> {
        let chain = [effects, std::slice::from_ref(&stop)].concat();
        Bench::notes(RATE, &[(0, 960, 57, velocity)], &chain)?.play(48_000, 512)
    };
    let sounds = |out: &[Frame], hz| part(&out[12_000..36_000], 0, hz) > -40.;
    let plain = heard(&[], 100)?;
    assert!(sounds(&plain, 220.) && !sounds(&plain, 440.));
    let stack = with("notestack", &[("note_2", 1.), ("note_2_offset", 12.)]);
    let out = heard(std::slice::from_ref(&stack), 100)?;
    assert!(sounds(&out, 220.) && sounds(&out, 440.));
    let never = with(
        "notestack",
        &[
            ("note_2", 1.),
            ("note_2_offset", 12.),
            ("note_2_chance", 0.),
        ],
    );
    assert_eq!(heard(&[never], 100)?, plain);
    let up = with("pitchcontrol", &[("octaves", 1.)]);
    let out = heard(std::slice::from_ref(&up), 100)?;
    assert!(!sounds(&out, 220.) && sounds(&out, 440.));
    let mut off = up.clone();
    off.bypass = true;
    assert_eq!(heard(&[off], 100)?, plain);
    let outside = [("octaves", 1.), ("key_on", 1.), ("key_low", 60.)];
    assert_eq!(heard(&[with("pitchcontrol", &outside)], 100)?, plain);
    // Behind the instrument there are no notes left to change.
    let chain = [stop.clone(), up];
    let late = Bench::notes(RATE, &[(0, 960, 57, 100)], &chain)?.play(48_000, 512)?;
    assert_eq!(late, plain);
    let grand = |effects: &[Insert], velocity| -> Result<Vec<Frame>> {
        let chain = [effects, &[Insert::new("grand")]].concat();
        Bench::notes(RATE, &[(0, 960, 57, velocity)], &chain)?.play(48_000, 512)
    };
    let set = with("velocitycontrol", &[("mode", 1.), ("set", 40.)]);
    assert_eq!(grand(&[set], 100)?, grand(&[], 40)?);
    let scale = with("velocitycontrol", &[("mode", 4.), ("scale", 50.)]);
    assert_eq!(grand(&[scale], 100)?, grand(&[], 50)?);
    Ok(())
}

#[test]
fn silence_stays_silent() -> Result<()> {
    // These make sound of their own.
    let own = ["signal", "dither"];
    for s in CATALOG.iter().filter(|s| !own.contains(&s.id)) {
        if s.role != Role::Audio {
            continue;
        }
        let mut insert = Insert::new(s.id);
        for p in s
            .params
            .iter()
            .filter(|p| ["hiss", "noise"].contains(&p.id))
        {
            insert.set(p, p.min);
        }
        let out = Bench::new(&[0.; 9600], insert)?.play(9600, 512)?;
        assert!(out.iter().all(|f| *f == [0.; 2]), "{}", s.id);
    }
    Ok(())
}

#[test]
fn every_rate_and_every_extreme_stays_finite() -> Result<()> {
    for rate in [44_100, 192_000] {
        // Full-scale steps are the harshest input.
        let input = (0..9000)
            .map(|n| if n / 37 % 2 == 0 { 1. } else { -1. })
            .collect::<Vec<_>>();
        let notes = (0..24)
            .map(|n| (n * 7, n * 7 + 30, 24 + n as u8 * 4, 127))
            .collect::<Vec<_>>();
        for s in CATALOG {
            for pick in [0., 1.] {
                let mut insert = Insert::new(s.id);
                for p in s.params {
                    insert.set(p, p.min + (p.max - p.min) * pick);
                }
                let bench = match s.role {
                    Role::Audio => Bench::at(rate, &input, &[insert])?,
                    Role::Notes => Bench::notes(rate, &notes, &[insert, Insert::new("solo")])?,
                    _ => Bench::notes(rate, &notes, &[insert])?,
                };
                let out = bench.play(9000, 512)?;
                let ok = out.iter().flatten().all(|x| x.is_finite());
                assert!(ok, "{} at {rate} {pick}", s.id);
                assert_eq!(out, bench.play(9000, 61)?, "{} at {rate} {pick}", s.id);
            }
        }
    }
    Ok(())
}

#[test]
fn the_shifter_dies_away_at_every_setting() -> Result<()> {
    for rate in [44_100, 48_000, 192_000] {
        for mode in [0., 1., 2., 3.] {
            for freq in [0.01, 30., 1000., 10_000.] {
                let set = [("mode", mode), ("freq", freq), ("feedback", 100.)];
                let quiet = click(0, rate as usize);
                let bench = Bench::at(rate, &quiet, &[with("shifter", &set)])?;
                let out = bench.play(rate as usize, 512)?;
                let top = |part: &[Frame]| part.iter().flatten().fold(0f32, |a, x| a.max(x.abs()));
                assert!(top(&out) < 2., "{mode} {freq} at {rate}");
                let end = top(&out[out.len() * 3 / 4..]);
                assert!(end < 0.02, "{mode} {freq} at {rate}: {end}");
            }
        }
    }
    Ok(())
}

#[test]
fn crowded_notes_and_beats_are_bounded() -> Result<()> {
    // Nine voices in each of ten effects would make billions of notes.
    let ids = (1..=9).map(|n| format!("note_{n}")).collect::<Vec<_>>();
    let set = ids.iter().map(|id| (id.as_str(), 1.)).collect::<Vec<_>>();
    let mut chain = vec![with("notestack", &set); 9];
    chain.push(Insert::new("solo"));
    let bench = Bench::notes(RATE, &[(0, 480, 60, 100)], &chain)?;
    assert!(bench.play(1, 1).is_err());
    // The built-in voice is no way around the limit.
    let six = vec![with("notestack", &set); 6];
    let bench = Bench::notes(RATE, &[(0, 480, 60, 100)], &six)?;
    assert!(bench.play(1, 1).is_err());
    // Notes that fall off the keyboard do not hide the ones that pile up.
    let up = (1..=9).flat_map(|n| [(format!("note_{n}"), 1.), (format!("note_{n}_offset"), 1.)]);
    let up = up.collect::<Vec<_>>();
    let up = up
        .iter()
        .map(|(id, v)| (id.as_str(), *v))
        .collect::<Vec<_>>();
    let mut notes = vec![(0, 480, 60, 100); 57];
    notes.extend((0..456).map(|n| (960 + 10 * n, 965 + 10 * n, 127, 100)));
    let bench = Bench::notes(RATE, &notes, &[with("notestack", &up)])?;
    assert!(bench.play(1, 1).is_err());
    // 56 of them stay within the limit.
    let bench = Bench::notes(RATE, &notes[1..], &[with("notestack", &up)])?;
    bench.play(1, 1)?;
    let many = vec![(0, 480, 60, 100); 1100];
    let bench = Bench::notes(RATE, &many, &[Insert::new("solo")])?;
    assert!(bench.play(1, 1).is_err());
    // Beats shorter than a tick, and more than one in a frame.
    let mut bench = Bench::notes(RATE, &[(0, 480, 60, 1)], &[Insert::new("click")])?;
    bench.event(0, 0xff, Some(0x58), &[1, 31, 24, 8]);
    bench.event(0, 0xff, Some(0x51), &[0, 0, 1]);
    bench.play(4800, 512)?;
    Ok(())
}

#[test]
fn held_notes_come_back_after_a_jump() -> Result<()> {
    let set = [("rotor", 0.), ("bar_1", 0.), ("bar_2", 0.)];
    let mut bench = Bench::notes(RATE, &[(0, 1920, 69, 100)], &[with("organ", &set)])?;
    let path = bench.dir.path().join("mix.json");
    let mut p = bench.doc.prepare(&path)?;
    let mut out = vec![[0.; 2]; 24_000];
    p.seek(48_000);
    p.play();
    p.render(&mut out);
    assert!(part(&out[4800..], 0, 440.) > -40.);
    // Every pass of a loop inside the note sounds, at any block size.
    let passes = |block: usize| -> Result<Vec<Frame>> {
        let mut p = bench.doc.prepare(&path)?;
        p.set_loop(Some(30_000..42_000))?;
        p.seek(30_000);
        p.play();
        let mut out = vec![[0.; 2]; 48_000];
        out.chunks_mut(block).for_each(|b| p.render(b));
        Ok(out)
    };
    let out = passes(512)?;
    assert_eq!(out, passes(77)?);
    for pass in out.chunks(12_000) {
        assert!(part(&pass[2000..], 0, 440.) > -40.);
    }
    // Bends reach the notes of their own channel, after a jump as well.
    bench = Bench::notes(
        RATE,
        &[(0, 1920, 57, 100)],
        &[with("layers", &[("a_sound", 8.)])],
    )?;
    bench.event(0, 0x91, None, &[69, 100]);
    bench.event(1920, 0x81, None, &[69, 0]);
    bench.event(10, 0xe1, None, &[127, 127]);
    for from in [0, 48_000] {
        let mut p = bench.doc.prepare(&path)?;
        p.seek(from);
        p.play();
        let mut out = vec![[0.; 2]; 48_000];
        p.render(&mut out);
        let held = &out[24_000..];
        let bent = 440. * 2f64.powf(2. / 12.);
        assert!(part(held, 0, 220.) > part(held, 0, 246.94) + 20., "{from}");
        assert!(part(held, 0, bent) > part(held, 0, 440.) + 5., "{from}");
    }
    Ok(())
}

#[test]
fn releases_and_dry_paths_are_complete() -> Result<()> {
    // Slow dampers outlast the short strings of this setting.
    let set = [("room", 0.), ("length", 10.), ("release", 3000.)];
    let bench = Bench::notes(RATE, &[(0, 48, 40, 127)], &[with("grand", &set)])?;
    let path = bench.dir.path().join("mix.json");
    let file = bench.dir.path().join("out.wav");
    bench.doc.prepare(&path)?.bounce(&file)?;
    let data = hound::WavReader::open(&file)?
        .into_samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let top = |x: &[f32]| x.iter().fold(0f32, |a, x| a.max(x.abs()));
    assert!(top(&data[data.len() - 200..]) < top(&data) * 1e-3);
    let input = sine(440., 0.);
    for character in [0., 100.] {
        let set = [("character", character), ("mix", 0.), ("threshold", -12.)];
        let bench = Bench::new(&input, with("limiter", &set))?;
        let (late, out) = (bench.latency()?, bench.play(9600, 512)?);
        for (f, x) in out[late..].iter().zip(&input) {
            assert_eq!(f[0], *x);
        }
    }
    let mut insert = with("space", &[("mix", 100.)]);
    insert.impulse = Some(Impulse {
        media: "none.wav".into(),
        sha256: None,
    });
    let bench = Bench::new(&input, insert)?;
    write(&bench.dir.path().join("none.wav"), RATE, &[0.; 4800])?;
    assert!(bench.play(9600, 512)?.iter().all(|f| *f == [0.; 2]));
    Ok(())
}

#[test]
fn jumps_find_old_notes_and_first_hits() -> Result<()> {
    // One note outlives a crowd that its instrument ignores.
    let mut notes = vec![(0, 1920, 60, 100)];
    notes.extend((0..100).map(|n| (10 + n, 480 + n, 61 + (n % 60) as u8, 100)));
    let set = [("a_sound", 8.), ("a_low", 60.), ("a_high", 60.)];
    let bench = Bench::notes(RATE, &notes, &[with("layers", &set)])?;
    let mut p = bench.doc.prepare(&bench.dir.path().join("mix.json"))?;
    p.seek(60_000);
    p.play();
    let mut out = vec![[0.; 2]; 24_000];
    p.render(&mut out);
    assert!(part(&out[4800..], 0, 261.63) > -50.);
    // Playback that starts just ahead of the wrap keeps the first hit.
    for effect in ["drums", "click"] {
        let notes = [(0, 48, 36, 127), (960, 1000, 36, 1)];
        // The click has to be heard without any note beside it.
        let notes = &notes[usize::from(effect == "click")..];
        let bench = Bench::notes(RATE, notes, &[Insert::new(effect)])?;
        let mut p = bench.doc.prepare(&bench.dir.path().join("mix.json"))?;
        p.set_loop(Some(0..12_000))?;
        p.seek(11_968);
        p.play();
        let mut out = vec![[0.; 2]; 2000];
        p.render(&mut out);
        let hit = first(&out, 0.02).ok_or(effect)?;
        assert!((32..200).contains(&hit), "{effect} at {hit}");
    }
    Ok(())
}

#[test]
fn an_impulse_file_follows_its_session() -> Result<()> {
    let mut insert = with("space", &[("mix", 100.)]);
    insert.impulse = Some(Impulse {
        media: "room.wav".into(),
        sha256: None,
    });
    let bench = Bench::new(&click(300, 4_800), insert)?;
    let (dir, doc) = (bench.dir.path(), &bench.doc);
    let room = dir.join("room.wav");
    write(&room, RATE, &[1., 0., 0.5])?;
    let song = dir.join("mix.json");
    let play = |doc: &Session, path: &Path| -> Result<Vec<Frame>> {
        let mut player = doc.compile(path, &mut MediaPool::default())?;
        let mut out = vec![[0.; 2]; 4_800];
        player.play();
        player.render(&mut out);
        Ok(out)
    };
    let heard = play(doc, &song)?;
    // Another folder, holding a different recording of the same name.
    let away = dir.join("Elsewhere");
    fs::create_dir(&away)?;
    write(&away.join("room.wav"), RATE, &[0., 1.])?;
    let saved = away.join("New.brotools");
    assert_eq!(play(&doc.rebase(&song, &saved)?, &saved)?, heard);
    let copy = away.join("Recovery.brotools");
    doc.save_recovery_copy(&song, &copy)?;
    let copied = serde_json::from_slice::<Session>(&fs::read(&copy)?)?;
    assert_eq!(play(&copied, &copy)?, heard);
    // Its name stays taken for as long as undo can bring the insert back.
    let mut bare = doc.clone();
    bare.tracks[0].inserts.clear();
    let mut history = History::default();
    assert!(history.verify_take_path(&song, &bare, &room).is_ok());
    history.record(doc.clone());
    assert!(history.verify_take_path(&song, &bare, &room).is_err());
    fs::remove_file(&room)?;
    let reserved = history.reserved(&song, &bare);
    assert!(reserved.contains(&dir.canonicalize()?.join("room.wav")));
    Ok(())
}

#[test]
fn a_chosen_impulse_file_is_checked() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let song = dir.path().join("mix.brotools");
    let room = dir.path().join("room.wav");
    write(&room, RATE, &[1., 0.5])?;
    let near = Impulse::new(&song, &room)?;
    assert_eq!(near.media, Path::new("room.wav"));
    near.check(&song, RATE)?;
    // Another file in its place is refused when the session comes back.
    let mut insert = with("space", &[]);
    insert.impulse = Some(near.clone());
    let bench = Bench::new(&click(3, 48), insert)?;
    let chosen = bench.dir.path().join("room.wav");
    fs::copy(&room, &chosen)?;
    let saved = bench.dir.path().join("saved.brotools");
    bench.doc.save_new(&saved)?;
    Session::load(&saved)?.prepare(&saved)?;
    write(&chosen, RATE, &[1., 0.25])?;
    assert!(Session::load(&saved)?.prepare(&saved).is_err());
    assert!(near.check(&song, RATE + 1).is_err());
    let other = tempfile::tempdir()?;
    let far = Impulse::new(&other.path().join("mix.brotools"), &room)?;
    assert!(far.media.is_absolute());
    fs::write(&room, "not a sound")?;
    assert!(near.check(&song, RATE).is_err());
    fs::remove_file(&room)?;
    assert!(near.check(&song, RATE).is_err());
    Ok(())
}
#[test]
fn what_sounds_without_input_stops_at_an_early_end_and_rings_on() -> Result<()> {
    let play = |samples: &[f32], chain: &[Insert], end: Option<usize>| -> Result<Vec<Frame>> {
        let bench = Bench::at(RATE, samples, chain)?;
        let mut p = bench.doc.prepare(&bench.dir.path().join("mix.json"))?;
        end.into_iter().for_each(|end| p.end_at(end as u64));
        let mut out = vec![[0.; 2]; 72_000];
        p.play();
        out.chunks_mut(333).for_each(|part| p.render(part));
        Ok(out)
    };
    let nothing = vec![0.; 96_000];
    let unity = play(&[1.; 96_000], &[], None)?[0][0];
    let verb = with("verb", &[("mix", 50.)]);
    let tone = with("signal", &[("freq", 750.)]);
    // A delay ahead of it moves its end as well, even if all of it is shorter
    // than the fade and hardly longer than the delay.
    for (end, waits) in [(24_050, false), (24_050, true), (100, false), (100, true)] {
        let mut chain = vec![tone.clone(), verb.clone()];
        if waits {
            chain.insert(0, with("gate", &[("look_ahead", 1.), ("range", 0.)]));
        }
        let late = Bench::at(RATE, &nothing, &chain)?.latency()?;
        assert_eq!(late > 0, waits);
        // The same tone from a file, faded over 5 ms.
        let mut file = play(&nothing, &chain[..chain.len() - 1], None)?;
        for (n, x) in file.iter_mut().enumerate() {
            let level = (end + late).saturating_sub(n).min(240) as f32 / 240.;
            *x = x.map(|x| x / unity * level);
        }
        let file = file.iter().map(|x| x[0]).collect::<Vec<_>>();
        let wanted = play(&file, std::slice::from_ref(&verb), None)?;
        let got = play(&nothing, &chain, Some(end))?;
        let same = |(a, b): (&Frame, &Frame)| (a[0] - b[0]).abs() < 1e-5;
        assert!(std::iter::zip(&got, &wanted).all(same), "{end} {late}");
        assert!(got[end + 1000..].iter().any(|x| x[0].abs() > 1e-4));
    }
    // Hiss of a tape, ahead of a reverb that adds next to nothing but keeps
    // playback going.
    let echo = [
        ("hiss", 1.),
        ("mix", 100.),
        ("delay", 10.),
        ("feedback", 0.),
        ("wow", 0.),
    ];
    for hiss in [with("tape", &[("noise", -24.)]), with("tapeecho", &echo)] {
        let name = hiss.plugin.clone();
        let quiet = with("verb", &[("mix", 1.), ("gain", -24.)]);
        let out = play(&nothing, &[hiss, quiet], Some(24_050))?;
        let peak = |part: &[Frame]| part.iter().fold(0f32, |most, x| most.max(x[0].abs()));
        let [before, after] = [&out[..23_810], &out[28_850..]].map(peak);
        assert!(
            before > 5e-5 && after > 0. && after < before / 20.,
            "{name} {before} {after}"
        );
    }
    Ok(())
}
/// Every other plug-in needs an input, whatever its settings are.
#[test]
fn only_known_plugins_sound_without_input() -> Result<()> {
    let mut found = std::collections::BTreeSet::new();
    for s in CATALOG.iter().filter(|s| s.role == Role::Audio) {
        for p in s.params {
            for value in [p.min, p.max] {
                let mut insert = Insert::new(s.id);
                insert.set(p, value);
                // Longer than any delay is by default.
                let out = Bench::new(&[0.; 24_000], insert)?.play(24_000, 512)?;
                let audible = out.iter().any(|f| *f != [0.; 2]);
                if s.id == "limiter" {
                    if p.id == "dither" {
                        assert_eq!((p.min, p.default, p.max), (0., 0., 1.));
                    }
                    assert_eq!(
                        audible,
                        p.id == "dither" && value == p.max,
                        "{} = {value}",
                        p.id
                    );
                }
                if audible {
                    found.insert(s.id);
                }
            }
        }
    }
    assert!(
        found
            .iter()
            .eq(&["dither", "limiter", "signal", "tape", "tapeecho"]),
        "{found:?}"
    );
    Ok(())
}
#[test]
fn nothing_starts_after_an_early_end_and_held_notes_are_let_go() -> Result<()> {
    // One note ends in time, one right at the end, one goes on past it, and one
    // starts just behind.
    let all = [
        (0, 100, 60, 100),
        (200, 481, 67, 100),
        (300, 2000, 64, 100),
        (482, 900, 72, 127),
    ];
    // No multiple of the frames between two looks at the controls.
    const END: usize = 24_050;
    // Without the second there is nothing to play right at the end.
    for (wait, exact) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut all = all.to_vec();
        if !exact {
            all.remove(1);
        }
        let mut chain = vec![Insert::new("layers")];
        if wait {
            // A delay ahead of it brings its notes later.
            chain.insert(0, with("gate", &[("look_ahead", 1.), ("range", 0.)]));
        }
        let play = |notes: &[_], end: Option<u64>| -> Result<(Vec<Frame>, bool)> {
            let bench = Bench::notes(RATE, notes, &chain)?;
            let mut p = bench.doc.prepare(&bench.dir.path().join("mix.json"))?;
            end.into_iter().for_each(|end| p.end_at(end));
            let mut out = vec![[0.; 2]; 480_000];
            p.play();
            out.chunks_mut(333).for_each(|part| p.render(part));
            Ok((out, p.finished()))
        };
        // The same as if the long note had ended there, and no other come.
        let (cut, finished) = play(&all, Some(END as u64))?;
        let mut short = all.clone();
        short.pop();
        short.last_mut().unwrap().1 = 481;
        let (wanted, _) = play(&short, None)?;
        assert!(finished && wanted[END..30_000].iter().any(|f| f[0] != 0.));
        let same = |(a, b): (&Frame, &Frame)| (a[0] - b[0]).abs() < 1e-6;
        let until = END + 24_000;
        assert!(
            std::iter::zip(&cut[..until], &wanted).all(same),
            "{wait} {exact}"
        );
        assert!(cut[400_000..].iter().all(|f| *f == [0.; 2]));
    }
    Ok(())
}
