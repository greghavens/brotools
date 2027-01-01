//! Clip commands, checked against samples that carry their own position.
use brotools_engine::timecode::Rate;
use brotools_engine::{
    Clip, Clips, FadeShape, Fades, GainPoint, History, Locked, LoopTo, MediaPool, Naming, Quiet,
    Result, Session, Side, Snap, Strip, Take, Track, Trim, Unloop, midi::Grid,
};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const LONG: u64 = 4_000;
const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

fn write(path: &Path, rate: u32, samples: impl Iterator<Item = f32>) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for x in samples {
        writer.write_sample(x)?;
    }
    Ok(writer.finalize()?)
}
/// Frame of the recording as a sample value.
fn mark(n: u64) -> f32 {
    (n + 1) as f32 / 65_536.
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
struct Bench {
    dir: tempfile::TempDir,
    path: PathBuf,
    pool: MediaPool,
    doc: Session,
}
/// A stereo pair of split recordings, and a mono track that no test edits
/// unless it says so. The right side sits ten frames later in its recording.
fn bench(rate: u32, spans: &[(u64, u64, u64)]) -> Result<Bench> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.brotools");
    write(&dir.path().join("L.wav"), rate, (0..LONG).map(mark))?;
    write(&dir.path().join("R.wav"), rate, (0..LONG).map(|n| -mark(n)))?;
    write(&dir.path().join("M.wav"), rate, (0..LONG).map(mark))?;
    let track = |name: &str, side: u8, shift: u64| {
        let mut track = Track::auxiliary(name.into());
        track.routing.auxiliary = false;
        track.balance = [0., -1., 1.][usize::from(side)];
        track.take = (side > 0).then_some(Take {
            group: 1,
            lane: 0,
            side,
        });
        let row = spans.iter().map(|s| (s.0, s.1 + shift, s.2));
        let media = format!("{name}.wav");
        track.clips = row.map(|(s, o, f)| clip(&media, s, o, f)).collect();
        track
    };
    let mut mono = track("M", 0, 0);
    mono.clips = vec![clip("M.wav", 0, 0, LONG)];
    let doc = Session {
        grouping: Default::default(),
        timecode: Default::default(),
        pan_depth: Default::default(),
        bit_depth: Default::default(),
        song: None,
        split_stereo: false,
        bar_offset: 0,
        container: Default::default(),
        outputs: vec![],
        loose: vec![],
        video: None,
        version: 1,
        locations: vec![],
        minimum_frames: Some(2 * LONG),
        sample_rate: rate,
        tracks: vec![track("L", 1, 0), track("R", 2, 10), mono],
    };
    Ok(Bench {
        dir,
        path,
        pool: MediaPool::default(),
        doc,
    })
}
impl Bench {
    fn render(&mut self, tracks: &[usize]) -> Result<Vec<[f32; 2]>> {
        let mut doc = self.doc.clone();
        for (i, track) in doc.tracks.iter_mut().enumerate() {
            track.mute = !tracks.contains(&i);
        }
        let mut player = doc.audition(&self.path, &mut self.pool)?;
        let mut out = vec![[0.; 2]; player.end() as usize];
        player.play();
        for part in out.chunks_mut(117) {
            player.render(part);
        }
        Ok(out)
    }
    /// The recording frame heard on both sides at each position. Checks that
    /// the sides agree and that gain is unity.
    fn heard(&mut self) -> Result<Vec<Option<u64>>> {
        let out = self.render(&[0, 1])?;
        let frame = |x: f32| (x != 0.).then(|| (x * 65_536.) as u64 - 1);
        let rows = out.iter().map(|[l, r]| {
            let (l, r) = (frame(*l), frame(-*r));
            assert_eq!(l.map(|l| l + 10), r, "sides apart");
            l
        });
        Ok(rows.collect())
    }
    fn pair(&self) -> BTreeSet<usize> {
        self.doc.linked([0])
    }
}
fn spans(doc: &Session) -> Vec<(u64, u64, u64)> {
    let row = |t: usize| {
        let clips = doc.tracks[t].clips.iter();
        clips.map(|c| (c.start, c.offset, c.frames)).collect()
    };
    let (left, right): (Vec<_>, Vec<_>) = (row(0), row(1));
    let moved = right
        .iter()
        .map(|&(s, o, f): &(u64, u64, u64)| (s, o - 10, f));
    assert!(left.iter().copied().eq(moved), "{left:?} {right:?}");
    left
}
fn sorted(doc: &Session) -> Vec<(u64, u64, u64)> {
    let mut out = spans(doc);
    out.sort_unstable();
    out
}
fn at(clips: &[usize]) -> Clips {
    clips.iter().map(|&c| (0, c)).collect()
}

#[test]
fn trims_reach_the_cursor_and_the_selection() -> Result<()> {
    let mut b = bench(48_000, &[(100, 50, 200), (400, 0, 100)])?;
    let pair = b.pair();
    let first = b.doc.clone();
    b.doc.trim_clips(&BTreeSet::from([1]), Trim::StartTo(150))?;
    assert_eq!(spans(&b.doc)[0], (150, 100, 150));
    b.doc.trim_clips(&pair, Trim::EndTo(200))?;
    assert_eq!(spans(&b.doc), [(150, 100, 50), (400, 0, 100)]);
    b.doc = first.clone();
    b.doc.trim_clips(&pair, Trim::To(250..450))?;
    assert_eq!(spans(&b.doc), [(250, 200, 50), (400, 0, 50)]);
    let heard = b.heard()?;
    assert_eq!(
        (heard[249], heard[250], heard[299]),
        (None, Some(200), Some(249))
    );
    for refused in [Trim::StartTo(350), Trim::EndTo(100), Trim::To(320..380)] {
        b.doc = first.clone();
        assert!(b.doc.trim_clips(&pair, refused).is_err());
        assert_eq!(b.doc, first);
    }
    Ok(())
}
#[test]
fn fades_follow_a_trimmed_edge_and_must_fit() -> Result<()> {
    let mut b = bench(48_000, &[(100, 50, 200)])?;
    for t in [0, 1] {
        let clip = &mut b.doc.tracks[t].clips[0];
        clip.fades = Some(Fades {
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::EqualPower,
            first: clip.offset,
            end: clip.offset + 200,
            fade_in: 40,
            fade_out: 30,
        });
    }
    let pair = b.pair();
    let first = b.doc.clone();
    b.doc.trim_clips(&pair, Trim::To(150..250))?;
    let fades = b.doc.tracks[1].clips[0].fades.unwrap();
    assert_eq!((fades.first, fades.end, fades.fade_in), (110, 210, 40));
    b.render(&[0, 1])?;
    b.doc = first.clone();
    let error = b.doc.trim_clips(&pair, Trim::To(150..180)).unwrap_err();
    assert!(error.to_string().contains("fade"));
    assert_eq!(b.doc, first);
    // A cut leaves the ramp with the front half, wherever the back is trimmed.
    b.doc.separate_range(&pair, 200..210)?;
    b.doc.trim_clips(&pair, Trim::StartTo(205))?;
    assert_eq!(b.doc.tracks[0].clips[1].fades.unwrap().first, 50);
    Ok(())
}
#[test]
fn cuts_heal_until_a_side_has_moved() -> Result<()> {
    let mut b = bench(48_000, &[(100, 50, 200)])?;
    let pair = b.pair();
    let first = b.doc.clone();
    let before = b.render(&[0, 1])?;
    b.doc.separate_range(&pair, 150..220)?;
    b.doc.separate_range(&pair, 180..200)?;
    assert_eq!(spans(&b.doc).len(), 5);
    assert_eq!(b.render(&[0, 1])?, before);
    let cut = b.doc.clone();
    assert_eq!(b.doc.heal_separation(&pair, 140..160)?, 1);
    b.doc = cut.clone();
    assert_eq!(b.doc.heal_separation(&pair, 100..300)?, 4);
    assert_eq!(b.doc, first);
    b.doc = cut.clone();
    b.doc.nudge_clips(&at(&[1]), 5)?;
    b.doc.set_clip_gain(&at(&[4]), 0.5)?;
    let moved = b.doc.clone();
    assert!(b.doc.heal_separation(&pair, 140..160).is_err());
    assert_eq!(b.doc, moved);
    // Clip 1 lies over the seam it left, and clip 4 has another gain.
    assert_eq!(b.doc.heal_separation(&pair, 100..300)?, 1);
    Ok(())
}
#[test]
fn moves_cover_and_uncover_what_lies_below() -> Result<()> {
    for rate in RATES {
        let mut b = bench(rate, &[(100, 0, 100), (300, 1_000, 100)])?;
        let mono = b.render(&[2])?;
        let before = b.render(&[0, 1])?;
        b.doc.nudge_clips(&Clips::from([(1, 0)]), 150)?;
        assert_eq!(spans(&b.doc), [(250, 0, 100), (300, 1_000, 100)]);
        let heard = b.heard()?;
        assert_eq!(heard[349], Some(99));
        assert_eq!(heard[350], Some(1_050));
        b.doc.nudge_clips(&at(&[0]), -150)?;
        assert_eq!(b.render(&[0, 1])?, before);
        assert_eq!(b.render(&[2])?, mono);
        // The other clip on top now, then below again.
        b.doc.nudge_clips(&at(&[1]), -150)?;
        assert_eq!(b.heard()?[150], Some(1_000));
        assert!(b.doc.send_to_back(&at(&[1]))?);
        assert_eq!(b.heard()?[199], Some(99));
        assert!(b.doc.bring_to_front(&at(&[1]))?);
        assert_eq!(b.heard()?[199], Some(1_049));
        assert!(!b.doc.bring_to_front(&at(&[1]))?);
    }
    let mut b = bench(48_000, &[(100, 0, 100)])?;
    let first = b.doc.clone();
    assert!(b.doc.nudge_clips(&at(&[0]), -101).is_err());
    assert!(b.doc.nudge_clips(&at(&[7]), 1).is_err());
    assert_eq!(b.doc, first);
    Ok(())
}
#[test]
fn overlapping_selections_stack_against_the_next_clip() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 100), (50, 1_000, 100), (100, 2_000, 100)])?;
    b.doc.bring_to_front(&at(&[0, 1, 2]))?;
    let heard = b.heard()?;
    assert_eq!(
        (heard[99], heard[149], heard[150]),
        (Some(99), Some(1_099), Some(2_050))
    );
    b.doc.send_to_back(&at(&[0, 1, 2]))?;
    let heard = b.heard()?;
    assert_eq!((heard[50], heard[100]), (Some(1_000), Some(2_000)));
    Ok(())
}
#[test]
fn crossfades_sum_whatever_the_layers() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 100), (60, 1_000, 100)])?;
    for t in [0, 1] {
        b.doc.tracks[t].crossfade(None, FadeShape::Linear)?;
    }
    let before = b.render(&[0, 1])?;
    assert!(!b.doc.bring_to_front(&at(&[1]))?);
    for t in [0, 1] {
        b.doc.tracks[t].clips[1].props.layer = 3;
    }
    assert_eq!(b.render(&[0, 1])?, before);
    // Moved together they stay joined. Alone, one covers the other.
    b.doc.nudge_clips(&at(&[0, 1]), 10)?;
    assert_eq!(b.render(&[0, 1])?[10..], before[..before.len() - 10]);
    Ok(())
}
#[test]
fn shifts_cut_the_selection_free() -> Result<()> {
    let mut b = bench(96_000, &[(100, 0, 200)])?;
    let pair = b.pair();
    assert_eq!(b.doc.shift_range(&pair, 150..200, 500)?, 650..700);
    let expected = [(100, 0, 50), (200, 100, 100), (650, 50, 50)];
    assert_eq!(sorted(&b.doc), expected);
    let kept = b.doc.clone();
    assert!(b.doc.shift_range(&pair, 100..150, -101).is_err());
    assert!(b.doc.shift_range(&pair, 400..500, 1).is_err());
    assert_eq!(b.doc, kept);
    Ok(())
}
#[test]
fn snapping_butts_clips_together() -> Result<()> {
    let base = [(0, 0, 50), (100, 100, 50), (170, 200, 20), (400, 300, 50)];
    let mut b = bench(48_000, &base)?;
    let first = b.doc.clone();
    let mut go = |to, expected: [u64; 2]| -> Result<()> {
        b.doc = first.clone();
        b.doc.snap_clips(&at(&[1, 2]), to)?;
        assert_eq!([spans(&b.doc)[1].0, spans(&b.doc)[2].0], expected);
        Ok(())
    };
    go(Snap::Previous, [50, 120])?;
    go(Snap::Next, [310, 380])?;
    go(Snap::Start(7), [7, 77])?;
    go(Snap::End(200), [110, 180])?;
    go(Snap::Sync(7), [7, 77])?;
    b.doc = first.clone();
    b.doc.set_sync_point(&BTreeSet::from([1]), 120)?;
    b.doc.snap_clips(&at(&[1]), Snap::Sync(1_000))?;
    assert_eq!(spans(&b.doc)[1].0, 980);
    assert_eq!(b.doc.tracks[1].clips[1].sync_point(), Some(1_000));
    b.doc.quantize_clips(&at(&[1]), Grid::Samples(300))?;
    assert_eq!(spans(&b.doc)[1].0, 880);
    b.doc.remove_sync_points(&at(&[1]))?;
    b.doc.quantize_clips(&at(&[1]), Grid::Samples(300))?;
    assert_eq!(spans(&b.doc)[1].0, 900);
    b.doc = first.clone();
    assert!(b.doc.snap_clips(&at(&[0]), Snap::Previous).is_err());
    assert!(b.doc.snap_clips(&at(&[3]), Snap::Next).is_err());
    assert!(b.doc.quantize_clips(&at(&[0]), Grid::Slip).is_err());
    assert_eq!(b.doc, first);
    Ok(())
}
#[test]
fn quantizing_is_exact_at_every_rate() -> Result<()> {
    for rate in RATES {
        let beat = u64::from(rate) / 2;
        let mut b = bench(rate, &[(3 * beat + 7, 0, 100), (5 * beat - 9, 200, 100)])?;
        b.doc.quantize_clips(&at(&[0, 1]), Grid::Quarter)?;
        assert_eq!(spans(&b.doc), [(3 * beat, 0, 100), (5 * beat, 200, 100)]);
    }
    Ok(())
}
#[test]
fn repeats_replace_or_make_room() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 100), (250, 1_000, 200)])?;
    let pair = b.pair();
    let first = b.doc.clone();
    assert_eq!(b.doc.repeat_range(&pair, 100..200, 2, false)?, 200..400);
    let expected = [
        (100, 0, 100),
        (200, 0, 100),
        (300, 0, 100),
        (400, 1_150, 50),
    ];
    assert_eq!(sorted(&b.doc), expected);
    b.doc = first.clone();
    b.doc.repeat_range(&pair, 100..200, 2, true)?;
    let expected = [
        (100, 0, 100),
        (200, 0, 100),
        (300, 0, 100),
        (450, 1_000, 200),
    ];
    assert_eq!(sorted(&b.doc), expected);
    b.doc = first.clone();
    for (range, times) in [
        (100..200, 0),
        (100..100, 2),
        (100..200, u32::MAX),
        (0..50, 2),
    ] {
        assert!(b.doc.repeat_range(&pair, range, times, false).is_err());
        assert_eq!(b.doc, first);
    }
    Ok(())
}
#[test]
fn silence_replaces_or_pushes() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 200)])?;
    let pair = b.pair();
    let first = b.doc.clone();
    assert!(b.doc.insert_silence(&pair, 150..180, false)?);
    assert_eq!(sorted(&b.doc), [(100, 0, 50), (180, 80, 120)]);
    b.doc = first.clone();
    assert!(b.doc.insert_silence(&pair, 150..180, true)?);
    assert_eq!(sorted(&b.doc), [(100, 0, 50), (180, 50, 150)]);
    assert!(b.doc.clear_range(&pair, 150..180, true)?);
    assert_eq!(b.doc.heal_separation(&pair, 100..300)?, 1);
    assert_eq!(b.doc, first);
    Ok(())
}
#[test]
fn edit_locks_refuse_until_allowed() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 100), (300, 500, 100)])?;
    let pair = b.pair();
    assert!(b.doc.toggle_edit_lock(&at(&[0]))?);
    let locked = b.doc.clone();
    let one = at(&[0]);
    type Edit<'a> = &'a dyn Fn(&mut Session) -> Result<()>;
    let edits: [Edit; 14] = [
        &|d| d.nudge_clips(&one, 1),
        &|d| d.trim_clips(&pair, Trim::StartTo(150)),
        &|d| d.trim_clips(&pair, Trim::To(150..350)),
        &|d| d.clear_range(&pair, 0..150, false).map(drop),
        &|d| d.clear_range(&pair, 50..250, true).map(drop),
        &|d| d.separate_range(&pair, 0..150).map(drop),
        &|d| d.split(0, 0, 150),
        &|d| d.set_clip_gain(&one, 0.5),
        &|d| d.toggle_time_lock(&one).map(drop),
        &|d| d.loop_clips(&one, LoopTo::Count(3), None),
        &|d| d.group_clips(&pair, 0..500, None),
        &|d| d.nudge_clips(&at(&[1]), -150),
        &|d| d.repeat_range(&pair, 0..50, 1, true).map(drop),
        &|d| d.tracks[0].shuffle_delete(0),
    ];
    for (n, edit) in edits.iter().enumerate() {
        let error = edit(&mut b.doc).unwrap_err();
        assert!(n == 12 || error.is::<Locked>(), "{n} {error}");
        assert_eq!(b.doc, locked, "{n}");
    }
    b.doc
        .allow_locked(|d| d.trim_clips(&pair, Trim::StartTo(150)))?;
    assert_eq!(spans(&b.doc)[0], (150, 50, 50));
    assert!(b.doc.nudge_clips(&one, 1).is_err());
    assert!(!b.doc.toggle_edit_lock(&one)?);
    b.doc.nudge_clips(&one, 1)
}
#[test]
fn locked_clips_stop_the_shuffle() -> Result<()> {
    let base = [(0, 0, 50), (100, 100, 50), (200, 200, 50), (300, 300, 50)];
    let mut b = bench(48_000, &base)?;
    let pair = b.pair();
    assert!(b.doc.toggle_time_lock(&at(&[2]))?);
    let first = b.doc.clone();
    assert!(b.doc.nudge_clips(&at(&[2]), 1).is_err());
    b.doc.clear_range(&pair, 0..50, true)?;
    assert_eq!(
        spans(&b.doc),
        [(50, 100, 50), (200, 200, 50), (300, 300, 50)]
    );
    b.doc = first.clone();
    for t in [0, 1] {
        b.doc.tracks[t].shuffle_delete(0)?;
    }
    assert_eq!(
        spans(&b.doc),
        [(50, 100, 50), (200, 200, 50), (300, 300, 50)]
    );
    b.doc = first.clone();
    b.doc.insert_silence(&pair, 60..110, true)?;
    assert_eq!(spans(&b.doc)[1..3], [(150, 100, 50), (200, 200, 50)]);
    b.doc = first.clone();
    assert!(b.doc.insert_silence(&pair, 60..111, true).is_err());
    assert_eq!(b.doc, first);
    // Trims and cuts are fine, and both halves stay locked.
    b.doc.trim_clips(&pair, Trim::EndTo(240))?;
    b.doc.separate_range(&pair, 210..220)?;
    let locks = b.doc.tracks[1].clips.iter().filter(|c| c.props.lock.time);
    assert_eq!(locks.count(), 3);
    Ok(())
}
#[test]
fn names_follow_clips() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 100)])?;
    assert_eq!(b.doc.tracks[0].clips[0].title(), "L");
    b.doc.rename_clips(&at(&[0]), " Verse ")?;
    assert_eq!(b.doc.tracks[1].clips[0].title(), "Verse");
    assert!(b.doc.rename_clips(&at(&[0]), "  ").is_err());
    let pair = b.pair();
    b.doc.group_clips(&pair, 0..200, Some("Band"))?;
    b.doc.rename_clips(&at(&[0]), "Choir")?;
    let clip = &b.doc.tracks[1].clips[0];
    assert_eq!(
        (clip.title().as_str(), clip.props.groups[0].name.as_str()),
        ("Verse", "Choir")
    );
    Ok(())
}
#[test]
fn clip_effects_follow_the_source_before_gain() -> Result<()> {
    use brotools_engine::ClipEffects;
    let mut b = bench(48_000, &[])?;
    b.pool.limit = Some(0);
    let one = Clips::from([(2, 0)]);
    let gain = 0.25;
    b.doc.tracks[2].clips[0].gain = gain;
    let dry = b.render(&[2])?;
    let mut fx = ClipEffects::default();
    fx.controls.insert("trim".into(), 6.);
    b.doc.set_clip_effects(&one, Some(&fx))?;
    let louder = b.render(&[2])?;
    assert!((louder[3000][0] / dry[3000][0] - 10f32.powf(6. / 20.)).abs() < 0.0001);
    fx.controls.insert("comp_on".into(), 1.);
    fx.controls.insert("comp_threshold".into(), -50.);
    b.doc.set_clip_effects(&one, Some(&fx))?;
    let wet = b.render(&[2])?;
    assert!(wet[3000][0] < louder[3000][0]);
    b.doc.bypass_clip_effects(&one)?;
    assert_eq!(b.render(&[2])?, dry);
    b.doc.bypass_clip_effects(&one)?;
    b.doc.separate_clips(&one, 1600)?;
    assert_eq!(b.render(&[2])?, wet);
    b.doc.trim_clips(&BTreeSet::from([2]), Trim::StartTo(120))?;
    assert_eq!(&b.render(&[2])?[120..], &wet[120..]);
    b.doc.save_new(&b.path)?;
    b.doc = Session::load(&b.path)?;
    let mut player = b.doc.audition(&b.path, &mut b.pool)?;
    player.seek(1525);
    player.play();
    let mut heard = [[0.; 2]; 200];
    player.render(&mut heard);
    assert_eq!(&heard[..], &wet[1525..1725]);
    let bounced = b.dir.path().join("Effects.wav");
    b.doc
        .audition(&b.path, &mut b.pool)?
        .bounce_range(&bounced, 1525..1725)?;
    let mut wave = hound::WavReader::open(bounced)?;
    assert!(
        wave.samples::<f32>()
            .map(|s| s.unwrap())
            .eq(heard.into_iter().flatten())
    );
    let both = Clips::from([(2, 0), (2, 1)]);
    b.doc.tracks[2].clips[1].props.lock.edit = true;
    assert!(b.doc.set_clip_effects(&both, None).is_err());
    b.doc.tracks[2].clips[1].props.lock.edit = false;
    assert!(
        b.doc
            .render_clip_gain(&b.path, &mut b.pool, &both, &Default::default())
            .is_err()
    );
    assert_eq!(
        b.doc
            .render_clip_effects(&b.path, &mut b.pool, &both, &Default::default())?
            .len(),
        2
    );
    assert!(
        b.doc.tracks[2]
            .clips
            .iter()
            .all(|c| c.props.effects.is_none() && c.gain == gain)
    );
    assert_eq!(&b.render(&[2])?[120..], &wet[120..]);
    fx.controls.insert("unknown".into(), 1.);
    assert!(b.doc.set_clip_effects(&one, Some(&fx)).is_err());
    Ok(())
}

#[test]
fn clip_gain_and_its_line_are_exact() -> Result<()> {
    let mut b = bench(48_000, &[(100, 50, 200)])?;
    let one = at(&[0]);
    let point = |frame, gain| GainPoint {
        frame,
        gain,
        step: false,
    };
    b.doc.set_clip_gain(&one, 0.5)?;
    b.doc
        .set_clip_gain_line((0, 0), &[point(100, 1.), point(200, 3.)])?;
    let expected = |n: u64| {
        let at = n.clamp(100, 200) - 100;
        0.5 * (1. + 2. * at as f32 / 100.)
    };
    let check = |out: &[[f32; 2]]| {
        for n in 50..250 {
            let x = out[n as usize + 50];
            assert!((x[0] - mark(n) * expected(n)).abs() < 1e-7, "{n}");
            assert!((x[1] + mark(n + 10) * expected(n)).abs() < 1e-7, "{n}");
        }
    };
    let whole = b.render(&[0, 1])?;
    check(&whole);
    // Cuts and moves take the line along, bit for bit.
    let pair = b.pair();
    b.doc.separate_range(&pair, 160..190)?;
    assert_eq!(b.render(&[0, 1])?, whole);
    b.doc.scale_clip_gain(&at(&[0, 1, 2]), 2.)?;
    assert_eq!(b.doc.tracks[1].clips[2].gain, 1.);
    let kept = b.doc.clone();
    assert!(b.doc.set_clip_gain(&one, 22.).is_err());
    assert!(b.doc.set_clip_gain(&one, f32::NAN).is_err());
    let line = [point(9, 1.), point(9, 1.)];
    assert!(b.doc.set_clip_gain_line((0, 0), &line).is_err());
    assert_eq!(b.doc, kept);
    b.doc.clear_clip_gain(&at(&[0, 1, 2]))?;
    b.heard()?;
    // The other side cannot reach frames before its recording.
    assert!(b.doc.set_clip_gain_line((1, 0), &[point(9, 1.)]).is_err());
    Ok(())
}
#[test]
fn timecode_loops_last_as_many_frames_wherever_they_start() -> Result<()> {
    let mut b = bench(48_000, &[(3_204, 0, 1_000), (4_805, 0, 1_000)])?;
    let find = Rate::ALL.into_iter().find(|r| r.1 == "29.97");
    b.doc.timecode.rate = find.unwrap().0;
    // These frames last 1601 and 1602 samples.
    for (n, start, end) in [(0, 3_204, 4_805), (1, 4_805, 6_407)] {
        let mut doc = b.doc.clone();
        doc.loop_clips(&at(&[n]), LoopTo::Timecode(1), None)?;
        let mut reel = b.doc.clone();
        reel.grouping.film.rate = b.doc.timecode.rate;
        reel.grouping.film.offset = -16;
        reel.timecode = Default::default();
        reel.loop_clips(&at(&[n]), LoopTo::Film(1), None)?;
        assert_eq!(sorted(&reel), sorted(&doc));
        let last = sorted(&doc).into_iter().filter(|c| c.0 == start + 1_000);
        assert_eq!(last.map(|c| c.0 + c.2).collect::<Vec<_>>(), [end]);
    }
    let kept = b.doc.clone();
    for n in [0, u64::MAX] {
        assert!(b.doc.loop_clips(&at(&[0]), LoopTo::Film(n), None).is_err());
        assert!(
            b.doc
                .loop_clips(&at(&[0]), LoopTo::Timecode(n), None)
                .is_err()
        );
    }
    assert_eq!(b.doc, kept);
    Ok(())
}
#[test]
fn loops_repeat_and_come_apart() -> Result<()> {
    let mut b = bench(48_000, &[(100, 20, 50), (400, 1_000, 50)])?;
    let one = at(&[0]);
    let first = b.doc.clone();
    b.doc.loop_clips(&one, LoopTo::Count(3), None)?;
    let expected = [
        (100, 20, 50),
        (150, 20, 50),
        (200, 20, 50),
        (400, 1_000, 50),
    ];
    assert_eq!(sorted(&b.doc), expected);
    // Any pass moves the whole loop.
    b.doc.nudge_clips(&Clips::from([(1, 3)]), 5)?;
    assert_eq!(sorted(&b.doc)[0].0, 105);
    b.doc.nudge_clips(&one, -5)?;
    let looped = b.doc.clone();
    b.doc.unloop_clips(&one, Unloop::Remove)?;
    assert_eq!(b.doc, first);
    b.doc = looped.clone();
    b.doc.unloop_clips(&one, Unloop::Flatten)?;
    assert_eq!(sorted(&b.doc), expected);
    b.doc.nudge_clips(&one, 1)?;
    assert_eq!(sorted(&b.doc)[1].0, 150);
    assert!(b.doc.unloop_clips(&one, Unloop::Flatten).is_err());

    b.doc = first.clone();
    b.doc.loop_clips(&one, LoopTo::Next, None)?;
    assert_eq!(sorted(&b.doc)[6], (400, 1_000, 50));
    assert_eq!(sorted(&b.doc)[5], (350, 20, 50));
    b.doc = first.clone();
    b.doc.loop_clips(&one, LoopTo::Length(120), None)?;
    assert_eq!(sorted(&b.doc)[2], (200, 20, 20));
    // Trimmed at the left, the first full pass is the one to keep.
    b.doc.trim_clips(&b.doc.linked([0]), Trim::StartTo(110))?;
    b.doc.unloop_clips(&one, Unloop::Remove)?;
    assert_eq!(sorted(&b.doc)[0], (150, 20, 50));
    // Loops cover what is in their way.
    b.doc = first.clone();
    b.doc.loop_clips(&one, LoopTo::Length(320), None)?;
    let heard = b.heard()?;
    assert_eq!((heard[419], heard[420]), (Some(39), Some(1_020)));
    b.doc = first.clone();
    for to in [
        LoopTo::Count(1),
        LoopTo::Length(50),
        LoopTo::Count(u32::MAX),
    ] {
        assert!(b.doc.loop_clips(&one, to, None).is_err());
        assert_eq!(b.doc, first);
    }
    Ok(())
}
#[test]
fn loop_crossfades_hand_over_ahead_of_the_loop_point() -> Result<()> {
    let mut b = bench(48_000, &[(100, 30, 50)])?;
    let one = at(&[0]);
    let first = b.doc.clone();
    let fade = Some((10, FadeShape::Linear));
    b.doc.loop_clips(&one, LoopTo::Count(3), fade)?;
    assert_eq!(
        sorted(&b.doc),
        [(100, 30, 50), (140, 20, 60), (190, 20, 60)]
    );
    let out = b.render(&[0, 1])?;
    // Ramps of a linear crossfade add up to one.
    let blend = |t: f32| mark(70) * (1. - t) + mark(20) * t;
    assert_eq!(out[140][0], blend(0.));
    assert_eq!(out[149][0], mark(29));
    assert_eq!(out[150][0], mark(30));
    b.doc.unloop_clips(&one, Unloop::Remove)?;
    assert_eq!(b.doc, first);
    let far = Some((31, FadeShape::Linear));
    assert!(b.doc.loop_clips(&one, LoopTo::Count(3), far).is_err());
    assert_eq!(b.doc, first);
    Ok(())
}
#[test]
fn groups_nest_move_and_come_back() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 100), (250, 500, 100), (600, 900, 50)])?;
    let pair = b.pair();
    let whole = b.render(&[0, 1])?;
    b.doc.group_clips(&pair, 150..400, None)?;
    // The selection cuts the first clip, and its silence belongs to the group.
    assert_eq!(spans(&b.doc).len(), 4);
    assert_eq!(b.doc.tracks[1].clips[2].span(), 150..400);
    assert_eq!(b.render(&[0, 1])?, whole);
    b.doc.group_clips(&pair, 100..500, Some("Outer"))?;
    assert_eq!(b.doc.whole_clips(&at(&[1]))?.len(), 6);
    b.doc.nudge_clips(&at(&[1]), 20)?;
    assert_eq!(b.doc.tracks[0].clips[0].span(), 120..520);
    b.doc.nudge_clips(&at(&[0]), -20)?;
    let nested = b.doc.clone();

    b.doc.ungroup_clips(&at(&[0]), false)?;
    assert_eq!(b.doc.whole_clips(&at(&[1]))?.len(), 4);
    b.doc.regroup_clips(&at(&[2]))?;
    assert_eq!(b.doc.tracks[0].clips[1].span(), 100..500);
    assert_eq!(b.doc.tracks[0].clips[1].props.groups[0].name, "Outer");
    b.doc = nested.clone();
    b.doc.ungroup_clips(&at(&[0]), true)?;
    assert!(
        b.doc.tracks[0]
            .clips
            .iter()
            .all(|c| c.props.groups.is_empty())
    );
    b.doc.nudge_clips(&at(&[2]), 30)?;
    b.doc.regroup_clips(&at(&[0]))?;
    let clip = &b.doc.tracks[1].clips[2];
    assert_eq!((clip.props.groups.len(), clip.span()), (2, 100..380));
    assert_eq!(b.doc.whole_clips(&at(&[1]))?.len(), 6);
    assert!(b.doc.regroup_clips(&at(&[3])).is_err());
    assert!(b.doc.ungroup_clips(&at(&[3]), false).is_err());
    assert!(b.doc.group_clips(&pair, 1_000..1_100, None).is_err());
    Ok(())
}
#[test]
fn groups_across_tracks_and_copies_stay_their_own() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 100)])?;
    let all = b.doc.linked([0, 2]);
    b.doc.group_clips(&all, 100..200, None)?;
    assert_eq!(b.doc.tracks[2].clips.len(), 3);
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 3);
    // Opening it leaves a group per track.
    let mut open = b.doc.clone();
    open.ungroup_clips(&at(&[0]), false)?;
    assert_eq!(open.whole_clips(&at(&[0]))?.len(), 2);
    b.doc.repeat_range(&all, 100..200, 2, false)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 3);
    b.doc.nudge_clips(&at(&[1]), 700)?;
    assert_eq!(
        sorted(&b.doc),
        [(100, 0, 100), (300, 0, 100), (900, 0, 100)]
    );
    // Pasted at the same time on another track, a copy needs a new number.
    let mut copy = b.doc.copy_range(0, 100..200)?;
    b.doc.renew_groups(&mut copy)?;
    copy[0].start += 100;
    b.doc.tracks[2].clips.push(copy.remove(0));
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 3);
    Ok(())
}
#[test]
fn groups_loop_trim_and_split_as_one() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 40), (160, 500, 20)])?;
    let pair = b.pair();
    b.doc.group_clips(&pair, 100..200, None)?;
    let first = b.doc.clone();
    let one = at(&[0]);
    b.doc.loop_clips(&one, LoopTo::Length(250), None)?;
    let looped = b.doc.clone();
    let expected = [
        (100, 0, 40),
        (160, 500, 20),
        (200, 0, 40),
        (260, 500, 20),
        (300, 0, 40),
    ];
    assert_eq!(sorted(&b.doc), expected);
    b.doc.unloop_clips(&one, Unloop::Remove)?;
    assert_eq!(b.doc, first);
    b.doc = looped;
    b.doc.trim_clips(&pair, Trim::EndTo(270))?;
    assert_eq!(b.doc.tracks[0].clips[0].span(), 100..270);
    // A cut opens the loop. Each pass is its own group again.
    b.doc.separate_range(&pair, 220..230)?;
    assert_eq!(b.doc.tracks[0].clips[0].span(), 100..200);
    assert_eq!(b.doc.whole_clips(&one)?.len(), 4);
    let before = b.doc.clone();
    b.doc.heal_separation(&pair, 200..240)?;
    let clips = b.doc.tracks[0].clips.iter().filter(|c| c.start >= 200);
    assert!(clips.clone().count() == 2 && clips.clone().all(|c| c.span() == (200..270)));
    b.doc = before;
    b.doc.separate_clips(&one, 120)?;
    assert_eq!(b.doc.whole_clips(&one)?.len(), 2);
    Ok(())
}
#[test]
fn consolidating_prints_clips_only() -> Result<()> {
    for rate in RATES {
        let mut b = bench(rate, &[(100, 20, 100), (300, 500, 100), (420, 900, 50)])?;
        b.doc.set_clip_gain(&at(&[0]), 0.3)?;
        for t in [0, 1] {
            b.doc.tracks[t].clips[2].muted = true;
            b.doc.tracks[t].gain_points = vec![GainPoint {
                frame: 0,
                gain: 0.5,
                step: false,
            }]
            .into();
        }
        let first = b.doc.clone();
        let before = b.render(&[0, 1])?;
        let sources = ["L.wav", "R.wav", "M.wav"].map(|n| b.dir.path().join(n));
        let bytes = sources.each_ref().map(|p| std::fs::read(p).unwrap());
        let pair = b.pair();
        let files =
            b.doc
                .consolidate_clips(&b.path, &mut b.pool, &pair, 50..350, &Default::default())?;
        assert_eq!(files.len(), 2);
        assert!(
            files
                .iter()
                .all(|f| f.parent() == b.dir.path().canonicalize().ok().as_deref())
        );
        let (spec, frames) = brotools_engine::inspect_wav(&files[0])?;
        assert_eq!((spec.channels, spec.sample_rate, frames), (1, rate, 300));
        let rows = b.doc.tracks[0].clips.iter();
        let rows = rows.map(|c| (c.start, c.offset, c.frames, c.gain));
        assert_eq!(
            rows.collect::<Vec<_>>(),
            [(350, 550, 50, 1.), (420, 900, 50, 1.), (50, 0, 300, 1.)]
        );
        for (a, b) in before.iter().zip(b.render(&[0, 1])?) {
            assert!((a[0] - b[0]).abs() < 1e-8 && (a[1] - b[1]).abs() < 1e-8);
        }
        assert_eq!(bytes, sources.each_ref().map(|p| std::fs::read(p).unwrap()));
        // Another print takes another name, and undo needs nothing but the session.
        b.doc = first;
        let again =
            b.doc
                .consolidate_clips(&b.path, &mut b.pool, &pair, 50..350, &Default::default())?;
        assert!(again[0].ends_with("L-02.wav"));
        b.doc.save_new(&b.path)?;
        assert_eq!(Session::load(&b.path)?, b.doc);
    }
    // A name that undo still needs stays free, although its file is away.
    let mut b = bench(48_000, &[(0, 0, 100)])?;
    let pair = b.pair();
    // Other capitals are the same file on many disks.
    let away = b.dir.path().canonicalize()?.join("l-01.WAV");
    let reserved = [away.clone()].into_iter().collect();
    let files = b
        .doc
        .consolidate_clips(&b.path, &mut b.pool, &pair, 0..50, &reserved)?;
    assert!(files[0].ends_with("L-02.wav") && !away.exists());
    let folder = b.dir.path().canonicalize()?;
    let names = ["Straße-01.WAV", "ΟΔΟΣ.wav"].map(|name| folder.join(name));
    let reserved = names.into_iter().collect::<brotools_engine::Reserved>();
    for (name, taken) in [
        ("STRAẞE-01.wav", true),
        ("οδος.wav", true),
        ("οδοσ.wav", true),
        ("Strase-01.wav", false),
    ] {
        assert_eq!(reserved.contains(&folder.join(name)), taken, "{name}");
    }
    let mut b = bench(48_000, &[(0, 0, 100)])?;
    b.doc.toggle_edit_lock(&at(&[0]))?;
    let first = b.doc.clone();
    let pair = b.pair();
    assert!(
        b.doc
            .consolidate_clips(&b.path, &mut b.pool, &pair, 0..50, &Default::default())
            .is_err()
    );
    assert_eq!(b.doc, first);
    assert_eq!(std::fs::read_dir(b.dir.path())?.count(), 3);
    Ok(())
}
#[test]
fn silence_is_cut_alike_on_both_sides() -> Result<()> {
    let mut b = bench(48_000, &[(1_000, 0, 1_000)])?;
    let tone = |on: std::ops::Range<u64>| {
        (0..LONG).map(move |n| if on.contains(&n) { 0.5 } else { 0.001 })
    };
    // The right side sounds later, so the pair sounds from 200 to 390.
    write(&b.dir.path().join("L.wav"), 48_000, tone(200..300))?;
    write(&b.dir.path().join("R.wav"), 48_000, tone(290..400))?;
    let quiet = Quiet {
        below: 0.01,
        least: 50,
        before: 10,
        after: 20,
    };
    let pair = b.pair();
    let first = b.doc.clone();
    let find = |b: &mut Bench, range| {
        b.doc
            .find_silence(&b.path, &mut b.pool, &pair, &range, &quiet)
    };
    let found = find(&mut b, 0..3_000)?;
    assert_eq!(found[0].spans(), [1_000..1_190, 1_410..2_000]);
    let names = Naming {
        name: "SFX".into(),
        first: 23,
        zeros: 1,
        suffix: ".Reel1".into(),
    };
    assert!(b.doc.strip_silence(&found, Strip::Strip, Some(&names))?);
    assert_eq!(spans(&b.doc), [(1_190, 190, 220)]);
    assert_eq!(b.doc.tracks[1].clips[0].title(), "SFX023.Reel1");
    assert!(b.doc.strip_silence(&found, Strip::Strip, None).is_err());
    b.doc = first.clone();
    b.doc.strip_silence(&found, Strip::Extract, None)?;
    assert_eq!(spans(&b.doc), [(1_000, 0, 190), (1_410, 410, 590)]);
    // What was stripped can be healed.
    b.doc.heal_separation(&pair, 1_000..2_000)?;
    assert_eq!(b.doc, first);
    b.doc.strip_silence(&found, Strip::Separate, Some(&names))?;
    assert_eq!(spans(&b.doc).len(), 3);
    assert_eq!(b.doc.tracks[0].clips[2].title(), "SFX025.Reel1");
    // Only the selection is searched, and it holds no edge of a clip.
    b.doc = first.clone();
    let found = find(&mut b, 1_100..1_500)?;
    assert_eq!(found[0].spans(), [1_100..1_190, 1_410..1_500]);
    b.doc.strip_silence(&found, Strip::Extract, None)?;
    let expected = [
        (1_000, 0, 100),
        (1_100, 100, 90),
        (1_410, 410, 90),
        (1_500, 500, 500),
    ];
    assert_eq!(spans(&b.doc), expected);
    Ok(())
}
/// One stereo track whose sides are separate recordings.
fn wide() -> Result<Bench> {
    let mut b = bench(48_000, &[])?;
    let right = Side {
        media: "R.wav".into(),
        sha256: None,
    };
    b.doc.tracks[2].clips = vec![Clip {
        right: Some(right),
        ..clip("L.wav", 1_000, 0, 1_000)
    }];
    Ok(b)
}
#[test]
fn silence_is_heard_in_a_separate_right_recording() -> Result<()> {
    let mut b = wide()?;
    let tone = |on: std::ops::Range<u64>| {
        (0..LONG).map(move |n| if on.contains(&n) { 0.5 } else { 0.001 })
    };
    write(&b.dir.path().join("L.wav"), 48_000, tone(200..300))?;
    write(&b.dir.path().join("R.wav"), 48_000, tone(500..600))?;
    let quiet = Quiet {
        below: 0.01,
        least: 50,
        before: 0,
        after: 0,
    };
    let mono = BTreeSet::from([2]);
    let find = |b: &mut Bench| {
        b.doc
            .find_silence(&b.path, &mut b.pool, &mono, &(0..3_000), &quiet)
    };
    let found = find(&mut b)?;
    let expected = [1_000..1_200, 1_300..1_500, 1_600..2_000];
    assert_eq!(found[0].spans(), expected);
    b.doc.strip_silence(&found, Strip::Strip, None)?;
    let clips = &b.doc.tracks[2].clips;
    assert_eq!(clips.len(), 2);
    assert!(clips.iter().all(|c| c.right.is_some()));
    // A right side that ends early is refused rather than read past its end.
    write(&b.dir.path().join("S.wav"), 48_000, tone(0..10).take(550))?;
    b.doc.tracks[2].clips[1].right.as_mut().unwrap().media = "S.wav".into();
    assert!(find(&mut b).is_err());
    Ok(())
}
#[test]
fn crossfades_notice_a_split_in_the_right_recording() -> Result<()> {
    let mut b = wide()?;
    let track = &mut b.doc.tracks[2];
    track.clips[0].frames = 100;
    let mut over = clip("M.wav", 1_080, 0, 100);
    let mut next = track.clips[0].clone();
    (next.media, next.start, next.offset) = ("S.wav".into(), 1_100, 100);
    // Only the right side goes on.
    track.clips.extend([over.clone(), next]);
    let error = track.crossfade(Some(1_090), FadeShape::Linear).unwrap_err();
    assert!(error.to_string().contains("continuous split"), "{error}");
    // The same file on the other side is no continuation.
    over.start = 1_080;
    track.clips[2].right = None;
    track.clips[2].media = "L.wav".into();
    track.clips[0].media = "M.wav".into();
    assert!(track.crossfade(Some(1_090), FadeShape::Linear).is_ok());
    Ok(())
}
#[test]
fn healing_compares_the_right_recording() -> Result<()> {
    let mut b = wide()?;
    let mono = BTreeSet::from([2]);
    let first = b.doc.clone();
    let heard = b.render(&[2])?;
    b.doc.separate_range(&mono, 1_400..2_000)?;
    let cut = b.doc.clone();
    b.doc.tracks[2].clips[1].right.as_mut().unwrap().media = "M.wav".into();
    assert!(b.doc.heal_separation(&mono, 1_000..2_000).is_err());
    b.doc.tracks[2].clips[1].right = None;
    assert!(b.doc.heal_separation(&mono, 1_000..2_000).is_err());
    b.doc = cut;
    b.doc.heal_separation(&mono, 1_000..2_000)?;
    assert_eq!(b.doc, first);
    // Both recordings go into the consolidated file.
    b.doc.consolidate_clips(
        &b.path,
        &mut b.pool,
        &mono,
        1_000..2_000,
        &Default::default(),
    )?;
    assert_eq!(b.doc.tracks[2].clips[0].right, None);
    assert_eq!(b.render(&[2])?, heard);
    Ok(())
}
#[test]
fn takes_keep_their_groups_apart() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 100)])?;
    let pair = b.pair();
    b.doc.group_clips(&pair, 100..200, None)?;
    b.doc.duplicate_take(0)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 2);
    b.doc.comp_take(3, 120..150)?;
    assert_eq!(b.doc.whole_clips(&Clips::from([(3, 0)]))?.len(), 2);
    Ok(())
}
/// Two clips that hand over between 160 and 200, the later one on top.
fn crossed() -> Result<Bench> {
    let mut b = bench(48_000, &[(100, 0, 100), (160, 500, 100)])?;
    for t in [0, 1] {
        let clips = &mut b.doc.tracks[t].clips;
        let fades = |c: &Clip, fade_in, fade_out| Fades {
            first: c.offset,
            end: c.offset + c.frames,
            fade_in,
            fade_out,
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::Linear,
        };
        clips[0].fades = Some(fades(&clips[0], 0, 40));
        clips[1].fades = Some(fades(&clips[1], 40, 0));
        clips[1].props.layer = 1;
    }
    Ok(b)
}
#[test]
fn cuts_inside_a_crossfade_are_silent() -> Result<()> {
    let mut b = crossed()?;
    let whole = b.render(&[0, 1])?;
    let pair = b.pair();
    b.doc.separate_range(&pair, 180..190)?;
    assert_eq!(spans(&b.doc).len(), 6);
    assert_eq!(b.render(&[0, 1])?, whole);
    Ok(())
}
#[test]
fn unlooping_keeps_crossfades_within_the_pass() -> Result<()> {
    let mut b = crossed()?;
    let pair = b.pair();
    b.doc.group_clips(&pair, 100..260, None)?;
    let first = b.doc.clone();
    b.doc.loop_clips(&at(&[0]), LoopTo::Count(2), None)?;
    b.doc.unloop_clips(&at(&[0]), Unloop::Remove)?;
    assert_eq!(b.doc, first);
    Ok(())
}
#[test]
fn one_side_brings_the_other_along() -> Result<()> {
    let left = BTreeSet::from([0]);
    let mut b = bench(48_000, &[(0, 0, 100), (100, 500, 100)])?;
    let first = b.doc.clone();
    b.doc.repeat_range(&left, 0..100, 1, false)?;
    assert_eq!(sorted(&b.doc), [(0, 0, 100), (100, 0, 100)]);
    b.doc.clear_range(&left, 20..40, true)?;
    b.doc.insert_silence(&left, 50..70, true)?;
    b.doc.separate_range(&left, 10..15)?;
    spans(&b.doc);
    b.doc = first;
    b.doc.separate_clips(&at(&[0, 1]), 40)?;
    assert_eq!(spans(&b.doc).len(), 3);
    // A lock on either side stops both.
    b.doc.tracks[1].clips[1].props.lock.edit = true;
    let before = b.doc.clone();
    assert!(b.doc.separate_clips(&at(&[1]), 60).is_err());
    assert!(b.doc.separate_clips(&at(&[0]), 60).is_err());
    assert_eq!(b.doc, before);
    Ok(())
}
#[test]
fn a_lock_on_one_side_holds_both() -> Result<()> {
    let left = BTreeSet::from([0]);
    let mut b = bench(48_000, &[(0, 0, 100), (200, 500, 100)])?;
    b.doc.tracks[1].clips[1].props.lock.time = true;
    let first = b.doc.clone();
    b.doc.insert_silence(&left, 150..170, true)?;
    assert_eq!(b.doc, first);
    b.doc.clear_range(&left, 20..40, true)?;
    assert_eq!(spans(&b.doc), [(0, 0, 20), (20, 40, 60), (200, 500, 100)]);
    b.doc = first.clone();
    b.doc.repeat_range(&left, 0..100, 1, true)?;
    assert_eq!(
        sorted(&b.doc),
        [(0, 0, 100), (100, 0, 100), (200, 500, 100)]
    );
    b.doc = first.clone();
    // The locked clip would have to move, or be cut and moved.
    assert!(b.doc.insert_silence(&left, 150..260, true).is_err());
    assert!(b.doc.insert_silence(&left, 250..260, true).is_err());
    assert_eq!(b.doc, first);
    Ok(())
}
#[test]
fn groups_part_and_heal_on_all_their_tracks() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 80), (120, 500, 80)])?;
    let all = b.doc.linked([0, 2]);
    b.doc.group_clips(&all, 0..200, None)?;
    let first = b.doc.clone();
    // The cut falls in silence on the pair.
    b.doc.separate_range(&all, 100..200)?;
    let left = b.doc.whole_clips(&at(&[0]))?;
    let right = b.doc.whole_clips(&at(&[1]))?;
    assert_eq!((left.len(), right.len()), (3, 3));
    b.doc.heal_separation(&all, 0..200)?;
    assert_eq!(b.doc.whole_clips(&at(&[1]))?.len(), 5);
    b.doc.nudge_clips(&at(&[0]), 10)?;
    assert_eq!(spans(&b.doc), [(10, 0, 80), (130, 500, 80)]);

    // Clips that overlap within the group part alike, on every track.
    b.doc = first;
    for t in [0, 1] {
        b.doc.tracks[t].clips[1].start = 60;
        b.doc.tracks[t].clips[1].props.groups[0].start += 60;
        b.doc.tracks[t].clips[1].props.groups[1].start += 60;
    }
    let both = Clips::from([(0, 0), (0, 1), (2, 0)]);
    b.doc.separate_clips(&both, 70)?;
    let late = |c: &Clip| c.start >= 70 && c.start < 200;
    let row = b.doc.tracks[0].clips.iter().position(late).unwrap();
    let whole = b.doc.whole_clips(&at(&[row]))?;
    assert_eq!(whole.len(), 5);
    assert!(whole.iter().all(|&(t, c)| late(&b.doc.tracks[t].clips[c])));
    Ok(())
}
#[test]
fn groups_cut_differently_heal_in_order() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 200)])?;
    let (all, pair) = (b.doc.linked([0, 2]), b.pair());
    let mono = BTreeSet::from([2]);
    b.doc.group_clips(&all, 0..200, None)?;
    let first = b.doc.clone();
    // One command cuts the group on all of its tracks.
    b.doc.separate_clips(&at(&[0]), 100)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 3);
    assert_eq!(b.doc.whole_clips(&at(&[1]))?.len(), 3);
    b.doc.separate_range(&mono, 150..200)?;
    let cut = b.doc.clone();
    assert!(b.doc.heal_separation(&pair, 0..200).is_err());
    assert_eq!(b.doc, cut);
    b.doc.heal_separation(&mono, 140..160)?;
    b.doc.heal_separation(&pair, 0..200)?;
    b.doc.heal_separation(&mono, 0..200)?;
    let whole = b.doc.whole_clips(&at(&[0]))?;
    assert_eq!(whole, first.whole_clips(&at(&[0]))?);
    // Or all at once.
    b.doc = cut;
    b.doc.heal_separation(&all, 0..200)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?, whole);
    assert_eq!(b.doc.tracks[2].clips[0].span(), 0..200);
    Ok(())
}
#[test]
fn groups_cut_apart_on_each_track_heal() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 200)])?;
    let (all, pair) = (b.doc.linked([0, 2]), b.pair());
    let mono = BTreeSet::from([2]);
    b.doc.tracks[2].clips = vec![clip("M.wav", 0, 0, 200)];
    b.doc.group_clips(&all, 0..200, None)?;
    let first = b.doc.clone();
    // The left parts end in different places.
    b.doc.separate_range(&pair, 100..200)?;
    b.doc.separate_range(&mono, 150..200)?;
    let cut = b.doc.clone();
    assert!(b.doc.heal_separation(&mono, 0..200).is_err());
    assert_eq!(b.doc, cut);
    b.doc.heal_separation(&all, 0..200)?;
    assert_eq!(b.doc, first);

    // The outer seam would swallow part of the other track.
    b.doc.separate_range(&all, 100..200)?;
    b.doc.separate_range(&mono, 50..100)?;
    let cut = b.doc.clone();
    assert!(b.doc.heal_separation(&mono, 90..110).is_err());
    assert_eq!(b.doc, cut);
    b.doc.heal_separation(&mono, 40..60)?;
    b.doc.heal_separation(&mono, 90..110)?;
    b.doc.heal_separation(&pair, 90..110)?;
    assert_eq!(b.doc, first);

    // A cut in silence leaves no seam of its own.
    b.doc.tracks[2].clips[0].frames = 80;
    b.doc.separate_range(&all, 100..200)?;
    b.doc.separate_range(&mono, 40..50)?;
    b.doc.heal_separation(&all, 0..200)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 3);
    assert_eq!(b.doc.tracks[2].clips[0].span(), 0..200);

    // A part that has moved is left out.
    b.doc.separate_range(&all, 100..200)?;
    b.doc.separate_range(&all, 50..100)?;
    b.doc.nudge_clips(&at(&[2]), -70)?;
    b.doc.heal_separation(&all, 0..100)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 3);
    assert_eq!(b.doc.tracks[0].clips[0].span(), 0..100);
    Ok(())
}
#[test]
fn partial_heals_keep_other_groups_apart() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 200)])?;
    let (all, pair) = (b.doc.linked([0, 2]), b.pair());
    let mono = BTreeSet::from([2]);
    b.doc.tracks[2].clips = vec![clip("M.wav", 0, 0, 200)];
    b.doc.group_clips(&all, 0..200, None)?;
    let first = b.doc.clone();
    // The other track was cut at one end of what heals, on its own.
    b.doc.separate_range(&mono, 50..100)?;
    b.doc.separate_range(&mono, 150..200)?;
    b.doc.separate_range(&pair, 50..200)?;
    b.doc.heal_separation(&mono, 90..110)?;
    whole_groups(&b.doc, "healed");
    assert_eq!(b.doc.whole_clips(&Clips::from([(2, 1)]))?.len(), 1);
    b.doc.heal_separation(&all, 0..200)?;
    assert_eq!(b.doc, first);

    // A group around one half does not hold the whole.
    b.doc.separate_range(&all, 100..200)?;
    b.doc.group_clips(&mono, 0..100, None)?;
    let wrapped = b.doc.clone();
    assert!(b.doc.heal_separation(&pair, 90..110).is_err());
    assert_eq!(b.doc, wrapped);
    b.doc.ungroup_clips(&Clips::from([(2, 0)]), false)?;
    b.doc.heal_separation(&pair, 90..110)?;
    whole_groups(&b.doc, "unwrapped");
    b.doc.heal_separation(&mono, 90..110)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 3);
    Ok(())
}
#[test]
fn cuts_reach_a_group_inside_others() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 200)])?;
    let all = b.doc.linked([0, 2]);
    b.doc.tracks[2].clips = vec![clip("M.wav", 0, 0, 200)];
    b.doc.group_clips(&all, 0..200, None)?;
    b.doc.group_clips(&BTreeSet::from([2]), 0..200, None)?;
    b.doc.separate_clips(&at(&[0]), 100)?;
    assert_eq!(b.doc.tracks[2].clips.len(), 2);
    b.doc.ungroup_clips(&Clips::from([(2, 0), (2, 1)]), false)?;
    for c in [0, 1] {
        assert_eq!(b.doc.whole_clips(&at(&[c]))?.len(), 3);
    }
    Ok(())
}
#[test]
fn cuts_in_silence_part_groups_on_every_track() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 80), (120, 500, 80)])?;
    let all = b.doc.linked([0, 2]);
    b.doc.group_clips(&all, 0..200, None)?;
    b.doc
        .separate_clips(&Clips::from([(0, 0), (0, 1), (2, 0)]), 100)?;
    let left = Clips::from([(0, 0), (1, 0), (2, 0)]);
    let right = Clips::from([(0, 1), (1, 1), (2, 1)]);
    assert_eq!(b.doc.whole_clips(&at(&[0]))?, left);
    assert_eq!(b.doc.whole_clips(&at(&[1]))?, right);
    Ok(())
}
/// A group begins and ends at one place for all of its members, and each one
/// holds those inside it.
fn whole_groups(doc: &Session, place: &str) {
    let mut known = std::collections::BTreeMap::new();
    for c in doc.tracks.iter().flat_map(|t| &t.clips) {
        let mut inner = (c.start as i64, (c.start + c.frames) as i64);
        for g in c.props.groups.iter().rev() {
            let begin = c.start as i64 - c.offset as i64 + g.start;
            let end = begin + g.frames as i64;
            assert_eq!(*known.entry((g.id, begin)).or_insert(end), end, "{place}");
            assert!(begin <= inner.0 && inner.1 <= end, "{place}");
            inner = (begin, end);
        }
    }
}
#[test]
fn groups_on_several_tracks_stay_whole() -> Result<()> {
    let mut done = [0; 9];
    for seed in 1..=300 {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        let mut b = bench(48_000, &[(100, 100, 300), (500, 900, 200)])?;
        let all = b.doc.linked([0, 2]);
        b.doc.tracks[2].clips = vec![clip("M.wav", 0, 0, 350), clip("M.wav", 420, 420, 400)];
        for step in 0..20 {
            let from = dice.roll(900);
            let range = from..from + 1 + dice.roll(400);
            let t = 2 * dice.roll(2) as usize;
            let count = b.doc.tracks[t].clips.len().max(1) as u64;
            let some = Clips::from([(t, dice.roll(count) as usize)]);
            let kind = dice.roll(9);
            let before = b.doc.clone();
            let d = &mut b.doc;
            let result = match kind {
                0 => d.group_clips(&all, range, None),
                1 => d.separate_range(&all, range).map(drop),
                2 | 3 => d.separate_clips(&some, from),
                4 => d.heal_separation(&all, range).map(drop),
                5 => d.nudge_clips(&some, dice.roll(200) as i64 - 100),
                6 => d.ungroup_clips(&some, dice.roll(2) == 0),
                7 => d.loop_clips(&some, LoopTo::Count(2), None),
                _ => d.unloop_clips(&some, Unloop::Remove),
            };
            let place = format!("seed {seed} step {step} kind {kind}");
            if result.is_err() {
                assert_eq!(b.doc, before, "{place}");
                continue;
            }
            done[kind as usize] += 1;
            spans(&b.doc);
            whole_groups(&b.doc, &place);
        }
    }
    assert!(done.iter().all(|&n| n > 20), "{done:?}");
    Ok(())
}
#[test]
fn healing_everything_undoes_any_cuts() -> Result<()> {
    let mut healed = 0;
    for seed in 1..=300 {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        let mut b = bench(48_000, &[(100, 0, 1_000)])?;
        b.doc.tracks[2].clips = vec![clip("M.wav", 100, 0, 1_000)];
        let all = b.doc.linked([0, 2]);
        let picks = [all.clone(), BTreeSet::from([0]), BTreeSet::from([2])];
        for _ in 0..1 + dice.roll(2) {
            b.doc.group_clips(&all, 100..1_100, None)?;
        }
        let first = b.doc.clone();
        for _ in 0..10 {
            let from = 90 + 10 * dice.roll(100);
            let range = from..from + 10 * (1 + dice.roll(20));
            let some = &picks[dice.roll(3) as usize];
            if dice.roll(3) > 0 {
                b.doc.separate_range(some, range)?;
            } else {
                healed += usize::from(b.doc.heal_separation(some, range).is_ok());
            }
            whole_groups(&b.doc, &format!("seed {seed}"));
        }
        if b.doc != first {
            b.doc.heal_separation(&all, 0..2_000)?;
        }
        assert_eq!(b.doc, first, "seed {seed}");
    }
    assert!(healed > 100, "{healed}");
    Ok(())
}
#[test]
fn unlooping_drops_only_what_is_left_of_a_crossfade() -> Result<()> {
    let mut b = bench(48_000, &[(100, 30, 50)])?;
    let pair = b.pair();
    b.doc
        .loop_clips(&at(&[0]), LoopTo::Count(2), Some((10, FadeShape::Linear)))?;
    b.doc.repeat_range(&pair, 145..200, 1, false)?;
    let copy = b.doc.tracks[0].clips.iter().position(|c| c.start == 200);
    b.doc.unloop_clips(&at(&[copy.unwrap()]), Unloop::Remove)?;
    assert!(spans(&b.doc).contains(&(205, 30, 50)));
    Ok(())
}
#[test]
fn locks_cover_names_and_the_silence_in_a_loop() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 40), (160, 500, 40)])?;
    let pair = b.pair();
    b.doc.group_clips(&pair, 100..200, None)?;
    b.doc.loop_clips(&at(&[0]), LoopTo::Count(2), None)?;
    b.doc.toggle_edit_lock(&at(&[0]))?;
    let before = b.doc.clone();
    let refused = b.doc.separate_range(&pair, 145..150).unwrap_err();
    assert!(refused.is::<Locked>());
    let refused = b.doc.rename_clips(&at(&[0]), "New").unwrap_err();
    assert!(refused.is::<Locked>());
    assert_eq!(b.doc, before);
    b.doc.allow_locked(|d| d.rename_clips(&at(&[0]), "New"))?;
    Ok(())
}
#[test]
fn halves_of_a_group_stay_apart() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 200)])?;
    let pair = b.pair();
    b.doc.group_clips(&pair, 0..200, None)?;
    let first = b.doc.clone();
    b.doc.separate_range(&pair, 100..200)?;
    let cut = b.doc.clone();
    b.doc.nudge_clips(&at(&[1]), -100)?;
    assert_eq!(b.doc.whole_clips(&at(&[0]))?.len(), 2);
    b.doc = cut;
    b.doc.heal_separation(&pair, 0..200)?;
    assert_eq!(b.doc.tracks[0].clips[0].span(), 0..200);
    assert_eq!(spans(&b.doc), spans(&first));
    Ok(())
}
#[test]
fn silence_found_in_a_locked_clip_can_be_allowed() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 1_000)])?;
    let quiet = Quiet {
        below: mark(499),
        least: 10,
        before: 0,
        after: 0,
    };
    let pair = b.pair();
    b.doc.toggle_edit_lock(&at(&[0]))?;
    let found = b
        .doc
        .find_silence(&b.path, &mut b.pool, &pair, &(0..1_000), &quiet)?;
    let refused = b.doc.strip_silence(&found, Strip::Strip, None).unwrap_err();
    assert!(refused.is::<Locked>());
    let mut other = b.doc.clone();
    other.tracks.truncate(1);
    let refused = other.strip_silence(&found, Strip::Strip, None).unwrap_err();
    assert!(!refused.is::<Locked>());
    b.doc
        .allow_locked(|d| d.strip_silence(&found, Strip::Strip, None))?;
    // The right side reaches the threshold ten frames ahead of the left.
    assert_eq!(spans(&b.doc), [(489, 489, 511)]);
    assert!(b.doc.tracks[0].clips[0].props.lock.edit);
    Ok(())
}
#[test]
fn limits_refuse_whole_commands() -> Result<()> {
    // No group number is left for the copy.
    let mut b = bench(48_000, &[])?;
    let mono = BTreeSet::from([2]);
    b.doc.group_clips(&mono, 0..100, None)?;
    b.doc.tracks[2].clips[0].props.groups[0].id = u32::MAX;
    let before = b.doc.clone();
    assert!(b.doc.duplicate_take(2).is_err());
    assert_eq!(b.doc, before);

    // The last pass ends ahead of a clip that would not fit on the timeline.
    let from = u64::MAX - 150;
    let mut b = bench(48_000, &[(from, 0, 20), (from + 80, 500, 20)])?;
    let pair = b.pair();
    b.doc.group_clips(&pair, from..from + 100, None)?;
    b.doc.loop_clips(&at(&[0]), LoopTo::Length(120), None)?;
    let expected = [(from, 0, 20), (from + 80, 500, 20), (from + 100, 0, 20)];
    assert_eq!(sorted(&b.doc), expected);

    // Every other frame is silent.
    let mut b = bench(48_000, &[])?;
    let frames = 300_000;
    let buzz = (0..frames).map(|n| (n % 2) as f32);
    write(&b.dir.path().join("M.wav"), 48_000, buzz)?;
    b.doc.tracks[2].clips[0].frames = frames;
    let quiet = Quiet {
        below: 0.5,
        least: 1,
        before: 0,
        after: 0,
    };
    let found = b
        .doc
        .find_silence(&b.path, &mut b.pool, &mono, &(0..frames), &quiet);
    assert!(found.is_err());

    b.doc.tracks[2].clips = vec![clip("M.wav", 0, 0, 10)];
    b.doc.repeat_range(&mono, 0..10, 50_000, false)?;
    assert_eq!(b.doc.tracks[2].clips.len(), 50_001);
    Ok(())
}
#[test]
fn files_from_before_load_and_save_unchanged() -> Result<()> {
    let old = r#"{
  "version": 1,
  "sample_rate": 48000,
  "tracks": [
    {
      "name": "M",
      "gain": 1.0,
      "balance": 0.0,
      "mute": false,
      "clips": [
        {
          "media": "M.wav",
          "start": 5,
          "offset": 0,
          "frames": 100,
          "gain": 0.5
        }
      ]
    }
  ]
}"#;
    let b = bench(48_000, &[])?;
    std::fs::write(&b.path, old)?;
    let doc = Session::load(&b.path)?;
    let copy = b.dir.path().join("copy.brotools");
    doc.save_new(&copy)?;
    assert_eq!(std::fs::read_to_string(copy)?, old);
    Ok(())
}

/// What the pair should sound like, one sample at a time.
fn reference(doc: &Session, side: usize) -> Vec<f32> {
    let clips = &doc.tracks[side].clips;
    let sign = if side == 0 { 1. } else { -1. };
    let end = |c: &Clip| c.start + c.frames;
    let mix = |at: u64| {
        let here = clips.iter().filter(|c| c.start <= at && at < end(c));
        // Both play the same ramp here, one down and the other up.
        let ramp = |c: &Clip, out: bool| {
            let (f, zero) = (c.fades?, c.start as i64 - c.offset as i64);
            let (from, len) = match out {
                true => (f.end - f.fade_out, f.fade_out),
                false => (f.first, f.fade_in),
            };
            let from = zero + from as i64;
            let whole = (from, from + len as i64);
            (whole.0 <= at as i64 && (at as i64) < whole.1).then_some(whole)
        };
        let meet = |a: &Clip, b: &Clip| {
            let (first, last) = (a.start.max(b.start) as i64, end(a).min(end(b)) as i64);
            let same = ramp(a, true).filter(|r| Some(*r) == ramp(b, false));
            same.is_some_and(|r| r.0 <= first && last <= r.1)
        };
        let joined = |a: &Clip, b: &Clip| meet(a, b) || meet(b, a);
        let sum = here.clone().map(|c| {
            let over = |o: &&Clip| o.props.layer > c.props.layer && !joined(o, c);
            if c.muted || here.clone().any(|o| over(&o)) {
                return 0.;
            }
            let n = c.offset + at - c.start;
            c.gain * sign * mark(n) * c.fades.map_or(1., |f| f.level(n))
        });
        sum.sum::<f32>()
    };
    let end = clips.iter().map(end).max().unwrap_or(0);
    (0..end.max(2 * LONG)).map(mix).collect()
}
struct Dice(u64);
impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }
}
#[test]
fn any_sequence_of_edits_keeps_the_session_whole() -> Result<()> {
    let mut done = 0;
    for seed in 1..=60 {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed));
        let rate = RATES[seed as usize % 6];
        let mut b = bench(rate, &[(200, 100, 300), (600, 900, 200), (900, 1_500, 100)])?;
        let mono = b.render(&[2])?;
        let mut history = History::default();
        let mut states = vec![b.doc.clone()];
        let pair = b.pair();
        for step in 0..25 {
            let from = dice.roll(1_500);
            let range = from..from + 1 + dice.roll(400);
            let count = b.doc.tracks[0].clips.len().max(1) as u64;
            let picks = (0..1 + dice.roll(2)).map(|_| dice.roll(count) as usize);
            let some = at(&picks.collect::<Vec<_>>());
            let by = dice.roll(400) as i64 - 200;
            let on = dice.roll(2) == 0;
            let kind = dice.roll(25);
            let before = b.doc.clone();
            let d = &mut b.doc;
            let done_now = match kind {
                0 => d.trim_clips(&pair, Trim::StartTo(from)),
                1 => d.trim_clips(&pair, Trim::EndTo(from)),
                2 => d.trim_clips(&pair, Trim::To(range)),
                3 => d.heal_separation(&pair, range).map(drop),
                4 | 5 => d.nudge_clips(&some, by),
                6 => d.shift_range(&pair, range, by).map(drop),
                7 => d.snap_clips(&some, if on { Snap::Previous } else { Snap::Next }),
                8 => d.quantize_clips(&some, Grid::Samples(100)),
                9 => d
                    .repeat_range(&pair, range, 1 + dice.roll(3) as u32, on)
                    .map(drop),
                10 => d.insert_silence(&pair, range, on).map(drop),
                11 => d.clear_range(&pair, range, on).map(drop),
                12 | 13 => d.separate_range(&pair, range).map(drop),
                14 | 15 => d.group_clips(&pair, range, None),
                16 => d.ungroup_clips(&some, on),
                17 => d.regroup_clips(&some),
                18 => {
                    let fade = on.then_some((8, FadeShape::Linear));
                    d.loop_clips(&some, LoopTo::Length(50 + dice.roll(600)), fade)
                }
                19 => d.unloop_clips(&some, if on { Unloop::Remove } else { Unloop::Flatten }),
                20 => d.bring_to_front(&some).map(drop),
                21 => d.send_to_back(&some).map(drop),
                24 => d.separate_clips(&some, from),
                22 => d.toggle_time_lock(&some).map(drop),
                _ => d.toggle_edit_lock(&some).map(drop),
            };
            if done_now.is_err() {
                assert_eq!(b.doc, before, "seed {seed} step {step} kind {kind}");
                continue;
            }
            done += 1;
            let where_ = format!("seed {seed} step {step} kind {kind}");
            spans(&b.doc);
            for (l, r) in b.doc.tracks[0].clips.iter().zip(&b.doc.tracks[1].clips) {
                assert_eq!(l.props.layer, r.props.layer, "{where_}");
                assert_eq!(l.props.lock, r.props.lock, "{where_}");
                assert_eq!(l.span(), r.span(), "{where_}");
                let names = |c: &Clip| {
                    let groups = c.props.groups.iter();
                    groups.map(|g| (g.id, g.frames, g.pass)).collect::<Vec<_>>()
                };
                assert_eq!(names(l), names(r), "{where_}");
                // Every group plays inside the one around it.
                assert!(l.span().start <= l.start, "{where_}");
            }
            let text = serde_json::to_string(&b.doc)?;
            assert_eq!(serde_json::from_str::<Session>(&text)?, b.doc, "{where_}");
            let out = b.render(&[0, 1])?;
            for side in [0, 1] {
                for (n, x) in reference(&b.doc, side).iter().enumerate() {
                    let got = out[n][side];
                    assert!((got - x).abs() < 1e-6, "{where_} at {n}: {got} {x}");
                }
            }
            assert_eq!(b.render(&[2])?[..], mono[..], "{where_}");
            history.record(before);
            states.push(b.doc.clone());
        }
        for state in states.iter().rev().skip(1) {
            assert!(history.undo(&mut b.doc));
            assert_eq!(&b.doc, state);
        }
        for state in &states[1..] {
            assert!(history.redo(&mut b.doc));
            assert_eq!(&b.doc, state);
        }
    }
    assert!(done > 600, "{done}");
    Ok(())
}
#[test]
fn every_pass_of_a_loop_copies_the_clip_as_it_was() -> Result<()> {
    for fade in [None, Some((10, FadeShape::Linear))] {
        let mut b = bench(48_000, &[(100, 20, 50)])?;
        let one = at(&[0]);
        let source = b.doc.tracks[0].clips[0].clone();
        b.doc.loop_clips(&one, LoopTo::Count(3), fade)?;
        for track in &b.doc.tracks[..2] {
            assert!(track.clips.iter().all(|c| c.props.groups.len() == 1));
            // Nothing follows the last pass, so it does not fade out.
            let last = track.clips.iter().max_by_key(|c| c.start).unwrap();
            assert_eq!(last.fades.map_or(0, |f| f.fade_out), 0);
        }
        b.doc.unloop_clips(&one, Unloop::Flatten)?;
        let clips = &b.doc.tracks[0].clips;
        assert!(clips.iter().all(|c| c.props == source.props));
        assert_eq!(clips.len(), 3);
    }
    Ok(())
}
#[test]
fn unlooping_keeps_the_pass_that_is_longest_without_its_crossfade() -> Result<()> {
    let mut b = bench(48_000, &[(100, 30, 50)])?;
    let fade = Some((10, FadeShape::Linear));
    b.doc.loop_clips(&at(&[0]), LoopTo::Length(90), fade)?;
    b.doc.trim_clips(&b.pair(), Trim::StartTo(105))?;
    b.doc.unloop_clips(&at(&[0]), Unloop::Remove)?;
    assert_eq!(spans(&b.doc), [(105, 35, 45)]);
    Ok(())
}
#[test]
fn a_loop_crossfade_never_replaces_a_fade_out() -> Result<()> {
    let mut b = bench(48_000, &[(100, 30, 50)])?;
    for track in &mut b.doc.tracks[..2] {
        let clip = &mut track.clips[0];
        clip.fades = Some(Fades {
            in_shape: FadeShape::Linear,
            out_shape: FadeShape::Linear,
            first: clip.offset,
            end: clip.offset + clip.frames,
            fade_in: 0,
            fade_out: 5,
        });
    }
    let first = b.doc.clone();
    let one = at(&[0]);
    let fade = Some((10, FadeShape::Linear));
    assert!(b.doc.loop_clips(&one, LoopTo::Count(2), fade).is_err());
    assert_eq!(b.doc, first);
    // Without a crossfade every pass keeps the fade, and so does the source.
    b.doc.loop_clips(&one, LoopTo::Count(2), None)?;
    b.doc.unloop_clips(&one, Unloop::Remove)?;
    assert_eq!(b.doc, first);
    Ok(())
}
#[test]
fn endless_loops_are_refused() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 1)])?;
    let first = b.doc.clone();
    for frames in [1 << 63, u64::MAX, 100_001] {
        assert!(
            b.doc
                .loop_clips(&at(&[0]), LoopTo::Length(frames), None)
                .is_err()
        );
        assert_eq!(b.doc, first);
    }
    Ok(())
}
#[test]
fn long_loops_come_apart_quickly() -> Result<()> {
    for how in [Unloop::Remove, Unloop::Flatten] {
        let mut b = bench(48_000, &[(0, 0, 1)])?;
        b.doc.tracks.remove(0);
        b.doc.tracks.remove(0);
        b.doc.tracks[0].clips = vec![clip("M.wav", 0, 0, 1)];
        b.doc.loop_clips(&at(&[0]), LoopTo::Count(100_000), None)?;
        let start = std::time::Instant::now();
        b.doc.unloop_clips(&at(&[0]), how)?;
        // Checking every pass against every other takes minutes.
        assert!(start.elapsed().as_secs() < 20);
    }
    Ok(())
}

#[test]
fn a_loop_ends_with_its_last_silence() -> Result<()> {
    let mut b = bench(48_000, &[(0, 0, 120)])?;
    b.doc.minimum_frames = None;
    b.doc.tracks.truncate(2);
    let pair = b.pair();
    b.doc.group_clips(&pair, 0..480, None)?;
    b.doc.loop_clips(&at(&[0]), LoopTo::Count(2), None)?;
    let mut player = b.doc.compile(&b.path, &mut b.pool)?;
    assert_eq!(player.end(), 960);
    player.set_loop(Some(0..960))?;
    Ok(())
}
#[test]
fn copied_takes_have_names_of_their_own() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 100)])?;
    for track in &mut b.doc.tracks {
        (track.name, track.take) = ("Kick".into(), None);
    }
    for track in 0..3 {
        b.doc.duplicate_take(track)?;
    }
    let mut names = b.doc.tracks[3..].iter().map(|t| t.name.as_str());
    let all = names.clone().collect::<BTreeSet<_>>();
    assert_eq!(all.len(), 3);
    assert_eq!(names.next(), Some("Kick · Take 1"));
    Ok(())
}
#[test]
fn colors_go_to_whole_groups_and_locked_clips_and_change_no_sound() -> Result<()> {
    let mut b = bench(48_000, &[(100, 0, 100), (200, 100, 100), (400, 500, 100)])?;
    let plain = b.doc.clone();
    assert!(!serde_json::to_string(&plain)?.contains("color"));
    b.doc.toggle_edit_lock(&at(&[0]))?;
    let locked = b.doc.clone();
    b.doc.color_clips(&at(&[0, 2]), Some([9, 80, 200]))?;
    let colors = |d: &Session| {
        let clips = d.tracks[0].clips.iter();
        clips.map(|c| c.props.color.is_some()).collect::<Vec<_>>()
    };
    assert_eq!(colors(&b.doc), [true, false, true]);
    assert!(locked.recolored(&b.doc) && b.doc.recolored(&locked));
    assert!(!locked.recolored(&locked));
    let mut moved = b.doc.clone();
    moved.tracks[0].clips[1].muted = true;
    assert!(!locked.recolored(&moved));
    let read: Session = serde_json::from_str(&serde_json::to_string(&b.doc)?)?;
    assert_eq!(read, b.doc);
    b.doc.color_clips(&at(&[0, 2]), None)?;
    assert_eq!(b.doc, locked);
    // Both halves of a split clip keep the color, and can be healed.
    let mut doc = plain.clone();
    doc.color_clips(&at(&[2]), Some([1; 3]))?;
    let pair = b.pair();
    doc.clear_range(&pair, 440..460, false)?;
    assert_eq!(colors(&doc), [false, false, true, true]);
    assert!(doc.color_clips(&at(&[99]), None).is_err());
    Ok(())
}
