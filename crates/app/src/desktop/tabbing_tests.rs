use super::super::tools::tests::Window;
use super::*;
use egui::Event;

/// Where the drums on the two tracks begin.
const HITS: [&[usize]; 2] = [&[10_000, 20_000, 40_000], &[10_300, 30_000]];

/// Two tracks with drums, and the cursor at the start of the first.
fn window() -> Result<Window> {
    let mut w = Window::new()?;
    let path = w.studio.path.clone();
    let mut files = vec![];
    for (name, hits) in [("Kick.wav", HITS[0]), ("Snare.wav", HITS[1])] {
        let file = path.with_file_name(name);
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&file, spec)?;
        for n in 0..48_000 {
            let since = hits.iter().filter(|h| **h <= n).max();
            let x = since.map_or(0., |h| {
                let time = (n - h) as f32 / 48_000.;
                (time * 150. * std::f32::consts::TAU).cos() * (-time * 25.).exp()
            });
            wav.write_sample((x * 20_000.) as i16)?;
        }
        wav.finalize()?;
        files.push(file);
    }
    let path = path.with_file_name("Drums.brotools");
    Session::stems(&path, &files)?.save_new(&path)?;
    w.studio.run(Action::Open(path))?;
    place(&mut w, 0, (0, 0));
    Ok(w)
}
fn place(w: &mut Window, at: u64, tracks: (usize, usize)) {
    let span = tools::Span::over(tracks.0..=tracks.1, &(at..at));
    w.studio.mark(span).unwrap();
    w.studio.picked();
    w.frame(vec![]);
}
fn event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}
fn tab(w: &mut Window, modifiers: Modifiers) {
    w.frame(vec![event(Key::Tab, modifiers)]);
    settle(w);
}
/// Until nothing is looked through any more.
fn settle(w: &mut Window) {
    let since = Instant::now();
    while w.studio.tabbing.work.is_some() {
        assert!(since.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(1));
        let ctx = w.ctx.clone();
        w.studio.poll_tabs(&ctx);
    }
    let status = &w.studio.status;
    assert!(!status.starts_with("Error") && status != SEARCH, "{status}");
}
fn range(w: &Window) -> std::ops::Range<u64> {
    w.studio.span.as_ref().unwrap().range()
}
fn near(at: u64, wanted: usize) {
    let wanted = wanted as u64;
    assert!(at <= wanted && wanted - at < 5, "{at} {wanted}");
}

#[test]
fn tab_goes_from_clip_edge_to_clip_edge() -> Result<()> {
    let mut w = window()?;
    w.studio.mark(tools::Span::over(0..=0, &(15_000..25_000)))?;
    let cut = w.studio.separation();
    w.studio.action(cut);
    place(&mut w, 0, (0, 0));
    for at in [15_000, 25_000, 48_000, 48_000] {
        tab(&mut w, Modifiers::NONE);
        assert_eq!((w.studio.cursor, range(&w)), (at, at..at));
    }
    for at in [25_000, 15_000, 0, 0] {
        tab(&mut w, BACK);
        assert_eq!((w.studio.cursor, range(&w)), (at, at..at));
    }
    // With Shift the other end of the selection stays.
    tab(&mut w, Modifiers::NONE);
    for end in [25_000, 48_000] {
        tab(&mut w, Modifiers::SHIFT);
        assert_eq!(range(&w), 15_000..end);
    }
    for back in [15_000..25_000, 15_000..15_000, 0..15_000] {
        tab(&mut w, BACK | Modifiers::SHIFT);
        assert_eq!(range(&w), back);
    }
    // From a selection it goes on where that ends.
    place(&mut w, 0, (0, 0));
    w.studio.mark(tools::Span::over(0..=0, &(1_000..20_000)))?;
    tab(&mut w, Modifiers::NONE);
    assert_eq!(range(&w), 25_000..25_000);
    Ok(())
}
#[test]
fn with_the_button_on_it_goes_from_sound_to_sound() -> Result<()> {
    let mut w = window()?;
    w.frame(vec![event(TOGGLE, Modifiers::COMMAND | Modifiers::ALT)]);
    assert!(w.studio.tabbing.on);
    for at in HITS[0] {
        tab(&mut w, Modifiers::NONE);
        near(w.studio.cursor, *at);
    }
    tab(&mut w, Modifiers::NONE);
    assert_eq!(w.studio.cursor, 48_000);
    for at in HITS[0].iter().rev() {
        tab(&mut w, BACK);
        near(w.studio.cursor, *at);
    }
    tab(&mut w, Modifiers::SHIFT);
    tab(&mut w, Modifiers::SHIFT);
    near(range(&w).start, 10_000);
    near(range(&w).end, 40_000);
    tab(&mut w, BACK | Modifiers::SHIFT);
    near(range(&w).end, 20_000);
    // Off again, it knows only the clip.
    w.frame(vec![event(TOGGLE, Modifiers::COMMAND | Modifiers::ALT)]);
    tab(&mut w, Modifiers::NONE);
    assert_eq!(w.studio.cursor, 48_000);
    Ok(())
}
#[test]
fn sounds_of_several_tracks_that_belong_together_are_one() -> Result<()> {
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    place(&mut w, 0, (0, 1));
    for at in [10_000, 20_000, 30_000, 40_000, 48_000] {
        tab(&mut w, Modifiers::NONE);
        assert!(w.studio.cursor <= at && at - w.studio.cursor < 5, "{at}");
        assert_eq!(w.studio.span.as_ref().unwrap().tracks(), 0..=1);
    }
    Ok(())
}
#[test]
fn quick_presses_are_all_carried_out_once_the_sounds_are_known() -> Result<()> {
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    let one = event(Key::Tab, Modifiers::NONE);
    // Nothing is done in the frame itself, which waits for nothing.
    w.frame(vec![one.clone(), one.clone()]);
    assert_eq!((w.studio.cursor, w.studio.status.as_str()), (0, SEARCH));
    w.frame(vec![one]);
    settle(&mut w);
    near(w.studio.cursor, 40_000);
    // A moved clip needs no new search.
    let doc = w.studio.doc.as_mut().unwrap();
    doc.tracks[0].clips[0].start = 5_000;
    place(&mut w, 0, (0, 0));
    for wanted in [5_000, 15_000] {
        w.frame(vec![event(Key::Tab, Modifiers::NONE)]);
        assert!(w.studio.tabbing.work.is_none());
        near(w.studio.cursor, wanted);
    }
    Ok(())
}
#[test]
fn a_cursor_put_elsewhere_meanwhile_stays_there() -> Result<()> {
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    let one = || vec![event(Key::Tab, Modifiers::NONE)];
    w.frame(one());
    place(&mut w, 25_000, (0, 0));
    settle(&mut w);
    assert_eq!(w.studio.cursor, 25_000);
    // The next press begins from there.
    tab(&mut w, Modifiers::NONE);
    near(w.studio.cursor, 40_000);
    // Another track, with another recording.
    w.frame(vec![]);
    place(&mut w, 0, (1, 1));
    w.frame(one());
    w.studio.tab_to_transients(false);
    settle(&mut w);
    assert_eq!(w.studio.cursor, 0);
    Ok(())
}
#[test]
fn notes_are_sounds_too() -> Result<()> {
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    let note = |start, stop| brotools_engine::midi::Note {
        on: 0,
        off: None,
        channel: 0,
        key: 60,
        velocity: 90,
        start,
        stop,
    };
    w.studio.score.notes = vec![vec![note(2_000, 3_000), note(3_000, 4_500)]];
    for at in [2_000, 3_000, 4_500] {
        tab(&mut w, Modifiers::NONE);
        assert_eq!(w.studio.cursor, at);
    }
    tab(&mut w, Modifiers::NONE);
    near(w.studio.cursor, 10_000);
    Ok(())
}
#[test]
fn tab_belongs_to_what_has_the_focus() -> Result<()> {
    let mut w = window()?;
    let field = egui::Id::new("a field");
    w.ctx.memory_mut(|m| m.request_focus(field));
    w.studio.tab_keys(&w.ctx.clone());
    tab(&mut w, Modifiers::NONE);
    assert_eq!(w.studio.cursor, 0);
    w.ctx.memory_mut(|m| m.surrender_focus(field));
    // Nor does it work behind a dialog, or without a track.
    w.studio.mark(tools::Span::over(0..=0, &(0..9)))?;
    w.studio.ask_shift();
    assert!(w.studio.dialog_open());
    tab(&mut w, Modifiers::NONE);
    assert_eq!((w.studio.cursor, range(&w)), (0, 0..9));
    w.studio.editing.dialog = None;
    // The mixer keeps it for its controls.
    w.studio.view = mix::View::Mix;
    tab(&mut w, Modifiers::NONE);
    assert_eq!((w.studio.cursor, range(&w)), (0, 0..9));
    w.studio.view = mix::View::Edit;
    w.studio.span = None;
    w.studio.paste_target = None;
    tab(&mut w, Modifiers::NONE);
    assert_eq!(w.studio.cursor, 0);
    // With one it takes the focus from nothing.
    w.ctx.memory_mut(|m| m.stop_text_input());
    let focus = w.ctx.memory(|m| m.focused());
    if let Some(focus) = focus {
        w.ctx.memory_mut(|m| m.surrender_focus(focus));
    }
    w.frame(vec![]);
    place(&mut w, 0, (0, 0));
    tab(&mut w, Modifiers::NONE);
    assert_eq!(w.studio.cursor, 48_000);
    assert_eq!(w.ctx.memory(|m| m.focused()), None);
    Ok(())
}
