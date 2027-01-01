use super::*;
use crate::desktop::tools::{Tool, tests::Window};

#[test]
fn the_scrubber_plays_under_the_hand_both_ways_and_leaves_the_insertion_there() -> Result<()> {
    for (percent, rate) in [(50, 0.5), (125, 1.25), (800, 8.)] {
        assert_eq!(speed(9, percent), rate);
        assert_eq!([0, 1, 5, 8].map(|n| speed(n, percent)), [0., -8., 1., 8.]);
    }
    let mut w = Window::new()?;
    w.studio.tool = Tool::Scrub;
    let (from, to) = (w.at(0.2, 0, 0.5), w.at(0.6, 0, 0.5));
    w.drag(from, to);
    assert!(
        w.studio.cursor.abs_diff(28_800) < 200,
        "{}",
        w.studio.cursor
    );
    let rows = [
        (0, Rect::from_x_y_ranges(0.0..=9., 0.0..=50.)),
        (1, Rect::from_x_y_ranges(0.0..=9., 50.0..=99.)),
    ];
    assert_eq!(under(&rows, 0, egui::pos2(5., 48.), None, None), [0, 1]);

    let mut trim = Window::new()?;
    trim.studio.tool = Tool::Trim;
    trim.studio.warps.scrub_trim = true;
    let original = trim.studio.doc.clone();
    let edge = |w: &Window, i: usize| w.studio.doc.as_ref().unwrap().tracks[i].clips[0].start;
    for (height, both) in [(0.5, false), (0.97, true)] {
        let from = trim.at(0.2, 0, height);
        let to = trim.at(0.4, 0, height);
        trim.drag(from, to);
        assert!(
            edge(&trim, 0).abs_diff(19200) < 100,
            "{} {}",
            edge(&trim, 0),
            trim.studio.status
        );
        assert_eq!(edge(&trim, 1) > 0, both);
        trim.studio.run(Action::Undo(false))?;
        assert_eq!(trim.studio.doc, original);
    }
    let from = trim.at(0.72, 0, 0.5);
    let to = trim.at(0.58, 0, 0.5);
    trim.frame(vec![egui::Event::PointerMoved(from)]);
    trim.button(from, true);
    trim.frame(vec![egui::Event::PointerMoved(to)]);
    assert!(trim.studio.scrub.as_ref().is_some_and(|s| s.trim.is_some()));
    assert_eq!(trim.studio.doc, original);
    trim.frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }]);
    trim.button(to, false);
    assert_eq!(trim.studio.doc, original);

    trim.studio.arrange("", |d| {
        d.tracks[0].clips.clear();
        Ok(())
    })?;
    let first = trim.at(0.2, 0, 0.97);
    let last = trim.at(0.4, 0, 0.97);
    trim.drag(first, last);
    assert!(
        edge(&trim, 1).abs_diff(19200) < 100,
        "{}",
        trim.studio.status
    );
    trim.studio.run(Action::Undo(false))?;
    trim.studio
        .begin_scrub_trim(vec![0, 1], 0., 12000, true, 100.)?;
    trim.studio.move_scrub(10., 100., egui::Modifiers::COMMAND);
    let own = trim.studio.scrub.as_ref().unwrap();
    assert_eq!(own.trim.as_ref().unwrap().zone, tools::Zone::TrimEnd);
    assert_eq!(own.place, 12100.);
    trim.studio.hush_scrub();

    // A recording that only rises falls while it is played backwards.
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("rise.wav");
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(&file, spec)?;
    for n in 0..48_000 {
        wav.write_sample(n as f32 / 96_000.)?;
    }
    wav.finalize()?;
    let path = dir.path().join("rise.brotools");
    let doc = Session::stems(&path, &[file])?;
    let aim = Arc::new(Aim::new(24_000));
    let mut player = doc.scrub(&path, &mut MediaPool::default(), &[0], &aim)?;
    player.play();
    let mut play = |blocks: usize| {
        let mut out = vec![[0f32; 2]; 256 * blocks];
        out.chunks_mut(256).for_each(|o| player.render(o));
        out
    };
    aim.follow(40_000.);
    let out = play(20);
    let there = aim.heard();
    // As fast as it was recorded once it is under way, and no faster.
    assert!((28_000..29_120).contains(&there), "{there}");
    assert!(out[2_000..].windows(2).all(|x| x[1][0] > x[0][0]));
    aim.follow(24_000.);
    let out = play(40);
    assert!(out[2_000..4_000].windows(2).all(|x| x[1][0] < x[0][0]));
    // A hand that rests is silent.
    play(200);
    assert!(aim.heard().abs_diff(24_000) < 10);
    assert!(play(1).iter().flatten().all(|x| x.abs() < 1e-3));
    for (rate, repeat) in [(1., true), (-1., false), (1., false)] {
        let aim = Arc::new(Aim::selected(12000..12317, rate, repeat)?);
        let mut player = doc.scrub(&path, &mut MediaPool::default(), &[0], &aim)?;
        player.play();
        let mut audio = vec![[0.; 2]; 1024];
        for block in audio.chunks_mut(256) {
            player.render(block);
        }
        assert!(audio[100][0] > 0.);
        if repeat {
            assert_eq!(audio[100], audio[417]);
            assert_eq!(audio[100], audio[734]);
        } else {
            assert_eq!(audio[100][0] > audio[200][0], rate < 0.);
            assert!(audio[317..].iter().flatten().all(|v| v.abs() < 1e-6));
        }
    }
    Ok(())
}
