//! Freezing, committing and bouncing tracks through the public session API.
use brotools_engine::{
    AutomationMode, Bounce, Cancelled, Commit, CommitSource, DelayProps, Depth, Duplicate,
    FadeShape, Format, GainPoint, Group, History, MediaPool, Moves, NewFile, Pan, Reserved, Result,
    Send, Session, Take, Track, Watch,
    midi::{Event, MidiTrack},
    plugins::{Insert, spec},
};
use std::{
    collections::BTreeSet,
    f64::consts::TAU,
    path::{Path, PathBuf},
    sync::Arc,
};

type Frame = [f32; 2];

fn with(plugin: &str, values: &[(&str, f32)]) -> Insert {
    let spec = spec(plugin).unwrap();
    let mut insert = Insert::new(plugin);
    for (id, value) in values {
        let p = spec.params.iter().find(|p| p.id == *id).unwrap();
        insert.set(p, *value);
        assert_eq!(insert.value(p), *value, "{plugin} {id}");
    }
    insert
}
struct Bench {
    dir: tempfile::TempDir,
    project: PathBuf,
    pool: MediaPool,
    doc: Session,
    rate: u32,
}
impl Bench {
    /// Tones of one second, mono or stereo, each on its own track.
    fn new(rate: u32, tracks: &[(&str, u16)]) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let project = dir.path().join("mix.brotools");
        let mut paths = vec![];
        for (n, (name, channels)) in tracks.iter().enumerate() {
            let path = dir.path().join(format!("{name}.wav"));
            let spec = hound::WavSpec {
                channels: *channels,
                sample_rate: rate,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            };
            let mut w = hound::WavWriter::create(&path, spec)?;
            for i in 0..rate {
                for side in 0..*channels {
                    let hz = 220. * (n + 1) as f64 + 110. * f64::from(side);
                    let phase = TAU * hz * f64::from(i) / f64::from(rate);
                    w.write_sample(0.4 * (phase.sin() as f32))?;
                }
            }
            w.finalize()?;
            paths.push(path);
        }
        let doc = Session::stems(&project, &paths)?;
        Ok(Self {
            dir,
            project,
            pool: MediaPool::default(),
            doc,
            rate,
        })
    }
    fn freeze(&mut self, tracks: &[(usize, Option<usize>)]) -> Result<Vec<NewFile>> {
        let watch = Watch::default();
        self.doc.freeze_tracks(
            &self.project,
            &mut self.pool,
            tracks,
            &Reserved::default(),
            &watch,
        )
    }
    fn play(&self, seconds: f64) -> Result<Vec<Frame>> {
        play(
            &self.doc,
            &self.project,
            (seconds * f64::from(self.rate)) as usize,
        )
    }
    /// Freezing changes nothing that can be heard, and unfreezing nothing at all.
    #[track_caller]
    fn stays_the_same(&mut self, tracks: &[(usize, Option<usize>)], seconds: f64) -> Result<()> {
        let before = self.doc.clone();
        let live = self.play(seconds)?;
        assert!(live.iter().flatten().any(|x| x.abs() > 0.01));
        self.freeze(tracks)?;
        alike(&live, &self.play(seconds)?);
        let text = serde_json::to_vec(&self.doc)?;
        assert_eq!(serde_json::from_slice::<Session>(&text)?, self.doc);
        let chosen = tracks.iter().map(|t| t.0).collect();
        let frozen = self.doc.clone();
        assert!(self.doc.unfreeze_tracks(&chosen));
        assert_eq!(self.doc, before);
        self.doc = frozen;
        Ok(())
    }
}
fn play(doc: &Session, project: &Path, frames: usize) -> Result<Vec<Frame>> {
    let mut p = doc.prepare(project)?;
    // Players trail the timeline by their latency.
    let late = p.latency();
    let mut out = vec![[0.; 2]; frames + late];
    p.play();
    out.chunks_mut(500).for_each(|part| p.render(part));
    out.drain(..late);
    Ok(out)
}
#[track_caller]
fn alike(a: &[Frame], b: &[Frame]) {
    assert_eq!(a.len(), b.len());
    let pairs = a.iter().zip(b).enumerate();
    let far = pairs.map(|(n, (a, b))| ((a[0] - b[0]).abs().max((a[1] - b[1]).abs()), n));
    let (most, at) = far.fold((0f32, 0), |x, y| if y.0 > x.0 { y } else { x });
    assert!(most < 1e-6, "{most} apart at {at}");
}
fn notes(rows: &[(u64, u8, u64)]) -> MidiTrack {
    let mut events = vec![Event {
        tick: 0,
        status: 255,
        meta: Some(0x51),
        data: vec![0x07, 0xa1, 0x20],
        was: None,
    }];
    for &(tick, key, length) in rows {
        for (tick, status, velocity) in [(tick, 0x90, 100), (tick + length, 0x80, 0)] {
            events.push(Event {
                tick,
                status,
                meta: None,
                data: vec![key, velocity],
                was: None,
            });
        }
    }
    events.sort_by_key(|e| e.tick);
    events.push(Event {
        tick: events.last().map_or(0, |e| e.tick),
        status: 255,
        meta: Some(47),
        data: vec![],
        was: None,
    });
    MidiTrack {
        events: Arc::new(events),
        ..MidiTrack::empty(480, "Keys")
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
fn line(points: &[(u64, f32)]) -> Arc<[GainPoint]> {
    let point = |&(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    };
    points.iter().map(point).collect()
}
fn plain(tracks: impl IntoIterator<Item = usize>) -> Commit {
    Commit {
        tracks: tracks.into_iter().collect(),
        up_to: None,
        range: None,
        consolidate: false,
        volume: false,
        pan: false,
        sends: true,
        groups: true,
        after_last: false,
        source: CommitSource::Mute,
    }
}

#[test]
fn audio_tracks_freeze_at_every_rate_with_the_mixer_still_live() -> Result<()> {
    for rate in [44_100, 48_000, 96_000] {
        let mut b = Bench::new(rate, &[("Mono", 1), ("Wide", 2)])?;
        for t in &mut b.doc.tracks {
            t.inserts = vec![
                with("eq7", &[("lf_gain", 6.)]),
                Insert::new("limiter"),
                with("moddelay", &[]),
            ];
        }
        let t = &mut b.doc.tracks[0];
        t.gain = 0.5;
        t.gain_points = line(&[(0, 0.2), (u64::from(rate), 1.)]);
        t.pan = Some(Pan {
            left: -0.4,
            right: None,
            center: -3.,
        });
        t.clips[0].start = 1_000;
        t.clips[0].gain = 0.7;
        t.routing.sends = vec![send("Verb", 0.5, false)];
        b.doc.tracks[1].routing.sends = vec![send("Verb", 0.3, true)];
        let mut verb = Track::auxiliary("Verb".into());
        // What moves by itself meets the audio at the same moment as before.
        verb.inserts = vec![Insert::new("comp"), Insert::new("autopan")];
        b.doc.tracks.push(verb);
        b.stays_the_same(&[(0, None), (1, None)], 3.)?;
        // The fader, the pan and the sends are not in the audio.
        let at = |b: &Bench| -> Result<f32> { Ok(b.play(1.)?[24_000][1].abs()) };
        let loud = at(&b)?;
        b.doc.tracks[0].mute = true;
        b.doc.tracks[1].mute = true;
        // One send is ahead of its fader, so it goes on.
        let sent = at(&b)?;
        assert!(sent > 0. && sent != loud);
        b.doc.tracks[1].routing.sends[0].pre_fader = false;
        assert_eq!(at(&b)?, 0.);
    }
    Ok(())
}

#[test]
fn a_frozen_track_keeps_the_inserts_behind_the_chosen_one() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    b.doc.tracks[0].inserts = vec![
        with("eq7", &[("lf_gain", 6.)]),
        Insert::new("limiter"),
        with("trim", &[("gain", -6.)]),
    ];
    b.stays_the_same(&[(0, Some(1))], 1.5)?;
    let t = &b.doc.tracks[0];
    assert!(t.holds_insert(0) && t.holds_insert(1) && !t.holds_insert(2));
    // Live controls stay with their slots.
    let player = b.doc.prepare(&b.project)?;
    let live = &player.controls()[0];
    assert!(live[0].is_none() && live[1].is_none() && live[2].is_some());
    let mut next = b.doc.clone();
    next.tracks[0].inserts[2].bypass = true;
    b.doc.check_frozen(&next)?;
    next.tracks[0].inserts.push(Insert::new("eq1"));
    b.doc.check_frozen(&next)?;
    next.tracks[0].inserts[0].bypass = true;
    assert!(b.doc.check_frozen(&next).is_err());
    assert!(b.freeze(&[(0, None)]).is_err());
    assert!(b.doc.tracks[0].holds_insert(1));
    Ok(())
}

#[test]
fn plug_ins_that_move_freeze_with_their_moves() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 2)])?;
    let ridden = |plugin: &str, id: &str, points: &[(u64, f32)]| {
        let mut insert = Insert::new(plugin);
        insert.moves.insert(id.into(), line(points));
        insert
    };
    let chain = vec![
        ridden("trim", "gain", &[(0, 0.4), (30_000, 0.7), (47_000, 0.6)]),
        ridden("verb", "decay", &[(0, 0.1), (40_000, 0.6)]),
        ridden("trim", "bypass", &[(0, 1.), (20_000, 0.)]),
    ];
    for t in &mut b.doc.tracks {
        t.inserts.clone_from(&chain);
        t.inserts[2].params.insert("gain".into(), -9.);
    }
    let live = b.doc.clone();
    b.stays_the_same(&[(0, None), (1, Some(0))], 5.)?;
    // Frozen audio keeps its moves, whatever becomes of the automation.
    assert!(
        b.doc
            .clear_automation(&[0, 1].into(), 10_000..60_000, Moves::All)?
    );
    assert_eq!(b.doc.tracks[0].inserts, live.tracks[0].inserts);
    assert_eq!(b.doc.tracks[1].inserts[0], live.tracks[1].inserts[0]);
    assert_ne!(b.doc.tracks[1].inserts[1], live.tracks[1].inserts[1]);
    Ok(())
}
/// One whose control has these points, each held until the next.
fn stepped(plugin: &str, id: &str, points: &[(u64, f32)]) -> Insert {
    let mut insert = Insert::new(plugin);
    let points = points.iter();
    let points = points.map(|&(frame, gain)| GainPoint {
        frame,
        gain,
        step: true,
    });
    insert.moves.insert(id.into(), points.collect());
    insert
}
#[test]
fn a_part_that_is_frozen_moves_the_end_for_nobody() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    // Behind the end of the session, but not of what rings on.
    let mute = stepped("trim", "mute", &[(0, 0.), (72_000, 1.)]);
    b.doc.tracks[0].inserts = vec![with("verb", &[]), mute.clone()];
    b.doc.tracks[1].inserts = vec![with("verb", &[]), mute];
    b.stays_the_same(&[(0, Some(0))], 5.)
}
#[test]
fn a_frozen_copy_without_automation_keeps_what_is_in_its_audio() -> Result<()> {
    let ride = |b: &mut Bench| {
        let own = || stepped("trim", "gain", &[(0, 0.4), (20_000, 0.7)]);
        b.doc.tracks[0].inserts = vec![own(), own()];
    };
    let what = Duplicate {
        automation: false,
        ..Default::default()
    };
    for (off, up_to) in [(false, None), (false, Some(0)), (true, None)] {
        let mut b = Bench::new(48_000, &[("A", 1)])?;
        ride(&mut b);
        if off {
            b.doc.set_automation(0, AutomationMode::Off, 0)?;
        }
        b.freeze(&[(0, up_to)])?;
        let new = b.doc.duplicate_tracks(&[0].into(), &what)?;
        let new = *new.first().unwrap();
        b.doc.tracks[if new == 0 { 1 } else { 0 }].mute = true;
        let frozen = b.play(1.)?;
        assert!(b.doc.unfreeze_tracks(&[new].into()));
        alike(&frozen, &b.play(1.)?);
        let kept = b.doc.tracks[new].inserts.iter().filter(|i| i.is_ridden());
        let wanted = match (off, up_to) {
            (true, _) => 0,
            (_, None) => 2,
            _ => 1,
        };
        assert_eq!(kept.count(), wanted);
    }
    Ok(())
}
#[test]
fn a_paste_tells_of_plug_ins_it_leaves_out() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1), ("C", 1)])?;
    let own = || stepped("trim", "gain", &[(0, 0.4), (20_000, 0.7)]);
    b.doc.tracks[0].inserts = vec![own(), own()];
    b.doc.tracks[1].inserts = vec![with("trim", &[]), with("trim", &[])];
    let new = b.doc.copy_automation(0, 0..30_000, Moves::Plugins)?;
    let left = |b: &Bench, i: usize| {
        let own = new.missing(&b.doc.tracks[i]);
        assert!(!own.sends);
        own.plugins
    };
    assert!(!left(&b, 1) && left(&b, 2));
    b.freeze(&[(1, Some(0))])?;
    assert!(left(&b, 1));
    assert!(b.doc.paste_automation(&[(1, &new)], 0..30_000)?);
    let ridden = b.doc.tracks[1].inserts.iter().map(|i| i.is_ridden());
    assert_eq!(ridden.collect::<Vec<_>>(), [false, true]);
    Ok(())
}
#[test]
fn instruments_freeze_with_their_notes_and_tempo() -> Result<()> {
    for plugin in [None, Some("layers")] {
        let mut b = Bench::new(48_000, &[("A", 1)])?;
        b.doc.tracks[0].inserts = vec![with("trim", &[])];
        let mut keys = Track::auxiliary("Keys".into());
        keys.routing.auxiliary = false;
        keys.midi = Some(notes(&[(240, 60, 240), (960, 67, 480)]));
        keys.inserts = plugin.into_iter().map(Insert::new).collect();
        keys.inserts.push(with("moddelay", &[]));
        b.doc.tracks.push(keys);
        if plugin.is_some() {
            // Nothing behind the instrument gets the notes.
            b.doc.tracks[1].inserts.swap(0, 1);
            assert!(b.freeze(&[(1, Some(0))]).is_err());
            b.doc.tracks[1].inserts.swap(0, 1);
        }
        b.stays_the_same(&[(1, Some(0))], 3.)?;
        // The notes can still be seen, and so can the tempo.
        let score = b.doc.prepare(&b.project)?.into_score();
        assert_eq!(score.notes[1].len(), 2);
        let mut next = b.doc.clone();
        assert!(next.set_tempo(0, Some(400_000)).is_err());
        next.unfreeze_tracks(&BTreeSet::from([1]));
        next.set_tempo(0, Some(400_000))?;
    }
    Ok(())
}

#[test]
fn auxiliaries_freeze_what_reaches_them() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 2), ("Key", 1)])?;
    b.doc.grouping.saturation = brotools_engine::saturation::Master {
        enabled: true,
        drive: 90,
        tone: 30,
        ..Default::default()
    };
    b.doc.tracks[0].props.saturation.pre = true;
    let mut verb = Track::auxiliary("Verb".into());
    verb.inserts = vec![Insert::new("limiter"), Insert::new("verb")];
    let mut squash = with("comp", &[("threshold", -40.), ("ratio", 10.)]);
    squash.key = Some("Key".into());
    verb.inserts.push(squash);
    b.doc.tracks.push(verb);
    b.doc.tracks[0].routing.output = Some("Verb".into());
    b.doc.tracks[1].routing.sends = vec![send("Verb", 0.5, false)];
    b.doc.tracks[2].clips[0].start = 20_000;
    b.stays_the_same(&[(3, None)], 5.)?;
    // What feeds it is no longer heard through it.
    b.doc.tracks[0].mute = true;
    let with_a = b.play(1.)?;
    b.doc.tracks[0].mute = false;
    alike(&with_a, &b.play(1.)?);
    // The frozen audio can be put on a track of its own.
    let mut alone = b.doc.clone();
    let watch = Watch::default();
    alone.commit_tracks(
        &b.project,
        &mut b.pool,
        &plain([3]),
        &Reserved::default(),
        &watch,
    )?;
    alone.tracks.retain(|t| t.name == "Verb.cm");
    assert!(alone.tracks[0].props.saturation.bypass);
    let mut only = b.doc.clone();
    only.tracks.iter_mut().take(3).for_each(|t| t.mute = true);
    alike(
        &play(&only, &b.project, 48_000)?,
        &play(&alone, &b.project, 48_000)?,
    );
    // A frozen track that still listens to another keeps doing so.
    b.doc.unfreeze_tracks(&BTreeSet::from([3]));
    b.stays_the_same(&[(3, Some(1))], 3.)
}

#[test]
fn a_frozen_source_feeds_a_frozen_auxiliary() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    b.doc.tracks[0].inserts = vec![Insert::new("limiter")];
    b.doc.tracks[0].routing.output = Some("Bus".into());
    b.doc.tracks[1].routing.output = Some("Bus".into());
    b.doc.tracks.push(Track::auxiliary("Bus".into()));
    b.doc.tracks[2].inserts = vec![with("moddelay", &[])];
    b.stays_the_same(&[(0, None)], 2.)?;
    b.stays_the_same(&[(2, None)], 2.)
}

#[test]
fn frozen_sessions_save_move_and_undo() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    b.doc.tracks[0].inserts = vec![with("moddelay", &[])];
    let before = b.doc.clone();
    assert!(!serde_json::to_string(&before)?.contains("frozen"));
    b.freeze(&[(0, None)])?;
    let mut history = History::default();
    history.record(before.clone());
    let frozen = b.doc.clone();
    assert_eq!(history.steps(&frozen)[0].name, "Freeze · A");
    assert!(history.undo(&mut b.doc) && b.doc == before);
    assert!(history.redo(&mut b.doc) && b.doc == frozen);
    let live = b.play(2.)?;
    b.doc.save_new(&b.project)?;
    assert_eq!(Session::load(&b.project)?, frozen);
    // Collected and rebased sessions bring the frozen audio along.
    let moved = b.dir.path().join("Moved");
    let path = b.doc.collect_media(&b.project, &moved, None)?;
    let other = Session::load(&path)?;
    assert_eq!(std::fs::read_dir(moved.join("Audio"))?.count(), 2);
    alike(&live, &play(&other, &path, live.len())?);
    std::fs::create_dir(b.dir.path().join("Deep"))?;
    let deep = b.dir.path().join("Deep/mix.brotools");
    alike(
        &live,
        &play(&b.doc.rebase(&b.project, &deep)?, &deep, live.len())?,
    );
    b.doc.save_recovery_copy(&b.project, &deep)?;
    alike(&live, &play(&Session::load(&deep)?, &deep, live.len())?);
    // Stems play the frozen audio as well.
    let stems = b.dir.path().join("Stems");
    let stems = b.doc.print_stems(&b.project, &stems, None, &mut b.pool)?;
    let end = b.doc.prepare(&b.project)?.end() as usize;
    alike(&live[..end], &play(&Session::load(&stems)?, &stems, end)?);
    Ok(())
}

#[test]
fn frozen_sources_refuse_edits() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    b.doc.tracks[0].inserts = vec![with("moddelay", &[])];
    b.freeze(&[(0, None)])?;
    let clip = BTreeSet::from([(0, 0)]);
    let mut next = b.doc.clone();
    assert!(next.set_clip_gain(&clip, 0.5).is_err());
    assert!(next.nudge_clips(&clip, 100).is_err());
    assert_eq!(next, b.doc);
    next.tracks[0].clips[0].muted = true;
    assert!(b.doc.check_frozen(&next).is_err());
    next = b.doc.clone();
    next.set_clip_gain(&BTreeSet::from([(1, 0)]), 0.5)?;
    next.tracks[0].gain = 0.3;
    next.tracks[0].name = "Other".into();
    next.tracks.swap(0, 1);
    b.doc.check_frozen(&next)?;
    next.tracks.pop();
    b.doc.check_frozen(&next)
}

#[test]
fn rendered_clips_end_with_their_echoes() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let one = b.doc.tracks[0].clips[0].clone();
    let at = |start: u64, frames: u64| brotools_engine::Clip {
        start,
        frames,
        ..one.clone()
    };
    b.doc.tracks[0].clips = vec![at(100, 1_000), at(1_100, 900), at(200_000, 1_000)];
    let mut muted = at(150_000, 1_000);
    muted.muted = true;
    b.doc.tracks[0].clips.push(muted);
    let spans = |t: &Track| {
        let clips = t.sounding().iter();
        clips.map(|c| (c.start, c.frames)).collect::<Vec<_>>()
    };
    b.freeze(&[(0, None)])?;
    let dry = [(100, 1_000), (1_100, 900), (200_000, 1_000)];
    assert_eq!(spans(&b.doc.tracks[0]), dry);
    b.doc.unfreeze_tracks(&BTreeSet::from([0]));
    b.doc.tracks[0].inserts = vec![with("moddelay", &[])];
    b.freeze(&[(0, None)])?;
    let wet = spans(&b.doc.tracks[0]);
    assert_eq!((wet[0], wet.len()), (dry[0], 3));
    assert!(wet[1].1 > 900 && wet[1].0 + wet[1].1 < 200_000, "{wet:?}");
    // A reverb that reaches the next clip joins the two.
    b.doc.unfreeze_tracks(&BTreeSet::from([0]));
    b.doc.tracks[0].clips[2].start = 6_000;
    b.doc.tracks[0].inserts = vec![Insert::new("verb")];
    b.freeze(&[(0, None)])?;
    let joined = spans(&b.doc.tracks[0]);
    assert_eq!((joined[0], joined[1].0, joined.len()), (dry[0], 1_100, 2));
    Ok(())
}

#[test]
fn committed_tracks_sound_like_their_sources() -> Result<()> {
    use brotools_engine::saturation::Master;
    let master = Master {
        enabled: true,
        drive: -100,
        tone: 30,
        ..Default::default()
    };
    for (pre, bypass, up_to) in [
        (false, false, None),
        (true, false, Some(0)),
        (false, false, Some(0)),
        (true, true, None),
    ] {
        let mut b = Bench::new(48_000, &[("A", 2)])?;
        b.doc.grouping.saturation = master;
        let t = &mut b.doc.tracks[0];
        t.props.saturation.pre = pre;
        t.props.saturation.bypass = bypass;
        t.inserts = vec![
            with("trim", &[("gain", 3.)]),
            with("trim", &[("gain", -6.)]),
        ];
        let before = b.play(1.)?;
        b.stays_the_same(&[(0, up_to)], 1.)?;
        b.doc.grouping.saturation.bypass = true;
        let after = b.play(1.)?;
        if pre || bypass {
            alike(&before, &after);
        } else {
            assert_ne!(before, after);
        }
        b.doc.grouping.saturation = master;
        b.doc.unfreeze_tracks(&BTreeSet::from([0]));
        let options = Commit {
            up_to,
            source: CommitSource::Delete,
            ..plain([0])
        };
        b.doc.commit_tracks(
            &b.project,
            &mut b.pool,
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        alike(&before, &b.play(1.)?);
        assert_eq!(
            b.doc.tracks[0].props.saturation.bypass,
            bypass || pre || up_to.is_none()
        );
    }
    let mut b = Bench::new(48_000, &[("Keys", 1)])?;
    b.doc.grouping.saturation = master;
    b.doc.tracks[0].clips.clear();
    b.doc.tracks[0].midi = Some(notes(&[(0, 60, 480)]));
    b.doc.tracks[0].inserts = vec![Insert::new("layers")];
    let before = b.play(1.)?;
    let options = Commit {
        source: CommitSource::Delete,
        ..plain([0])
    };
    b.doc.commit_tracks(
        &b.project,
        &mut b.pool,
        &options,
        &Reserved::default(),
        &Watch::default(),
    )?;
    assert!(b.doc.tracks[0].props.saturation.bypass);
    alike(&before, &b.play(1.)?);
    for (volume, pan) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut b = Bench::new(48_000, &[("A", 1), ("B", 2)])?;
        let t = &mut b.doc.tracks[0];
        t.inserts = vec![with("moddelay", &[]), Insert::new("limiter")];
        t.gain = 0.5;
        t.gain_points = line(&[(0, 0.2), (48_000, 1.)]);
        t.pan = Some(Pan {
            left: 0.5,
            right: None,
            center: -3.,
        });
        t.routing.sends = vec![send("Verb", 0.4, false), send("Verb", 0.1, true)];
        b.doc.tracks.push(Track::auxiliary("Verb".into()));
        // The send ahead of the fader is lost with a rendered fader.
        let mut dry = b.doc.clone();
        if volume {
            dry.tracks[0].routing.sends.pop();
        }
        let whole = play(&dry, &b.project, 96_000)?;
        let options = Commit {
            volume,
            pan,
            source: CommitSource::Delete,
            ..plain([0])
        };
        let watch = Watch::default();
        let made = b.doc.commit_tracks(
            &b.project,
            &mut b.pool,
            &options,
            &Reserved::default(),
            &watch,
        )?;
        assert_eq!(watch.share(), 1.);
        assert_eq!(made.tracks, BTreeSet::from([0]));
        let t = &b.doc.tracks[0];
        assert_eq!((t.name.as_str(), b.doc.tracks.len()), ("A.cm", 3));
        assert!(t.inserts.is_empty() && t.routing.sends.len() == if volume { 1 } else { 2 });
        assert_eq!(t.gain == 1. && t.gain_points.is_empty(), volume);
        let heard = b.play(2.)?;
        // Ahead of the pan, a send takes both sides as they are.
        if volume || !pan {
            alike(&whole, &heard);
        }
    }
    Ok(())
}

#[test]
fn commits_follow_the_selection_and_their_options() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 2), ("C", 1)])?;
    let one = b.doc.tracks[0].clips[0].clone();
    b.doc.tracks[0].clips = [(1_000, 2_000), (5_000, 2_000)]
        .map(|(start, frames)| brotools_engine::Clip {
            start,
            frames,
            ..one.clone()
        })
        .to_vec();
    b.doc.tracks[0].inserts = vec![with("trim", &[("gain", -6.)]), Insert::new("eq1")];
    let source = b.doc.clone();
    let mut commit = |options: Commit| -> Result<Session> {
        let mut doc = source.clone();
        let watch = Watch::default();
        doc.commit_tracks(
            &b.project,
            &mut b.pool,
            &options,
            &Reserved::default(),
            &watch,
        )?;
        Ok(doc)
    };
    let spans = |t: &Track| {
        let clips = t.clips.iter();
        clips.map(|c| (c.start, c.frames)).collect::<Vec<_>>()
    };
    let names = |d: &Session| d.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    let doc = commit(plain([0, 1]))?;
    assert_eq!(names(&doc), ["A", "A.cm", "B", "B.cm", "C"]);
    assert_eq!(spans(&doc.tracks[1]), [(1_000, 2_000), (5_000, 2_000)]);
    assert!(doc.tracks[0].mute && doc.tracks[2].mute && !doc.tracks[4].mute);
    let doc = commit(Commit {
        after_last: true,
        consolidate: true,
        source: CommitSource::Keep,
        ..plain([0, 1])
    })?;
    assert_eq!(names(&doc), ["A", "B", "A.cm", "B.cm", "C"]);
    assert_eq!(spans(&doc.tracks[2]), [(1_000, 6_000)]);
    assert!(!doc.tracks[0].mute);
    for (consolidate, want) in [
        (false, vec![(500, 1_500), (5_000, 1_000)]),
        (true, vec![(500, 5_500)]),
    ] {
        let doc = commit(Commit {
            range: Some(500..6_000),
            consolidate,
            ..plain([0])
        })?;
        let first = spans(&doc.tracks[1]);
        assert_eq!(first[0].0, want[0].0);
        assert_eq!(first.last(), want.last(), "{consolidate}");
    }
    let doc = commit(Commit {
        up_to: Some(0),
        ..plain([0])
    })?;
    assert_eq!(doc.tracks[1].inserts, [Insert::new("eq1")]);
    assert!(
        commit(Commit {
            up_to: Some(7),
            ..plain([0])
        })
        .is_err()
    );
    assert!(commit(plain([])).is_err());
    assert!(
        commit(Commit {
            range: Some(90_000..99_000),
            ..plain([0])
        })
        .is_err()
    );
    // Removing the live insert exposes the printed signal exactly as it
    // sounded with the first insert and the requested automation alone.
    let mut partial = Bench::new(48_000, &[("Voice", 2)])?;
    let t = &mut partial.doc.tracks[0];
    t.inserts = vec![
        with("trim", &[("gain", 6.)]),
        with("warmth", &[("drive", -6.)]),
    ];
    t.gain = 0.5;
    t.balance = 0.5;
    t.mute_points = [(0, false), (16000, true), (24000, false)]
        .map(|(frame, mute)| brotools_engine::MutePoint { frame, mute })
        .into();
    let original = partial.play(1.)?;
    let mut expected = partial.doc.clone();
    expected.tracks[0].inserts.truncate(1);
    let printed = play(&expected, &partial.project, 48000)?;
    let options = Commit {
        up_to: Some(0),
        source: CommitSource::Delete,
        volume: true,
        pan: true,
        ..plain([0])
    };
    partial.doc.commit_tracks(
        &partial.project,
        &mut partial.pool,
        &options,
        &Reserved::default(),
        &Watch::default(),
    )?;
    let t = &partial.doc.tracks[0];
    assert_eq!(t.inserts[0].plugin, "warmth");
    assert_eq!((t.gain, t.balance), (1., 0.));
    assert!(t.mute_points.is_empty());
    let result = partial.play(1.)?;
    assert!(
        original
            .iter()
            .zip(&result)
            .any(|(a, b)| (a[0] - b[0]).abs() > 0.001)
    );
    partial.doc.tracks[0].inserts.clear();
    alike(&printed, &partial.play(1.)?);
    Ok(())
}

#[test]
fn sources_in_use_are_not_deleted() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    b.doc.tracks[0].routing.output = Some("Bus".into());
    b.doc.tracks.push(Track::auxiliary("Bus".into()));
    let before = b.doc.clone();
    let options = Commit {
        source: CommitSource::Delete,
        ..plain([1])
    };
    let watch = Watch::default();
    let gone = b.doc.commit_tracks(
        &b.project,
        &mut b.pool,
        &options,
        &Reserved::default(),
        &watch,
    );
    assert!(gone.is_err() && b.doc == before);
    // Together with what feeds it, it can go. The clips of its feeder stay.
    let both = Commit {
        source: CommitSource::Keep,
        ..plain([1])
    };
    b.doc
        .commit_tracks(&b.project, &mut b.pool, &both, &Reserved::default(), &watch)?;
    let made = &b.doc.tracks[2];
    assert!(!made.routing.auxiliary);
    assert_eq!((made.clips[0].start, made.clips[0].frames), (0, 48_000));
    Ok(())
}

#[test]
fn cancelled_and_failed_renders_leave_nothing_behind() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    let before = b.doc.clone();
    let watch = Watch::default();
    watch.cancel();
    let error = b
        .doc
        .freeze_tracks(
            &b.project,
            &mut b.pool,
            &[(0, None)],
            &Reserved::default(),
            &watch,
        )
        .unwrap_err();
    assert!(error.is::<Cancelled>() && b.doc == before);
    // The second track cannot be read, so the first render goes too.
    b.doc.tracks[1].clips[0].media = "missing.wav".into();
    assert!(b.freeze(&[(0, None), (1, None)]).is_err());
    assert_eq!(
        std::fs::read_dir(b.dir.path().join("Rendered Files"))?.count(),
        0
    );
    Ok(())
}

#[test]
fn tracks_bounce_in_every_format() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 2), ("B", 1)])?;
    b.doc.tracks[0].gain = 0.5;
    b.doc.tracks[0].clips[0].start = 480;
    b.doc.tracks.push(Track::auxiliary("Empty".into()));
    let folder = b.dir.path().join("Bounced Files");
    let base = Bounce {
        tracks: BTreeSet::from([0]),
        range: None,
        volume: true,
        pan: false,
        name: "One".into(),
        folder: folder.clone(),
        format: Format::Interleaved,
        depth: Depth::Int24,
        flac: false,
    };
    let watch = Watch::default();
    let mut bounce = |o: &Bounce| {
        b.doc
            .bounce_tracks(&b.project, &mut b.pool, o, &Reserved::default(), &watch)
    };
    let files = bounce(&base)?;
    assert_eq!(files, [folder.join("One.wav")]);
    let mut wav = hound::WavReader::open(&files[0])?;
    let spec = wav.spec();
    assert_eq!((spec.channels, spec.bits_per_sample), (2, 24));
    // From the start of the session to the last sample on the track.
    assert_eq!(wav.duration(), 48_480);
    let peak = wav.samples::<i32>().map(|x| x.unwrap().abs()).max();
    assert!((f64::from(peak.unwrap()) / f64::from(1 << 23) - 0.2).abs() < 1e-3);
    assert!(bounce(&base).is_err(), "an existing file was replaced");
    let sides = bounce(&Bounce {
        name: "Sides".into(),
        format: Format::MultipleMono,
        depth: Depth::Int16,
        range: Some(1_000..2_000),
        ..base.clone()
    })?;
    assert_eq!(
        sides,
        ["Sides.L.wav", "Sides.R.wav"].map(|n| folder.join(n))
    );
    assert_eq!(hound::WavReader::open(&sides[1])?.duration(), 1_000);
    let both = bounce(&Bounce {
        name: "Both".into(),
        tracks: BTreeSet::from([0, 1]),
        depth: Depth::Float,
        ..base.clone()
    })?;
    assert_eq!(
        both,
        ["Both_A_1.wav", "Both_B_2.wav"].map(|n| folder.join(n))
    );
    assert_eq!(hound::WavReader::open(&both[1])?.spec().channels, 1);
    let sum = bounce(&Bounce {
        name: "Sum".into(),
        format: Format::Mono,
        ..base.clone()
    })?;
    assert_eq!(hound::WavReader::open(&sum[0])?.spec().channels, 1);
    let empty = Bounce {
        name: "Nothing".into(),
        tracks: BTreeSet::from([0, 2]),
        ..base.clone()
    };
    assert!(bounce(&empty).is_err());
    assert_eq!(std::fs::read_dir(&folder)?.count(), 6);
    assert!(
        bounce(&Bounce {
            name: "../x".into(),
            ..base.clone()
        })
        .is_err()
    );
    b.doc.tracks.truncate(1);
    b.doc.tracks[0].inserts = vec![with("trim", &[("gain", 4.)])];
    for (name, pre, bypass) in [
        ("Before", true, false),
        ("After", false, false),
        ("Dry", true, true),
    ] {
        b.doc.grouping.saturation = brotools_engine::saturation::Master {
            enabled: true,
            drive: 100,
            tone: -50,
            bypass,
        };
        b.doc.tracks[0].props.saturation.pre = pre;
        let expected = b.play(1.)?;
        let job = Bounce {
            name: name.into(),
            depth: Depth::Float,
            range: Some(0..48_000),
            ..base.clone()
        };
        let files =
            b.doc
                .bounce_tracks(&b.project, &mut b.pool, &job, &Reserved::default(), &watch)?;
        let mut wav = hound::WavReader::open(&files[0])?;
        let actual = wav
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        alike(&expected, actual.as_chunks::<2>().0);
        assert_eq!(b.doc.grouping.saturation.bypass, bypass);
        assert_eq!(b.doc.tracks[0].props.saturation.pre, pre);
    }
    Ok(())
}

#[test]
fn the_silence_of_a_group_and_impulse_files_are_kept() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("Room", 1)])?;
    b.doc.tracks.truncate(1);
    b.doc.tracks[0].clips[0].frames = 10_000;
    b.doc.group_clips(&BTreeSet::from([0]), 0..30_000, None)?;
    let mut space = with("space", &[("mix", 50.)]);
    space.impulse = Some(brotools_engine::plugins::Impulse {
        media: "Room.wav".into(),
        sha256: None,
    });
    let watch = Watch::default();
    let mut dry = b.doc.clone();
    let options = Commit {
        consolidate: true,
        ..plain([0])
    };
    dry.commit_tracks(
        &b.project,
        &mut b.pool,
        &options,
        &Reserved::default(),
        &watch,
    )?;
    assert_eq!(dry.tracks[1].clips[0].frames, 30_000);
    assert_eq!(b.doc.prepare(&b.project)?.end(), 30_000);
    b.doc.tracks[0].inserts = vec![space];
    b.stays_the_same(&[(0, None)], 2.)?;
    // Unfreezing needs the impulse, so it moves along with the audio.
    let moved = b.dir.path().join("Moved");
    let path = b.doc.collect_media(&b.project, &moved, None)?;
    assert_eq!(std::fs::read_dir(moved.join("Audio"))?.count(), 3);
    let mut other = Session::load(&path)?;
    let frozen = play(&other, &path, 48_000)?;
    other.unfreeze_tracks(&BTreeSet::from([0]));
    alike(&frozen, &play(&other, &path, 48_000)?);
    Ok(())
}

#[test]
fn new_tracks_never_take_a_name_in_use() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1), ("C", 1)])?;
    b.doc.tracks[1].name = "A".into();
    b.doc.tracks[2].name = "A.cm".into();
    let watch = Watch::default();
    for _ in 0..2 {
        b.doc.commit_tracks(
            &b.project,
            &mut b.pool,
            &plain([0, 1]),
            &Reserved::default(),
            &watch,
        )?;
    }
    let mut names = b.doc.tracks.iter().map(|t| &t.name).collect::<Vec<_>>();
    names.retain(|n| n.as_str() != "A");
    let all = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!((names.len(), all), (5, 5), "{names:?}");
    Ok(())
}

/// Two tones in a group with a master at half level.
fn led() -> Result<(Bench, usize)> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    let both = BTreeSet::from([0, 1]);
    b.doc.put_group(Group::new(1, "Both"), &both, None, false)?;
    let vca = b.doc.add_vca("Master", 2)?;
    b.doc.assign_vca(vca, Some(1), false)?;
    b.doc.tracks[vca].gain = 0.5;
    b.doc.tracks[0].gain = 0.8;
    Ok((b, vca))
}
#[test]
fn commits_keep_the_level_of_their_masters() -> Result<()> {
    let (b, vca) = led()?;
    let heard = b.play(1.)?;
    let watch = Watch::default();
    for (groups, volume) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut doc = b.doc.clone();
        let mut pool = MediaPool::default();
        let options = Commit {
            groups,
            volume,
            source: CommitSource::Inactive,
            ..plain([0, 1])
        };
        let made = doc.commit_tracks(
            &b.project,
            &mut pool,
            &options,
            &Reserved::default(),
            &watch,
        )?;
        alike(&heard, &play(&doc, &b.project, 48_000)?);
        for &i in &made.tracks {
            assert_eq!(doc.tracks[i].props.groups.contains(&1), groups);
            assert!(doc.is_active(i));
        }
        assert_eq!(doc.tracks.iter().filter(|t| t.props.inactive).count(), 2);
        // Only what is still in the group follows the master.
        let master = doc.tracks.iter().position(|t| t.props.vca.is_some());
        doc.tracks[master.unwrap()].mute = true;
        let after = play(&doc, &b.project, 48_000)?;
        match groups {
            true => assert!(after.iter().flatten().all(|x| *x == 0.)),
            false => alike(&heard, &after),
        }
    }
    // Freezing leaves the fader and its master in charge.
    let mut b = b;
    b.stays_the_same(&[(0, None)], 1.)?;
    b.doc.tracks[vca].mute = true;
    assert!(b.play(1.)?.iter().flatten().all(|x| *x == 0.));
    // A muted master stays with the copy that leaves it.
    b.doc.unfreeze_tracks(&BTreeSet::from([0]));
    let options = Commit {
        groups: false,
        source: CommitSource::HideInactive,
        ..plain([0])
    };
    let made = b.doc.commit_tracks(
        &b.project,
        &mut b.pool,
        &options,
        &Reserved::default(),
        &watch,
    )?;
    let new = *made.tracks.first().unwrap();
    assert!(b.doc.tracks[new].mute && !b.doc.is_shown(0) && !b.doc.is_active(0));
    Ok(())
}
#[test]
fn routing_folders_freeze_and_commit() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    let folder = b.doc.add_folder("Drums", 0, true)?;
    b.doc
        .move_tracks(&BTreeSet::from([1, 2]), 0, Some(folder))?;
    for i in b
        .doc
        .members(b.doc.tracks.iter().position(|t| t.name == "Drums").unwrap())
    {
        b.doc.tracks[i].routing.output = Some("Drums".into());
    }
    let folder = b.doc.tracks.iter().position(|t| t.props.folder.is_some());
    let folder = folder.unwrap();
    b.doc.tracks[folder].inserts = vec![with("space", &[("mix", 30.)])];
    let members = b.doc.members(folder);
    assert_eq!(members.len(), 2);
    b.stays_the_same(&[(folder, None)], 1.)?;
    // Meters and stems go through the same path.
    b.doc.metered(&b.project, &mut b.pool)?;
    let stems = b.dir.path().join("Stems");
    b.doc
        .print_stems(&b.project, &stems, Some(0..100), &mut b.pool)?;
    b.doc.unfreeze_tracks(&BTreeSet::from([folder]));
    let heard = b.play(1.)?;
    let watch = Watch::default();
    let options = Commit {
        volume: true,
        pan: true,
        ..plain([folder])
    };
    let made = b.doc.commit_tracks(
        &b.project,
        &mut b.pool,
        &options,
        &Reserved::default(),
        &watch,
    )?;
    let new = *made.tracks.first().unwrap();
    assert!(b.doc.tracks[new].props.folder.is_none());
    assert_eq!(b.doc.members(folder).len(), 2);
    alike(&heard, &b.play(1.)?);
    Ok(())
}
#[test]
fn inactive_and_hidden_tracks_do_not_render() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    let first = BTreeSet::from([0]);
    b.doc.set_hidden(&first, true)?;
    assert!(b.freeze(&[(0, None)]).is_err());
    b.doc.set_hidden(&first, false)?;
    let folder = b.doc.add_folder("Folder", 2, false)?;
    let vca = b.doc.add_vca("Master", 3)?;
    let watch = Watch::default();
    for i in [folder, vca] {
        assert!(b.freeze(&[(i, None)]).is_err());
        let made = b.doc.commit_tracks(
            &b.project,
            &mut b.pool,
            &plain([i]),
            &Reserved::default(),
            &watch,
        );
        assert!(made.is_err());
    }
    // A frozen track that is made inactive is silent, and comes back frozen.
    b.freeze(&[(0, None)])?;
    let heard = b.play(1.)?;
    let mut other = b.doc.clone();
    other.tracks[0].mute = true;
    let rest = play(&other, &b.project, 48_000)?;
    b.doc.set_active(&first, false)?;
    alike(&rest, &b.play(1.)?);
    assert!(b.freeze(&[(0, None)]).is_err());
    b.doc.set_active(&first, true)?;
    alike(&heard, &b.play(1.)?);
    Ok(())
}
#[test]
fn frozen_tracks_duplicate_but_do_not_split() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 2)])?;
    b.doc.tracks[0].inserts = vec![with("space", &[("mix", 50.)])];
    b.freeze(&[(0, None)])?;
    let first = BTreeSet::from([0]);
    let before = b.doc.clone();
    assert!(
        b.doc
            .split_to_mono(&b.project, &mut b.pool, &first)
            .is_err()
    );
    assert_eq!(b.doc, before);
    let new = b.doc.duplicate_tracks(&first, &Duplicate::default())?;
    let copy = *new.first().unwrap();
    let made = |i: usize| b.doc.tracks[i].frozen.as_ref().unwrap().made;
    assert_ne!(made(0), made(copy));
    // Each can be edited once it is free, whatever the other is.
    b.doc.unfreeze_tracks(&BTreeSet::from([copy]));
    b.doc.nudge_clips(&BTreeSet::from([(copy, 0)]), 10)?;
    assert!(b.doc.nudge_clips(&BTreeSet::from([(0, 0)]), 10).is_err());
    let dry = Duplicate {
        inserts: false,
        ..Duplicate::default()
    };
    let new = b.doc.duplicate_tracks(&first, &dry)?;
    assert!(b.doc.tracks[*new.first().unwrap()].frozen.is_none());
    b.play(1.)?;
    Ok(())
}

#[test]
fn later_movement_meets_frozen_audio_at_the_same_moment() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    let late = || with("gate", &[("look_ahead", 1.), ("threshold", -80.)]);
    b.doc.tracks[0].inserts = vec![late(), Insert::new("autopan")];
    b.doc.tracks[0].routing.output = Some("Bus".into());
    let mut bus = Track::auxiliary("Bus".into());
    bus.inserts = vec![late(), Insert::new("chorus")];
    b.doc.tracks.push(bus);
    assert!(b.doc.prepare(&b.project)?.latency() > 0);
    b.stays_the_same(&[(0, Some(0))], 1.)?;
    b.doc.unfreeze_tracks(&BTreeSet::from([0]));
    b.stays_the_same(&[(2, Some(0))], 1.)?;
    // Both one after the other, and with nothing live any more.
    b.doc.unfreeze_tracks(&BTreeSet::from([2]));
    b.stays_the_same(&[(0, Some(0)), (2, Some(0))], 1.)?;
    b.doc.unfreeze_tracks(&BTreeSet::from([0, 2]));
    b.stays_the_same(&[(0, None), (2, None)], 1.)?;
    Ok(())
}
#[test]
fn plug_ins_that_sound_alone_are_rendered() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    b.doc.tracks[0].clips.clear();
    b.doc.tracks[0].inserts = vec![with("signal", &[("level", -12.)])];
    b.stays_the_same(&[(0, None)], 1.)?;
    b.doc.unfreeze_tracks(&BTreeSet::from([0]));
    let bounce = Bounce {
        tracks: BTreeSet::from([0]),
        range: None,
        volume: false,
        pan: false,
        name: "Tone".into(),
        folder: b.dir.path().join("Out"),
        format: Format::Interleaved,
        depth: Depth::Float,
        flac: false,
    };
    let watch = Watch::default();
    let none = Reserved::default();
    let files = b
        .doc
        .bounce_tracks(&b.project, &mut b.pool, &bounce, &none, &watch)?;
    assert!(hound::WavReader::open(&files[0])?.duration() >= 48_000);
    Ok(())
}
#[test]
fn every_way_to_edit_refuses_frozen_sources() -> Result<()> {
    let mut b = Bench::new(48_000, &[("L", 1), ("R", 1)])?;
    // A linked pair, frozen on one side only.
    for (n, t) in b.doc.tracks.iter_mut().enumerate() {
        t.take = Some(Take {
            group: 1,
            lane: 0,
            side: n as u8 + 1,
        });
        t.clips[0].gain = 0.5;
    }
    b.doc.duplicate_take(0)?;
    let right = b.doc.tracks.iter().position(|t| {
        let side = |t: Take| (t.lane, t.side) == (0, 2);
        t.take.is_some_and(side)
    });
    let right = right.unwrap();
    b.freeze(&[(right, None)])?;
    let before = b.doc.clone();
    let left = BTreeSet::from([0]);
    let clip = BTreeSet::from([(0, 0)]);
    let own = BTreeSet::from([(right, 0)]);
    let part = 1_000..2_000;
    let alternate = b.doc.tracks.iter().position(|t| {
        let lane = |t: Take| t.lane != 0;
        t.take.is_some_and(lane)
    });
    type Edit<'a> = Box<dyn Fn(&mut Session) -> bool + 'a>;
    let edits: Vec<Edit> = vec![
        Box::new(|d| d.clear_range(&left, part.clone(), false).is_err()),
        Box::new(|d| d.separate_range(&left, part.clone()).is_err()),
        Box::new(|d| d.comp_take(alternate.unwrap(), part.clone()).is_err()),
        Box::new(|d| d.clear_clip_gain(&own).is_err()),
        Box::new(|d| d.split(right, 0, 500).is_err()),
        Box::new(|d| d.tracks[right].shuffle_delete(0).is_err()),
        Box::new(|d| d.tracks[right].crossfade(None, FadeShape::Linear).is_err()),
        Box::new(|d| d.rename_clips(&own, "x").is_err()),
        Box::new(|d| d.toggle_edit_lock(&own).is_err()),
        Box::new(|d| d.toggle_time_lock(&own).is_err()),
        Box::new(|d| d.remove_sync_points(&own).is_err()),
        Box::new(|d| d.separate_clips(&clip, 500).is_err()),
    ];
    for (n, edit) in edits.iter().enumerate() {
        let mut doc = before.clone();
        assert!(edit(&mut doc) && doc == before, "edit {n}");
    }
    Ok(())
}
#[test]
fn frozen_notes_stay_and_long_gaps_still_play() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    // Alone, each step is short enough for a file. Without the notes the way
    // to the end would not be.
    let mut midi = notes(&[(0, 60, 240)]);
    let far = |tick, status, meta, data: &[u8]| Event {
        tick,
        status,
        meta,
        data: data.to_vec(),
        was: None,
    };
    midi.ppq = 32_767;
    let events = Arc::make_mut(&mut midi.events);
    events[0].data = vec![0, 0, 1];
    events.pop();
    events.push(far(0x0c00_0000, 0x90, None, &[62, 90]));
    events.push(far(0x0c00_0010, 0x80, None, &[62, 0]));
    events.push(far(0x1800_0000, 0xff, Some(47), &[]));
    keys.midi = Some(midi);
    b.doc.tracks.push(keys);
    let i = b.doc.tracks.len() - 1;
    b.freeze(&[(i, None)])?;
    b.doc.prepare(&b.project)?;
    // Rendering another track goes past the same notes.
    b.freeze(&[(0, None)])?;
    let before = b.doc.clone();
    assert!(b.doc.edit_note(i, Some(1), None).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn folder_mutes_stay_with_the_folder() -> Result<()> {
    for volume in [true, false] {
        let (mut b, vca) = led()?;
        let all = BTreeSet::from([0, 1, vca]);
        let folder = b.doc.move_to_new_folder(&all, "Band", false, false)?;
        b.doc.tracks[folder].mute = true;
        let a = b.doc.tracks.iter().position(|t| t.name == "A").unwrap();
        let options = Commit {
            groups: false,
            volume,
            ..plain([a])
        };
        let none = Reserved::default();
        let watch = Watch::default();
        let made = b
            .doc
            .commit_tracks(&b.project, &mut b.pool, &options, &none, &watch)?;
        let new = *made.tracks.first().unwrap();
        assert!(!b.doc.tracks[new].mute);
        assert!(b.play(0.5)?.iter().flatten().all(|x| *x == 0.));
        let folder = b.doc.tracks.iter().position(|t| t.name == "Band");
        b.doc.tracks[folder.unwrap()].mute = false;
        for t in &mut b.doc.tracks {
            t.mute |= t.name == "B";
        }
        assert!(b.play(0.5)?.iter().flatten().any(|x| x.abs() > 0.05));
    }
    Ok(())
}
#[test]
fn both_sides_and_every_copy_are_kept_apart() -> Result<()> {
    let mut b = Bench::new(48_000, &[("L", 1), ("R", 1)])?;
    for (n, t) in b.doc.tracks.iter_mut().enumerate() {
        t.balance = [-1., 1.][n];
        t.take = Some(Take {
            group: 1,
            lane: 0,
            side: n as u8 + 1,
        });
    }
    let heard = b.play(1.)?;
    let whole = b.doc.clone();
    let (none, watch) = (Reserved::default(), Watch::default());
    let options = Commit {
        source: CommitSource::Delete,
        ..plain([0])
    };
    b.doc
        .commit_tracks(&b.project, &mut b.pool, &options, &none, &watch)?;
    assert_eq!(b.doc.tracks.len(), 2);
    alike(&heard, &b.play(1.)?);
    // A take of a frozen pair with a clip group is frozen for itself.
    b.doc = whole;
    b.doc
        .group_clips(&BTreeSet::from([0, 1]), 0..48_000, None)?;
    b.freeze(&[(0, None), (1, None)])?;
    b.doc.duplicate_take(0)?;
    let made = b.doc.tracks.iter().filter_map(|t| t.frozen.as_ref());
    let made = made.map(|f| f.made).collect::<BTreeSet<_>>();
    assert_eq!(made.len(), 4);
    // A number at its limit is refused before anything is rendered.
    for t in &mut b.doc.tracks {
        t.frozen = None;
    }
    b.freeze(&[(0, None)])?;
    b.doc.tracks[0].frozen.as_mut().unwrap().made = u64::MAX - 1;
    let before = b.doc.clone();
    assert!(b.freeze(&[(1, None), (2, None)]).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn inactive_notes_stay_out_of_a_render() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(notes(&[(0, 60, 900)]));
    b.doc.tracks.push(keys);
    let mut comp = with("comp", &[("threshold", -40.)]);
    comp.key = Some("Keys".into());
    b.doc.tracks[0].inserts = vec![comp];
    let live = b.play(1.)?;
    b.doc.set_active(&BTreeSet::from([1]), false)?;
    b.stays_the_same(&[(0, None)], 1.)?;
    let quiet = b.play(1.)?;
    let mut pairs = live.iter().zip(&quiet);
    assert!(pairs.any(|(a, b)| (a[0] - b[0]).abs() > 0.01));
    Ok(())
}
#[test]
fn names_that_undo_needs_are_left_alone() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let taken = b.dir.path().canonicalize()?.join("a-CM-01.wav");
    let reserved = Reserved::from_iter([taken]);
    let watch = Watch::default();
    let made = b
        .doc
        .commit_tracks(&b.project, &mut b.pool, &plain([0]), &reserved, &watch)?;
    assert!(made.files[0].ends_with("A-cm-02.wav"), "{:?}", made.files);
    let folder = b.dir.path().canonicalize()?;
    let bounce = Bounce {
        tracks: BTreeSet::from([0]),
        range: None,
        volume: false,
        pan: false,
        name: "A-cm-01".into(),
        folder,
        format: Format::Interleaved,
        depth: Depth::Int16,
        flac: false,
    };
    let refused = b
        .doc
        .bounce_tracks(&b.project, &mut b.pool, &bounce, &reserved, &watch);
    assert!(refused.is_err());
    Ok(())
}

#[test]
fn live_inputs_stay_out_of_frozen_buses() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let mut verb = Track::auxiliary("Verb".into());
    verb.inserts = vec![Insert::new("hall")];
    b.doc.tracks.push(verb);
    b.doc.tracks[0].routing.sends = vec![send("Verb", 1., false)];
    let heard = BTreeSet::from([0]);
    let mut buses = |doc: &Session| -> Result<[f32; 2]> {
        let bare = doc.stripped(&heard).0;
        let mut strips = bare.live_strips(&b.project, &mut b.pool, &heard, 1024)?;
        strips.start(|_| true);
        let mut loudest = [0f32; 2];
        for _ in 0..40 {
            let (mut own, mut buses) = ([[0.; 2]; 1024], [[0.; 2]; 1024]);
            strips.render(
                &mut own,
                &mut buses,
                None,
                |_| true,
                |_, _, x| {
                    x.iter_mut().step_by(7).for_each(|x| *x = [0.5; 2]);
                },
            );
            for (most, part) in loudest.iter_mut().zip([own, buses]) {
                let part = part.iter().flatten().map(|x| x.abs());
                *most = part.fold(*most, f32::max);
            }
        }
        Ok(loudest)
    };
    let [own, bus] = buses(&b.doc)?;
    assert!(own > 0.1 && bus > 0.001);
    let mut frozen = b.doc.clone();
    let watch = Watch::default();
    let none = Reserved::default();
    frozen.freeze_tracks(
        &b.project,
        &mut MediaPool::default(),
        &[(1, None)],
        &none,
        &watch,
    )?;
    let [same, bus] = buses(&frozen)?;
    assert!(same == own && bus == 0., "{bus}");
    Ok(())
}
#[test]
fn takes_of_a_frozen_track_are_free_of_it() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    b.doc.tracks[0].inserts = vec![with("space", &[("mix", 50.)])];
    b.freeze(&[(0, None)])?;
    let clips = b.doc.tracks[0].clips.clone();
    b.doc.add_takes(&[vec![(0, clips)]])?;
    assert!(b.doc.tracks[0].frozen.is_some() && b.doc.tracks[1].frozen.is_none());
    // The same clips again are frozen for themselves.
    b.doc.duplicate_take(0)?;
    let made = |i: usize| b.doc.tracks[i].frozen.as_ref().map(|f| f.made);
    let all = (0..3).filter_map(made).collect::<BTreeSet<_>>();
    assert_eq!(all.len(), 2);
    Ok(())
}
#[test]
fn sleeping_lanes_hold_nothing_up() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    let late = || with("gate", &[("look_ahead", 1.), ("threshold", -80.)]);
    for track in &mut b.doc.tracks {
        track.routing.output = Some("Bus".into());
    }
    b.doc.duplicate_take(0)?;
    let lane = b.doc.tracks.iter().position(|t| t.mute).unwrap();
    b.doc.tracks[lane].inserts = vec![late(), late()];
    let mut bus = Track::auxiliary("Bus".into());
    bus.inserts = vec![Insert::new("chorus"), Insert::new("autopan")];
    b.doc.tracks.push(bus);
    let bus = b.doc.tracks.len() - 1;
    assert_eq!(b.doc.prepare(&b.project)?.latency(), 0);
    b.stays_the_same(&[(bus, Some(0))], 1.)?;
    assert_eq!(b.doc.prepare(&b.project)?.latency(), 0);
    b.doc.unfreeze_tracks(&BTreeSet::from([bus]));
    // A lane frozen in its sleep sounds right once it is chosen.
    let mut awake = b.doc.clone();
    awake.select_take(lane)?;
    let live = play(&awake, &b.project, 48_000)?;
    b.freeze(&[(lane, None)])?;
    // It does not hold up the others, while an effect elsewhere is at work.
    b.doc.tracks[1].inserts = vec![Insert::new("eq7")];
    assert_eq!(b.doc.prepare(&b.project)?.latency(), 0);
    b.doc.tracks[1].inserts.clear();
    b.doc.select_take(lane)?;
    alike(&live, &b.play(1.)?);
    Ok(())
}

#[test]
fn only_new_files_are_thrown_away() -> Result<()> {
    use brotools_engine::discard;
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1), ("C", 1)])?;
    let files = b.freeze(&[(0, None), (1, None), (2, None)])?;
    // One was moved away for another, one was written over.
    std::fs::rename(&files[0], b.dir.path().join("moved.wav"))?;
    std::fs::copy(b.dir.path().join("moved.wav"), &files[0])?;
    std::fs::write(&files[1], b"theirs")?;
    let error = discard(&files, "stopped".into()).to_string();
    assert!(files[0].is_file() && b.dir.path().join("moved.wav").is_file());
    assert_eq!(std::fs::read(&files[1])?, b"theirs");
    assert!(!files[2].exists());
    assert!(error.starts_with("stopped. ") && error.matches("stays").count() == 2);
    Ok(())
}
#[test]
fn names_stay_taken_while_their_folder_is_gone() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let before = b.doc.clone();
    let mut history = History::default();
    // Windows moves no folder with an open file in it, and a new file stays
    // open until its owner lets go of it.
    let first = b.freeze(&[(0, None)])?[0].to_path_buf();
    history.record(before.clone());
    assert!(history.go(&mut b.doc, 0) && b.doc == before);
    let folder = b.dir.path().join("Rendered Files");
    std::fs::rename(&folder, b.dir.path().join("Offline"))?;
    let reserved = history.reserved(&b.project, &b.doc);
    assert!(reserved.contains(&first));
    let watch = Watch::default();
    let made = b
        .doc
        .freeze_tracks(&b.project, &mut b.pool, &[(0, None)], &reserved, &watch)?;
    assert_ne!(made[0].file_name(), first.file_name());
    Ok(())
}
#[test]
fn colors_of_frozen_clips_stay() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    let both = BTreeSet::from([0, 1]);
    b.doc.group_clips(&both, 0..48_000, Some("Both"))?;
    b.freeze(&[(0, None)])?;
    let before = b.doc.clone();
    let clips = BTreeSet::from([(1, 0)]);
    assert!(b.doc.color_clips(&clips, Some([1, 2, 3])).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
/// The fader is printed ahead of the inserts that stay, as the options say.
#[test]
fn a_printed_fader_comes_before_the_inserts_that_stay() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let squash = with("comp", &[("threshold", -40.), ("ratio", 10.)]);
    b.doc.tracks[0].gain = 0.25;
    b.doc.tracks[0].inserts = vec![Insert::new("eq7"), squash.clone()];
    let live = b.play(1.)?;
    let (none, watch) = (Reserved::default(), Watch::default());
    let up_to = |up_to| Commit {
        up_to,
        volume: true,
        ..plain([0])
    };
    let mut all = b.doc.clone();
    all.commit_tracks(&b.project, &mut b.pool, &up_to(Some(0)), &none, &watch)?;
    all.tracks.retain(|t| t.name == "A.cm");
    assert_eq!((all.tracks[0].gain, all.tracks[0].inserts.len()), (1., 1));
    // The same as printing that much and adding the rest by hand.
    let mut hand = b.doc.clone();
    hand.tracks[0].inserts.truncate(1);
    hand.commit_tracks(&b.project, &mut b.pool, &up_to(None), &none, &watch)?;
    hand.tracks.retain(|t| t.name == "A.cm");
    hand.tracks[0].inserts.push(squash);
    let made = play(&all, &b.project, 48_000)?;
    alike(&made, &play(&hand, &b.project, 48_000)?);
    let mut pairs = made.iter().zip(&live);
    assert!(pairs.any(|(a, b)| (a[0] - b[0]).abs() > 0.01));
    Ok(())
}

#[test]
fn a_frozen_click_holds_the_meter() -> Result<()> {
    use brotools_engine::{Beat, Meter, Place};
    let place = Place {
        bar: 1,
        beat: 1,
        tick: 0,
    };
    let meter = Meter { beats: 3, unit: 4 };
    let beat = Beat { place, meter };
    for (plugin, holds) in [("click", true), ("moddelay", false)] {
        let mut b = Bench::new(48_000, &[("A", 1)])?;
        b.doc.tracks[0].inserts = vec![with(plugin, &[])];
        b.freeze(&[(0, None)])?;
        let mut next = b.doc.clone();
        assert_eq!(next.identify_beat(0..0, beat, beat).is_err(), holds);
        assert_eq!(next == b.doc, holds);
        // Another tempo is refused with or without a click.
        let two = Place { bar: 2, ..place };
        let to = Beat { place: two, meter };
        assert!(b.doc.clone().identify_beat(0..90_000, beat, to).is_err());
    }
    Ok(())
}

#[test]
fn a_repeated_meter_still_begins_a_bar_for_a_frozen_click() -> Result<()> {
    use brotools_engine::{Beat, Meter, Place};
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    let mut midi = MidiTrack::empty(960, "Keys");
    let sign = |tick, meta, data: &[u8]| Event {
        tick,
        status: 0xff,
        meta: Some(meta),
        data: data.into(),
        was: None,
    };
    let half = [7, 161, 32];
    let events = Arc::make_mut(&mut midi.events);
    events.splice(
        1..1,
        [
            sign(0, 0x51, &half),
            sign(960, 0x51, &half),
            sign(960, 0x58, &[4, 2, 24, 8]),
        ],
    );
    events.last_mut().unwrap().tick = 960;
    keys.midi = Some(midi);
    b.doc.tracks.push(keys);
    b.doc.tracks[0].inserts = vec![with("click", &[])];
    b.freeze(&[(0, None)])?;
    let place = Place {
        bar: 1,
        beat: 2,
        tick: 0,
    };
    let beat = Beat {
        place,
        meter: Meter::default(),
    };
    let mut next = b.doc.clone();
    let error = next.identify_beat(24_000..24_000, beat, beat).unwrap_err();
    assert!(error.to_string().contains("click"), "{error}");
    Ok(())
}

/// One tone that only reaches the bus "Phones", ahead of its fader.
fn phones() -> Result<(Bench, Vec<Frame>)> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    b.doc.tracks[0].routing.sends = vec![send("Phones", 0.5, true)];
    b.doc.tracks.push(Track::auxiliary("Phones".into()));
    let mut alone = b.doc.clone();
    alone.tracks[0].gain = 0.;
    let sent = play(&alone, &b.project, 48_000)?;
    assert!(sent.iter().flatten().any(|x| x.abs() > 0.1));
    Ok((b, sent))
}
fn silent(sound: &[Frame]) -> bool {
    sound.iter().flatten().all(|x| *x == 0.)
}
#[test]
fn sends_ahead_of_the_fader_outlast_every_mute_of_their_track() -> Result<()> {
    let (b, sent) = phones()?;
    let mut own = b.doc.clone();
    own.tracks[0].mute = true;
    let mut folder = b.doc.clone();
    let id = folder.add_folder("F", 0, false)?;
    folder.move_tracks(&BTreeSet::from([1]), 0, Some(id))?;
    let at = folder.tracks.iter().position(|t| t.props.folder.is_some());
    folder.tracks[at.unwrap()].mute = true;
    let mut led = b.doc.clone();
    led.put_group(Group::new(1, "G"), &BTreeSet::from([0]), None, false)?;
    let vca = led.add_vca("V", 2)?;
    led.assign_vca(vca, Some(1), false)?;
    led.tracks[vca].mute = true;
    for mut doc in [own, folder, led] {
        alike(&sent, &play(&doc, &b.project, 48_000)?);
        // The mute of the bus itself, and a track that is off, are silent.
        let find = |doc: &Session, name| doc.tracks.iter().position(|t| t.name == name);
        let (a, bus) = (find(&doc, "A").unwrap(), find(&doc, "Phones").unwrap());
        doc.tracks[bus].mute = true;
        assert!(silent(&play(&doc, &b.project, 48_000)?));
        doc.tracks[bus].mute = false;
        doc.tracks[a].props.inactive = true;
        assert!(silent(&play(&doc, &b.project, 48_000)?));
    }
    Ok(())
}
#[test]
fn a_frozen_bus_has_the_sends_of_muted_tracks() -> Result<()> {
    let (mut b, _) = phones()?;
    b.doc.tracks[0].mute = true;
    b.stays_the_same(&[(1, None)], 1.)
}
#[test]
fn only_the_chosen_take_feeds_a_send_of_a_muted_track() -> Result<()> {
    let (mut b, main) = phones()?;
    b.doc.duplicate_take(0)?;
    let lane = b.doc.tracks.iter().position(|t| t.mute).unwrap();
    // The other take is told by its level.
    b.doc.tracks[lane].clips[0].gain = 0.5;
    let half = main.iter().map(|x| x.map(|x| x / 2.)).collect::<Vec<_>>();
    let first = b.doc.tracks.iter().position(|t| t.name == "A").unwrap();
    for (chosen, heard) in [(lane, &half), (first, &main), (lane, &half)] {
        b.doc.select_take(chosen)?;
        b.doc.set_mute(chosen, true)?;
        assert!(b.doc.tracks[lane].mute && b.doc.tracks[first].mute);
        alike(heard, &b.play(1.)?);
        let text = serde_json::to_vec(&b.doc)?;
        alike(
            heard,
            &play(&serde_json::from_slice(&text)?, &b.project, 48_000)?,
        );
        // A copy of it is one more take that is not heard.
        let mut more = b.doc.clone();
        more.duplicate_take(chosen)?;
        alike(heard, &play(&more, &b.project, 48_000)?);
        b.doc.set_mute(chosen, false)?;
        // Muting and opening all tracks keeps the choice too.
        let open = b.doc.clone();
        b.doc.set_mutes(true);
        assert!(b.doc.tracks[lane].mute && b.doc.tracks[first].mute);
        b.doc.set_mutes(false);
        assert_eq!(b.doc, open);
    }
    Ok(())
}
#[test]
fn a_muted_source_does_not_double_the_sends_of_its_commit() -> Result<()> {
    for (volume, sends) in [(false, true), (false, false), (true, true)] {
        let (b, _) = phones()?;
        let mut doc = b.doc.clone();
        let options = Commit {
            volume,
            sends,
            ..plain([0])
        };
        let watch = Watch::default();
        let mut pool = MediaPool::default();
        doc.commit_tracks(
            &b.project,
            &mut pool,
            &options,
            &Reserved::default(),
            &watch,
        )?;
        alike(&b.play(1.)?, &play(&doc, &b.project, 48_000)?);
    }
    Ok(())
}
/// The same with another take at half the level. Returns their places.
fn two_takes() -> Result<(Bench, [usize; 2])> {
    let (mut b, _) = phones()?;
    b.doc.duplicate_take(0)?;
    let lane = b.doc.tracks.iter().position(|t| t.mute).unwrap();
    b.doc.tracks[lane].clips[0].gain = 0.5;
    let main = b.doc.tracks.iter().position(|t| t.name == "A").unwrap();
    Ok((b, [main, lane]))
}
#[test]
fn a_frozen_bus_has_nothing_of_other_takes() -> Result<()> {
    for (mute, chosen) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
        let (mut b, takes) = two_takes()?;
        b.doc.select_take(takes[chosen])?;
        b.doc.set_mute(takes[chosen], mute)?;
        let bus = b
            .doc
            .tracks
            .iter()
            .position(|t| t.name == "Phones")
            .unwrap();
        b.stays_the_same(&[(bus, None)], 1.)?;
    }
    Ok(())
}
#[test]
fn commits_of_takes_leave_what_the_sends_play() -> Result<()> {
    let (b, [main, lane]) = two_takes()?;
    for (track, chosen) in [(main, main), (lane, main), (lane, lane), (main, lane)] {
        for range in [None, Some(12_000..24_000)] {
            let mut doc = b.doc.clone();
            // Chosen by the mute buttons alone.
            doc.set_mute(main + lane - chosen, true)?;
            doc.set_mute(chosen, false)?;
            let before = play(&doc, &b.project, 48_000)?;
            let options = Commit {
                range: range.clone(),
                ..plain([track])
            };
            let watch = Watch::default();
            let mut pool = MediaPool::default();
            doc.commit_tracks(
                &b.project,
                &mut pool,
                &options,
                &Reserved::default(),
                &watch,
            )?;
            let after = play(&doc, &b.project, 48_000)?;
            let part = match (range, track == chosen) {
                // The rest of a chosen take is muted, but for its sends.
                (Some(range), true) => range.start as usize + 500..range.end as usize - 500,
                _ => 0..48_000,
            };
            alike(&before[part.clone()], &after[part]);
            if track == chosen {
                let sends = after[30_000..].iter().flatten();
                assert!(sends.fold(0f32, |m, x| m.max(x.abs())) > 0.05);
            }
        }
    }
    Ok(())
}
#[test]
fn copies_of_a_take_group_keep_the_chosen_one() -> Result<()> {
    let (mut b, [main, lane]) = two_takes()?;
    b.doc.put_group(
        Group::new(1, "G"),
        &BTreeSet::from([main, lane]),
        None,
        false,
    )?;
    let count = b.doc.tracks.len();
    let vca = b.doc.add_vca("V", count)?;
    b.doc.assign_vca(vca, Some(1), false)?;
    b.doc.set_mute(vca, true)?;
    b.doc.set_mute(main, true)?;
    b.doc.set_mute(lane, false)?;
    let one = b.play(1.)?;
    let what = Duplicate {
        alternates: true,
        sends: true,
        groups: false,
        ..Default::default()
    };
    b.doc
        .duplicate_tracks(&BTreeSet::from([main, lane]), &what)?;
    let twice = one.iter().map(|x| x.map(|x| x * 2.)).collect::<Vec<_>>();
    alike(&twice, &b.play(1.)?);
    Ok(())
}
/// Both takes open at once, each by its own mute button.
fn both_takes() -> Result<(Bench, [usize; 2])> {
    let (mut b, takes) = two_takes()?;
    b.doc.set_mute(takes[1], false)?;
    assert!(takes.iter().all(|&i| !b.doc.tracks[i].mute));
    Ok((b, takes))
}
#[test]
fn a_commit_of_one_of_two_open_takes_leaves_the_sends_of_both() -> Result<()> {
    for track in 0..2 {
        for range in [None, Some(12_000..24_000)] {
            let (b, takes) = both_takes()?;
            let before = b.play(1.)?;
            let mut doc = b.doc.clone();
            let options = Commit {
                range,
                ..plain([takes[track]])
            };
            let watch = Watch::default();
            let mut pool = MediaPool::default();
            let reserved = Reserved::default();
            doc.commit_tracks(&b.project, &mut pool, &options, &reserved, &watch)?;
            let find = |doc: &Session, name: &str| doc.tracks.iter().position(|t| t.name == name);
            // Only what the sends play: the bus by itself.
            let phones = |doc: &Session| -> Result<Vec<Frame>> {
                let mut doc = doc.clone();
                for t in &mut doc.tracks {
                    if !t.routing.auxiliary {
                        t.gain = 0.;
                    }
                }
                play(&doc, &b.project, 48_000)
            };
            assert!(find(&doc, "Phones").is_some() && !silent(&before));
            let sent = phones(&b.doc)?;
            alike(&sent, &phones(&doc)?);
            // Also when another track, or the other take, is muted and opened.
            let bus = find(&doc, "Phones").unwrap();
            doc.set_mute(bus, true)?;
            doc.set_mute(bus, false)?;
            alike(&sent, &phones(&doc)?);
            doc.set_mutes(true);
            doc.set_mutes(false);
            alike(&sent, &phones(&doc)?);
        }
    }
    Ok(())
}
#[test]
fn copies_under_a_muted_master_keep_every_open_take() -> Result<()> {
    let (mut b, takes) = both_takes()?;
    let own = BTreeSet::from(takes);
    b.doc.put_group(Group::new(1, "G"), &own, None, false)?;
    let count = b.doc.tracks.len();
    let vca = b.doc.add_vca("V", count)?;
    b.doc.assign_vca(vca, Some(1), false)?;
    b.doc.tracks[vca].mute = true;
    let one = b.play(1.)?;
    let what = Duplicate {
        alternates: true,
        sends: true,
        groups: false,
        ..Default::default()
    };
    b.doc.duplicate_tracks(&own, &what)?;
    let twice = one.iter().map(|x| x.map(|x| x * 2.)).collect::<Vec<_>>();
    alike(&twice, &b.play(1.)?);
    Ok(())
}
#[test]
fn mute_buttons_choose_between_takes() -> Result<()> {
    let (b, [main, lane]) = two_takes()?;
    let mut doc = b.doc;
    let is = |doc: &Session, want: [bool; 2]| {
        let chosen = doc.chosen();
        assert_eq!([chosen[main], chosen[lane]], want);
    };
    let plain = doc.clone();
    is(&doc, [true, false]);
    // The main one alone leaves no note in the session.
    doc.set_mute(main, true)?;
    is(&doc, [true, false]);
    assert!(doc.tracks.iter().all(|t| !t.props.chosen));
    // Another one takes its place, and joins it while it is open.
    doc.set_mute(lane, false)?;
    is(&doc, [false, true]);
    doc.set_mute(main, false)?;
    is(&doc, [true, true]);
    // The last one to be muted stays chosen.
    doc.set_mute(lane, true)?;
    is(&doc, [true, false]);
    doc.set_mute(main, true)?;
    doc.set_mute(main, false)?;
    assert_eq!(doc, plain);
    // What was opened in some other way counts more than an old note.
    doc.select_take(lane)?;
    (doc.tracks[lane].mute, doc.tracks[main].mute) = (true, false);
    is(&doc, [true, false]);
    Ok(())
}
#[test]
fn takes_that_follow_a_mix_group_keep_their_choice() -> Result<()> {
    let (mut b, [main, lane]) = both_takes()?;
    let mut other = b.doc.tracks[main].clone();
    (other.name, other.take, other.mute) = ("Other".into(), None, false);
    other.clips.clear();
    other.routing.sends.clear();
    b.doc.tracks.push(other);
    let other = b.doc.tracks.len() - 1;
    for member in [main, lane] {
        let mut doc = b.doc.clone();
        let members = BTreeSet::from([member, other]);
        doc.put_group(Group::new(1, "G"), &members, None, false)?;
        let open = play(&doc, &b.project, 48_000)?;
        doc.set_mute(other, true)?;
        assert!(doc.tracks[member].mute && doc.chosen()[member]);
        // The sends go on, so only faders are missing.
        let mut faded = b.doc.clone();
        for i in [main, lane] {
            faded.tracks[i].gain *= f32::from(u8::from(!doc.tracks[i].mute));
        }
        let faded = play(&faded, &b.project, 48_000)?;
        alike(&faded, &play(&doc, &b.project, 48_000)?);
        doc.set_mute(other, false)?;
        assert!(!doc.tracks[member].mute);
        alike(&open, &play(&doc, &b.project, 48_000)?);
        // The button of the lane itself does choose.
        doc.set_mute(member, true)?;
        let all = doc.tracks[main].mute && doc.tracks[lane].mute;
        assert_eq!(doc.chosen()[member], all);
    }
    Ok(())
}
/// The end lies inside the bypass once the delay is frozen.
#[test]
fn a_bypass_that_opens_later_is_heard_behind_a_part_that_is_frozen() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1)])?;
    let echo = [
        ("l_delay", 500.),
        ("l_mix", 100.),
        ("r_delay", 500.),
        ("r_mix", 100.),
    ];
    let mut hall = with("verb", &[("decay", 8.)]);
    let shut = stepped("verb", "bypass", &[(0, 0.), (50_400, 1.), (96_000, 0.)]);
    hall.moves = shut.moves;
    b.doc.tracks[0].inserts = vec![with("moddelay", &echo), hall];
    b.stays_the_same(&[(0, Some(0))], 8.)
}
/// Offsets and noise that starts ahead of the session move the audio of a bus against
/// the clock. A loop still comes round where it does without freezing.
fn heard_in_loop(b: &Bench) -> Result<Vec<Frame>> {
    const LOOP: std::ops::Range<u64> = 20_000..23_000;
    let mut p = b.doc.prepare(&b.project)?;
    let late = p.latency();
    p.set_loop(Some(LOOP))?;
    p.approach(LOOP.start - 5_000);
    let mut out = vec![[0.; 2]; 14_500 + late];
    p.play();
    out.chunks_mut(500).for_each(|part| p.render(part));
    Ok(out.split_off(late))
}

#[test]
fn committed_bus_keeps_the_common_delay_of_later_clips() -> Result<()> {
    for (a, b_delay, bus, moving) in [
        (100, 100, 0, false),
        (-100, -100, 0, false),
        (-100, -100, 500, false),
        (100, 100, -50, false),
        (100, 0, 0, false),
        (100, 100, 0, true),
    ] {
        let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
        for (t, start) in b.doc.tracks.iter_mut().zip([4000, 5000]) {
            t.clips[0].start = start;
            t.routing.output = Some("Bus".into());
        }
        if moving {
            let mut input = send("Bus", 0.5, false);
            input.gain_points = line(&[(0, 0.3), (46_000, 1.)]);
            b.doc.tracks[0].routing.output = None;
            b.doc.tracks[0].routing.sends.push(input);
        }
        b.doc.tracks.push(Track::auxiliary("Bus".into()));
        for (i, offset) in [a, b_delay, bus].into_iter().enumerate() {
            b.doc.set_delay(
                i,
                DelayProps {
                    offset,
                    ..Default::default()
                },
            )?;
        }
        assert_eq!(b.doc.mixed_offset_buses().contains(&2), a != b_delay);
        if a != b_delay {
            let mut nested = b.doc.clone();
            nested.tracks[0].routing.output = None;
            nested.tracks[0]
                .routing
                .sends
                .push(send("Submix", 0.5, false));
            let mut sub = Track::auxiliary("Submix".into());
            sub.routing.output = Some("Bus".into());
            nested.tracks.push(sub);
            assert_eq!(nested.mixed_offset_buses(), BTreeSet::from([2]));
            nested.tracks[3].props.delay.offset = -a;
            assert!(nested.mixed_offset_buses().is_empty());
            nested.tracks[3].props.delay.offset_off = true;
            assert_eq!(nested.mixed_offset_buses(), BTreeSet::from([2]));
            nested.tracks[0].props.delay.offset_off = true;
            assert!(nested.mixed_offset_buses().is_empty());
            nested.tracks[0].props.delay.offset_off = false;
            nested.compensate(false);
            assert!(nested.mixed_offset_buses().is_empty());
        }
        let live = heard_in_loop(&b)?;
        let whole = b.play(1.2)?;
        let options = Commit {
            source: CommitSource::Inactive,
            ..plain([2])
        };
        b.doc.commit_tracks(
            &b.project,
            &mut b.pool,
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        alike(&whole, &b.play(1.2)?);
        let t = &b.doc.tracks[3];
        if a == b_delay && !moving {
            assert_eq!(t.props.delay.offset, bus + a);
            assert_eq!(t.clips[0].start, 4000);
            alike(&live, &heard_in_loop(&b)?);
        } else {
            assert_eq!(t.props.delay.offset, bus);
        }
    }
    Ok(())
}

#[test]
fn freezing_inputs_preserves_mixed_delays_on_a_processed_bus() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 2)])?;
    for (t, start) in b.doc.tracks.iter_mut().zip([0, 4000]) {
        t.clips[0].start = start;
        t.routing.output = Some("Bus".into());
    }
    b.doc.tracks[0].inserts.push(with("trim", &[("gain", -3.)]));
    let mut bus = Track::auxiliary("Bus".into());
    bus.inserts
        .push(with("comp", &[("threshold", -26.), ("ratio", 5.)]));
    b.doc.tracks.push(bus);
    assert_eq!(b.doc.freezable_bus_inputs(2), None);
    for (i, offset) in [100, -50, 300].into_iter().enumerate() {
        b.doc.set_delay(
            i,
            DelayProps {
                offset,
                ..Default::default()
            },
        )?;
    }
    let inputs = b.doc.freezable_bus_inputs(2).unwrap();
    assert_eq!(inputs, [0, 1]);
    let before = b.doc.clone();
    let rejected = |doc: &mut Session| {
        assert_eq!(doc.freezable_bus_inputs(2), None);
        *doc = before.clone();
    };
    b.doc.tracks[1].inserts.push(Insert::new("verb"));
    assert_eq!(b.doc.freezable_bus_inputs(2), Some(vec![0, 1]));
    b.doc = before.clone();
    b.doc.tracks[0].routing.sends.push(send("Bus", 1., true));
    assert_eq!(b.doc.freezable_bus_inputs(2), Some(vec![0, 1]));
    b.doc = before.clone();
    b.doc.set_hidden(&BTreeSet::from([0]), true)?;
    rejected(&mut b.doc);
    b.doc.tracks[1].props.input_only.0 = true;
    rejected(&mut b.doc);
    b.doc.tracks[0].props.groups.insert(1);
    rejected(&mut b.doc);
    for (n, t) in b.doc.tracks[..2].iter_mut().enumerate() {
        t.take = Some(Take {
            group: 1,
            lane: 0,
            side: n as u8 + 1,
        });
    }
    rejected(&mut b.doc);
    b.doc.tracks[2].routing.wide = Some(brotools_engine::Layout::Five);
    rejected(&mut b.doc);
    let live = b.play(1.2)?;
    assert!(live.iter().flatten().any(|s| s.abs() > 0.01));
    let loops = heard_in_loop(&b)?;
    b.freeze(&inputs.into_iter().map(|i| (i, None)).collect::<Vec<_>>())?;
    assert_eq!(b.doc.freezable_bus_inputs(2), None);
    assert_eq!(b.doc.tracks[2], before.tracks[2]);
    b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
    alike(&live, &b.play(1.2)?);
    alike(&loops, &heard_in_loop(&b)?);
    b.doc.unfreeze_tracks(&BTreeSet::from([0, 1]));
    assert_eq!(b.doc, before);
    Ok(())
}
fn heard_after_seek(b: &Bench) -> Result<Vec<Frame>> {
    let mut p = b.doc.prepare(&b.project)?;
    p.play();
    p.render(&mut [[0.; 2]; 1024]);
    p.seek(15337);
    let late = p.latency();
    let mut out = vec![[0.; 2]; 4096 + late];
    p.render(&mut out);
    Ok(out.split_off(late))
}

#[test]
fn delayed_input_effects_keep_their_memory_at_seeks_and_loops() -> Result<()> {
    let mut b = Bench::new(48_000, &[("First", 2), ("Other", 1)])?;
    for (n, t) in b.doc.tracks.iter_mut().enumerate() {
        t.clips[0].start = 2000 + n as u64 * 2500;
        t.routing.output = Some("Live".into());
        t.props.delay.offset = if n == 0 { 120 } else { -135 };
    }
    b.doc.tracks[0].inserts.push(Insert::new("verb"));
    b.doc.tracks[0]
        .inserts
        .push(stepped("trim", "gain", &[(0, 0.4), (21_510, 0.7)]));
    b.doc.tracks[1].inserts.push(with("trim", &[("gain", -5.)]));
    b.doc.tracks[1]
        .inserts
        .push(with("speakertrim", &[("l_level", -3.), ("r_invert", 1.)]));
    let mut bus = Track::auxiliary("Live".into());
    bus.inserts
        .push(with("comp", &[("threshold", -21.), ("ratio", 4.)]));
    b.doc.tracks.push(bus);
    let before = b.doc.clone();
    let live = b.play(2.)?;
    let looped = heard_in_loop(&b)?;
    let late = heard_after_seek(&b)?;
    let inputs = b.doc.freezable_bus_inputs(2).unwrap();
    let freeze = |b: &mut Bench, group: &[usize]| {
        b.doc.freeze_bus_inputs(
            &b.project,
            &mut b.pool,
            2,
            group,
            &Reserved::default(),
            &Watch::default(),
        )
    };
    assert!(freeze(&mut b, &[1]).is_err());
    assert_eq!(b.doc, before);
    freeze(&mut b, &inputs)?;
    assert!(!b.doc.tracks[0].holds_insert(0));
    assert!(!b.doc.tracks[0].holds_insert(1));
    assert!(b.doc.tracks[1].holds_insert(0));
    assert!(b.doc.tracks[1].holds_insert(1));
    assert_eq!(b.doc.tracks[2], before.tracks[2]);
    b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
    alike(&live, &b.play(2.)?);
    alike(&looped, &heard_in_loop(&b)?);
    alike(&late, &heard_after_seek(&b)?);
    b.doc.unfreeze_tracks(&BTreeSet::from([0, 1]));
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn nested_freeze_inputs_follow_cumulative_offsets() -> Result<()> {
    let mut b = Bench::new(48_000, &[("Keys", 2), ("Ambience", 1), ("Vocal", 1)])?;
    b.doc.tracks[0].routing.output = Some("Band".into());
    b.doc.tracks[1].routing.sends.push(send("Band", 0.5, true));
    b.doc.tracks[2].routing.output = Some("Hall".into());
    let mut sub = Track::auxiliary("Band".into());
    sub.inserts
        .push(with("comp", &[("threshold", -18.), ("ratio", 5.)]));
    sub.routing.output = Some("Hall".into());
    b.doc.tracks.push(sub);
    b.doc.tracks.push(Track::auxiliary("Hall".into()));
    for (i, offset) in [100, 100, -50, -150, 20].into_iter().enumerate() {
        b.doc.set_delay(
            i,
            DelayProps {
                offset,
                ..Default::default()
            },
        )?;
    }
    assert_eq!(b.doc.freezable_bus_inputs(4), None);
    b.doc.set_delay(
        3,
        DelayProps {
            offset: 85,
            ..Default::default()
        },
    )?;
    let inputs = b.doc.freezable_bus_inputs(4).unwrap();
    assert_eq!(inputs, [0, 1, 2]);
    let before = b.doc.clone();
    b.doc.tracks[1].inserts.push(Insert::new("verb"));
    assert_eq!(b.doc.freezable_bus_inputs(4), Some(vec![0, 1, 2]));
    b.doc = before.clone();
    // Ambience now reaches Hall dry and through Band. Both paths stay
    // live, and the operator must see exactly one source to be frozen.
    b.doc.tracks[1].routing.output = Some("Hall".into());
    assert_eq!(b.doc.freezable_bus_inputs(4), Some(vec![0, 1, 2]));
    let parallel = b.doc.clone();
    let normal = b.play(1.2)?;
    let looped = heard_in_loop(&b)?;
    let jumped = heard_after_seek(&b)?;
    assert_eq!(b.doc.bus_input_commit(&plain([4])), None);
    let made = b.doc.freeze_bus_inputs(
        &b.project,
        &mut b.pool,
        4,
        &[0, 1, 2],
        &Reserved::default(),
        &Watch::default(),
    )?;
    assert_eq!(made.len(), 3);
    b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
    assert_eq!(b.doc.tracks[3..], parallel.tracks[3..]);
    alike(&normal, &b.play(1.2)?);
    alike(&looped, &heard_in_loop(&b)?);
    alike(&jumped, &heard_after_seek(&b)?);
    b.doc.unfreeze_tracks(&BTreeSet::from([0, 1, 2]));
    assert_eq!(b.doc, parallel);
    b.doc.tracks.push(Track::auxiliary("Other".into()));
    b.doc.tracks[1].routing.sends.push(send("Other", 0.4, true));
    assert_eq!(b.doc.freezable_bus_inputs(4), None);
    assert!(
        b.doc
            .freeze_bus_inputs(
                &b.project,
                &mut b.pool,
                4,
                &[0, 1, 2],
                &Reserved::default(),
                &Watch::default()
            )
            .is_err()
    );
    b.doc = before.clone();
    b.doc.tracks[3].routing.sends.push(send("Band", 1., true));
    assert_eq!(b.doc.freezable_bus_inputs(4), None);
    b.doc = before.clone();
    b.doc.set_hidden(&BTreeSet::from([3]), true)?;
    assert_eq!(b.doc.freezable_bus_inputs(4), None);
    b.doc = before.clone();
    let live = b.play(1.2)?;
    let loops = heard_in_loop(&b)?;
    b.freeze(&inputs.into_iter().map(|i| (i, None)).collect::<Vec<_>>())?;
    b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
    assert_eq!(b.doc.tracks[3..], before.tracks[3..]);
    alike(&live, &b.play(1.2)?);
    alike(&loops, &heard_in_loop(&b)?);
    b.doc.unfreeze_tracks(&BTreeSet::from([0, 1, 2]));
    assert_eq!(b.doc, before);

    // Every tap targets its own immediate parent. The compressor on Band
    // must see the recombined inputs, once, before its own three routes.
    b.doc.tracks[1].routing.output = Some("Band".into());
    let group = &mut b.doc.tracks[3];
    group.routing.sends.push(send("Hall", 0.21, true));
    group.routing.sends.push(send("Hall", 0.32, false));
    group.routing.sends[0].gain_points = line(&[(0, 0.1), (16_330, 0.4), (21_000, 0.9)]);
    let parallel = b.doc.clone();
    for dry_to_master in [false, true] {
        b.doc = parallel.clone();
        if dry_to_master {
            b.doc.tracks[3].routing.output = None;
        }
        let marked = b.doc.clone();
        assert_eq!(
            b.doc.freezable_bus_inputs(4).as_deref(),
            Some(&[0, 1, 2][..])
        );
        let wet = b.play(1.2)?;
        assert!(
            wet.iter()
                .zip(&live)
                .any(|(x, y)| (x[0] - y[0]).abs() > 0.001)
        );
        let seek = heard_after_seek(&b)?;
        let cycle = heard_in_loop(&b)?;
        b.doc.freeze_bus_inputs(
            &b.project,
            &mut b.pool,
            4,
            &[0, 1, 2],
            &Reserved::default(),
            &Watch::default(),
        )?;
        assert_eq!(b.doc.tracks[3..], marked.tracks[3..]);
        b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
        alike(&wet, &b.play(1.2)?);
        alike(&cycle, &heard_in_loop(&b)?);
        alike(&seek, &heard_after_seek(&b)?);
        b.doc.unfreeze_tracks(&BTreeSet::from([0, 1, 2]));
        assert_eq!(b.doc, marked);
    }
    Ok(())
}
#[test]
fn freeze_input_sends_keep_dry_and_delayed_returns() -> Result<()> {
    for (pre, muted, both, direct) in [
        (true, true, false, false),
        (false, false, false, false),
        (true, false, true, false),
        (true, true, false, true),
        (false, false, false, true),
        (true, false, true, true),
    ] {
        let mut b = Bench::new(48_000, &[("Dry", 1), ("Stem", 2)])?;
        let mut bus = Track::auxiliary("Return".into());
        bus.inserts
            .push(with("comp", &[("threshold", -26.), ("ratio", 5.)]));
        b.doc.tracks.push(bus);
        let a = &mut b.doc.tracks[0];
        a.clips[0].start = 3000;
        a.mute = muted;
        a.gain = 0.5;
        a.inserts.push(with("trim", &[("gain", -4.)]));
        if direct {
            a.routing.output = Some("Return".into());
        }
        a.routing.sends.push(send("Return", 0.63, pre));
        if both {
            a.routing.sends.push(send("Return", 0.25, !pre));
        }
        b.doc.tracks[1].clips[0].start = 5100;
        b.doc.tracks[1].routing.output = Some("Return".into());
        for (i, offset) in [100, -50, 300].into_iter().enumerate() {
            b.doc.set_delay(
                i,
                DelayProps {
                    offset,
                    ..Default::default()
                },
            )?;
        }
        let inputs = b.doc.freezable_bus_inputs(2).unwrap();
        assert_eq!(inputs, [0, 1]);
        // Each lane moves over the seek and the loop. Freezing the source
        // must not move those decisions onto the print clock.
        let tap = b.doc.tracks[0].routing.sends.last_mut().unwrap();
        tap.gain_points = line(&[(0, 0.3), (16_250, 1.), (22_119, 0.1)]);
        tap.trim_points = line(&[(0, 0.9), (21_034, 0.2)]);
        tap.pan = Some(Pan {
            left: 0.,
            right: None,
            center: -3.,
        });
        tap.pan_points = [(0, -1.), (16_000, 0.75), (21_000, -0.25)]
            .map(|(frame, left)| brotools_engine::PanPoint {
                frame,
                left,
                right: None,
                step: false,
            })
            .into();
        tap.mute_points = [(0, false), (21_417, true), (22_301, false)]
            .map(|(frame, mute)| brotools_engine::MutePoint { frame, mute })
            .into();
        assert_eq!(b.doc.freezable_bus_inputs(2).as_deref(), Some(&inputs[..]));
        let before = b.doc.clone();
        b.doc.tracks[0].routing.sends[0].surround = Some(Box::default());
        assert_eq!(b.doc.freezable_bus_inputs(2), None);
        b.doc = before.clone();
        b.doc.tracks.push(Track::auxiliary("Other".into()));
        b.doc.tracks[0].routing.output = Some("Other".into());
        assert_eq!(b.doc.freezable_bus_inputs(2), None);
        let freeze = |b: &mut Bench, watch: &Watch| {
            b.doc.freeze_bus_inputs(
                &b.project,
                &mut b.pool,
                2,
                &inputs,
                &Reserved::default(),
                watch,
            )
        };
        let changed = b.doc.clone();
        assert!(freeze(&mut b, &Watch::default()).is_err());
        assert_eq!(b.doc, changed);
        b.doc.tracks[0]
            .routing
            .output
            .clone_from(&before.tracks[0].routing.output);
        b.doc.tracks[0].routing.sends.push(send("Other", 1., true));
        assert_eq!(b.doc.freezable_bus_inputs(2), None);
        b.doc = before.clone();
        let live = b.play(1.2)?;
        assert!(live[3200..4900].iter().flatten().any(|s| s.abs() > 0.01));
        let loops = heard_in_loop(&b)?;
        let seek = heard_after_seek(&b)?;
        let cancelled = Watch::default();
        cancelled.cancel();
        assert!(freeze(&mut b, &cancelled).unwrap_err().is::<Cancelled>());
        assert_eq!(b.doc, before);
        freeze(&mut b, &Watch::default())?;
        b.doc.save_new(&b.project)?;
        b.doc = Session::load(&b.project)?;
        assert_eq!(
            b.doc.tracks[0].routing.output,
            before.tracks[0].routing.output
        );
        assert_eq!(b.doc.tracks[2], before.tracks[2]);
        assert_eq!(
            b.doc.tracks[0].routing.sends,
            before.tracks[0].routing.sends
        );
        alike(&live, &b.play(1.2)?);
        alike(&loops, &heard_in_loop(&b)?);
        alike(&seek, &heard_after_seek(&b)?);
        // A later send edit remains audible without a fresh render.
        let edit = |session: &mut Session| {
            session.tracks[0]
                .routing
                .sends
                .last_mut()
                .unwrap()
                .gain_points = line(&[(0, 0.8), (16_114, 0.01), (22_000, 0.9)]);
        };
        edit(&mut b.doc);
        let moved = heard_after_seek(&b)?;
        assert!(
            moved
                .iter()
                .zip(&seek)
                .any(|(a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) > 0.001)
        );
        b.doc.unfreeze_tracks(&BTreeSet::from([0, 1]));
        let mut expected = before;
        edit(&mut expected);
        assert_eq!(b.doc, expected);
        alike(&moved, &heard_after_seek(&b)?);
    }
    Ok(())
}
#[test]
fn ordinary_commit_keeps_one_shared_delay_after_subgroups_cancel_only_part_of_it() -> Result<()> {
    for (a, group, top) in [(130, -47, 112), (-184, 27, -21), (210, -156, -54)] {
        let mut b = Bench::new(48000, &[("Lead", 1), ("Double", 2)])?;
        for (i, t) in b.doc.tracks.iter_mut().enumerate() {
            t.clips[0].start = 4100 + i as u64 * 2400;
            t.props.delay.offset = if i == 0 { a } else { a + group };
            t.routing.output = Some(if i == 0 { "Stack" } else { "Mix" }.into());
        }
        let mut sub = Track::auxiliary("Stack".into());
        sub.routing.output = Some("Mix".into());
        sub.props.delay.offset = group;
        sub.gain = 0.66;
        sub.routing.sends.push(send("Mix", 0.15, false));
        let mut mix = Track::auxiliary("Mix".into());
        mix.props.delay.offset = top;
        b.doc.tracks.extend([sub, mix]);
        let options = Commit {
            source: CommitSource::Inactive,
            ..plain([3])
        };
        assert_eq!(b.doc.split_commit_count(&options), None);
        assert!(b.doc.mixed_offset_buses().is_empty());
        let before = b.doc.clone();
        let seek = heard_after_seek(&b)?;
        let loops = heard_in_loop(&b)?;
        let normal = b.play(1.2)?;
        let commit = |b: &mut Bench| {
            b.doc.commit_tracks(
                &b.project,
                &mut b.pool,
                &options,
                &Reserved::default(),
                &Watch::default(),
            )
        };
        let made = commit(&mut b)?;
        assert_eq!(made.tracks, BTreeSet::from([4]));
        assert_eq!(b.doc.tracks[4].props.delay.offset, a + group + top);
        assert_eq!(b.doc.tracks[4].clips[0].start, 4100);
        alike(&normal, &b.play(1.2)?);
        alike(&seek, &heard_after_seek(&b)?);
        alike(&loops, &heard_in_loop(&b)?);
        b.doc = before.clone();
        let selection = Commit {
            range: Some(4400..12_000),
            ..options.clone()
        };
        b.doc.commit_tracks(
            &b.project,
            &mut b.pool,
            &selection,
            &Reserved::default(),
            &Watch::default(),
        )?;
        assert_eq!(b.doc.tracks[4].props.delay.offset, top);
        b.doc = before;
        b.doc.tracks[2].gain_points = line(&[(0, 0.4), (8224, 1.)]);
        commit(&mut b)?;
        assert_eq!(b.doc.tracks[4].props.delay.offset, top);
    }
    Ok(())
}

#[test]
fn committed_inputs_keep_one_live_compressor_through_seeks_and_loops() -> Result<()> {
    for (tapped, main, via_mix) in [
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        let mut b = Bench::new(48000, &[("A", 1), ("B", 2), ("C", 1)])?;
        for (i, t) in b.doc.tracks.iter_mut().enumerate() {
            t.clips[0].start = 2400 + i as u64 * 1800;
            t.props.delay.offset = [120, -135, 120][i];
            t.gain = 0.65;
            if tapped && i == 1 {
                t.routing.sends.push(send("Bus", 0.7, true));
                t.routing.sends.push(send("Bus", 0.21, false));
                if main {
                    t.routing.output = Some("Bus".into());
                }
            } else {
                t.routing.output = Some("Bus".into());
            }
        }
        b.doc.tracks[0].inserts.push(with("trim", &[("gain", -3.)]));
        let mut bus = Track::auxiliary("Bus".into());
        bus.props.delay.offset = 270;
        bus.inserts
            .push(with("comp", &[("threshold", -26.), ("ratio", 5.)]));
        bus.gain_points = line(&[(0, 0.23), (19_300, 0.9), (21_750, 0.1)]);
        if via_mix {
            bus.routing.output = Some("Mix".into());
        }
        b.doc.tracks.push(bus.clone());
        if via_mix {
            let mut sum = Track::auxiliary("Mix".into());
            sum.props.delay.offset = -93;
            sum.inserts.push(with("trim", &[("gain", -4.)]));
            sum.routing.output = Some("Print".into());
            b.doc.tracks.push(sum);
            let mut print = Track::auxiliary("Print".into());
            print.props.delay.offset = 75;
            print.inserts.push(with("comp", &[("threshold", -20.)]));
            b.doc.tracks.push(print);
        }
        let options = plain([3]);
        assert_eq!(b.doc.split_commit_count(&options), None);
        assert_eq!(b.doc.bus_input_commit(&options), Some((vec![0, 1, 2], 2)));
        let live = b.play(1.2)?;
        let seek = heard_after_seek(&b)?;
        let loops = heard_in_loop(&b)?;
        let before = b.doc.clone();
        if via_mix {
            for route in [
                "inactive",
                "return cycle",
                "parallel tap",
                "missing output",
                "back to bus",
            ] {
                let mut other = before.clone();
                other.tracks.push(Track::auxiliary("Third".into()));
                let last = &mut other.tracks[5];
                match route {
                    "inactive" => last.props.inactive = true,
                    "return cycle" => last.routing.output = Some("Mix".into()),
                    "missing output" => last.routing.output = Some("Missing".into()),
                    "back to bus" => last.routing.output = Some("Bus".into()),
                    _ => last.routing.sends.push(send("Third", 0.4, true)),
                }
                assert_eq!(other.freezable_bus_inputs(3), None, "{route}");
                assert_eq!(other.bus_input_commit(&options), None, "{route}");
            }
            assert_eq!(b.doc.freezable_bus_inputs(3), Some(vec![0, 1, 2]));
            b.doc.freeze_bus_inputs(
                &b.project,
                &mut b.pool,
                3,
                &[0, 1, 2],
                &Reserved::default(),
                &Watch::default(),
            )?;
            assert_eq!(b.doc.tracks[3..], before.tracks[3..]);
            alike(&live, &b.play(1.2)?);
            alike(&seek, &heard_after_seek(&b)?);
            alike(&loops, &heard_in_loop(&b)?);
            b.doc.unfreeze_tracks(&BTreeSet::from([0, 1, 2]));
            assert_eq!(b.doc, before);
        }
        let commit = |b: &mut Bench, watch: &Watch| {
            b.doc.commit_bus_inputs(
                &b.project,
                &mut b.pool,
                &options,
                &[0, 1, 2],
                &Reserved::default(),
                watch,
            )
        };
        b.doc.tracks[0].gain_points = line(&[(0, 1.), (1600, 0.2)]);
        assert_eq!(b.doc.bus_input_commit(&options), None);
        assert!(commit(&mut b, &Watch::default()).is_err());
        b.doc = before.clone();
        let stop = Watch::default();
        stop.cancel();
        assert!(commit(&mut b, &stop).unwrap_err().is::<Cancelled>());
        assert_eq!(b.doc, before);
        let made = commit(&mut b, &Watch::default())?;
        assert_eq!(made.tracks, BTreeSet::from([4, 5]));
        assert_eq!(b.doc.tracks[3], bus);
        assert_eq!(b.doc.tracks[6..], before.tracks[4..]);
        assert_eq!(b.doc.tracks[1].props.inactive, main);
        if main {
            assert_eq!(b.doc.tracks[1].routing, before.tracks[1].routing);
        } else {
            assert!(b.doc.tracks[1].routing.sends.is_empty());
        }
        for (t, offset) in b.doc.tracks[4..6].iter().zip([-135, 120]) {
            assert_eq!(t.props.delay.offset, offset);
            assert_eq!(t.routing.output.as_deref(), Some("Bus"));
            assert!(t.inserts.is_empty());
        }
        b.doc.save_new(&b.project)?;
        b.doc = Session::load(&b.project)?;
        alike(&live, &b.play(1.2)?);
        alike(&seek, &heard_after_seek(&b)?);
        alike(&loops, &heard_in_loop(&b)?);
        b.doc.tracks[3].inserts.clear();
        let changed = b.play(1.2)?;
        assert!(
            live.iter()
                .zip(&changed)
                .any(|(a, b)| (a[0] - b[0]).abs() > 0.001)
        );
        b.doc = before;
        b.doc.tracks[3].inserts.clear();
        alike(&changed, &b.play(1.2)?);
    }
    Ok(())
}

#[test]
fn split_commit_keeps_mixed_input_delays_across_loop_turns() -> Result<()> {
    for (a, other, bus, source) in [
        (100, 0, 0, CommitSource::Inactive),
        (-100, 0, 0, CommitSource::Mute),
        (100, -50, 0, CommitSource::Inactive),
        (100, 30, 500, CommitSource::HideInactive),
    ] {
        let mut b = Bench::new(48_000, &[("A", 1), ("B", 2), ("C", 1)])?;
        for (t, start) in b.doc.tracks.iter_mut().zip([4000, 5000, 6000]) {
            t.clips[0].start = start;
            t.routing.output = Some("Bus".into());
            t.gain = 0.75;
        }
        b.doc.tracks.push(Track::auxiliary("Bus".into()));
        for (i, offset) in [a, other, a, bus].into_iter().enumerate() {
            b.doc.set_delay(
                i,
                DelayProps {
                    offset,
                    ..Default::default()
                },
            )?;
        }
        let live = heard_in_loop(&b)?;
        let whole = b.play(1.2)?;
        let options = Commit {
            source,
            ..plain([3])
        };
        assert_eq!(b.doc.split_commit_count(&options), Some(2));
        let made = b.doc.commit_split_offsets(
            &b.project,
            &mut b.pool,
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        assert_eq!(made.tracks.len(), 2);
        let offsets: BTreeSet<_> = made
            .tracks
            .iter()
            .map(|&i| b.doc.tracks[i].props.delay.offset)
            .collect();
        assert_eq!(offsets, BTreeSet::from([a + bus, other + bus]));
        b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
        alike(&whole, &b.play(1.2)?);
        alike(&live, &heard_in_loop(&b)?);
    }
    Ok(())
}

#[test]
fn split_commit_isolates_static_sends_and_keeps_the_master_feed() -> Result<()> {
    for (pre, mute, offset, other, source, trim) in [
        (true, true, 100, -50, CommitSource::Mute, false),
        (true, false, -75, 100, CommitSource::Inactive, false),
        (false, false, 100, 0, CommitSource::HideInactive, false),
        (true, false, 100, -50, CommitSource::Inactive, true),
    ] {
        let mut b = Bench::new(48000, &[("Dry", 1), ("Direct", 2)])?;
        let mut feed = send("Bus", 0.63, pre);
        feed.pan = Some(Pan {
            left: 0.5,
            right: None,
            center: -3.,
        });
        let t = &mut b.doc.tracks[0];
        t.routing.sends.push(feed);
        t.mute = mute;
        t.gain = 0.45;
        t.clips[0].start = 3000;
        t.props.delay.offset = offset;
        b.doc.tracks[1].routing.output = Some("Bus".into());
        b.doc.tracks[1].clips[0].start = 5100;
        b.doc.tracks[1].props.delay.offset = other;
        if trim {
            b.doc.tracks[0].inserts.push(with("trim", &[("gain", -4.)]));
            b.doc.tracks[1]
                .inserts
                .push(with("trim", &[("gain", 2.), ("invert", 1.)]));
        }
        let mut bus = Track::auxiliary("Bus".into());
        bus.gain = 0.8;
        b.doc.tracks.push(bus);
        let options = Commit {
            source,
            ..plain([2])
        };
        assert_eq!(b.doc.split_commit_count(&options), Some(2));
        let clean = b.doc.clone();
        b.doc.tracks[0].routing.sends[0].gain_points = line(&[(0, 0.5), (9600, 1.)]);
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = clean.clone();
        b.doc.tracks[0].routing.sends[0].trim_points = line(&[(0, 0.5)]);
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = clean.clone();
        b.doc.tracks[0].routing.sends.push(send("Bus", 0.26, !pre));
        assert_eq!(b.doc.split_commit_count(&options), Some(2));
        let paired = b.doc.clone();
        b.doc.tracks[0].routing.sends[1].gain_points = line(&[(0, 0.5), (9600, 1.)]);
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = paired.clone();
        b.doc.tracks.push(Track::auxiliary("Other".into()));
        b.doc.tracks[0].routing.sends[1].bus = "Other".into();
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = clean.clone();
        b.doc.tracks[0].props.delay.offset_off = true;
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = clean.clone();
        b.doc.tracks[0].routing.output = Some("Bus".into());
        assert_eq!(b.doc.split_commit_count(&options), Some(2));
        let parallel = b.doc.clone();
        b.doc = if trim || mute {
            parallel
        } else if pre {
            paired
        } else {
            clean
        };
        let send_count = b.doc.tracks[0].routing.sends.len();
        let live = b.play(1.2)?;
        let loops = heard_in_loop(&b)?;
        let after_seek = |b: &Bench| -> Result<Vec<Frame>> {
            let mut player = b.doc.prepare(&b.project)?;
            player.play();
            player.render(&mut [[0.; 2]; 512]);
            player.seek(12_345);
            let late = player.latency();
            let mut out = vec![[0.; 2]; 1024 + late];
            player.render(&mut out);
            Ok(out.split_off(late))
        };
        let sought = after_seek(&b)?;
        assert!(sought.iter().flatten().any(|s| s.abs() > 0.01));
        // Before the direct track starts, even a muted pre-fader
        // source must reach the bus with its own pan.
        assert!(live[3200..4900].iter().any(|x| x[1].abs() > 0.01));
        let made = b.doc.commit_split_offsets(
            &b.project,
            &mut b.pool,
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        assert_eq!(made.tracks.len(), 2);
        b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
        assert_eq!(
            b.doc.tracks[0].routing.output.as_deref(),
            (trim || mute).then_some("Bus")
        );
        assert_eq!(b.doc.tracks[0].routing.sends.len(), send_count);
        alike(&sought, &after_seek(&b)?);
        alike(&live, &b.play(1.2)?);
        alike(&loops, &heard_in_loop(&b)?);
    }
    Ok(())
}
#[test]
fn split_commit_carries_cumulative_offsets_through_one_destination_subgroups() -> Result<()> {
    for (first, second, top) in [(75, -110, 200), (-112, 215, -85)] {
        let mut b = Bench::new(48000, &[("Room", 1), ("Direct", 2), ("Vox", 1)])?;
        for (i, t) in b.doc.tracks.iter_mut().enumerate() {
            t.clips[0].start = 2400 + i as u64 * 1700;
            t.props.delay.offset = [147, 147 + first + second, -204][i];
            t.routing.output = Some(if i == 1 { "Bus" } else { "Sub" }.into());
        }
        if first < 0 {
            // The master is None. Both sends share the same upstream edge.
            let room = &mut b.doc.tracks[0];
            room.routing.output = None;
            room.routing.sends.push(send("Sub", 0.4, true));
            room.routing.sends.push(send("Sub", 0.11, false));
        }
        let mut sub = Track::auxiliary("Sub".into());
        sub.props.delay.offset = first;
        sub.gain = 0.5;
        sub.routing.output = Some("Middle".into());
        sub.routing.sends.push(send("Middle", 0.4, true));
        sub.routing.sends.push(send("Middle", 0.19, false));
        // A different fixed factor on each channel has no history to restart.
        b.doc.tracks[0]
            .inserts
            .push(with("balance", &[("position", 0.35)]));
        b.doc.tracks[1]
            .inserts
            .push(with("speakertrim", &[("l_invert", 1.), ("r_level", -4.)]));
        sub.inserts
            .push(with("speakertrim", &[("l_level", -5.), ("r_invert", 1.)]));
        sub.inserts.push(with("trim", &[("gain", -2.)]));
        sub.inserts.push(with("balance", &[("position", -0.3)]));
        let mut middle = Track::auxiliary("Middle".into());
        middle.inserts.push(with("balance", &[("position", 0.2)]));
        middle.props.delay.offset = second;
        middle.routing.output = Some("Bus".into());
        middle.gain = 0.72;
        let mut bus = Track::auxiliary("Bus".into());
        bus.props.delay.offset = top;
        b.doc.tracks.extend([sub, middle, bus]);
        let options = plain([5]);
        let before = b.doc.clone();
        assert_eq!(b.doc.split_commit_count(&options), Some(2));
        assert_eq!(b.doc.bus_input_commit(&options), Some((vec![1, 4], 2)));
        for n in [0, 1, 3, 4] {
            b.doc.tracks[n].inserts.push(stepped(
                "speakertrim",
                "r_level",
                &[(0, 0.15), (20_000, 0.72)],
            ));
            assert_eq!(b.doc.split_commit_count(&options), None);
            assert_eq!(b.doc.bus_input_commit(&options), None);
            b.doc = before.clone();
            b.doc.tracks[n].inserts.push(stepped(
                "balance",
                "position",
                &[(0, 0.3), (12_000, 0.95)],
            ));
            assert_eq!(b.doc.split_commit_count(&options), None);
            assert_eq!(b.doc.bus_input_commit(&options), None);
            b.doc = before.clone();
            b.doc.tracks[n].gain_points = line(&[(0, 0.1), (2441, 0.5)]);
            assert_eq!(b.doc.split_commit_count(&options), None);
            b.doc = before.clone();
            b.doc.tracks[n].inserts.push(Insert::new("comp"));
            assert_eq!(b.doc.split_commit_count(&options), None);
            b.doc = before.clone();
        }
        b.doc.tracks[3].routing.sends[1].gain_points = line(&[(0, 0.25), (8_000, 0.4)]);
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = before.clone();
        b.doc.tracks[3].routing.sends[1].bus = "Bus".into();
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = before.clone();
        b.doc.tracks[4].props.delay.offset = 16_383;
        assert_eq!(b.doc.split_commit_count(&options), None);
        b.doc = before.clone();
        let live = b.play(1.2)?;
        let seek = heard_after_seek(&b)?;
        let turns = heard_in_loop(&b)?;
        assert!(turns.iter().flatten().any(|x| x.abs() > 0.01));
        let mut processed = before.clone();
        processed.tracks[5]
            .inserts
            .push(with("comp", &[("threshold", -28.), ("ratio", 4.)]));
        processed.tracks[5].gain_points = line(&[(0, 0.15), (17990, 0.67), (21500, 0.36)]);
        b.doc = processed.clone();
        let wet = b.play(1.2)?;
        let sought = heard_after_seek(&b)?;
        let loops = heard_in_loop(&b)?;
        let live_commit = |b: &mut Bench, approved: &[usize]| {
            b.doc.commit_bus_inputs(
                &b.project,
                &mut b.pool,
                &options,
                approved,
                &Reserved::default(),
                &Watch::default(),
            )
        };
        assert!(live_commit(&mut b, &[0, 1, 2]).is_err());
        assert_eq!(b.doc, processed);
        let printed = live_commit(&mut b, &[1, 4])?;
        assert_eq!(printed.tracks, BTreeSet::from([6, 7]));
        assert_eq!(b.doc.tracks[..1], processed.tracks[..1]);
        assert_eq!(b.doc.tracks[2..4], processed.tracks[2..4]);
        assert!(b.doc.tracks[1].props.inactive && b.doc.tracks[4].props.inactive);
        assert_eq!(b.doc.tracks[5], processed.tracks[5]);
        b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
        alike(&wet, &b.play(1.2)?);
        alike(&sought, &heard_after_seek(&b)?);
        alike(&loops, &heard_in_loop(&b)?);
        b.doc = before;
        let done = b.doc.commit_split_offsets(
            &b.project,
            &mut b.pool,
            &options,
            &Reserved::default(),
            &Watch::default(),
        )?;
        let delays: BTreeSet<_> = done
            .tracks
            .iter()
            .map(|&i| b.doc.tracks[i].props.delay.offset)
            .collect();
        assert_eq!(
            delays,
            BTreeSet::from([147 + first + second + top, -204 + first + second + top])
        );
        b.doc = serde_json::from_slice(&serde_json::to_vec(&b.doc)?)?;
        alike(&live, &b.play(1.2)?);
        alike(&seek, &heard_after_seek(&b)?);
        alike(&turns, &heard_in_loop(&b)?);
    }
    Ok(())
}

#[test]
fn split_commit_refuses_processing_and_partial_selections_before_render() -> Result<()> {
    let mut b = Bench::new(48_000, &[("A", 1), ("B", 1)])?;
    for t in &mut b.doc.tracks {
        t.routing.output = Some("Bus".into());
    }
    b.doc.tracks.push(Track::auxiliary("Bus".into()));
    let options = plain([2]);
    assert_eq!(b.doc.split_commit_count(&options), None);
    b.doc.set_delay(
        0,
        DelayProps {
            offset: 100,
            ..Default::default()
        },
    )?;
    assert_eq!(b.doc.split_commit_count(&options), Some(2));
    assert_eq!(
        b.doc.split_commit_count(&Commit {
            range: Some(10..100),
            ..options.clone()
        }),
        None
    );
    b.doc.tracks[0]
        .inserts
        .push(stepped("trim", "gain", &[(0, 0.), (5000, 1.)]));
    assert_eq!(b.doc.split_commit_count(&options), None);
    b.doc.tracks[0].inserts = vec![Insert::new("comp")];
    assert_eq!(b.doc.split_commit_count(&options), None);
    b.doc.tracks[0].inserts.clear();
    b.doc.tracks[2].inserts.push(Insert::new("trim"));
    assert_eq!(b.doc.split_commit_count(&options), None);
    b.doc.tracks[2].inserts.clear();
    b.doc.tracks[0].gain_points = line(&[(0, 0.3), (46_000, 1.)]);
    assert_eq!(b.doc.split_commit_count(&options), None);
    b.doc.tracks[0].gain_points = Default::default();
    let files = b.dir.path().read_dir()?.count();
    let before = b.doc.clone();
    let delete = Commit {
        source: CommitSource::Delete,
        ..options.clone()
    };
    let error = b
        .doc
        .commit_split_offsets(
            &b.project,
            &mut b.pool,
            &delete,
            &Reserved::default(),
            &Watch::default(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("still uses Bus"));
    assert_eq!(b.doc, before);
    assert_eq!(b.dir.path().read_dir()?.count(), files);
    b.doc.tracks[2].inserts.push(Insert::new("limiter"));
    let prior = b.doc.clone();
    assert!(
        b.doc
            .commit_split_offsets(
                &b.project,
                &mut b.pool,
                &options,
                &Reserved::default(),
                &Watch::default()
            )
            .is_err()
    );
    assert_eq!(b.doc, prior);
    assert_eq!(b.dir.path().read_dir()?.count(), files);
    Ok(())
}

#[test]
fn a_loop_over_a_frozen_bus_comes_round_in_time() -> Result<()> {
    for (source, bus_offset, noise) in [
        (-100, 100, false),
        (0, 0, true),
        (100, 0, false),
        (0, 500, true),
    ] {
        let mut b = Bench::new(48_000, &[("A", 1)])?;
        b.doc.tracks[0].clips[0].start = 40;
        b.doc.tracks[0].routing.output = Some("Bus".into());
        let mut bus = Track::auxiliary("Bus".into());
        if noise {
            b.doc.tracks[0].inserts = vec![Insert::new("limiter")];
            bus.inserts = vec![with("tape", &[("noise", -60.)])];
        }
        b.doc.tracks.push(bus);
        for (track, offset) in [(0, source), (1, bus_offset)] {
            let to = DelayProps {
                offset,
                ..Default::default()
            };
            b.doc.set_delay(track, to)?;
        }
        let start = |b: &Bench| -> Result<Vec<Frame>> {
            let mut player = b.doc.prepare(&b.project)?;
            let mut out = vec![[0.; 2]; 1100 + player.latency()];
            player.play();
            player.render(&mut out);
            Ok(out.split_off(player.latency()))
        };
        let initial = start(&b)?;
        let live = heard_in_loop(&b)?;
        b.freeze(&[(1, None)])?;
        if noise && bus_offset == 500 {
            let first = start(&b)?;
            let mut again = b.doc.prepare(&b.project)?;
            again.play();
            again.seek(12000);
            again.render(&mut [[0.; 2]; 1400]);
            again.seek(0);
            let mut after = vec![[0.; 2]; 1100 + again.latency()];
            again.render(&mut after);
            assert_eq!(&after[again.latency()..], &first);
            assert!(initial[422..500].iter().any(|f| f[0].abs() > 1e-6));
            for (n, (a, b)) in initial.iter().zip(first).enumerate() {
                assert!((a[0] - b[0]).abs() < 1e-5, "start {a:?} {b:?} at {n}");
            }
        }
        let frozen = heard_in_loop(&b)?;
        for (n, (a, b)) in live.iter().zip(&frozen).enumerate() {
            // A plug-in that is live still rings for a few frames after a jump.
            let rings = noise
                && n.checked_sub(bus_offset as usize).is_some_and(|heard| {
                    heard < 8 || heard >= 8_000 && (heard - 8_000) % 3_000 < 8
                });
            assert!(rings || (a[0] - b[0]).abs() < 0.03, "{a:?} {b:?} at {n}");
        }
    }
    Ok(())
}
