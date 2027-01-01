use super::super::tools::tests::Window;
use super::*;
use egui::Event;

/// Where the drums on the two tracks begin.
pub(in crate::desktop) const HITS: [&[usize]; 2] = [&[10_000, 20_000, 40_000], &[10_300, 30_000]];

/// Two tracks with drums, and the cursor at the start of the first.
pub(in crate::desktop) fn window() -> Result<Window> {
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
pub(in crate::desktop) fn place(w: &mut Window, at: u64, tracks: (usize, usize)) {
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
/// The key goes up again. Without this the next one counts as held, and on a Mac
/// Tab is also the key for the button.
fn up(key: Key, modifiers: Modifiers) -> Event {
    let mut up = event(key, modifiers);
    if let Event::Key { pressed, .. } = &mut up {
        *pressed = false;
    }
    up
}
fn tab(w: &mut Window, modifiers: Modifiers) {
    w.frame(vec![event(Key::Tab, modifiers)]);
    w.frame(vec![up(Key::Tab, modifiers)]);
    settle(w);
}
fn toggle(w: &mut Window) {
    let held = Modifiers::COMMAND | Modifiers::ALT;
    w.frame(vec![event(TOGGLE, held)]);
    w.frame(vec![up(TOGGLE, held)]);
}
/// Until nothing is looked through any more.
pub(in crate::desktop) fn search(w: &mut Window) {
    let since = Instant::now();
    while w.studio.tabbing.work.is_some() {
        assert!(since.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(1));
        let ctx = w.ctx.clone();
        w.studio.poll_tabs(&ctx);
    }
}
pub(in crate::desktop) fn settle(w: &mut Window) {
    search(w);
    let status = &w.studio.status;
    assert!(!status.starts_with("Error") && status != SEARCH, "{status}");
}
fn range(w: &Window) -> std::ops::Range<u64> {
    w.studio.span.as_ref().unwrap().range()
}
pub(in crate::desktop) fn near(at: u64, wanted: usize) {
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
    toggle(&mut w);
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
    toggle(&mut w);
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
    Ok(())
}
#[test]
fn a_press_counts_as_the_button_was_when_it_came() -> Result<()> {
    let mut w = window()?;
    let one = || event(Key::Tab, Modifiers::NONE);
    let both = Modifiers::COMMAND | Modifiers::ALT;
    let button = || event(TOGGLE, both);
    let lifted = || up(Key::Tab, Modifiers::NONE);
    // With a recording that has to be searched first, and once it is known.
    for known in [false, true] {
        w.studio.tab_to_transients(true);
        place(&mut w, 0, (0, 0));
        w.quick(vec![one(), lifted(), button()]);
        assert_eq!(w.studio.tabbing.work.is_none(), known);
        settle(&mut w);
        assert!(!w.studio.tabbing.on);
        w.frame(vec![up(TOGGLE, both)]);
        near(w.studio.cursor, 10_000);
        assert_ne!(w.studio.cursor, 0);
    }
    // One more with the button off goes on from there, to the end of the clip.
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    let back = event(Key::Tab, BACK | Modifiers::SHIFT);
    w.quick(vec![
        one(),
        lifted(),
        button(),
        up(TOGGLE, both),
        one(),
        back,
    ]);
    settle(&mut w);
    assert_eq!(range(&w), 0..48_000);
    Ok(())
}
/// The same with four notes on a track of their own, a quarter second apart.
pub(in crate::desktop) fn with_notes() -> Result<Window> {
    use brotools_engine::{
        Track,
        midi::{Event, MidiTrack},
    };
    let mut w = window()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let event = |tick, status: u8, data: &[u8]| Event {
        tick,
        status,
        meta: (status == 0xff).then_some(0x2f),
        data: data.to_vec(),
        was: None,
    };
    let mut events = vec![];
    for at in [0, 240, 480, 720] {
        events.push(event(at, 0x90, &[60, 64]));
        events.push(event(at + 120, 0x80, &[60, 0]));
    }
    events.push(event(960, 0xff, &[]));
    let mut keys = Track::auxiliary("Keys".into());
    keys.routing.auxiliary = false;
    keys.midi = Some(MidiTrack {
        patch: Default::default(),
        format: 1,
        ppq: 480,
        events: events.into(),
    });
    doc.tracks.push(keys);
    let (path, pool) = (w.studio.path.clone(), w.studio.pool.clone());
    w.studio.refresh(doc, path, pool)?;
    w.studio.tab_to_transients(true);
    Ok(w)
}
#[test]
fn notes_begin_and_end_on_tracks_of_their_own() -> Result<()> {
    let mut w = with_notes()?;
    place(&mut w, 0, (2, 2));
    for at in [6_000, 12_000, 18_000, 24_000] {
        tab(&mut w, Modifiers::NONE);
        assert_eq!(w.studio.cursor, at);
    }
    tab(&mut w, BACK);
    assert_eq!(w.studio.cursor, 18_000);
    // Together with the drums on the track above.
    place(&mut w, 0, (1, 2));
    for (at, drum) in [(6_000, false), (10_300, true), (12_000, false)] {
        tab(&mut w, Modifiers::NONE);
        near(w.studio.cursor, at);
        assert!(drum || w.studio.cursor == at as u64);
    }
    Ok(())
}
#[test]
fn a_chosen_clip_is_a_selection_too() -> Result<()> {
    let mut w = window()?;
    w.studio.mark(tools::Span::over(0..=0, &(15_000..25_000)))?;
    let cut = w.studio.separation();
    w.studio.action(cut);
    let choose = |w: &mut Window| {
        let clips = &w.studio.doc.as_ref().unwrap().tracks[0].clips;
        let middle = clips.iter().position(|c| c.start == 15_000).unwrap();
        w.studio.span = None;
        w.studio.selection = Some((0, middle));
        w.studio.cursor = 17_000;
    };
    for (on, held, wanted) in [
        (false, Modifiers::NONE, 48_000),
        (false, BACK, 0),
        (true, Modifiers::NONE, 40_000),
        (true, BACK, 10_000),
    ] {
        w.studio.tab_to_transients(on);
        choose(&mut w);
        tab(&mut w, held);
        near(w.studio.cursor, wanted);
    }
    choose(&mut w);
    tab(&mut w, Modifiers::SHIFT);
    assert_eq!(range(&w).start, 15_000);
    near(range(&w).end, 40_000);
    Ok(())
}
#[test]
fn a_press_at_a_new_place_counts_although_older_ones_wait() -> Result<()> {
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    let one = || vec![event(Key::Tab, Modifiers::NONE)];
    w.frame([one(), one()].concat());
    assert!(w.studio.tabbing.work.is_some());
    // Another track, while the first is still looked through.
    let span = tools::Span::over(1..=1, &(20_000..20_000));
    w.studio.mark(span)?;
    w.studio.tab(&[Step {
        back: false,
        extend: false,
    }]);
    settle(&mut w);
    near(w.studio.cursor, 30_000);
    assert_eq!(w.studio.span.as_ref().unwrap().tracks(), 1..=1);
    Ok(())
}
#[test]
fn a_key_held_through_a_search_is_carried_out_at_once() -> Result<()> {
    let mut w = window()?;
    w.studio.tab_to_transients(true);
    for back in [false, true] {
        w.studio.tab(&vec![
            Step {
                back,
                extend: false
            };
            200_000
        ]);
    }
    let since = Instant::now();
    settle(&mut w);
    assert_eq!(w.studio.cursor, 0);
    assert!(since.elapsed() < Duration::from_secs(20));
    Ok(())
}
#[test]
fn the_keys_for_the_button_work_in_order_and_once() -> Result<()> {
    let mut w = window()?;
    let both = Modifiers::COMMAND | Modifiers::ALT;
    let held = |repeat| Event::Key {
        key: TOGGLE,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: both,
    };
    let one = || event(Key::Tab, Modifiers::NONE);
    // To the end of the clip, and with the button on back to the last drum.
    let back = event(Key::Tab, BACK);
    let lifted = up(Key::Tab, Modifiers::NONE);
    w.quick(vec![one(), lifted, held(false), held(true), back]);
    settle(&mut w);
    assert!(w.studio.tabbing.on);
    near(w.studio.cursor, 40_000);
    // Not over the mixer.
    w.studio.view = mix::View::Mix;
    w.frame(vec![up(TOGGLE, both)]);
    w.frame(vec![held(false)]);
    assert!(w.studio.tabbing.on);
    Ok(())
}
#[test]
fn an_open_menu_keeps_tab() -> Result<()> {
    let mut w = window()?;
    let menu = egui::Id::new("a menu");
    egui::Popup::open_id(&w.ctx, menu);
    assert!(egui::Popup::is_any_open(&w.ctx));
    assert!(!w.studio.tab_keys(&w.ctx.clone()));
    let input = egui::RawInput {
        events: vec![event(Key::Tab, Modifiers::NONE)],
        ..Default::default()
    };
    let studio = &mut w.studio;
    let _ = w.ctx.run(input, |ctx| {
        egui::Popup::open_id(ctx, menu);
        assert!(!studio.tab_keys(ctx));
    });
    assert_eq!(w.studio.cursor, 0);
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
#[test]
fn clips_are_selected_in_turn_renamed_together_and_floats_hide() -> Result<()> {
    use egui::{Event, Key, Modifiers};
    let mut w = tools::tests::Window::new()?;
    w.studio.run(Action::Place(24_000))?;
    w.studio.pick_clip(0, 0);
    let doc = w.studio.doc.as_mut().ok_or("a session")?;
    let first = doc.tracks[0].clips[0].clone();
    for start in [48_000, 120_000] {
        let clip = brotools_engine::Clip {
            start,
            ..first.clone()
        };
        doc.tracks[0].clips.push(clip);
    }
    let doc = doc.clone();
    w.studio
        .refresh(doc, w.studio.path.clone(), w.studio.pool.clone())?;
    w.studio.pick_clip(0, 0);
    let range = |w: &tools::tests::Window| w.studio.area().ok().map(|a| a.range);
    let press = |w: &mut tools::tests::Window, key, held: Modifiers| {
        // As it is told on every system.
        let held = Modifiers {
            mac_cmd: held.command && held.ctrl,
            ..held
        };
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: held,
        };
        w.quick(vec![event(true), event(false)]);
    };
    let (start, shift) = (start::START, Modifiers::SHIFT);
    press(&mut w, Key::Tab, start);
    assert_eq!(range(&w), Some(48_000..96_000), "{}", w.studio.status);
    press(&mut w, Key::Quote, Modifiers::COMMAND | start | shift);
    assert_eq!(range(&w), Some(48_000..168_000));
    press(&mut w, Key::L, Modifiers::COMMAND | start);
    assert_eq!(range(&w), Some(48_000..96_000), "back from the last one");
    press(&mut w, Key::Tab, BACK | start);
    assert_eq!(range(&w), Some(0..48_000));
    // All clips of the list, in one step, and no file has another name.
    let before = w.studio.doc.clone().ok_or("a session")?;
    let steps = w.studio.history.done();
    w.studio.clip_list_do(clip_list::Do::All);
    w.studio.clip_list_do(clip_list::Do::Batch);
    let Some(clip_list::Dialog::Batch(how, false)) = &mut w.studio.clip_list.dialog else {
        return Err("no dialog".into());
    };
    how.0.replace = brotools_engine::Replace {
        on: true,
        clear: true,
        with: "Take".into(),
        ..Default::default()
    };
    how.0.numbers.on = true;
    w.frame(vec![]);
    press(&mut w, Key::Enter, Modifiers::NONE);
    let after = w.studio.doc.clone().ok_or("a session")?;
    assert_eq!(w.studio.history.done(), steps + 1, "{}", w.studio.status);
    for (a, b) in before.tracks.iter().zip(&after.tracks) {
        for (a, b) in a.clips.iter().zip(&b.clips) {
            assert!(clip_view::name(b).starts_with("Take"));
            assert_eq!((&a.media, a.start), (&b.media, b.start));
        }
    }
    // C major without a key signature.
    let key = after.steps_in_key();
    assert_eq!([key(60, 0, 1), key(64, 0, 1), key(60, 0, -1)], [62, 65, 59]);
    // The Transport is hidden and stays open. Another window shows them all again.
    w.studio.floats.transport = true;
    let picture = |w: &mut tools::tests::Window| {
        let ctx = w.ctx.clone();
        _ = ctx.run(Default::default(), |ctx| {
            let asked = std::mem::take(&mut w.studio.floats.asked);
            w.studio.floats.hidden = window::begin(ctx, asked);
            w.studio.floats(ctx, true);
        });
    };
    picture(&mut w);
    picture(&mut w);
    press(&mut w, Key::W, Modifiers::COMMAND | Modifiers::ALT | start);
    picture(&mut w);
    assert!(window::hides(&w.ctx) && w.studio.floats.transport);
    w.studio.floats.counter = true;
    picture(&mut w);
    assert!(!window::hides(&w.ctx));
    Ok(())
}
