//! Elastic Audio through the public session API.
use brotools_engine::{
    Elastic, History, Lines, MediaPool, NewFile, Quantize, Reserved, Result, Session, Shape,
    WarpEdit, Watch, open_audio,
};
use std::path::Path;

/// Clicks, each with a level of its own, on a quiet tone.
fn recording(path: &Path, clicks: &[(usize, f32)]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(path, spec)?;
    for n in 0..96_000 {
        let tone = (n as f32 * 0.03).sin() * 0.05;
        let click = clicks.iter().find(|c| (c.0..c.0 + 40).contains(&n));
        let x = tone + click.map_or(0., |c| c.1);
        wav.write_sample(x)?;
        wav.write_sample(x * 0.5)?;
    }
    wav.finalize()?;
    Ok(())
}
#[test]
fn a_tone_goes_up_an_octave_and_keeps_its_length() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, file) = (
        dir.path().join("Song.brotools"),
        dir.path().join("Tone.wav"),
    );
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(&file, spec)?;
    for n in 0..96_000 {
        wav.write_sample((n as f32 * 440. / 48_000. * std::f32::consts::TAU).sin() * 0.5)?;
    }
    wav.finalize()?;
    let mut doc = Session::stems(&path, std::slice::from_ref(&file))?;
    doc.bind_media(&path)?;
    // A part of the recording, somewhere in the session.
    let clip = &mut doc.tracks[0].clips[0];
    (clip.start, clip.offset, clip.frames) = (7_000, 20_000, 48_000);
    // Settings are metadata even when a new recording is rendered for pitch.
    let mut tuner = brotools_engine::plugins::Insert::new("tuner");
    tuner.params.insert("a440".into(), 442.);
    let mut amp = brotools_engine::plugins::Insert::new("amp");
    amp.params.insert("voice".into(), 3.);
    doc.tracks[0].inserts = vec![tuner, amp];
    let rows = [doc.tracks[0].clips[0].row()].into();
    doc.store_listed_rig(&rows, 0)?;
    doc.tracks[0].inserts.clear();
    let start = doc.clone();
    let mut pool = MediaPool::default();
    let mut tune = |doc: &mut Session, cents, frames| {
        let edits = [((0, 0), WarpEdit::Tune(cents, frames))];
        let (reserved, watch) = (Reserved::default(), Watch::default());
        doc.warp_clips(&path, &mut pool, &edits, &reserved, &watch)
    };
    for (how, _) in Elastic::ALL {
        doc = start.clone();
        doc.set_elastic(&[0].into(), Some(how))?;
        if how == Elastic::Varispeed {
            assert!(tune(&mut doc, 1_200, 48_000).is_err());
            continue;
        }
        for (cents, frames, wanted) in [(1_200, 48_000, 880.), (-700, 72_000, 293.66)] {
            assert_eq!(tune(&mut doc, cents, frames)?.len(), 1);
            let saved = dir.path().join(format!("{how:?}-{cents}.brotools"));
            doc.save_new(&saved)?;
            let reopened = Session::load(&saved)?;
            let clip = &reopened.tracks[0].clips[0];
            assert_eq!(clip.media, doc.tracks[0].clips[0].media);
            assert_ne!(clip.media, start.tracks[0].clips[0].media);
            assert_eq!(
                (clip.start, clip.frames, clip.cents()),
                (7_000, frames, cents)
            );
            assert!((clip.recorded() - 48_000.).abs() < 1.);
            assert_eq!(clip.props.amp.as_ref().unwrap()["voice"], 3.);
            assert_eq!(clip.props.pedals[0].params["a440"], 442.);
            let all = open_audio(&dir.path().join(&clip.media))?.into_samples::<f32>();
            let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
            let from = clip.offset as usize;
            let own = &all[from..from + frames as usize];
            let ups = own.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count();
            let tone = ups as f64 * 48_000. / frames as f64;
            assert!((tone - wanted).abs() < wanted * 0.01, "{how:?} {tone}");
            let loud = own.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!((0.45..0.6).contains(&loud), "{how:?} {loud}");
        }
        // Without either it plays the recording itself again.
        assert!(tune(&mut doc, 0, 48_000)?.is_empty());
        assert_eq!(doc.tracks[0].clips, start.tracks[0].clips);
    }
    Ok(())
}
#[test]
fn a_moved_warp_marker_stretches_both_sides_and_nothing_else() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, file) = (dir.path().join("Song.brotools"), dir.path().join("Kit.wav"));
    recording(&file, &[(10_000, 0.5), (30_000, 0.9), (60_000, 0.7)])?;
    let bytes = std::fs::read(&file)?;
    let mut doc = Session::stems(&path, std::slice::from_ref(&file))?;
    doc.bind_media(&path)?;
    let mut pool = MediaPool::default();
    let mut warp = |doc: &mut Session, edits: &[WarpEdit]| -> Result<Vec<NewFile>> {
        let edits = edits.iter().map(|e| ((0, 0), *e)).collect::<Vec<_>>();
        doc.warp_clips(
            &path,
            &mut pool,
            &edits,
            &Reserved::default(),
            &Watch::default(),
        )
    };
    // What the clip plays on its left side.
    let heard = |doc: &Session| -> Result<Vec<f32>> {
        let clip = &doc.tracks[0].clips[0];
        let all = open_audio(&dir.path().join(&clip.media))?.into_samples::<f32>();
        let all = all.collect::<std::result::Result<Vec<_>, _>>()?;
        let own = all.as_chunks::<2>().0;
        assert!(own.iter().all(|f| (f[0] * 0.5 - f[1]).abs() < 1e-5));
        let from = clip.offset as usize;
        Ok(own[from..from + clip.frames as usize]
            .iter()
            .map(|f| f[0])
            .collect())
    };
    let first = heard(&doc)?;
    let start = doc.clone();
    for (how, _) in Elastic::ALL {
        doc = start.clone();
        doc.set_elastic(&[0].into(), Some(how))?;
        // Markers alone change nothing, and make no file.
        let marks = [10_000, 60_000].map(WarpEdit::Add);
        assert!(warp(&mut doc, &marks)?.is_empty());
        assert_eq!(doc.tracks[0].clips[0].media, start.tracks[0].clips[0].media);
        assert_eq!(warp(&mut doc, &[WarpEdit::Move(30_000, 36_000)])?.len(), 1);
        let clip = &doc.tracks[0].clips[0];
        assert_eq!((clip.start, clip.frames), (0, 96_000));
        let now = heard(&doc)?;
        let before = doc.clone();
        assert!(warp(&mut doc, &[WarpEdit::Relocate(36_000, 61_000)]).is_err());
        assert_eq!(doc, before);
        assert!(warp(&mut doc, &[WarpEdit::Relocate(36_000, 40_000)])?.is_empty());
        let changed = &doc.tracks[0].clips[0];
        assert_eq!(changed.media, before.tracks[0].clips[0].media);
        let handles = changed.props.warp.as_ref().unwrap().handles();
        assert!(handles.iter().any(|m| m.at == 40_000));
        assert!(!handles.iter().any(|m| m.at == 36_000));
        assert_eq!(heard(&doc)?, now);
        let mut again = doc.clone();
        assert_eq!(
            warp(&mut again, &[WarpEdit::Move(40_000, 42_000)])?.len(),
            1
        );
        assert!(now[..10_000] == first[..10_000] && now[60_000..] == first[60_000..]);
        // The click is where the marker went, with all of its level.
        let loud = |from: usize, to: usize| {
            let all = now[from..to].iter().enumerate();
            let top = all.max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
            (from + top.0, *top.1)
        };
        let (at, level) = loud(12_000, 59_000);
        assert!((35_990..36_050).contains(&at), "{how:?} {at}");
        assert!((level - 0.9).abs() < 0.12, "{how:?} {level}");
        // It opens again as it was, and knows its recording.
        let saved = dir.path().join(format!("{how:?}.brotools"));
        let unmarked = doc.clone();
        assert!(warp(&mut doc, &[WarpEdit::Event(23_000, true)])?.is_empty());
        doc.save_new(&saved)?;
        let mut doc_loaded = Session::load(&saved)?;
        assert_eq!(doc_loaded, doc);
        assert_eq!(heard(&doc_loaded)?, now);
        assert!(warp(&mut doc_loaded, &[WarpEdit::Event(23_000, false)])?.is_empty());
        assert_eq!(doc_loaded, unmarked);
        doc = doc_loaded;
        // Trimmed as a whole, and back to what was recorded.
        warp(&mut doc, &[WarpEdit::Stretch(false, 120_000)])?;
        assert_eq!(doc.tracks[0].clips[0].frames, 120_000);
        assert_eq!(heard(&doc)?.len(), 120_000);
        assert!(warp(&mut doc, &[WarpEdit::Clear])?.is_empty());
        assert_eq!(doc.tracks[0].clips, start.tracks[0].clips);
    }
    let far = warp(&mut doc, &[WarpEdit::Stretch(false, 1_000)]);
    assert!(far.unwrap_err().to_string().contains("further"));
    assert_eq!(std::fs::read(&file)?, bytes);
    Ok(())
}
/// What is stretched while it plays has every sample of the file that is written
/// otherwise, in a bounce, from any place while it streams, and after an edit. Sounds
/// that are quantized are heard on the grid.
#[test]
fn real_time_sounds_as_rendered_and_writes_no_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (path, file) = (dir.path().join("Song.brotools"), dir.path().join("Kit.wav"));
    recording(&file, &[(10_000, 0.5), (26_000, 0.9), (60_000, 0.7)])?;
    let mut start = Session::stems(&path, std::slice::from_ref(&file))?;
    start.bind_media(&path)?;
    let mut pool = MediaPool::default();
    let (reserved, watch) = (Reserved::default(), Watch::default());
    let own = (0, 0);
    let files = || Ok::<_, std::io::Error>(std::fs::read_dir(dir.path())?.count());
    let heard = |doc: &Session, pool: &mut MediaPool, from: usize, live: bool| {
        let mut player = doc.audition(&path, pool)?;
        player.seek(from as u64);
        if live {
            player.stream()?;
        }
        player.play();
        let mut out = vec![[0f32; 2]; if live { 8_192 } else { 130_000 - from }];
        out.chunks_mut(512).for_each(|block| player.render(block));
        assert_eq!(player.take_gaps(), 0);
        Ok::<_, Box<dyn std::error::Error>>(out)
    };
    for (how, _) in Elastic::ALL {
        let mut written = start.clone();
        written.set_elastic(&[0].into(), Some(how))?;
        let mut live = written.clone();
        live.stretch_live(&[0].into(), true)?;
        let mut edits = vec![
            WarpEdit::Move(1_000, 1_200),
            WarpEdit::Move(26_000, 36_000),
            WarpEdit::Relocate(36_000, 38_000),
            WarpEdit::Stretch(false, 120_000),
        ];
        if how != Elastic::Varispeed {
            edits.extend([WarpEdit::Tune(300, 110_000), WarpEdit::Tune(-500, 110_000)]);
        }
        if how == Elastic::Monophonic {
            edits.push(WarpEdit::Envelope(-500, 110_000, Some(0)));
        }
        for edit in edits {
            let previous = (how == Elastic::Monophonic && matches!(edit, WarpEdit::Tune(-500, _)))
                .then(|| [written.clone(), live.clone()]);
            let voice = live.tracks[0].clips[0].stretched();
            let original = if matches!(edit, WarpEdit::Relocate(..)) {
                Some(heard(&live, &mut MediaPool::default(), 0, false)?)
            } else {
                None
            };
            let edit = [(own, edit)];
            written.warp_clips(&path, &mut pool, &edit, &reserved, &watch)?;
            let before = files()?;
            live.warp_clips(&path, &mut pool, &edit, &reserved, &watch)?;
            assert_eq!(files()?, before);
            if let WarpEdit::Envelope(_, _, target) = edit[0].1 {
                let clip = &live.tracks[0].clips[0];
                assert_eq!(clip.formants(), target);
                assert_ne!(clip.stretched(), voice);
            }
            if let Some(original) = original {
                assert_eq!(live.tracks[0].clips[0].stretched(), voice);
                let place = dir.path().join(format!("Relocated {how:?}.brotools"));
                live.save_new(&place)?;
                let reopened = Session::load(&place)?;
                assert_eq!(reopened, live);
                let moved = heard(&reopened, &mut MediaPool::default(), 0, false)?;
                assert!(original == moved, "{how:?} relocation changed live samples");
                let stream = heard(&reopened, &mut MediaPool::default(), 33_000, true)?;
                assert!(
                    stream == original[33_000..41_192],
                    "{how:?} stream changed near the bend"
                );
            }
            let (a, b) = (&written.tracks[0].clips[0], &live.tracks[0].clips[0]);
            assert_eq!((a.start, a.offset, a.frames), (b.start, b.offset, b.frames));
            assert_eq!(b.media, start.tracks[0].clips[0].media);
            let all = heard(&written, &mut pool, 0, false)?;
            assert!(
                heard(&live, &mut pool, 0, false)? == all,
                "{how:?} {edit:?}"
            );
            assert!(heard(&live, &mut pool, 50_001, true)? == all[50_001..58_193]);
            if let Some(previous) = previous {
                for (mut target, source) in previous.into_iter().zip([&written, &live]) {
                    let mut take = source.tracks[0].clone();
                    take.name = "Alternate".into();
                    take.mute = true;
                    target.tracks.push(take.clone());
                    let count = files()?;
                    let list = target.matching_alternates(own, Default::default())?;
                    assert_eq!(list.len(), 1);
                    let next = list[0].replacement(&path)?;
                    assert_eq!(next.props.warp, take.clips[0].props.warp);
                    target.tracks[1].clips[0].frames -= 1;
                    assert!(
                        target
                            .matching_alternates(own, Default::default())?
                            .is_empty()
                    );
                    target.tracks[1].clips[0].frames += 1;
                    let before = target.clone();
                    let mut history = History::default();
                    history.record(before.clone());
                    target.tracks[0].clips[0] = next;
                    assert!(heard(&target, &mut pool, 0, false)? == all);
                    assert_eq!(target.tracks[1], take);
                    assert_eq!(files()?, count);
                    let after = target.clone();
                    assert!(history.undo(&mut target) && target == before);
                    assert!(history.redo(&mut target) && target == after);
                    if target.tracks[0].props.real_time {
                        target.tracks[0].clips[0].media = "Wrong.wav".into();
                        assert!(target.matching_alternates(own, Default::default()).is_err());
                        target = after;
                    }
                    target.tracks[0].props.real_time ^= true;
                    assert!(target.matching_alternates(own, Default::default()).is_err());
                }
            }
        }
        // It opens as it was, and becomes a file when that is asked for.
        let saved = dir.path().join(format!("Live {how:?}.brotools"));
        live.save_new(&saved)?;
        assert_eq!(Session::load(&saved)?, live);
        live.collect_media(&path, &dir.path().join(format!("Copy {how:?}")), None)?;
        assert!(live.set_elastic(&[0].into(), None).is_err());
        // Also of a clip that was cut short, which then sounds as before.
        let clip = &mut live.tracks[0].clips[0];
        (clip.start, clip.offset, clip.frames) = (40_000, clip.offset + 40_000, 9_000);
        let all = heard(&live, &mut pool, 0, false)?;
        live.stretch_live(&[0].into(), false)?;
        let made = live.process_clips(&path, &mut pool, &[own], &reserved, &watch)?;
        assert!(heard(&live, &mut pool, 0, false)? == all);
        assert!(made.len() == 1 && live.tracks[0].clips[0].media != Path::new("Kit.wav"));
    }
    // The clicks go to the quarters, 24,000 frames apart, and are found there again.
    let file = dir.path().join("Late.wav");
    recording(&file, &[(22_000, 0.5), (50_000, 0.9), (75_000, 0.7)])?;
    let mut doc = Session::stems(&path, &[file])?;
    doc.bind_media(&path)?;
    doc.set_elastic(&[0].into(), Some(Elastic::Rhythmic))?;
    doc.stretch_live(&[0].into(), true)?;
    let to = Quantize {
        starts: false,
        ends: false,
        keep: false,
        lines: Lines {
            note: 4,
            kind: Shape::Straight,
            tuplet: None,
            offset: 0,
            swing: 0,
        },
        include: None,
        exclude: None,
        strength: 100,
        random: 0,
    };
    doc.audition(&path, &mut pool)?;
    let clip = &doc.tracks[0].clips[0];
    let sounds = pool.sounds(&path, 48_000, clip)?;
    let found = sounds.iter().map(|s| s.source().transients(48_000));
    let found = vec![found.collect::<Result<Vec<_>>>()?];
    let places = |doc: &Session| {
        let all = doc.tracks[0].transients(&found).into_iter();
        // Without the one that the tone itself begins with.
        let mut all = all
            .map(|t| t.at)
            .filter(|at| *at > 1_000)
            .collect::<Vec<_>>();
        all.dedup();
        all
    };
    assert_eq!(places(&doc).len(), 3);
    let all = [(0, found.clone())].into();
    let area = (&[own].into(), &(0..96_000));
    let (moves, stay) = doc.quantize_events(area, &all, &to, 1)?;
    assert_eq!((moves[&own].len(), stay), (3, 0));
    doc.move_warps(&path, &mut pool, &moves, &reserved, &watch)?;
    assert_eq!(places(&doc), [24_000, 48_000, 72_000]);
    let all = heard(&doc, &mut pool, 0, false)?;
    for (line, level) in [(24_000, 0.5), (48_000, 0.9), (72_000, 0.7)] {
        let loud = all[line - 20..line + 60].iter().map(|f| f[0]);
        assert!((loud.fold(0., f32::max) - level).abs() < 0.1);
        assert!(all[line - 400..line - 20].iter().all(|f| f[0].abs() < 0.1));
    }
    Ok(())
}
