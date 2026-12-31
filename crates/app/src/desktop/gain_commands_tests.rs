//! The commands of clip gain on a stereo pair.
use super::*;
use brotools_engine::{Clip, Take, Track};

#[test]
fn clip_gain_goes_through_every_command_in_one_step_each() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Gain.brotools");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(dir.path().join("a.wav"), spec)?;
    (0..9_000).try_for_each(|_| wav.write_sample(0.1f32))?;
    wav.finalize()?;
    let mut doc = Session::stems(&path, &[dir.path().join("a.wav")])?;
    let mut clip = doc.tracks[0].clips[0].clone();
    (clip.start, clip.offset, clip.frames) = (1_000, 500, 4_000);
    let other = Clip {
        start: 6_000,
        ..clip.clone()
    };
    doc.tracks[0].clips = vec![clip, other];
    let mut right = doc.tracks[0].clone();
    right.name = "R".into();
    doc.tracks.push(right);
    for (side, t) in (1..).zip(&mut doc.tracks) {
        t.take = Some(Take {
            group: 1,
            lane: 0,
            side,
        });
    }
    doc.save_new(&path)?;
    let mut s = Studio::default();
    s.run(Action::Open(path.clone()))?;
    fn tracks(s: &Studio) -> &[Track] {
        &s.doc.as_ref().unwrap().tracks
    }
    // What is heard at a frame, on both sides.
    fn level(s: &Studio, at: u64) -> f32 {
        let one = |t: &Track| {
            let clip = t
                .clips
                .iter()
                .find(|c| c.start <= at && at < c.start + c.frames);
            let clip = clip.unwrap();
            let line = clip_view::line(&clip.props.line, clip.offset + at - clip.start);
            clip.gain * line * t.gain * clip_view::line(&t.gain_points, at)
        };
        assert_eq!(one(&tracks(s)[0]), one(&tracks(s)[1]));
        one(&tracks(s)[0])
    }
    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 2e-3, "{a} is not {b}");
    }
    let mut steps = 0;
    let mut gain = |s: &mut Studio, how| -> Result<()> {
        s.run(Action::Command(edits::Command::Gain(how)))?;
        steps += 1;
        assert_eq!(s.history.done(), steps, "{}", s.status);
        Ok(())
    };
    s.selection = Some((0, 0));
    for _ in 0..4 {
        gain(&mut s, Gain::Nudge(true))?;
        s.selection = Some((0, 0));
    }
    // A whole clip keeps one value, and the next clip its own.
    assert!(tracks(&s)[1].clips[0].props.line.is_empty());
    near(level(&s, 2_000), 1.2589);
    near(level(&s, 7_000), 1.);
    // Only a part of it.
    let part = |s: &mut Studio, from, to| {
        let mut span = tools::Span::new(0, from);
        span.extend(1, to);
        (s.selection, s.span) = (None, Some(span));
    };
    part(&mut s, 2_000, 3_000);
    gain(&mut s, Gain::Clear)?;
    near(level(&s, 2_500), 1.);
    near(level(&s, 1_990), 1.2589);
    near(level(&s, 3_010), 1.2589);
    // On to the other clip, at the same distance.
    s.span = None;
    s.selection = Some((0, 0));
    s.copy_gain(false);
    assert!(s.holds_gain(), "{}", s.status);
    part(&mut s, 6_000, 6_000);
    s.cursor = 6_000;
    s.run(Action::Paste)?;
    let mut steps = steps + 1;
    let mut gain = |s: &mut Studio, how| -> Result<()> {
        s.run(Action::Command(edits::Command::Gain(how)))?;
        steps += 1;
        assert_eq!(s.history.done(), steps, "{}", s.status);
        Ok(())
    };
    near(level(&s, 7_500), 1.);
    near(level(&s, 9_000), 1.2589);
    // The settings wait while they are bypassed.
    let kept = tracks(&s).to_vec();
    s.span = None;
    s.selection = Some((0, 0));
    gain(&mut s, Gain::Bypass)?;
    near(level(&s, 1_500), 1.);
    s.selection = Some((0, 0));
    gain(&mut s, Gain::Bypass)?;
    assert_eq!(tracks(&s), kept);
    // To the volume and back it sounds the same.
    s.selection = Some((0, 0));
    gain(&mut s, Gain::ToVolume(true))?;
    assert!(tracks(&s)[0].clips[0].props.line.is_empty());
    assert!(!tracks(&s)[1].gain_points.is_empty());
    for (at, wanted) in [(1_500, 1.2589), (2_500, 1.), (3_500, 1.2589), (5_500, 1.)] {
        if at < 5_000 {
            near(level(&s, at), wanted);
        }
    }
    s.selection = Some((0, 0));
    gain(&mut s, Gain::ToClips(true))?;
    near(level(&s, 2_500), 1.);
    near(clip_view::line(&tracks(&s)[0].gain_points, 1_500), 1.);
    near(level(&s, 3_500), 1.2589);
    // Rendered, the files have it.
    s.selection = Some((0, 0));
    gain(&mut s, Gain::Render)?;
    let clip = &tracks(&s)[1].clips[0];
    assert!((clip.gain, clip.offset, clip.start) == (1., 0, 1_000) && clip.props.line.is_empty());
    let file = brotools_engine::open_audio(&dir.path().join(&clip.media))?;
    let audio = file
        .into_samples::<f32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    near(audio[500], 0.12589);
    near(audio[1_500], 0.1);
    let done = tracks(&s).to_vec();
    s.run(Action::Undo(false))?;
    assert!(tracks(&s) != done);
    s.run(Action::Undo(true))?;
    assert_eq!(tracks(&s), done);
    s.run(Action::Save(false))?;
    assert_eq!(Session::load(&path)?.tracks, done);
    Ok(())
}
