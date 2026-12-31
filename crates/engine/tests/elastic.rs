//! Elastic Audio through the public session API.
use brotools_engine::{
    Elastic, MediaPool, NewFile, Reserved, Result, Session, WarpEdit, Watch, open_audio,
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
            let clip = &doc.tracks[0].clips[0];
            assert_eq!(
                (clip.start, clip.frames, clip.cents()),
                (7_000, frames, cents)
            );
            assert!((clip.recorded() - 48_000.).abs() < 1.);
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
        doc.save_new(&saved)?;
        assert_eq!(Session::load(&saved)?, doc);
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
