//! Plug-ins printed into real files.
use brotools_engine::{
    Clip, Clips, Fades, Frozen, GainPoint, Locked, MediaPool, Result, Session, Take, Track,
    audiosuite::{AudioSuite, Files, Handles, Pass, Progress, Target},
    file_sha256,
};
use std::{
    collections::BTreeSet,
    ops::Range,
    path::{Path, PathBuf},
};

const RATE: u32 = 48_000;

fn wav(path: &Path, channels: u16, frames: usize, value: impl Fn(usize, u16) -> f32) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for n in 0..frames {
        for ch in 0..channels {
            w.write_sample(value(n, ch)).unwrap();
        }
    }
    w.finalize().unwrap();
}
fn read(path: &Path) -> (u16, Vec<f32>) {
    let mut r = hound::WavReader::open(path).unwrap();
    let all = r.samples::<f32>().map(|x| x.unwrap()).collect();
    (r.spec().channels, all)
}
fn tone(n: usize) -> f32 {
    (n as f32 * 0.05).sin() * 0.25
}
fn clip(media: &str, start: u64, offset: u64, frames: u64) -> Clip {
    Clip {
        muted: false,
        sha256: None,
        media: media.into(),
        right: None,
        start,
        offset,
        frames,
        gain: 1.,
        fades: None,
        props: Default::default(),
    }
}
struct Rig {
    dir: tempfile::TempDir,
    doc: Session,
    pool: MediaPool,
}
impl Rig {
    /// A mono and a stereo recording of 4800 frames, and these clips per track.
    fn new(tracks: Vec<Vec<Clip>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        wav(&dir.path().join("mono.wav"), 1, 4_800, |n, _| tone(n));
        wav(&dir.path().join("wide.wav"), 2, 4_800, |n, ch| {
            tone(n) * if ch == 0 { 1. } else { -0.5 }
        });
        let track = |(n, clips)| {
            let mut t = Track::auxiliary(format!("Audio {}", n + 1));
            t.routing.auxiliary = false;
            t.clips = clips;
            t
        };
        let doc = Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            bar_offset: 0,
            version: 1,
            locations: vec![],
            minimum_frames: None,
            sample_rate: RATE,
            tracks: tracks.into_iter().enumerate().map(track).collect(),
        };
        Self {
            dir,
            doc,
            pool: MediaPool::default(),
        }
    }
    fn project(&self) -> PathBuf {
        self.dir.path().join("Song.brotools")
    }
    fn render(&mut self, job: &AudioSuite, range: Range<u64>) -> Result<(Session, Vec<PathBuf>)> {
        let target = Target {
            tracks: (0..self.doc.tracks.len()).collect(),
            range,
            clip: None,
        };
        let project = self.project();
        let progress = Progress::default();
        let out = job.render(&self.doc, &project, &mut self.pool, &target, &progress)?;
        assert_eq!(progress.done(), 1.);
        Ok(out)
    }
    fn names(&self) -> Vec<String> {
        let all = std::fs::read_dir(self.dir.path()).unwrap();
        let mut all: Vec<_> = all
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }
    /// What the session plays.
    fn play(&mut self, doc: &Session) -> Vec<[f32; 2]> {
        let mut player = doc.audition(&self.project(), &mut self.pool).unwrap();
        let mut out = vec![[0.; 2]; player.end() as usize];
        player.play();
        player.render(&mut out);
        out
    }
}
#[test]
fn time_shift_has_independent_pitch_and_speed_and_coherent_inputs() -> Result<()> {
    use brotools_engine::{
        Elastic,
        audiosuite::{Command, Shift, TimeFit, Treatment},
    };
    let job = |frames, shift| {
        Command::Time(TimeFit {
            treatment: Treatment::Shift(shift),
            ..TimeFit::new(frames)
        })
        .job()
    };
    let mut rig = Rig::new(vec![vec![clip("input.wav", 0, 0, 48000)]]);
    wav(&rig.dir.path().join("input.wav"), 2, 48000, |i, ch| {
        let sign = if ch == 0 { 1. } else { -0.5 };
        sign * (i as f32 * std::f32::consts::TAU * 220. / 48000.).sin() * 0.25
    });
    for (mode, cents, frames, expected) in [
        (Elastic::Polyphonic, 1200, 60000, 440.),
        (Elastic::Monophonic, -1200, 60000, 110.),
        (Elastic::Varispeed, 0, 24000, 440.),
        (Elastic::Rhythmic, 0, 72000, 220.),
    ] {
        let shift = Shift {
            mode,
            cents,
            linked: mode != Elastic::Monophonic,
            ..Shift::default()
        };
        let (_, files) = rig.render(&job(frames, shift), 0..48000)?;
        let (_, data) = read(&files[0]);
        assert_eq!(data.len(), frames as usize * 2);
        let mid = data
            .as_chunks::<2>()
            .0
            .iter()
            .skip(3000)
            .take(frames as usize - 6000)
            .map(|f| f[0])
            .collect::<Vec<_>>();
        let cycles = mid.windows(2).filter(|p| p[0] <= 0. && p[1] > 0.).count();
        let hz = cycles as f64 * 48000. / mid.len() as f64;
        assert!((hz - expected).abs() < 3., "{mode:?} {hz}");
        if shift.linked {
            assert!(
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .all(|p| (p[0] + 2. * p[1]).abs() < 1e-5)
            );
        }
    }
    let mut hits = Rig::new(vec![vec![clip("hits.wav", 0, 0, 24000)]]);
    wav(&hits.dir.path().join("hits.wav"), 1, 24000, |i, _| {
        if matches!(i, 6000 | 14200) { 1. } else { 0. }
    });
    let shift = Shift {
        mode: Elastic::Rhythmic,
        decay: 1,
        ..Shift::default()
    };
    let (_, files) = hits.render(&job(36000, shift), 0..24000)?;
    let (_, data) = read(&files[0]);
    assert_eq!((data[9000], data[21300]), (1., 1.));
    let mut later = Rig::new(vec![
        vec![clip("bed.wav", 0, 0, 24000)],
        vec![clip("quiet.wav", 0, 0, 24000)],
    ]);
    wav(&later.dir.path().join("bed.wav"), 2, 24000, |_, _| 0.9);
    wav(&later.dir.path().join("quiet.wav"), 1, 24000, |i, _| {
        if i == 11231 { 0.6 } else { 0. }
    });
    let (_, files) = later.render(&job(36000, shift), 0..24000)?;
    assert_eq!(read(&files[1]).1[16847], 0.6);
    let mut wide = Rig::new(vec![vec![clip("three.wav", 0, 0, 24000)]]);
    wav(&wide.dir.path().join("three.wav"), 3, 24000, |_, _| 0.);
    let before = wide.names();
    assert!(wide.render(&job(36000, shift), 0..24000).is_err());
    assert_eq!(wide.names(), before);
    let mut many = Rig::new(vec![vec![clip("mono.wav", 0, 0, 4800)]; 48]);
    let linked = job(
        6500,
        Shift {
            follow: true,
            ..Shift::default()
        },
    );
    let (_, files) = many.render(&linked, 0..4800)?;
    assert_eq!(files.len(), 48);
    let reference = read(&files[0]).1;
    assert!(files.iter().all(|file| read(file).1 == reference));
    let folder = tempfile::tempdir_in(many.dir.path())?;
    let target = Target {
        tracks: (0..48).collect(),
        ..first(0..4800)
    };
    let preview = linked.preview(
        &many.doc,
        &many.project(),
        &mut many.pool,
        &target,
        folder.path(),
        &Progress::default(),
    )?;
    assert_eq!(many.play(&preview).len(), 6500);
    assert_eq!(
        read(&many.dir.path().join(&preview.tracks[0].clips[0].media)).1,
        reference
    );
    let mut extra = many.doc.tracks[0].clone();
    extra.name = "Extra".into();
    many.doc.tracks.push(extra);
    let before = many.names();
    let err = many.render(&linked, 0..4800).unwrap_err().to_string();
    assert!(err.contains("48 input"), "{err}");
    assert_eq!(many.names(), before);
    Ok(())
}
#[test]
fn legacy_pitch_selects_corrected_or_tape_duration() -> Result<()> {
    use brotools_engine::audiosuite::{Command, TimeFit};
    let mut rig = Rig::new(vec![vec![clip("voice.wav", 0, 0, 48000)]]);
    wav(&rig.dir.path().join("voice.wav"), 1, 48000, |i, _| {
        (i as f32 * std::f32::consts::TAU * 220. / 48000.).sin() * 0.5
    });
    for (cents, corrected) in [
        (1200, true),
        (-1200, true),
        (537, true),
        (1200, false),
        (-1200, false),
        (537, false),
    ] {
        let job = Command::Time(TimeFit::new(48000).pitch(48000, cents, corrected, -60)).job();
        let ratio = (f64::from(cents) / 1200.).exp2();
        let len = if corrected {
            48000
        } else {
            (48000. / ratio).round() as usize
        };
        let (_, files) = rig.render(&job, 0..48000)?;
        let (_, audio) = read(&files[0]);
        assert_eq!(audio.len(), len);
        let center = &audio[len / 8..len * 7 / 8];
        let cycles = center
            .windows(2)
            .filter(|p| p[0] <= 0. && p[1] > 0.)
            .count();
        let hz = cycles as f64 * 48000. / center.len() as f64;
        assert!((hz - 220. * ratio).abs() < 3., "{cents} {corrected} {hz}");
        let peak = center.iter().copied().fold(0., f32::max);
        assert!((peak - 0.25059).abs() < 0.002, "{peak}");
        let folder = tempfile::tempdir_in(rig.dir.path())?;
        let preview = job.preview(
            &rig.doc,
            &rig.project(),
            &mut rig.pool,
            &first(0..48000),
            folder.path(),
            &Progress::default(),
        )?;
        assert_eq!(rig.play(&preview).len(), len);
        let print = std::fs::read_dir(folder.path())?.next().unwrap()?.path();
        assert_eq!(read(&print).1, audio);
    }
    Ok(())
}
#[test]
fn time_fit_keeps_pitch_attacks_and_stereo_alignment() -> Result<()> {
    use brotools_engine::audiosuite::{Command, TimeFit};
    let mut c = clip("test.wav", 100, 0, 48000);
    c.props.sync = Some(24000);
    c.props.events.insert(12000);
    let mut rig = Rig::new(vec![vec![c]]);
    let input = rig.dir.path().join("test.wav");
    wav(&input, 2, 48000, |n, ch| {
        let sign = if ch == 0 { 1. } else { -1. };
        sign * if matches!(n, 0 | 47999) {
            0.9
        } else {
            0.25 * (std::f32::consts::TAU * 220. * n as f32 / 48000.).sin()
        }
    });
    let original = std::fs::read(&input)?;
    for length in [32003, 48000, 72317] {
        let job = Command::Time(TimeFit::new(length)).job();
        let (doc, files) = rig.render(&job, 100..48100)?;
        let c = &doc.tracks[0].clips[0];
        assert_eq!((c.start, c.frames, c.offset), (100, length, 0));
        assert_eq!(c.props.sync, Some(length.div_ceil(2)));
        assert!(c.props.events.contains(&((length + 2) / 4)));
        let (channels, data) = read(&files[0]);
        assert_eq!((channels, data.len()), (2, length as usize * 2));
        assert!(data.as_chunks::<2>().0.iter().all(|f| f[0] == -f[1]));
        assert!((data[0] - 0.9).abs() < 0.001);
        assert!((data[data.len() - 2] - 0.9).abs() < 0.001);
        let mono: Vec<_> = data.iter().step_by(2).copied().collect();
        let middle = &mono[4000..mono.len() - 4000];
        let crossings = middle
            .windows(2)
            .filter(|p| p[0] <= 0. && p[1] > 0.)
            .count();
        let hz = crossings as f64 * 48000. / middle.len() as f64;
        assert!((hz - 220.).abs() < 2.1, "{length}: {hz}");
    }
    assert_eq!(std::fs::read(input)?, original);
    rig.doc.tracks[0]
        .clips
        .push(clip("mono.wav", 48101, 0, 100));
    let before = rig.names();
    assert!(
        rig.render(&Command::Time(TimeFit::new(60000)).job(), 100..48100)
            .is_err()
    );
    assert_eq!(before, rig.names());
    Ok(())
}
#[test]
fn offline_commands_keep_the_selection_and_treat_channels_independently() -> Result<()> {
    use brotools_engine::audiosuite::Command;
    let mut rig = Rig::new(vec![vec![clip("wide.wav", 0, 0, 12)]]);
    let source = rig.dir.path().join("wide.wav");
    wav(&source, 2, 12, |n, ch| {
        if !(2..10).contains(&n) {
            return 0.875;
        }
        let tone = if n % 2 == 0 { 0.125 } else { -0.125 };
        if ch == 0 { 0.25 + tone } else { -0.5 - tone }
    });
    let hash = file_sha256(&source)?;
    let (doc, files) = rig.render(&Command::RemoveDc.job(), 2..10)?;
    assert_eq!(
        doc.tracks[0]
            .clips
            .iter()
            .map(|c| (c.start, c.frames))
            .collect::<Vec<_>>(),
        [(0, 2), (2, 8), (10, 2)]
    );
    let (channels, samples) = read(&files[0]);
    assert_eq!(channels, 2);
    assert_eq!(samples, [0.125, -0.125, -0.125, 0.125].repeat(4));
    assert_eq!(file_sha256(&source)?, hash);
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 0, 12)]]);
    wav(&rig.dir.path().join("mono.wav"), 1, 12, |n, _| {
        if n == 3 { 0.75 } else { 0. }
    });
    let (_, files) = rig.render(&Command::Reverse.job(), 2..10)?;
    assert_eq!(read(&files[0]).1, [0., 0., 0., 0., 0., 0., 0.75, 0.]);
    let (_, files) = rig.render(&Command::RemoveDc.job(), 4..10)?;
    assert_eq!(read(&files[0]).1, vec![0.; 6]);
    Ok(())
}
#[test]
fn duplication_and_inversion_ignore_live_mixer_processing() -> Result<()> {
    use brotools_engine::audiosuite::Command;
    let mut rig = Rig::new(vec![vec![
        clip("wide.wav", 0, 0, 4),
        clip("wide.wav", 6, 10, 4),
    ]]);
    let track = &mut rig.doc.tracks[0];
    track.gain = 0.25;
    track.inserts.push(invert().insert);
    let (_, source) = read(&rig.dir.path().join("wide.wav"));
    let expected = [&source[0..8], &[0.; 4], &source[20..28]].concat();
    for effect in [Command::Duplicate, Command::Invert] {
        let (doc, files) = rig.render(&effect.job(), 0..10)?;
        let clips = &doc.tracks[0].clips;
        assert_eq!(clips.len(), 1);
        assert_eq!(
            (clips[0].start, clips[0].offset, clips[0].frames),
            (0, 0, 10)
        );
        let (channels, actual) = read(&files[0]);
        assert_eq!((channels, actual.len()), (2, expected.len()));
        for (sample, want) in actual.iter().zip(&expected) {
            if effect == Command::Duplicate {
                assert_eq!(sample, want);
            } else {
                assert_eq!(sample + want, 0.);
            }
        }
    }
    Ok(())
}
#[test]
fn calibrated_gain_and_normalization_preserve_linked_balance_and_silence() -> Result<()> {
    use brotools_engine::audiosuite::{Command, Levels};
    let mut rig = Rig::new(vec![
        vec![clip("wide.wav", 0, 0, 8)],
        vec![clip("mono.wav", 0, 0, 8)],
    ]);
    wav(&rig.dir.path().join("wide.wav"), 2, 8, |n, ch| {
        if n % 2 == 0 {
            [0.5, -0.25][ch as usize]
        } else {
            0.
        }
    });
    wav(&rig.dir.path().join("mono.wav"), 1, 8, |_, _| 0.125);
    let levels = Levels::measure(
        &rig.doc,
        &rig.project(),
        &mut rig.pool,
        &first(0..8),
        &Progress::default(),
    )?;
    assert_eq!(levels.peak, 0.5);
    assert!((levels.rms() - (0.3125f64 / 4.).sqrt()).abs() < 1e-6);
    let near = |x: f32, y: f32| assert!((x - y).abs() < 1e-5, "{x} vs {y}");
    let factor = 10f32.powf(-6. / 20.);
    for (rms, linked) in [(false, true), (false, false), (true, true), (true, false)] {
        let (_, files) = rig.render(
            &Command::Normalize {
                tenths: -60,
                rms,
                linked,
            }
            .job(),
            0..8,
        )?;
        let wide = read(&files[0]).1;
        let mono = read(&files[1]).1;
        let scale = if rms {
            factor / ((0.3125f32 * 4. + 0.125f32.powi(2) * 8.) / 24.).sqrt()
        } else {
            factor / 0.5
        };
        let own = if rms { factor * 2f32.sqrt() } else { factor };
        near(wide[0], if linked { scale * 0.5 } else { own });
        near(wide[1], if linked { -scale * 0.25 } else { -own });
        near(mono[0], if linked { scale * 0.125 } else { factor });
        assert_eq!(wide[2], 0.);
    }
    let (_, files) = rig.render(&Command::Gain { tenths: -60 }.job(), 0..8)?;
    near(read(&files[0]).1[0], factor * 0.5);
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 0, 8)]]);
    wav(&rig.dir.path().join("mono.wav"), 1, 8, |_, _| 0.);
    let (_, files) = rig.render(
        &Command::Normalize {
            tenths: 0,
            rms: true,
            linked: true,
        }
        .job(),
        0..8,
    )?;
    assert_eq!(read(&files[0]).1, [0.; 8]);
    Ok(())
}
#[test]
fn normalization_measures_both_clips_and_the_gap_as_one_channel() -> Result<()> {
    use brotools_engine::audiosuite::Command;
    let mut rig = Rig::new(vec![vec![
        clip("mono.wav", 0, 0, 2),
        clip("mono.wav", 6, 2, 2),
    ]]);
    wav(&rig.dir.path().join("mono.wav"), 1, 4, |n, _| {
        if n < 2 { 0.125 } else { 0.5 }
    });
    let (_, files) = rig.render(
        &Command::Normalize {
            tenths: 0,
            rms: false,
            linked: false,
        }
        .job(),
        0..8,
    )?;
    assert_eq!(read(&files[0]).1, [0.25, 0.25, 0., 0., 0., 0., 1., 1.]);
    Ok(())
}
#[test]
fn printed_effects_are_heard_once_and_markers_follow_the_samples() -> Result<()> {
    use brotools_engine::{ClipEffects, audiosuite::Command};
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 100, 600)]]);
    let mut fx = ClipEffects::default();
    fx.controls.insert("trim".into(), 6.);
    let props = &mut rig.doc.tracks[0].clips[0].props;
    props.effects = Some(Box::new(fx));
    props.events = BTreeSet::from([102, 190, 300]);
    props.sync = Some(130);
    let reference = rig.play(&rig.doc.clone());
    for job in [
        unity(),
        Command::Duplicate.job(),
        Command::Gain { tenths: 0 }.job(),
        Command::Reverse.job(),
    ] {
        let reverse = job.pass == Pass::Offline(Command::Reverse);
        let (doc, files) = rig.render(&job, 0..600)?;
        let after = &doc.tracks[0].clips[0];
        assert!(after.props.effects.is_none());
        assert_eq!(after.props.sync, Some(if reverse { 569 } else { 30 }));
        assert_eq!(
            after.props.events,
            if reverse {
                [597, 509, 399].into()
            } else {
                [2, 90, 200].into()
            }
        );
        let played = rig.play(&doc);
        for n in 0..600 {
            let expected = reference[if reverse { 599 - n } else { n }][0];
            assert!((played[n][0] - expected).abs() < 1e-5);
        }
        assert!(
            (read(&files[0]).1[if reverse { 579 } else { 20 }] - tone(120) * 10f32.powf(0.3)).abs()
                < 1e-5
        );
    }
    Ok(())
}
fn first(range: Range<u64>) -> Target {
    Target {
        tracks: BTreeSet::from([0]),
        range,
        clip: None,
    }
}
fn job(plugin: &str, set: &[(&str, f32)]) -> AudioSuite {
    let mut job = AudioSuite::new(plugin);
    let set = set.iter().map(|(id, v)| ((*id).to_owned(), *v));
    job.insert.params = set.collect();
    job
}
fn invert() -> AudioSuite {
    let mut job = AudioSuite::new("trim");
    let spec = brotools_engine::plugins::spec("trim").unwrap();
    let p = spec.params.iter().find(|p| p.name.contains("nvert"));
    let p = p.or_else(|| spec.params.iter().find(|p| p.id.contains("inv")));
    job.insert.set(p.expect("a polarity switch"), 1.);
    job
}
fn spans(track: &Track) -> Vec<(u64, u64, u64)> {
    let span = |c: &Clip| (c.start, c.offset, c.frames);
    track.clips.iter().map(span).collect()
}
fn near(a: &[f32], b: impl Iterator<Item = f32>) {
    for (n, (a, b)) in a.iter().zip(b).enumerate() {
        assert!((a - b).abs() < 1e-5, "{n}: {a} {b}");
    }
}

#[test]
fn a_part_of_a_clip_is_printed_and_the_source_stays() {
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 1_000, 0, 4_800)]]);
    rig.doc.tracks[0].clips[0].gain = 0.5;
    rig.doc.tracks[0].clips[0].muted = true;
    let source = rig.dir.path().join("mono.wav");
    let before = file_sha256(&source).unwrap();
    let mut job = invert();
    job.handles = Handles::Frames(100);
    let (doc, files) = rig.render(&job, 2_000..3_000).unwrap();
    assert_eq!(file_sha256(&source).unwrap(), before);
    assert_eq!(rig.names(), ["mono-BroTrim_01.wav", "mono.wav", "wide.wav"]);
    let track = &doc.tracks[0];
    assert_eq!(
        spans(track),
        [
            (1_000, 0, 1_000),
            (2_000, 100, 1_000),
            (3_000, 2_000, 2_800)
        ]
    );
    // Its gain is kept and not printed, and it can be heard again.
    let new = &track.clips[1];
    assert_eq!((new.gain, new.muted), (0.5, false));
    assert!(track.clips[0].muted && track.clips[2].muted);
    let (channels, sound) = read(&files[0]);
    assert_eq!((channels, sound.len()), (1, 1_200));
    near(&sound, (900..2_100).map(|n| -tone(n)));
    // The next one takes the next name.
    let (_, files) = rig.render(&job, 2_000..3_000).unwrap();
    assert!(files[0].ends_with("mono-BroTrim_02.wav"));
}
#[test]
fn handles_stop_at_the_ends_of_the_recording() {
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 1_000, 3_000)]]);
    let mut job = invert();
    job.handles = Handles::Frames(5_000);
    let (doc, files) = rig.render(&job, 0..3_000).unwrap();
    assert_eq!(spans(&doc.tracks[0]), [(0, 1_000, 3_000)]);
    assert_eq!(read(&files[0]).1.len(), 4_800);
    job.handles = Handles::WholeFile;
    let (doc, files) = rig.render(&job, 500..600).unwrap();
    assert_eq!(doc.tracks[0].clips[1].offset, 1_500);
    near(&read(&files[0]).1, (0..4_800).map(|n| -tone(n)));
}
#[test]
fn fades_sound_the_same_on_the_new_clip() {
    let fades = Fades {
        in_shape: Default::default(),
        out_shape: Default::default(),
        first: 200,
        end: 4_200,
        fade_in: 1_000,
        fade_out: 1_500,
    };
    let mut whole = clip("mono.wav", 0, 200, 4_000);
    whole.fades = Some(fades);
    let mut rig = Rig::new(vec![vec![whole]]);
    let before = rig.play(&rig.doc.clone());
    // Within a ramp, across both, and where nothing fades.
    for range in [300..600, 500..3_500, 1_500..2_000, 0..4_000] {
        let (doc, _) = rig.render(&invert(), range.clone()).unwrap();
        let after = rig.play(&doc);
        for (n, (a, b)) in after.iter().zip(&before).enumerate() {
            let sign = if range.contains(&(n as u64)) { -1. } else { 1. };
            assert!((a[0] - sign * b[0]).abs() < 1e-5, "{range:?} at {n}");
        }
    }
}
#[test]
fn a_continuous_file_holds_gain_and_blank_time() {
    let mut second = clip("mono.wav", 3_000, 100, 1_000);
    second.gain = 0.5;
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 500, 1_000), second]]);
    for pass in [Pass::ClipByClip, Pass::Selection] {
        let mut job = invert();
        (job.files, job.pass) = (Files::Continuous, pass);
        job.handles = Handles::Frames(200);
        let (doc, files) = rig.render(&job, 0..4_000).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(spans(&doc.tracks[0]), [(0, 200, 4_000)]);
        assert_eq!(doc.tracks[0].clips[0].gain, 1.);
        let sound = read(&files[0]).1;
        assert_eq!(sound.len(), 4_400);
        near(&sound[..1_200], (300..1_500).map(|n| -tone(n)));
        assert!(sound[1_200..3_200].iter().all(|x| *x == 0.));
        near(&sound[3_200..], (100..1_300).map(|n| -0.5 * tone(n)));
    }
}
#[test]
fn one_pass_over_the_selection_prints_a_file_per_clip() {
    let mut rig = Rig::new(vec![vec![
        clip("mono.wav", 0, 0, 1_000),
        clip("mono.wav", 1_000, 2_000, 1_000),
    ]]);
    rig.doc.tracks[0].clips[1].gain = 0.5;
    let mut job = invert();
    job.pass = Pass::Selection;
    job.handles = Handles::WholeFile;
    let (doc, files) = rig.render(&job, 0..2_000).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(spans(&doc.tracks[0]), [(0, 0, 1_000), (1_000, 0, 1_000)]);
    assert_eq!(doc.tracks[0].clips[1].gain, 1.);
    near(&read(&files[1]).1, (2_000..3_000).map(|n| -0.5 * tone(n)));
}
#[test]
fn echoes_run_into_blank_time_and_backwards_in_reverse() {
    // The delay is far shorter than the blank time around the clip.
    let mut rig = Rig::new(vec![vec![
        clip("mono.wav", 30_000, 0, 500),
        clip("mono.wav", 90_000, 0, 500),
    ]]);
    let mut job = job("moddelay", &[]);
    let (doc, _) = rig.render(&job, 0..120_000).unwrap();
    let first = &doc.tracks[0].clips[0];
    assert_eq!(first.start, 30_000);
    assert!(first.frames > 500 && first.start + first.frames <= 90_000);
    let forward = rig.play(&doc);
    assert!(forward[30_500..90_000].iter().any(|x| x[0].abs() > 1e-4));
    job.reverse = true;
    let (doc, _) = rig.render(&job, 0..120_000).unwrap();
    let first = &doc.tracks[0].clips[0];
    assert_eq!(first.start + first.frames, 30_500);
    assert!(first.start < 30_000);
    let back = rig.play(&doc);
    assert!(back[..30_000].iter().any(|x| x[0].abs() > 1e-4));
    // Without blank time in the selection the clip keeps its length.
    let (doc, _) = rig.render(&job, 30_000..30_500).unwrap();
    assert_eq!(spans(&doc.tracks[0])[0], (30_000, 0, 500));
}
#[test]
fn only_echoes_can_be_reversed() {
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 0, 500)]]);
    let mut job = invert();
    job.reverse = true;
    assert!(rig.render(&job, 0..500).is_err());
}
#[test]
fn stereo_stays_stereo_and_pairs_stay_pairs() {
    let mut rig = Rig::new(vec![
        vec![clip("wide.wav", 0, 0, 1_000)],
        vec![clip("wide.wav", 0, 0, 1_000)],
        vec![clip("wide.wav", 0, 0, 1_000)],
    ]);
    for (n, side) in [(1, 1), (2, 2)] {
        rig.doc.tracks[n].take = Some(Take {
            group: 1,
            lane: 0,
            side,
        });
    }
    for multi in [true, false] {
        let mut job = invert();
        job.multi = multi;
        let (_, files) = rig.render(&job, 0..1_000).unwrap();
        let read: Vec<_> = files.iter().map(|f| read(f)).collect();
        assert_eq!(read.iter().map(|r| r.0).collect::<Vec<_>>(), [2, 1, 1]);
        let left = |n: usize| -tone(n);
        let right = |n: usize| 0.5 * tone(n);
        near(&read[0].1, (0..1_000).flat_map(|n| [left(n), right(n)]));
        near(&read[1].1, (0..1_000).map(left));
        near(&read[2].1, (0..1_000).map(right));
    }
}
#[test]
fn what_needs_notes_beats_or_a_sound_file_is_refused() {
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 0, 2_000)]]);
    let before = rig.names();
    let mut refused = 0;
    for s in brotools_engine::plugins::CATALOG {
        if !brotools_engine::audiosuite::suits(s) {
            let error = rig.render(&AudioSuite::new(s.id), 0..2_000).unwrap_err();
            assert!(error.to_string().contains("AudioSuite"), "{}", s.id);
            refused += 1;
        }
    }
    assert!(refused > 0);
    assert_eq!(rig.names(), before);
}
#[test]
fn latency_is_taken_out() {
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 0, 2_000)]]);
    let spec = brotools_engine::plugins::CATALOG;
    let ahead = spec
        .iter()
        .find(|s| s.params.iter().any(|p| p.id == "look_ahead"));
    let ahead = ahead.expect("a plug-in that looks ahead");
    let mut late = AudioSuite::new(ahead.id);
    let p = ahead.params.iter().find(|p| p.id == "look_ahead").unwrap();
    late.insert.set(p, 1.);
    let mut now = late.clone();
    now.insert.set(p, 0.);
    let (_, a) = rig.render(&late, 0..2_000).unwrap();
    let (_, b) = rig.render(&now, 0..2_000).unwrap();
    let (a, b) = (read(&a[0]).1, read(&b[0]).1);
    assert_eq!(a.len(), 2_000);
    // The best match of both lies at no shift at all.
    let apart = |shift: usize| -> f32 {
        let pairs = a[500 + shift..1_500 + shift].iter().zip(&b[500..1_500]);
        pairs.map(|(a, b)| (a - b).abs()).sum()
    };
    assert!((1..60).all(|s| apart(s) > apart(0)));
}
#[test]
fn a_key_opens_the_gate() {
    let mut rig = Rig::new(vec![
        vec![clip("mono.wav", 0, 0, 4_800)],
        vec![clip("wide.wav", 2_400, 0, 2_400)],
    ]);
    let mut job = AudioSuite::new("gate");
    job.insert.key = Some("Audio 2".into());
    let (project, progress) = (rig.project(), Progress::default());
    let run = |job: &AudioSuite, rig: &mut Rig| {
        job.render(
            &rig.doc,
            &project,
            &mut rig.pool,
            &first(0..4_800),
            &progress,
        )
    };
    let (_, files) = run(&job, &mut rig).unwrap();
    let sound = read(&files[0]).1;
    let loud = |part: &[f32]| part.iter().fold(0f32, |m, x| m.max(x.abs()));
    assert!(loud(&sound[1_500..2_300]) < loud(&sound[3_500..4_700]) * 0.5);
    job.insert.key = Some("Nobody".into());
    let error = run(&job, &mut rig).unwrap_err().to_string();
    assert!(error.contains("Nobody"), "{error}");
}
#[test]
fn refused_and_cancelled_renders_leave_nothing_behind() {
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 0, 4_800)]]);
    let before = rig.names();
    assert!(rig.render(&invert(), 10_000..20_000).is_err());
    assert!(rig.render(&invert(), 5..5).is_err());
    assert!(rig.render(&AudioSuite::new("nothing"), 0..100).is_err());
    let (project, progress) = (rig.project(), Progress::default());
    progress.cancel();
    let mut run = |project: &Path, progress: &Progress| {
        let pool = &mut rig.pool;
        invert().render(&rig.doc, project, pool, &first(0..100), progress)
    };
    assert!(run(&project, &progress).is_err());
    let error = run(Path::new(""), &Progress::default()).unwrap_err();
    assert!(error.to_string().contains("Save"));
    assert_eq!(rig.names(), before);

    // The second rebase runs after both prints have reached disk.
    // An unrepresentable group origin must leave neither print nor folder.
    let mut later = clip("mono.wav", 100, 100, 100);
    later.props.ungrouped.push(brotools_engine::ClipGroup {
        id: 1,
        start: i64::MIN,
        frames: 100,
        cut_from: None,
        name: String::new(),
        pass: None,
    });
    rig.doc.tracks[0].clips = vec![clip("mono.wav", 0, 0, 100), later];
    let error = invert()
        .render_set(
            &rig.doc,
            &project,
            &mut rig.pool,
            &first(0..200),
            &Progress::default(),
        )
        .unwrap_err();
    assert_eq!(error.to_string(), "clip group exceeds the timeline");
    assert_eq!(rig.names(), before);
}
#[test]
fn a_preview_sounds_like_the_print() {
    let mut rig = Rig::new(vec![vec![
        clip("mono.wav", 1_000, 0, 1_000),
        clip("mono.wav", 2_000, 3_000, 1_000),
    ]]);
    rig.doc.tracks[0].clips[0].gain = 0.5;
    let project = rig.project();
    let folder = tempfile::tempdir().unwrap();
    let preview = |job: &AudioSuite, rig: &mut Rig| {
        job.preview(
            &rig.doc,
            &project,
            &mut rig.pool,
            &first(1_000..3_000),
            folder.path(),
            &Progress::default(),
        )
        .unwrap()
    };
    let mut job = invert();
    let doc = preview(&job, &mut rig);
    let sound: Vec<_> = rig.play(&doc).iter().map(|x| x[0]).collect();
    // Clip by clip, only the first clip is heard.
    assert_eq!(sound.len(), 1_000);
    near(&sound, (0..1_000).map(|n| -0.5 * tone(n)));
    job.pass = Pass::Selection;
    let doc = preview(&job, &mut rig);
    let sound: Vec<_> = rig.play(&doc).iter().map(|x| x[0]).collect();
    assert_eq!(sound.len(), 2_000);
    near(&sound[1_000..], (3_000..4_000).map(|n| -tone(n)));
    assert_eq!(rig.names(), ["mono.wav", "wide.wav"]);
}

#[test]
fn a_chosen_clip_leaves_its_neighbour_alone() {
    let mut rig = Rig::new(vec![vec![
        clip("mono.wav", 0, 0, 1_000),
        clip("mono.wav", 800, 2_000, 1_000),
    ]]);
    let (project, progress) = (rig.project(), Progress::default());
    let target = Target {
        clip: Some(1),
        ..first(800..1_800)
    };
    let (doc, files) = invert()
        .render(&rig.doc, &project, &mut rig.pool, &target, &progress)
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(doc.tracks[0].clips[0], rig.doc.tracks[0].clips[0]);
    assert_eq!(spans(&doc.tracks[0])[1], (800, 0, 1_000));
}

/// Every way of making files.
const MODES: [(Files, Pass); 4] = [
    (Files::Individual, Pass::ClipByClip),
    (Files::Individual, Pass::Selection),
    (Files::Continuous, Pass::ClipByClip),
    (Files::Continuous, Pass::Selection),
];
/// Nothing but unity gain.
fn unity() -> AudioSuite {
    AudioSuite::new("trim")
}
/// A plug-in that changes nothing has to leave the sound as it was.
fn unchanged(rig: &mut Rig, range: Range<u64>, modes: &[(Files, Pass)], what: &str) {
    let doc = rig.doc.clone();
    let before = rig.play(&doc);
    for &(files, pass) in modes {
        let mut job = unity();
        (job.files, job.pass) = (files, pass);
        for handles in [Handles::Frames(0), Handles::Frames(300)] {
            job.handles = handles;
            let (doc, _) = rig.render(&job, range.clone()).unwrap();
            let after = rig.play(&doc);
            let end = before.len().min(after.len());
            for n in 0..end {
                for side in 0..2 {
                    let (a, b) = (before[n][side], after[n][side]);
                    assert!(
                        (a - b).abs() < 1e-5,
                        "{what} {files:?} {pass:?} {n}: {a} {b}"
                    );
                }
            }
        }
    }
}
fn point(frame: u64, gain: f32, step: bool) -> GainPoint {
    GainPoint { frame, gain, step }
}
#[test]
fn overlapping_clips_keep_all_of_their_sound() {
    let (a, b) = (
        clip("mono.wav", 0, 0, 1_000),
        clip("mono.wav", 600, 2_000, 1_000),
    );
    let mut rig = Rig::new(vec![vec![a.clone(), b.clone()]]);
    unchanged(&mut rig, 0..1_600, &MODES, "a sum");
    // One of them completely inside the other, and wide.
    let small = clip("wide.wav", 300, 1_000, 200);
    let mut rig = Rig::new(vec![vec![a.clone(), small]]);
    unchanged(&mut rig, 0..1_000, &MODES, "inside");
    let (mut a, mut b) = (a, b);
    let fades = |first, end, fade_in, fade_out| {
        Some(Fades {
            in_shape: Default::default(),
            out_shape: Default::default(),
            first,
            end,
            fade_in,
            fade_out,
        })
    };
    a.fades = fades(0, 1_000, 0, 400);
    b.fades = fades(2_000, 3_000, 400, 0);
    let mut rig = Rig::new(vec![vec![a, b]]);
    unchanged(&mut rig, 0..1_600, &MODES, "a crossfade");
}
#[test]
fn a_hidden_layer_stays_hidden() {
    let mut over = clip("mono.wav", 300, 2_000, 400);
    over.props.layer = 1;
    let under = clip("mono.wav", 0, 0, 1_000);
    let mut rig = Rig::new(vec![vec![under.clone(), over.clone()]]);
    unchanged(&mut rig, 0..1_000, &MODES, "a hole");
    // Nothing is left of the lower one.
    over.start = 0;
    over.frames = 1_000;
    let mut rig = Rig::new(vec![vec![under, over]]);
    unchanged(&mut rig, 0..1_000, &MODES, "all of it");
}
#[test]
fn gain_lines_are_heard_once() {
    let mut one = clip("mono.wav", 500, 700, 2_000);
    one.gain = 0.8;
    one.props.line = [
        point(200, 0.5, false),
        point(1_200, 1., false),
        point(1_800, 0.25, true),
        point(2_400, 0.75, false),
    ]
    .into();
    let mut rig = Rig::new(vec![vec![one]]);
    for range in [500..2_500, 900..1_700] {
        unchanged(&mut rig, range, &MODES, "a line");
    }
    // On its own the clip keeps the line, and the file has full level.
    let (doc, files) = rig.render(&unity(), 500..2_500).unwrap();
    assert!(!doc.tracks[0].clips[0].props.line.is_empty());
    near(&read(&files[0]).1, (700..2_700).map(tone));
    // Echoes go on behind a line that ends in silence.
    rig.doc.tracks[0].clips[0].props.line = [point(700, 1., false), point(2_700, 0., false)].into();
    let mut echo = AudioSuite::new("verb");
    echo.handles = Handles::Frames(0);
    let (doc, _) = rig.render(&echo, 500..40_000).unwrap();
    let sound = rig.play(&doc);
    assert!(sound[3_000..].iter().any(|x| x[0].abs() > 1e-4));
}
#[test]
fn a_preview_has_the_gain_of_the_print() {
    let mut one = clip("mono.wav", 1_000, 500, 1_000);
    one.gain = 0.5;
    one.props.line = [point(0, 1., false), point(1_500, 0.2, false)].into();
    let mut rig = Rig::new(vec![vec![one]]);
    let project = rig.project();
    // Loud enough for a compressor, whose input must not have the gain yet.
    for plugin in ["trim", "comp"] {
        let Some(_) = brotools_engine::plugins::spec(plugin) else {
            continue;
        };
        let job = AudioSuite::new(plugin);
        let (doc, _) = rig.render(&job, 1_000..2_000).unwrap();
        let print = rig.play(&doc);
        let heard = job
            .preview(
                &rig.doc,
                &project,
                &mut rig.pool,
                &first(1_000..2_000),
                Path::new(""),
                &Progress::default(),
            )
            .unwrap();
        let heard = rig.play(&heard);
        for n in 0..500 {
            let (a, b) = (heard[n][0], print[1_000 + n][0]);
            assert!((a - b).abs() < 1e-4, "{plugin} {n}: {a} {b}");
        }
    }
}
#[test]
fn locked_clips_are_refused_before_any_file() {
    let mut rig = Rig::new(vec![vec![clip("mono.wav", 0, 0, 2_000)]]);
    rig.doc.tracks[0].clips[0].props.lock.edit = true;
    let before = rig.names();
    let error = rig.render(&unity(), 500..1_000).unwrap_err();
    assert!(error.is::<Locked>(), "{error}");
    assert_eq!(rig.names(), before);
    // With leave it goes, and the rest stays locked.
    let project = rig.project();
    let mut doc = rig.doc.clone();
    doc.allow_locked(|doc| {
        let (pool, told) = (&mut rig.pool, Progress::default());
        *doc = unity()
            .render(doc, &project, pool, &first(500..1_000), &told)?
            .0;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        spans(&doc.tracks[0]),
        [(0, 0, 500), (500, 0, 500), (1_000, 1_000, 1_000)]
    );
    assert!(doc.tracks[0].clips.iter().all(|c| c.props.lock.edit));
    // Outside of the range a lock is in nobody's way.
    let mut rig = Rig::new(vec![vec![
        clip("mono.wav", 0, 0, 1_000),
        clip("mono.wav", 1_000, 0, 1_000),
    ]]);
    rig.doc.tracks[0].clips[1].props.lock.edit = true;
    rig.render(&unity(), 0..1_000).unwrap();
}
#[test]
fn sync_points_and_groups_stay_in_their_place() {
    let mut rig = Rig::new(vec![
        vec![clip("mono.wav", 1_000, 2_000, 1_000)],
        vec![clip("wide.wav", 1_200, 700, 500)],
    ]);
    rig.doc.tracks[0].clips[0].props.sync = Some(2_100);
    rig.doc
        .group_clips(&BTreeSet::from([0, 1]), 1_000..2_000, None)
        .unwrap();
    let whole = rig.doc.tracks[0].clips[0].span();
    for (files, pass) in MODES {
        for handles in [Handles::Frames(0), Handles::Frames(150)] {
            let mut job = unity();
            (job.files, job.pass, job.handles) = (files, pass, handles);
            let (doc, _) = rig.render(&job, whole.clone()).unwrap();
            let clips = [&doc.tracks[0].clips[0], &doc.tracks[1].clips[0]];
            assert_eq!(clips[0].sync_point(), Some(1_100), "{files:?} {pass:?}");
            let both = doc.whole_clips(&Clips::from([(0, 0)])).unwrap();
            assert_eq!(both, Clips::from([(0, 0), (1, 0)]), "{files:?} {pass:?}");
            assert_eq!(clips[0].span(), whole);
        }
    }
    // Half of a group is no longer in one with the other half.
    let (doc, _) = rig.render(&unity(), 1_000..1_400).unwrap();
    let left = doc.whole_clips(&Clips::from([(0, 0)])).unwrap();
    for (t, c) in left {
        assert!(doc.tracks[t].clips[c].start < 1_400);
    }
}
#[test]
fn frozen_tracks_are_refused_before_any_file() {
    let pair = || clip("mono.wav", 0, 0, 2_000);
    // The second track is the other side of the first, or on its own.
    for linked in [false, true] {
        let mut rig = Rig::new(vec![vec![pair()], vec![pair()]]);
        if linked {
            for (side, track) in rig.doc.tracks.iter_mut().enumerate() {
                track.take = Some(Take {
                    group: 1,
                    lane: 0,
                    side: side as u8 + 1,
                });
            }
        }
        rig.doc.tracks[1].frozen = Some(Box::new(Frozen {
            more: vec![],
            made: 1,
            lead: 0,
            shift: 0,
            inserts: 0,
            clips: vec![],
        }));
        let before = rig.names();
        let (project, told) = (rig.project(), Progress::default());
        let target = Target {
            tracks: BTreeSet::from([usize::from(!linked)]),
            // No cut that would refuse on its own.
            ..first(0..2_000)
        };
        let error = AudioSuite::may_render(&rig.doc, &target).unwrap_err();
        assert!(error.to_string().contains("frozen"), "{linked} {error}");
        let made = unity().render(&rig.doc, &project, &mut rig.pool, &target, &told);
        let error = made.unwrap_err().to_string();
        assert!(error.contains("frozen"), "{linked} {error}");
        assert_eq!(rig.names(), before);
    }
}
#[test]
fn one_long_clip_stays_in_the_group_of_its_parts() {
    let mut rig = Rig::new(vec![
        vec![
            clip("mono.wav", 1_000, 2_000, 400),
            clip("mono.wav", 1_600, 100, 400),
        ],
        vec![clip("wide.wav", 1_000, 700, 1_000)],
    ]);
    // One around the first of them only, which goes, inside one around all.
    for (tracks, end) in [(vec![0], 1_400), (vec![0, 1], 2_000)] {
        rig.doc
            .group_clips(&tracks.into_iter().collect(), 1_000..end, None)
            .unwrap();
    }
    // A group over several tracks holds one for each of them as well.
    assert_eq!(rig.doc.tracks[0].clips[0].props.groups.len(), 3);
    for pass in [Pass::ClipByClip, Pass::Selection] {
        for handles in [Handles::Frames(0), Handles::Frames(150)] {
            let mut job = unity();
            (job.files, job.pass, job.handles) = (Files::Continuous, pass, handles);
            let (doc, _) = rig.render(&job, 1_000..2_000).unwrap();
            assert_eq!(doc.tracks[0].clips.len(), 1);
            let both = doc.whole_clips(&Clips::from([(1, 0)])).unwrap();
            assert_eq!(both, Clips::from([(0, 0), (1, 0)]), "{pass:?}");
            assert_eq!(doc.tracks[0].clips[0].props.groups.len(), 2);
            assert_eq!(doc.tracks[0].clips[0].span(), 1_000..2_000);
        }
    }
}
#[test]
fn a_preview_is_as_loud_as_the_print_however_loud_that_is() {
    let line = |gain| -> std::sync::Arc<[GainPoint]> {
        [point(0, gain, false), point(1_000, gain / 2., false)].into()
    };
    let mut job = AudioSuite::new("comp");
    job.handles = Handles::Frames(0);
    // Both sides alike, and then each with a gain of its own.
    for (left, right) in [((1., 8.), (1., 8.)), ((5., 8.), (0.5, 1.))] {
        let side = |(gain, high)| {
            let mut one = clip("mono.wav", 0, 0, 1_000);
            (one.gain, one.props.line) = (gain, line(high));
            vec![one]
        };
        let mut rig = Rig::new(vec![side(left), side(right)]);
        for (n, track) in rig.doc.tracks.iter_mut().enumerate() {
            track.balance = if n == 0 { -1. } else { 1. };
            track.take = Some(Take {
                group: 1,
                lane: 0,
                side: n as u8 + 1,
            });
        }
        let project = rig.project();
        for multi in [false, true] {
            job.multi = multi;
            let (doc, _) = rig.render(&job, 0..1_000).unwrap();
            let print = rig.play(&doc);
            let (pool, told) = (&mut rig.pool, Progress::default());
            let (all, at) = (first(0..1_000), Path::new(""));
            let heard = job
                .preview(&rig.doc, &project, pool, &all, at, &told)
                .unwrap();
            // The meters show what is heard.
            let mut player = heard.metered(&project, &mut rig.pool).unwrap();
            let mut out = vec![[0.; 2]; 1_000];
            player.play();
            player.render(&mut out);
            let peaks: Vec<_> = AudioSuite::outputs(&heard)
                .map(|n| player.mixer().take_peaks(n)[1])
                .collect();
            for side in 0..2 {
                let shown = peaks.iter().map(|p| p[side]).fold(0., f32::max);
                let loudest = out.iter().map(|f| f[side].abs()).fold(0., f32::max);
                assert!((shown - loudest).abs() < 1e-3, "{shown} {loudest}");
            }
            let heard = rig.play(&heard);
            let sides = if multi { 0..2 } else { 0..1 };
            for n in 0..1_000 {
                for side in sides.clone() {
                    let (a, b) = (heard[n][side], print[n][side]);
                    assert!((a - b).abs() < 1e-3, "{multi} {side} {n}: {a} {b}");
                }
            }
        }
    }
}
#[test]
fn a_chosen_channel_is_all_there_is_in_the_print() {
    let mut one = clip("wide.wav", 0, 0, 1_000);
    one.props.channel = Some(1);
    let mut rig = Rig::new(vec![vec![one]]);
    unchanged(&mut rig, 0..1_000, &MODES, "a channel");
}
#[test]
fn a_preview_takes_in_the_first_clip_alone() {
    let mut rig = Rig::new(vec![vec![
        clip("mono.wav", 0, 0, 1_000),
        clip("mono.wav", 400, 2_000, 1_000),
    ]]);
    let (project, folder) = (rig.project(), tempfile::tempdir().unwrap());
    for reverse in [false, true] {
        let mut job = if reverse {
            AudioSuite::new("verb")
        } else {
            unity()
        };
        job.reverse = reverse;
        let mut doc = job
            .preview(
                &rig.doc,
                &project,
                &mut rig.pool,
                &first(0..1_400),
                folder.path(),
                &Progress::default(),
            )
            .unwrap();
        if reverse {
            // The sound as it was waits behind the print.
            assert_eq!(doc.tracks.len(), 3);
            assert_eq!((doc.tracks[0].gain, doc.tracks[1].gain), (1., 0.));
            (doc.tracks[0].gain, doc.tracks[1].gain) = (0., 1.);
        }
        let sound = rig.play(&doc);
        assert_eq!(doc.tracks[0].clips.len(), 1);
        near(
            &sound.iter().map(|x| x[0]).collect::<Vec<_>>()[..1_000],
            (0..1_000).map(tone),
        );
    }
}
